//! Generating the mesh of one map.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use easymesh_core::content::{ContentPath, Source};
use easymesh_core::maps::{content_for_map, read_map, MapEntry, MapOrigin, MapReadError};
use easymesh_core::save::save_replacing_with;
use easymesh_core::steam::SourceKind;
use easymesh_core::{
    generate, write_nav, Bsp, Cancelled, GenControl, GenError, LoadControl, LoadStep, Phase, World,
};
use serde::{Serialize, Serializer};

use crate::options::{in_plain_words, Options};
use crate::session::Session;
use crate::settings::SaveTo;
use crate::summary::{full_stop, sentence, Summary};

/// The least time between two reports of one stage: 20 a second.
const REPORT_INTERVAL: Duration = Duration::from_millis(50);

/// What a job is doing, in the order it does it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    ReadingMap,
    LoadingContent,
    /// Counts props.
    LoadingProps,
    /// Counts the nodes so far; how many there will be is not known.
    Sampling,
    /// Counts passes.
    CreatingAreas,
    /// Counts areas. Left out if the options ask for no analysis.
    Analyzing,
    Saving,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Progress {
    pub stage: Stage,
    pub current: u64,
    /// `None` if it is not known, or if there is nothing to count.
    pub total: Option<u64>,
    /// Since the job started.
    pub seconds: f32,
}

/// Why there is no mesh. Serialised as `{ kind, message }`, where the message is
/// what this displays.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum JobError {
    #[error("The map has no spawn point to start from.")]
    NoSpawn,
    #[error("No walkable ground was found under the map's spawn points.")]
    SpawnWithoutGround,
    #[error("No walkable ground large enough for an area was found.")]
    NoAreas,
    #[error("Cancelled. Nothing was saved.")]
    Cancelled,
    /// Holds a sentence for the user.
    #[error("{0}")]
    Failed(String),
}

impl Serialize for JobError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Shape {
            kind: &'static str,
            message: String,
        }
        let kind = match self {
            JobError::NoSpawn => "noSpawn",
            JobError::SpawnWithoutGround => "spawnWithoutGround",
            JobError::NoAreas => "noAreas",
            JobError::Cancelled => "cancelled",
            JobError::Failed(_) => "failed",
        };
        let message = self.to_string();
        Shape { kind, message }.serialize(serializer)
    }
}

impl From<Cancelled> for JobError {
    fn from(_: Cancelled) -> JobError {
        JobError::Cancelled
    }
}

