//! The command-line tool: `generate` and `info`.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::{bail, Context};
use clap::{Args, Parser, Subcommand};
use easymesh_core::{
    generate,
    nav::{NAV_SUBVERSION, NAV_VERSION},
    read_nav,
    save::save_replacing,
    write_nav, Bsp, GenControl, GenError, GenOptions, NavMesh, Phase, Progress, SolidOptions,
    World,
};
use time::OffsetDateTime;

/// Makes Garry's Mod nav meshes from Source engine maps.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Generate the .nav file of a map
    Generate(GenerateArgs),
    /// Describe a .nav file
    Info {
        #[arg(value_name = "FILE.nav")]
        file: PathBuf,
    },
}

// The values are checked by the library, so negative ones are let through to it.
#[derive(Args)]
struct GenerateArgs {
    #[arg(value_name = "MAP.bsp")]
    map: PathBuf,
    /// Where to write [default: the map's path, ending in .nav]
    #[arg(short, value_name = "OUT.nav")]
    output: Option<PathBuf>,
    /// Treat brush entities as if they were not there
    #[arg(long)]
    no_brush_entities: bool,
    /// Only start from info_player_start, as GMod does
    #[arg(long)]
    no_spawn_fallback: bool,
    /// Also find the map's ladders
    #[arg(long)]
    ladders: bool,
    /// Steepest walkable ground, as the upward part of its normal
    #[arg(long, value_name = "F", allow_negative_numbers = true)]
    slope_limit: Option<f32>,
    /// Longest side of an area, in steps of 25 units
    #[arg(long, value_name = "N", allow_negative_numbers = true)]
    max_area_size: Option<i32>,
    /// Do not make areas on the tops of fences
    #[arg(long)]
    no_fence_tops: bool,
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Generate(args) => run_generate(&args),
        Command::Info { file } => run_info(&file),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // There is nowhere left to report a failure to write this.
            let _ = writeln!(io::stderr(), "error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run_generate(args: &GenerateArgs) -> anyhow::Result<()> {
    let started = Instant::now();
    let mut opts = GenOptions {
        spawn_fallback: !args.no_spawn_fallback,
        ladders: args.ladders,
        fence_tops: !args.no_fence_tops,
        ..GenOptions::default()
    };
    if let Some(limit) = args.slope_limit {
        opts.slope_limit = limit;
    }
    if let Some(size) = args.max_area_size {
        opts.area_max_size = size;
    }
    let solid = SolidOptions {
        brush_entities: !args.no_brush_entities,
        ..SolidOptions::default()
    };

    let map = &args.map;
    let path = args
        .output
        .clone()
        .unwrap_or_else(|| map.with_extension("nav"));
    if would_overwrite(&path, map) {
        bail!("the output would overwrite the map itself");
    }
    let bytes = fs::read(map).with_context(|| format!("cannot read {}", map.display()))?;
    let bsp = Bsp::parse(&bytes).with_context(|| map.display().to_string())?;
    let world = World::from_bsp(&bsp, &solid);
    let out = generate(&bsp, &world, &opts, &mut Reporter::default()).map_err(name_flags)?;

    // All of it is made before the disk is touched.
    let mut nav = Vec::new();
    write_nav(&out.mesh, &mut nav).context("cannot encode the mesh")?;
    let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
    save_replacing(&path, &nav, &backup_stamp(now))?;

    let stats = out.stats;
    let mut summary = format!(
        "{} areas, {} connections, {} ladders, {} nodes in {:.2}s -> {}\n",
        stats.areas,
        stats.connections,
        stats.ladders,
        stats.nodes,
        started.elapsed().as_secs_f64(),
        path.display()
    );
    if stats.seed_fallback {
        summary += &format!("started from {} (no info_player_start)\n", stats.seed_class);
    }
    print(&summary)
}

/// The time as it is put in the name of a backup.
fn backup_stamp(now: OffsetDateTime) -> String {
    format!(
        "{:04}-{:02}-{:02}_{:02}{:02}",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute()
    )
}

/// Whether writing to `output` would replace `map`, or some other map.
fn would_overwrite(output: &Path, map: &Path) -> bool {
    let is_bsp = output
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("bsp"));
    is_bsp || {
        // The output may not exist yet, so only its directory is resolved.
        let directory = match output.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        match (
            fs::canonicalize(map),
            fs::canonicalize(directory),
            output.file_name(),
        ) {
            (Ok(map), Ok(directory), Some(name)) => directory.join(name) == map,
            // Reading the map or writing the output will say what is wrong.
            _ => false,
        }
    }
}

