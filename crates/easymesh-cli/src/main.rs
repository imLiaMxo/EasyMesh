//! The command-line tool: `generate`, `info`, `props` and `where`.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use anyhow::{bail, Context};
use clap::{Args, Parser, Subcommand, ValueEnum};
use easymesh_core::{
    generate, map_search_path,
    nav::{NAV_SUBVERSION, NAV_VERSION},
    read_nav,
    save::save_replacing_with,
    steam::{self, Detection, GmodInstall},
    write_nav, AnalysisOptions, Bsp, GenControl, GenError, GenOptions, LoadReport, ModelOutcome,
    ModelResult, NavArea, NavMesh, Phase, Progress, PropError, PropKind, SearchPath, SkipReason,
    SolidOptions, Stats, VisData, World,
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
    /// List what became of each prop model of a map
    Props {
        #[arg(value_name = "MAP.bsp")]
        map: PathBuf,
        #[command(flatten)]
        game: GameArgs,
    },
    /// Show where Garry's Mod and other games were found
    Where {
        /// The GarrysMod folder, instead of looking for it
        #[arg(long, value_name = "FOLDER")]
        game: Option<PathBuf>,
    },
}

/// Where the game's content comes from.
#[derive(Args)]
struct GameArgs {
    /// The GarrysMod folder [default: found through Steam]
    #[arg(long, value_name = "FOLDER", conflicts_with = "no_game")]
    game: Option<PathBuf>,
    /// Use only the files packed into the map
    #[arg(long)]
    no_game: bool,
}

/// What is worked out about the areas.
#[derive(Clone, Copy, ValueEnum)]
enum Preset {
    /// What nav_generate does in GMod: hiding spots and visibility
    Gmod,
    /// Areas and connections only, without analysis. The quickest
    Mesh,
    /// Sniper spots and encounter spots too, as GMod does with nav_quicksave 0
    Full,
}

impl Preset {
    fn options(self) -> GenOptions {
        let mut opts = GenOptions::gmod();
        match self {
            Preset::Gmod => {}
            Preset::Mesh => opts.analysis = AnalysisOptions::default(),
            Preset::Full => {
                opts.analysis.sniper_spots = true;
                opts.analysis.encounter_spots = true;
            }
        }
        opts
    }
}

/// Which steps of analysis to do.
#[derive(Args)]
#[command(next_help_heading = "Analysis")]
struct AnalysisArgs {
    /// What to work out about the areas. The switches below change it
    #[arg(long, value_enum, default_value_t = Preset::Gmod)]
    preset: Preset,
    /// Find places to hide
    #[arg(long, conflicts_with = "no_hiding_spots")]
    hiding_spots: bool,
    /// Do not find places to hide
    #[arg(long)]
    no_hiding_spots: bool,
    /// Tell which hiding spots suit a sniper. Needs hiding spots
    #[arg(long, conflicts_with = "no_sniper_spots")]
    sniper_spots: bool,
    /// Do not look for sniper spots
    #[arg(long)]
    no_sniper_spots: bool,
    /// Find the hiding spots that come into view on the way through each area.
    /// Needs hiding spots
    #[arg(long, conflicts_with = "no_encounter_spots")]
    encounter_spots: bool,
    /// Do not find encounter spots
    #[arg(long)]
    no_encounter_spots: bool,
    /// Work out which areas can be seen from each area
    #[arg(long, conflicts_with = "no_visibility")]
    visibility: bool,
    /// Do not work out visibility
    #[arg(long)]
    no_visibility: bool,
    /// How far apart areas can be and still see each other, 100 to 100000
    /// [default: 6000]
    #[arg(long, value_name = "UNITS", allow_negative_numbers = true)]
    max_view_distance: Option<f32>,
    /// Threads for analysis, up to 256; 0 is as many as suit the machine. The
    /// file is the same with any number
    #[arg(long, value_name = "N", default_value_t = 0)]
    threads: usize,
}