/// Generates the mesh of a map and saves it. This takes as long as it takes, so it
/// is not for the thread that the window is on.
///
/// `stamp` is the time as text, such as `2026-12-25_1430`, for the name of the
/// backup if there is a file already. Once `cancel` is true the job ends with
/// [`JobError::Cancelled`]. If it fails or is cancelled, nothing on the disk has
/// changed. Writing the file is one step that is not interrupted: cancelling after
/// it has begun is too late, and the job ends well.
///
/// A panic in here is not caught, so whoever runs this on a thread has to see to
/// it that a job that panics counts as ended too.
///
/// `progress` is called at the start and the end of what each stage has to
/// report, and in between at most 20 times a second.
pub fn run_job(
    session: &Session,
    map: u32,
    options: &Options,
    save_to: &SaveTo,
    stamp: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<Summary, JobError> {
    let cancelled = || cancel.load(Ordering::Relaxed);
    let mut watch = Watch::new(&cancelled, progress);
    run(session, map, options, save_to, stamp, &mut watch)
}

fn run(
    session: &Session,
    map: u32,
    options: &Options,
    save_to: &SaveTo,
    stamp: &str,
    watch: &mut Watch,
) -> Result<Summary, JobError> {
    let failed = |why: String| JobError::Failed(why);
    let (gen_options, solid_options) = options.to_core().map_err(invalid_options)?;
    let entry = session
        .map(map)
        .ok_or_else(|| failed("This map is not in the list any more.".to_owned()))?;
    let path = session
        .save_path(map, save_to)
        .ok_or_else(|| failed("There is no folder to save to. Choose one first.".to_owned()))?;
    check_target(&path, entry)?;

    watch.enter(Stage::ReadingMap)?;
    let bytes = read_map(entry, Some(session.content())).map_err(|error| {
        // These start with the name of the map or file, which has to stay as it is.
        failed(full_stop(&match error {
            MapReadError::Content(why) => format!("{} could not be read: {why}", entry.name),
            other => other.to_string(),
        }))
    })?;
    watch.check()?;
    let bsp = Bsp::parse(&bytes)
        .map_err(|e| failed(full_stop(&format!("{} could not be read: {e}", entry.name))))?;
    // Maps can be hundreds of megabytes.
    drop(bytes);

    watch.enter(Stage::LoadingContent)?;
    let (content, packed_warning) = content_for_map(&bsp, entry, Some(session.content()));
    let mut warnings = Vec::from_iter(packed_warning);
    if options.needs_models() {
        warnings.extend(session.content().warnings.iter().cloned());
    }
    // Before there is one from this job.
    // The files packed into the map come first, but are left out if damaged.
    let has_packed = content.sources().count() > session.content().path.sources().count();
    let packed = content.sources().next().filter(|_| has_packed);
    warnings.extend(other_nav(session, entry, packed, &path));

    watch.enter(Stage::LoadingProps)?;
    let (world, report) = World::from_bsp_with_content_ctl(&bsp, &content, &solid_options, watch)?;
    let out = generate(&bsp, &world, &gen_options, watch)
        .map_err(|error| explain(error, options.seed_all_walkable))?;

    watch.enter(Stage::Saving)?;
    let mut summary = Summary::new(&out.mesh, out.stats, report, warnings, &content, &path);
    summary.visibility = options.visibility;
    summary.seed_all = options.seed_all_walkable;
    // The last chance: from here on the disk changes.
    watch.check()?;
    // Not put together in memory first, as visibility can make it large.
    let nav = |mut file: &mut dyn Write| write_nav(&out.mesh, &mut file);
    let saved = save_replacing_with(&path, &nav, stamp)
        .map_err(|e| failed(sentence(&format!("The mesh could not be saved: {e}"))))?;
    summary.backup = saved.backup.map(|backup| backup.display().to_string());
    summary.seconds = watch.seconds();
    Ok(summary)
}

fn invalid_options(why: String) -> JobError {
    // The library calls them by their names in its code.
    let why = in_plain_words(&why);
    JobError::Failed(sentence(&format!("An option cannot be used: {why}")))
}

/// Finds out before the work what would keep the mesh from being saved.
fn check_target(path: &Path, entry: &MapEntry) -> Result<(), JobError> {
    let folder = path.parent().unwrap_or(path);
    if !folder.is_dir() {
        let folder = folder.display();
        return Err(JobError::Failed(format!(
            "The folder to save to does not exist: {folder}"
        )));
    }
    let is_bsp = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("bsp"));
    // A map that is opened can have any name, even one that ends in `.nav`.
    let is_the_map = match &entry.origin {
        MapOrigin::File(map) => match (fs::canonicalize(map), fs::canonicalize(path)) {
            (Ok(map), Ok(path)) => map == path,
            // Then there is nothing to replace, or reading the map says why.
            _ => false,
        },
        MapOrigin::Source { .. } => false,
    };
    if is_bsp || is_the_map {
        return Err(JobError::Failed(
            "The mesh would replace the map itself. Choose another folder to save to.".to_owned(),
        ));
    }
    Ok(())
}

/// Says so if the map comes with a nav mesh of its own, since then there are two.
/// `packed` is what is packed into the map.
fn other_nav(
    session: &Session,
    entry: &MapEntry,
    packed: Option<&dyn Source>,
    saved_to: &Path,
) -> Option<String> {
    let name = ContentPath::new(&format!("maps/{}.nav", entry.name));
    let is_packed = packed.zip(name).is_some_and(|(p, name)| p.contains(&name));
    let place = if is_packed {
        "packed into the map itself".to_owned()
    } else {
        let MapOrigin::Source { index, path } = &entry.origin else {
            return None;
        };
        let source = session.content().path.sources().nth(*index)?;
        let info = session.content().sources.get(*index)?;
        let is_replaced = session.nav_in_source(entry).is_some_and(|p| p == saved_to);
        let is_game = matches!(info.kind, SourceKind::Game);
        if is_game || is_replaced || !source.contains(&path.with_extension("nav")) {
            return None;
        }
        let name = info.title.as_ref().unwrap_or(&info.name);
        format!("in {name}")
    };
    Some(format!(
        "There is another nav mesh for this map {place}. It is not known which of the two \
         Garry's Mod uses."
    ))
}