/// Makes a complaint about an option name the flag that sets it.
fn name_flags(error: GenError) -> GenError {
    let GenError::InvalidOptions(why) = error else {
        return error;
    };
    let flags = [
        ("area_max_size ", "--max-area-size "),
        ("slope_limit ", "--slope-limit "),
    ];
    let renamed = flags.iter().find_map(|(field, flag)| {
        let rest = why.strip_prefix(field)?;
        Some(format!("{flag}{rest}"))
    });
    GenError::InvalidOptions(renamed.unwrap_or(why))
}

fn run_info(file: &Path) -> anyhow::Result<()> {
    let bytes = fs::read(file).with_context(|| format!("cannot read {}", file.display()))?;
    let mesh = read_nav(&bytes).with_context(|| file.display().to_string())?;
    print(&describe(&mesh))
}

/// What `info` prints.
fn describe(mesh: &NavMesh) -> String {
    let links = mesh.areas.iter().flat_map(|area| &area.connections);
    // `read_nav` accepts no other version or sub-version.
    let mut text = format!(
        "version {NAV_VERSION}\nsubversion {NAV_SUBVERSION}\nbsp_size {}\nanalyzed {}\n\
         areas {}\nconnections {}\nladders {}\n",
        mesh.bsp_size,
        u8::from(mesh.analyzed),
        mesh.areas.len(),
        links.map(Vec::len).sum::<usize>(),
        mesh.ladders.len()
    );
    // Two opposite corners and the heights of the other two.
    let mut points = mesh.areas.iter().flat_map(|area| {
        let (mut ne, mut sw) = (area.nw, area.se);
        (ne.x, ne.z) = (area.se.x, area.ne_z);
        (sw.x, sw.z) = (area.nw.x, area.sw_z);
        [area.nw, ne, area.se, sw]
    });
    if let Some(first) = points.next() {
        let (min, max) = points.fold((first, first), |(min, max), p| (min.min(p), max.max(p)));
        text += &format!(
            "bounds {} {} {} {} {} {}\n",
            min.x, min.y, min.z, max.x, max.y, max.z
        );
    }
    text
}

/// Writes to stdout. A reader that has stopped listening is not an error.
fn print(text: &str) -> anyhow::Result<()> {
    match io::stdout().write_all(text.as_bytes()) {
        Err(error) if error.kind() != io::ErrorKind::BrokenPipe => {
            Err(error).context("cannot write to stdout")
        }
        _ => Ok(()),
    }
}

/// Puts progress on stderr.
#[derive(Default)]
struct Reporter {
    phase: Option<Phase>,
    last_line: Option<Instant>,
}

impl Reporter {
    /// The line to show for `progress`, if there is one.
    fn line(&mut self, progress: Progress, now: Instant) -> Option<String> {
        let line = if self.phase != Some(progress.phase) {
            self.phase = Some(progress.phase);
            match progress.phase {
                Phase::Sampling => "sampling",
                Phase::CreatingAreas => "creating areas",
                Phase::Finishing => "finishing",
            }
            .to_owned()
        } else if progress.phase == Phase::Sampling
            && self
                .last_line
                .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(1))
        {
            format!("sampling: {} nodes", progress.current)
        } else {
            return None;
        };
        self.last_line = Some(now);
        Some(line)
    }
}

impl GenControl for Reporter {
    fn progress(&mut self, progress: Progress) {
        if let Some(line) = self.line(progress, Instant::now()) {
            // Generating goes on if nobody can be told about it.
            let _ = writeln!(io::stderr(), "{line}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backups_are_stamped_with_date_and_minute() {
        // 2026-03-04 05:06:07 UTC.
        let now = OffsetDateTime::from_unix_timestamp(1_772_600_767).unwrap();
        assert_eq!(backup_stamp(now), "2026-03-04_0506");
    }

    #[test]
    fn sampling_is_reported_at_most_once_a_second() {
        let mut reporter = Reporter::default();
        let start = Instant::now();
        let mut at = |phase, current, millis| {
            let progress = Progress {
                phase,
                current,
                total: None,
            };
            reporter.line(progress, start + Duration::from_millis(millis))
        };
        assert_eq!(at(Phase::Sampling, 0, 0).as_deref(), Some("sampling"));
        assert_eq!(at(Phase::Sampling, 10, 999), None);
        assert_eq!(
            at(Phase::Sampling, 20, 1000).as_deref(),
            Some("sampling: 20 nodes")
        );
        assert_eq!(at(Phase::Sampling, 30, 1999), None);
        assert!(at(Phase::CreatingAreas, 0, 2000).is_some());
        assert_eq!(at(Phase::CreatingAreas, 1, 9000), None);
        assert_eq!(at(Phase::Finishing, 0, 9001).as_deref(), Some("finishing"));
    }
}