impl AnalysisArgs {
    /// The options of the preset, with the switches applied.
    fn options(&self) -> GenOptions {
        let mut opts = self.preset.options();
        let steps = &mut opts.analysis;
        for (step, on, off) in [
            (
                &mut steps.hiding_spots,
                self.hiding_spots,
                self.no_hiding_spots,
            ),
            (
                &mut steps.sniper_spots,
                self.sniper_spots,
                self.no_sniper_spots,
            ),
            (
                &mut steps.encounter_spots,
                self.encounter_spots,
                self.no_encounter_spots,
            ),
            (&mut steps.visibility, self.visibility, self.no_visibility),
        ] {
            *step = (*step || on) && !off;
        }
        if let Some(distance) = self.max_view_distance {
            opts.max_view_distance = distance;
        }
        opts.threads = self.threads;
        opts
    }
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
    #[command(flatten)]
    game: GameArgs,
    /// Do not collide with static props
    #[arg(long)]
    no_static_props: bool,
    /// Also collide with fixed entity props and prop doors
    #[arg(long)]
    dynamic_props: bool,
    /// Also collide with loose physics props
    #[arg(long)]
    loose_props: bool,
    #[command(flatten)]
    analysis: AnalysisArgs,
    /// Also start from all walkable ground inside the map, not only from a spawn
    #[arg(long, help_heading = "EasyMesh's own fixes, which GMod does not have")]
    seed_all: bool,
    /// Remove tiny groups of areas that are cut off from the rest
    #[arg(long, help_heading = "EasyMesh's own fixes, which GMod does not have")]
    clean_tiny_areas: bool,
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Generate(args) => run_generate(&args),
        Command::Info { file } => run_info(&file),
        Command::Props { map, game } => run_props(&map, &game),
        Command::Where { game } => run_where(game.as_deref()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            note(&format!("error: {error:#}"));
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
        seed_all_walkable: args.seed_all,
        clean_tiny_areas: args.clean_tiny_areas,
        ..args.analysis.options()
    };
    if let Some(limit) = args.slope_limit {
        opts.slope_limit = limit;
    }
    if let Some(size) = args.max_area_size {
        opts.area_max_size = size;
    }
    let solid = SolidOptions {
        brush_entities: !args.no_brush_entities,
        static_props: !args.no_static_props,
        dynamic_props: args.dynamic_props,
        loose_props: args.loose_props,
    };

    let map = &args.map;
    let path = args
        .output
        .clone()
        .unwrap_or_else(|| map.with_extension("nav"));
    if would_overwrite(&path, map) {
        bail!("the output would overwrite the map itself");
    }
    // Before the game's archives are opened and the map is read, which take a while.
    opts.validate()
        .map_err(|why| name_flags(GenError::InvalidOptions(why)))?;
    let install = find_install(&args.game)?;
    let bsp = read_map(map)?;
    let (world, report) = load_world(&bsp, install.as_ref(), &solid);
    let out = generate(&bsp, &world, &opts, &mut Reporter::default()).map_err(name_flags)?;

    let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
    let nav = |mut file: &mut dyn Write| write_nav(&out.mesh, &mut file);
    save_replacing_with(&path, &nav, &backup_stamp(now))?;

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
    summary += &describe_start(&stats, args.seed_all);
    if stats.hiding_spots > 0 {
        summary += &format!("hiding spots: {}\n", stats.hiding_spots);
    }
    let seeing = count_seeing(&out.mesh);
    if seeing > 0 {
        summary += &format!("visibility: computed for {seeing} areas\n");
    }
    if let Some(problem) = stats.vis_data.and_then(VisData::problem) {
        summary += &format!("{problem}\n");
    }
    if stats.removed_areas > 0 {
        summary += &format!("removed: {} tiny areas\n", stats.removed_areas);
    }
    summary += &describe_props(&report);
    print(&summary)
}

/// The line that says where the map was explored from, if that is not simply
/// `info_player_start`.
fn describe_start(stats: &Stats, seed_all: bool) -> String {
    let everywhere = "all walkable ground";
    let why = if stats.seed_fallback {
        " (no info_player_start)"
    } else {
        ""
    };
    match (&stats.seed_class[..], seed_all) {
        ("", _) => format!("started from {everywhere} (no usable spawn)\n"),
        (class, true) => format!("started from {class} and {everywhere}{why}\n"),
        (class, false) if stats.seed_fallback => format!("started from {class}{why}\n"),
        _ => String::new(),
    }
}