/// `everywhere` is whether all walkable ground was tried.
fn explain(error: GenError, everywhere: bool) -> JobError {
    match error {
        // The window offers to try all walkable ground for these, which would come
        // to the same again.
        GenError::NoSpawn | GenError::SpawnWithoutGround { .. } if everywhere => JobError::NoAreas,
        GenError::NoSpawn => JobError::NoSpawn,
        GenError::SpawnWithoutGround { .. } => JobError::SpawnWithoutGround,
        GenError::NoAreas => JobError::NoAreas,
        GenError::Cancelled => JobError::Cancelled,
        GenError::InvalidOptions(why) => invalid_options(why),
        GenError::TooLarge => {
            JobError::Failed("The map is too large to make a mesh for.".to_owned())
        }
        GenError::TooMuchVisibility => JobError::Failed(
            "The visibility data would be too large to keep in memory. Choose a smaller view \
             distance, or turn visibility off."
                .to_owned(),
        ),
        GenError::Invalid(why) => JobError::Failed(sentence(&format!(
            "The mesh was not saved, because of a mistake in EasyMesh: {why}"
        ))),
    }
}

/// Passes on progress, and says when to stop.
struct Watch<'a> {
    cancelled: &'a dyn Fn() -> bool,
    progress: &'a mut dyn FnMut(Progress),
    started: Instant,
    /// The last report that was passed on.
    last: Option<(Stage, Instant)>,
    /// A report since then that came too soon.
    held: Option<Progress>,
}

impl<'a> Watch<'a> {
    fn new(cancelled: &'a dyn Fn() -> bool, progress: &'a mut dyn FnMut(Progress)) -> Watch<'a> {
        Watch {
            cancelled,
            progress,
            started: Instant::now(),
            last: None,
            held: None,
        }
    }

    fn seconds(&self) -> f32 {
        self.started.elapsed().as_secs_f32()
    }

    fn check(&self) -> Result<(), Cancelled> {
        if (self.cancelled)() {
            return Err(Cancelled);
        }
        Ok(())
    }

    /// Begins a stage that cannot say how far it is yet.
    fn enter(&mut self, stage: Stage) -> Result<(), Cancelled> {
        self.report(stage, 0, None);
        self.check()
    }

    fn report(&mut self, stage: Stage, current: u64, total: Option<u64>) {
        self.report_at(Instant::now(), stage, current, total);
    }

    fn report_at(&mut self, now: Instant, stage: Stage, current: u64, total: Option<u64>) {
        let progress = Progress {
            stage,
            current,
            total,
            seconds: now.duration_since(self.started).as_secs_f32(),
        };
        if let Some((last_stage, at)) = self.last {
            if last_stage == stage && now.duration_since(at) < REPORT_INTERVAL {
                self.held = Some(progress);
                return;
            }
            if last_stage != stage {
                // So that each stage is seen to finish.
                if let Some(held) = self.held.take() {
                    (self.progress)(held);
                }
            }
        }
        self.held = None;
        self.last = Some((stage, now));
        (self.progress)(progress);
    }
}

impl LoadControl for Watch<'_> {
    fn step(&mut self, step: LoadStep<'_>) {
        match step {
            LoadStep::LoadingProps { done, total } => {
                self.report(Stage::LoadingProps, done as u64, Some(total as u64));
            }
            // The session has done that.
            LoadStep::OpeningSource { .. } => {}
        }
    }

    fn cancelled(&self) -> bool {
        (self.cancelled)()
    }
}