/// How many areas say what can be seen, themselves or through another area.
fn count_seeing(mesh: &NavMesh) -> usize {
    let is_known = |a: &&NavArea| !a.visible.is_empty() || a.inherit_visibility_from != 0;
    mesh.areas.iter().filter(is_known).count()
}

fn read_map(map: &Path) -> anyhow::Result<Bsp> {
    let bytes = fs::read(map).with_context(|| format!("cannot read {}", map.display()))?;
    Bsp::parse(&bytes).with_context(|| map.display().to_string())
}

/// Looks for Steam and Garry's Mod.
///
/// `EASYMESH_STEAM_ROOTS` is a hook for tests: if it is set, the Steam folders it
/// lists, separated as in `PATH`, are used instead of this machine's own.
fn detect() -> Detection {
    match std::env::var_os("EASYMESH_STEAM_ROOTS") {
        Some(roots) => steam::detect_from(&std::env::split_paths(&roots).collect::<Vec<_>>()),
        None => steam::detect(),
    }
}

/// The install in a folder that the user picked, with every library that Steam
/// is known to have.
fn install_at(folder: &Path) -> anyhow::Result<GmodInstall> {
    GmodInstall::with_libraries(folder.to_path_buf(), &detect()).with_context(|| {
        format!(
            "{} is not a Garry's Mod folder (expected garrysmod/garrysmod_dir.vpk inside it)",
            folder.display()
        )
    })
}

/// The install to take content from, if any.
fn find_install(args: &GameArgs) -> anyhow::Result<Option<GmodInstall>> {
    match &args.game {
        _ if args.no_game => Ok(None),
        Some(folder) => install_at(folder).map(Some),
        None => Ok(detect().gmod),
    }
}

/// Makes the collision world of a map and tells the user what was wrong on the
/// way.
fn load_world(
    bsp: &Bsp,
    install: Option<&GmodInstall>,
    options: &SolidOptions,
) -> (World, LoadReport) {
    // Opening every archive of the game takes a while.
    let needs_models = options.static_props || options.dynamic_props || options.loose_props;
    let (game, game_warnings) = match install {
        _ if !needs_models => (SearchPath::default(), Vec::new()),
        Some(install) => install.search_path(),
        None => {
            note("game content: not found (props without packed models are ignored)");
            (SearchPath::default(), Vec::new())
        }
    };
    let (content, map_warning) = map_search_path(bsp, &game);
    map_warning
        .iter()
        .chain(&game_warnings)
        .for_each(|w| warn(w));
    let (world, report) = World::from_bsp_with_content(bsp, &content, options);
    report.warnings.iter().for_each(|w| warn(w));
    (world, report)
}

/// The lines of the `generate` summary that are about props.
fn describe_props(report: &LoadReport) -> String {
    let mut text = format!(
        "props: {} static, {} dynamic, {} loose\n",
        report.static_props, report.dynamic_props, report.loose_props
    );
    let skipped: usize = report.skipped.iter().map(|(.., count)| count).sum();
    if skipped > 0 {
        let models: BTreeSet<&str> = report.skipped.iter().map(|(m, ..)| m.as_str()).collect();
        text += &format!(
            "skipped: {skipped} props across {} models (run \"easymesh-cli props\" for the list)\n",
            models.len()
        );
    }
    if report.left_out > 0 {
        text += &format!(
            "left out: {} props (limits reached; see warnings)\n",
            report.left_out
        );
    }
    if report.damaged_models > 0 {
        text += &format!(
            "damaged: {} models lost part of their collision\n",
            report.damaged_models
        );
    }
    text
}

fn run_props(map: &Path, game: &GameArgs) -> anyhow::Result<()> {
    let install = find_install(game)?;
    let bsp = read_map(map)?;
    let everything = SolidOptions {
        brush_entities: true,
        static_props: true,
        dynamic_props: true,
        loose_props: true,
    };
    let (_, report) = load_world(&bsp, install.as_ref(), &everything);
    print(&list_models(report.models))
}

/// What `props` prints: a line for each entry, most placements first, with tabs
/// between the columns, then the totals.
fn list_models(mut models: Vec<ModelOutcome>) -> String {
    // Stable, so the kinds of a model stay in their order.
    models.sort_by(|a, b| {
        let by_count = b.placements.cmp(&a.placements);
        by_count.then_with(|| a.model.cmp(&b.model))
    });
    let mut text = String::new();
    let (mut ok, mut skipped, mut left_out) = (0, 0, 0);
    for entry in &models {
        let count = entry.placements;
        match entry.result {
            ModelResult::Loaded { .. } => ok += count,
            ModelResult::Skipped(_) => skipped += count,
            ModelResult::LeftOut => left_out += count,
        }
        let kind = match entry.kind {
            PropKind::Static => "static",
            PropKind::Dynamic => "dynamic",
            PropKind::Loose => "loose",
        };
        text += &format!(
            "{count}\t{kind}\t{}\t{}\t[{}]\n",
            one_line(&describe_result(&entry.result)),
            one_line(&entry.model),
            one_line(entry.source.as_deref().unwrap_or("-")),
        );
    }
    let names: BTreeSet<&str> = models.iter().map(|m| m.model.as_str()).collect();
    text += &format!(
        "\n{} models, {} placements: {ok} ok, {skipped} skipped, {left_out} left out\n",
        names.len(),
        ok + skipped + left_out
    );
    text
}

/// The outcome column of `props`.
fn describe_result(result: &ModelResult) -> String {
    match result {
        &ModelResult::Loaded {
            pieces,
            boxed,
            damaged,
            bounding_box,
        } => {
            let mut text = format!("ok {pieces} pieces");
            if bounding_box {
                text += " (bounding box)";
            }
            if boxed > 0 {
                text += &format!(" ({boxed} boxed)");
            }
            if damaged {
                text += " (damaged)";
            }
            text
        }
        ModelResult::Skipped(reason) => describe_skip(reason),
        ModelResult::LeftOut => "left out (see warnings)".to_owned(),
    }
}

fn describe_skip(reason: &SkipReason) -> String {
    match reason {
        SkipReason::ModelNotFound => "model not found".to_owned(),
        SkipReason::ModelUnreadable(why) => format!("model unreadable: {why}"),
        SkipReason::CollisionNotFound => "collision file not found".to_owned(),
        SkipReason::CollisionUnreadable(PropError::UnsupportedCollision(what)) => {
            format!("collision file unreadable: {what}")
        }
        SkipReason::CollisionUnreadable(why) => format!("collision file unreadable: {why}"),
        SkipReason::ChecksumMismatch => "model and collision do not match".to_owned(),
        SkipReason::NoUsablePieces => "no usable collision pieces".to_owned(),
        SkipReason::ContentUnreadable(why) => format!("could not be read: {why}"),
        SkipReason::BadPlacement => "position, angles or scale not usable".to_owned(),
    }
}

fn run_where(game: Option<&Path>) -> anyhow::Result<()> {
    let (install, libraries, tried) = match game {
        Some(folder) => {
            let install = install_at(folder)?;
            let libraries = install.libraries.clone();
            (Some(install), libraries, Vec::new())
        }
        None => {
            let found = detect();
            let libraries = match &found.gmod {
                Some(install) => install.libraries.clone(),
                None => found.libraries,
            };
            (found.gmod, libraries, found.tried)
        }
    };
    let mut text = match &install {
        Some(install) => format!("garrysmod: {}\n", shown(&install.root)),
        None => "garrysmod: not found\n".to_owned(),
    };
    // A library that Steam lists may be on a drive that is not there.
    for library in libraries.iter().filter(|l| l.is_dir()) {
        text += &format!("library: {}\n", shown(library));
    }
    let mut sources = 0;
    if let Some(install) = &install {
        for game in install.other_games() {
            text += &format!("game: {} ({})\n", game.name, shown(&game.root));
        }
        let (search, warnings) = install.search_path();
        warnings.iter().for_each(|w| warn(w));
        sources = search.sources().count();
    }
    text += &format!("sources: {sources}\n");
    if install.is_none() {
        text += "looked in:\n";
        for place in &tried {
            text += &format!("  {}\n", one_line(place));
        }
    }
    print(&text)
}