impl GenControl for Watch<'_> {
    fn progress(&mut self, progress: easymesh_core::Progress) {
        let stage = match progress.phase {
            Phase::Sampling => Stage::Sampling,
            Phase::CreatingAreas => Stage::CreatingAreas,
            Phase::Analyzing => Stage::Analyzing,
            // Too short to tell the user about.
            Phase::Finishing => return,
        };
        self.report(stage, progress.current, progress.total);
    }

    fn cancelled(&self) -> bool {
        (self.cancelled)()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{Fake, MISSING, PILLAR};
    use crate::options::Preset;
    use easymesh_core::bsp::MapBuilder;
    use easymesh_core::props::{write_mdl, write_phy};
    use easymesh_core::read_nav;
    use easymesh_core::testmaps::{box_piece, empty_room, flat_room, ladder_room};
    use glam::{vec3, Vec3};
    use serde_json::json;
    use std::cell::Cell;

    const STAMP: &str = "2026-03-04_0506";

    /// A fake install with one map.
    fn fake_with(map: MapBuilder) -> Fake {
        let fake = Fake::new();
        fake.game("maps/room.bsp", &map.build());
        fake
    }

    /// Runs a job on the first map, and gives what was reported too.
    fn run_first(
        session: &Session,
        options: &Options,
        save_to: &SaveTo,
    ) -> (Result<Summary, JobError>, Vec<Progress>) {
        let mut seen = Vec::new();
        let mut progress = |p| seen.push(p);
        let never = AtomicBool::new(false);
        let result = run_job(session, 0, options, save_to, STAMP, &never, &mut progress);
        (result, seen)
    }

    /// Runs a job that has to fail, and checks that it leaves everything alone.
    fn fail(fake: &Fake, session: &Session, options: &Options, save_to: &SaveTo) -> JobError {
        let before = fake.listing();
        let error = run_first(session, options, save_to).0.unwrap_err();
        assert_eq!(fake.listing(), before);
        error
    }

    fn message(error: &JobError) -> &str {
        match error {
            JobError::Failed(message) => message,
            other => panic!("{other:?}"),
        }
    }

    fn static_prop(map: MapBuilder, model: &str) -> MapBuilder {
        map.static_prop(model, Vec3::ZERO, Vec3::ZERO, 6)
    }

    /// The stages that were reported, each once.
    fn stages(seen: &[Progress]) -> Vec<Stage> {
        let mut stages: Vec<_> = seen.iter().map(|p| p.stage).collect();
        stages.dedup();
        stages
    }

    #[test]
    fn a_job_saves_a_nav_and_sums_it_up() {
        let fake = fake_with(flat_room());
        let session = fake.open();
        let options = Options::for_preset(Preset::MeshOnly);
        let run = || run_first(&session, &options, &SaveTo::GameMaps);
        let (summary, seen) = run();
        let summary = summary.unwrap();
        let path = fake.root().join("garrysmod").join("maps").join("room.nav");
        let mesh = read_nav(&fs::read(&path).unwrap()).unwrap();
        let [area] = &mesh.areas[..] else {
            panic!("{mesh:?}");
        };
        let bounds = [area.nw.x, area.nw.y, area.se.x, area.se.y];
        let expected = Summary {
            areas: 1,
            connections: 0,
            ladders: 0,
            nodes: 225,
            hiding_spots: 0,
            visibility: false,
            removed_areas: 0,
            seconds: summary.seconds,
            saved_to: path.display().to_string(),
            backup: None,
            started_from: None,
            seed_all: false,
            props: [0; 3],
            skipped: vec![],
            warnings: vec![],
            preview: summary.preview.clone(),
            bounds,
        };
        assert_eq!(summary, expected);
        assert!(summary.seconds > 0.0);
        let [rect] = summary.preview[..] else {
            panic!("{:?}", summary.preview);
        };
        assert_eq!([rect.x0, rect.y0, rect.x1, rect.y1], bounds);
        assert_eq!(rect.flags, area.attributes.bits());
        assert_eq!(
            stages(&seen),
            [
                Stage::ReadingMap,
                Stage::LoadingContent,
                Stage::LoadingProps,
                Stage::Sampling,
                Stage::CreatingAreas,
                Stage::Saving,
            ]
        );
        assert!(seen.is_sorted_by(|a, b| a.seconds <= b.seconds));

        let backup = format!("{}.{STAMP}.bak", path.display());
        let again = run().0.unwrap();
        assert_eq!(again.backup.as_deref(), Some(&backup[..]));
        assert!(Path::new(&backup).is_file());
    }

    #[test]
    fn a_map_in_an_addon_uses_the_games_models() {
        let fake = Fake::new();
        let spot = vec3(100., 100., 0.);
        let map = static_prop(flat_room(), PILLAR)
            .static_prop(MISSING, spot, Vec3::ZERO, 6)
            .static_prop(MISSING, -spot, Vec3::ZERO, 6)
            .entity(&[
                ("classname", "prop_dynamic"),
                ("model", PILLAR),
                ("solid", "6"),
                ("origin", "0 0 0"),
            ]);
        fake.workshop(9, "Room", &[("maps/room.bsp", &map.build())]);
        let session = fake.open();
        let run = |options: &Options| run_first(&session, options, &SaveTo::GameMaps);

        let (summary, seen) = run(&Options::default());
        let summary = summary.unwrap();
        assert_eq!(summary.props, [1, 0, 0]);
        let missing = |count| {
            [crate::SkippedModel {
                model: MISSING.to_owned(),
                reason: "model not found".to_owned(),
                count,
            }]
        };
        assert_eq!(summary.skipped, missing(2));
        assert!(summary.areas > 1);
        assert_eq!(summary.preview.len(), summary.areas);
        // The last of a stage is always passed on.
        let mut props = seen.iter().filter(|p| p.stage == Stage::LoadingProps);
        let last = props.next_back().unwrap();
        assert_eq!((last.current, last.total), (3, Some(3)));

        let dynamic = Options {
            dynamic_props: true,
            ..Options::default()
        };
        assert_eq!(run(&dynamic).0.unwrap().props, [1, 1, 0]);
        let none = Options {
            static_props: false,
            ..Options::default()
        };
        let summary = run(&none).0.unwrap();
        assert_eq!((summary.props, summary.skipped), ([0; 3], vec![]));
        assert_eq!(summary.areas, 1);
    }

    #[test]
    fn a_summary_says_whether_all_walkable_ground_was_used() {
        let fake = fake_with(flat_room());
        let session = fake.open();
        for seed_all in [false, true] {
            let options = Options {
                seed_all_walkable: seed_all,
                ..Options::for_preset(Preset::MeshOnly)
            };
            let summary = run_first(&session, &options, &SaveTo::GameMaps).0.unwrap();
            assert_eq!(summary.seed_all, seed_all);
            // The spawn is there either way.
            assert_eq!(summary.started_from, None);
        }
    }

    #[test]
    fn every_preset_runs_and_reports_its_stages() {
        let fake = fake_with(ladder_room(128.0));
        let session = fake.open();
        for preset in [Preset::Gmod, Preset::MeshOnly, Preset::Full] {
            let options = Options::for_preset(preset);
            let (summary, seen) = run_first(&session, &options, &SaveTo::GameMaps);
            let summary = summary.unwrap();
            assert_eq!(summary.ladders, 0);
            let is_analyzed = preset != Preset::MeshOnly;
            assert_eq!(summary.hiding_spots > 0, is_analyzed, "{preset:?}");
            assert_eq!(summary.visibility, is_analyzed, "{preset:?}");
            let reported = stages(&seen).contains(&Stage::Analyzing);
            assert_eq!(reported, is_analyzed, "{preset:?}");
        }
        let ladders = Options {
            ladders: true,
            ..Options::default()
        };
        let (summary, _) = run_first(&session, &ladders, &SaveTo::GameMaps);
        assert_eq!(summary.unwrap().ladders, 1);
    }

    #[test]
    fn another_kind_of_spawn_is_named() {
        let spawn = [
            ("classname", "info_player_terrorist"),
            ("origin", "-100 0 1"),
        ];
        let fake = fake_with(empty_room().entity(&spawn));
        let session = fake.open();
        let (summary, _) = run_first(&session, &Options::default(), &SaveTo::GameMaps);
        let from = summary.unwrap().started_from;
        assert_eq!(from.as_deref(), Some("info_player_terrorist"));
        let strict = Options {
            spawn_fallback: false,
            ..Options::default()
        };
        let error = fail(&fake, &session, &strict, &SaveTo::GameMaps);
        assert_eq!(error, JobError::NoSpawn);
    }

    #[test]
    fn each_kind_of_missing_start_has_its_own_error() {
        let start = |origin| [("classname", "info_player_start"), ("origin", origin)];
        let post = MapBuilder::new().solid_box(vec3(-20., -20., -16.), vec3(20., 20., 0.));
        for (map, expected) in [
            (empty_room(), JobError::NoSpawn),
            (
                empty_room().entity(&start("5000 5000 0")),
                JobError::SpawnWithoutGround,
            ),
            (post.entity(&start("0 0 1")), JobError::NoAreas),
        ] {
            let fake = fake_with(map);
            let session = fake.open();
            let error = fail(&fake, &session, &Options::default(), &SaveTo::GameMaps);
            assert_eq!(error, expected);
        }
        // Trying everywhere would not help if that has been done.
        let class = || "x".to_owned();
        for error in [
            GenError::NoSpawn,
            GenError::SpawnWithoutGround { class: class() },
        ] {
            assert_eq!(explain(error, true), JobError::NoAreas);
        }
    }

    #[test]
    fn what_keeps_a_job_from_running_is_said_plainly() {
        let fake = fake_with(flat_room());
        fake.game("maps/zz_bad.bsp", b"nonsense");
        let mut session = fake.open();
        let options = Options::default();
        let error = |save_to: &SaveTo| fail(&fake, &session, &options, save_to);

        let missing = fake.path("nowhere").display().to_string();
        assert_eq!(
            message(&error(&SaveTo::Folder(missing.clone()))),
            format!("The folder to save to does not exist: {missing}")
        );
        assert_eq!(
            message(&error(&SaveTo::Folder("maps".to_owned()))),
            "There is no folder to save to. Choose one first."
        );
        let steep = Options {
            slope_limit: 5.0,
            ..Options::default()
        };
        assert_eq!(
            message(&fail(&fake, &session, &steep, &SaveTo::GameMaps)),
            "An option cannot be used: slope limit must be above 0 and at most 1, not 5."
        );

        let gone = session.add_file(&fake.path("gone.bsp")).id;
        let before = fake.listing();
        for (map, expected) in [
            (1, "zz_bad could not be read: not a Source BSP file."),
            (gone, "gone.bsp could not be read"),
            (77, "This map is not in the list any more."),
        ] {
            let never = AtomicBool::new(false);
            let result = run_job(
                &session,
                map,
                &options,
                &SaveTo::GameMaps,
                STAMP,
                &never,
                &mut |_| {},
            );
            let error = result.unwrap_err();
            assert!(message(&error).contains(expected), "{error}");
        }
        assert_eq!(fake.listing(), before);
    }

    #[test]
    fn names_at_the_start_of_a_message_stay_as_they_are() {
        let fake = Fake::new();
        fake.game("maps/construct.bsp", b"nonsense");
        let archive = fake.workshop(9, "t", &[("maps/gone.bsp", b"nonsense")]);
        let session = fake.open();
        fs::remove_file(archive).unwrap();
        for (id, start) in [
            (0, "construct could not be read: "),
            (1, "gone could not be read: "),
        ] {
            let never = AtomicBool::new(false);
            let (options, to) = (Options::default(), SaveTo::GameMaps);
            let result = run_job(&session, id, &options, &to, STAMP, &never, &mut |_| {});
            let error = result.unwrap_err();
            assert!(message(&error).starts_with(start), "{error}");
        }
    }

    /// The place where the mesh goes is taken by a folder, which is only noticed when
    /// it is saved.
    #[test]
    fn a_mesh_that_cannot_be_saved_leaves_nothing_behind() {
        let fake = fake_with(flat_room());
        fs::create_dir(fake.root().join("garrysmod/maps/room.nav")).unwrap();
        let session = fake.open();
        let error = fail(&fake, &session, &Options::default(), &SaveTo::GameMaps);
        let message = message(&error);
        assert!(
            message.starts_with("The mesh could not be saved: ") && message.contains("room.nav"),
            "{message}"
        );
    }

    #[test]
    fn a_map_is_not_replaced_by_its_mesh() {
        let fake = Fake::without_game();
        let mut session = fake.open();
        // Nothing says what an opened file has to be called.
        let map = fake.put("room.nav", &flat_room().build());
        session.add_file(&map);
        let folder = SaveTo::Folder(fake.path("").display().to_string());
        for save_to in [SaveTo::GameMaps, SaveTo::BesideMap, folder] {
            let error = fail(&fake, &session, &Options::default(), &save_to);
            assert!(message(&error).contains("replace the map"), "{error}");
        }
        let entry = session.map(0).unwrap();
        for name in ["other.bsp", "OTHER.BSP"] {
            check_target(&fake.path(name), entry).unwrap_err();
        }
        check_target(&fake.path("other.nav"), entry).unwrap();
    }

    #[test]
    fn problems_with_content_and_models_are_warnings() {
        const DAMAGED: &str = "models/easymesh_test/damaged.mdl";
        let mdl = write_mdl(Vec3::splat(-32.), Vec3::splat(32.), 7);
        let piece = box_piece(Vec3::splat(-32.), Vec3::splat(32.));
        // The second solid is cut short.
        let mut phy = write_phy(7, &[vec![piece.clone()], vec![piece]]);
        phy.truncate(phy.len() - 40);
        let map = static_prop(flat_room(), DAMAGED)
            .packed_file(DAMAGED, &mdl)
            .packed_file(&DAMAGED.replace(".mdl", ".phy"), &phy);
        let fake = fake_with(map);
        let broken = fake.game("addons/broken.gma", b"GMAD\x03");
        let session = fake.open();
        let warnings = |options: &Options| {
            let (summary, _) = run_first(&session, options, &SaveTo::GameMaps);
            summary.unwrap().warnings
        };
        let found = warnings(&Options::for_preset(Preset::MeshOnly));
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].contains(&broken.display().to_string()));
        assert!(found[0].ends_with('.'));
        assert_eq!(
            found[1],
            "Parts of the collision shape of 1 model are missing or damaged."
        );
        // Then content does not matter.
        let no_props = Options {
            static_props: false,
            ..Options::for_preset(Preset::MeshOnly)
        };
        assert_eq!(warnings(&no_props), [""; 0]);
    }

    #[test]
    fn a_map_without_visibility_data_is_a_warning_if_that_was_wanted() {
        let fake = fake_with(flat_room());
        let session = fake.open();
        let warnings = |preset| {
            let options = Options::for_preset(preset);
            let (summary, _) = run_first(&session, &options, &SaveTo::GameMaps);
            summary.unwrap().warnings
        };
        assert_eq!(
            warnings(Preset::Gmod),
            [
                "The map has no usable visibility data, so visibility took longer and may list \
                 more areas."
            ]
        );
        assert_eq!(warnings(Preset::MeshOnly), [""; 0]);
    }

    #[test]
    fn a_nav_that_comes_with_the_map_is_mentioned() {
        let map = flat_room().build();
        let packed = flat_room().packed_file("maps/c.nav", b"nav").build();
        let fake = Fake::new();
        fake.game("maps/a.bsp", &map);
        // This one is replaced, so there are not two.
        fake.game("maps/a.nav", b"old");
        fake.game("addons/pack/maps/b.bsp", &map);
        fake.game("addons/pack/maps/b.nav", b"nav");
        fake.game("addons/pack/maps/c.bsp", &packed);
        let files: &[(&str, &[u8])] = &[("maps/d.bsp", &map), ("maps/d.nav", b"nav")];
        fake.workshop(9, "Nice Map", files);
        let session = fake.open();
        let warnings = |map, save_to| {
            let never = AtomicBool::new(false);
            let options = Options::for_preset(Preset::MeshOnly);
            let mut ignore = |_| {};
            run_job(
                &session,
                map,
                &options,
                &save_to,
                STAMP,
                &never,
                &mut ignore,
            )
            .unwrap()
            .warnings
        };
        let end = "It is not known which of the two Garry's Mod uses.";
        for (id, place) in [
            (1, "in pack"),
            (2, "packed into the map itself"),
            (3, "in Nice Map"),
        ] {
            let expected = [format!(
                "There is another nav mesh for this map {place}. {end}"
            )];
            assert_eq!(warnings(id, SaveTo::GameMaps), expected);
        }
        assert_eq!(warnings(0, SaveTo::GameMaps), [""; 0]);
        assert_eq!(warnings(1, SaveTo::BesideMap), [""; 0]);
    }

    /// A map that goes through every stage, with a mesh that is there already.
    fn fake_for_cancelling() -> (Fake, Options) {
        let map = static_prop(flat_room(), PILLAR).static_prop(MISSING, Vec3::ZERO, Vec3::ZERO, 6);
        let fake = Fake::new();
        fake.workshop(9, "Room", &[("maps/room.bsp", &map.build())]);
        fake.game("maps/room.nav", b"old");
        (fake, Options::for_preset(Preset::Full))
    }

    /// From the callback, as when Cancel is pressed upon seeing the progress.
    #[test]
    fn cancelling_at_every_report_changes_nothing_on_disk() {
        let (fake, options) = fake_for_cancelling();
        let session = fake.open();
        let before = fake.listing();
        let mut reached = Vec::new();
        for stop_at in 1.. {
            let cancel = AtomicBool::new(false);
            let mut seen = Vec::new();
            let mut progress = |p: Progress| {
                seen.push(p.stage);
                if seen.len() == stop_at {
                    cancel.store(true, Ordering::Relaxed);
                }
            };
            let to = SaveTo::GameMaps;
            let result = run_job(&session, 0, &options, &to, STAMP, &cancel, &mut progress);
            // How many reports there are depends on the time that it takes.
            if seen.len() < stop_at {
                result.unwrap();
                break;
            }
            assert_eq!(result, Err(JobError::Cancelled), "{stop_at}");
            // The end of a stage and the start of the next are reported together.
            assert!(seen.len() <= stop_at + 1, "{stop_at}");
            assert_eq!(fake.listing(), before, "{stop_at}");
            reached.push(seen[stop_at - 1]);
        }
        reached.dedup();
        assert_eq!(
            reached,
            [
                Stage::ReadingMap,
                Stage::LoadingContent,
                Stage::LoadingProps,
                Stage::Sampling,
                Stage::CreatingAreas,
                Stage::Analyzing,
                Stage::Saving,
            ]
        );
    }

    /// At every question whether to stop, which there are more of than reports.
    #[test]
    fn cancelling_at_every_check_changes_nothing_on_disk() {
        let (fake, options) = fake_for_cancelling();
        let session = fake.open();
        let before = fake.listing();
        let run_until = |stop_at: usize| {
            let asked = Cell::new(0);
            let cancelled = || {
                asked.set(asked.get() + 1);
                asked.get() >= stop_at
            };
            let mut ignore = |_| {};
            let mut watch = Watch::new(&cancelled, &mut ignore);
            let result = run(&session, 0, &options, &SaveTo::GameMaps, STAMP, &mut watch);
            (result, asked.get())
        };
        let mut checks = 0;
        for stop_at in 1.. {
            let (result, asked) = run_until(stop_at);
            if asked < stop_at {
                // The same session is ready for another run.
                assert!(result.unwrap().backup.is_some());
                break;
            }
            assert_eq!(result, Err(JobError::Cancelled), "{stop_at}");
            // It does not go on after the answer.
            assert_eq!(asked, stop_at);
            assert_eq!(fake.listing(), before, "{stop_at}");
            checks = stop_at;
        }
        assert!(checks > 20, "{checks}");
        println!("{checks} checks");
        assert_eq!(fake.listing().len(), before.len() + 1);
    }

    #[test]
    fn reports_come_at_most_twenty_times_a_second() {
        let mut seen = Vec::new();
        let mut progress = |p: Progress| seen.push((p.stage, p.current));
        let mut watch = Watch::new(&|| false, &mut progress);
        let start = watch.started;
        let mut at = |millis, stage, current| {
            watch.report_at(start + Duration::from_millis(millis), stage, current, None);
        };
        at(0, Stage::Sampling, 0);
        at(1, Stage::Sampling, 1);
        at(49, Stage::Sampling, 2);
        at(50, Stage::Sampling, 3);
        at(99, Stage::Sampling, 4);
        // The last of one stage and the first of the next are never dropped.
        at(99, Stage::CreatingAreas, 0);
        at(100, Stage::CreatingAreas, 1);
        at(149, Stage::CreatingAreas, 2);
        at(150, Stage::Saving, 0);
        assert_eq!(
            seen,
            [
                (Stage::Sampling, 0),
                (Stage::Sampling, 3),
                (Stage::Sampling, 4),
                (Stage::CreatingAreas, 0),
                (Stage::CreatingAreas, 2),
                (Stage::Saving, 0),
            ]
        );
    }

    #[test]
    fn the_json_of_progress_and_errors_is_pinned() {
        let progress = |stage, total| Progress {
            stage,
            current: 3,
            total,
            seconds: 0.5,
        };
        assert_eq!(
            serde_json::to_string(&progress(Stage::LoadingProps, Some(9))).unwrap(),
            "{\"stage\":\"loadingProps\",\"current\":3,\"total\":9,\"seconds\":0.5}"
        );
        assert_eq!(json!(progress(Stage::Sampling, None))["total"], json!(null));
        assert_eq!(
            json!([
                Stage::ReadingMap,
                Stage::LoadingContent,
                Stage::LoadingProps,
                Stage::Sampling,
                Stage::CreatingAreas,
                Stage::Analyzing,
                Stage::Saving,
            ]),
            json!([
                "readingMap",
                "loadingContent",
                "loadingProps",
                "sampling",
                "creatingAreas",
                "analyzing",
                "saving"
            ])
        );
        for (error, kind, message) in [
            (
                JobError::NoSpawn,
                "noSpawn",
                "The map has no spawn point to start from.",
            ),
            (
                JobError::SpawnWithoutGround,
                "spawnWithoutGround",
                "No walkable ground was found under the map's spawn points.",
            ),
            (
                JobError::NoAreas,
                "noAreas",
                "No walkable ground large enough for an area was found.",
            ),
            (
                JobError::Cancelled,
                "cancelled",
                "Cancelled. Nothing was saved.",
            ),
            (
                JobError::Failed("The disk is full.".to_owned()),
                "failed",
                "The disk is full.",
            ),
        ] {
            assert_eq!(json!(error), json!({ "kind": kind, "message": message }));
        }
    }
}