/// A path as it is printed.
fn shown(path: &Path) -> String {
    one_line(&path.display().to_string())
}

/// Text from files and maps may hold characters that would break the layout of
/// the output, or control the terminal.
fn one_line(text: &str) -> String {
    text.replace(char::is_control, "?")
}

/// Writes a line to stderr.
fn note(line: &str) {
    // There is nowhere left to report a failure to write this.
    let _ = writeln!(io::stderr(), "{}", one_line(line));
}

fn warn(warning: &str) {
    note(&format!("warning: {warning}"));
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
        ("max_view_distance ", "--max-view-distance "),
        ("threads ", "--threads "),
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
    let spots = mesh.areas.iter().flat_map(|area| &area.hiding_spots);
    for (name, count) in [
        ("hiding_spots", spots.clone().count()),
        ("sniper_spots", spots.filter(|s| s.suits_sniper()).count()),
        (
            "encounters",
            mesh.areas.iter().map(|a| a.encounters.len()).sum(),
        ),
        ("visibility_areas", count_seeing(mesh)),
        (
            "visibility_entries",
            mesh.areas.iter().map(|a| a.visible.len()).sum(),
        ),
        (
            "visibility_inherited",
            mesh.areas
                .iter()
                .filter(|a| a.inherit_visibility_from != 0)
                .count(),
        ),
    ] {
        text += &format!("{name} {count}\n");
    }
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
                Phase::Analyzing => "analysing",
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
    use clap::CommandFactory;

    #[test]
    fn the_help_gives_the_default_view_distance_of_the_library() {
        let command = Cli::command();
        let generate = command.find_subcommand("generate").unwrap();
        let mut args = generate.get_arguments();
        let arg = args.find(|a| a.get_id() == "max_view_distance").unwrap();
        let help = arg.get_help().unwrap().to_string();
        let default = GenOptions::default().max_view_distance;
        assert!(help.ends_with(&format!("[default: {default}]")), "{help}");
    }

    #[test]
    fn backups_are_stamped_with_date_and_minute() {
        // 2026-03-04 05:06:07 UTC.
        let now = OffsetDateTime::from_unix_timestamp(1_772_600_767).unwrap();
        assert_eq!(backup_stamp(now), "2026-03-04_0506");
    }

    #[test]
    fn skip_reasons_are_in_plain_words() {
        let legacy = PropError::UnsupportedCollision("legacy solid");
        for (reason, words) in [
            (SkipReason::ModelNotFound, "model not found"),
            (SkipReason::CollisionNotFound, "collision file not found"),
            (
                SkipReason::CollisionUnreadable(legacy),
                "collision file unreadable: legacy solid",
            ),
            (
                SkipReason::CollisionUnreadable(PropError::Truncated),
                "collision file unreadable: the file is cut short or refers past its end",
            ),
            (
                SkipReason::ModelUnreadable(PropError::UnsupportedModelVersion(9)),
                "model unreadable: unsupported model version 9",
            ),
            (
                SkipReason::ChecksumMismatch,
                "model and collision do not match",
            ),
            (SkipReason::NoUsablePieces, "no usable collision pieces"),
            (
                SkipReason::BadPlacement,
                "position, angles or scale not usable",
            ),
        ] {
            assert_eq!(describe_skip(&reason), words);
        }
    }

    #[test]
    fn outcomes_mention_boxed_pieces_and_damage() {
        let loaded = ModelResult::Loaded {
            pieces: 3,
            boxed: 2,
            damaged: true,
            bounding_box: false,
        };
        assert_eq!(describe_result(&loaded), "ok 3 pieces (2 boxed) (damaged)");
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
        assert_eq!(at(Phase::Analyzing, 0, 9001).as_deref(), Some("analysing"));
        assert_eq!(at(Phase::Analyzing, 256, 99_000), None);
        assert_eq!(
            at(Phase::Finishing, 0, 99_001).as_deref(),
            Some("finishing")
        );
    }
}
