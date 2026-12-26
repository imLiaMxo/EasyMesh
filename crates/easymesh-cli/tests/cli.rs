//! Runs the built binary on maps in a temporary directory.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use easymesh_core::bsp::MapBuilder;
use easymesh_core::content::write_vpk;
use easymesh_core::props::{write_mdl, write_phy, ConvexPiece};
use easymesh_core::testmaps::{box_piece, empty_room, flat_room, ladder_room};
use glam::{vec3, Vec3};
use tempfile::TempDir;

/// Where the Steam folder of a test is, if it makes one.
const STEAM: &str = ".steam/steam";

const NO_SPAWN: &str = "error: the map has no spawn point to start from";

fn run(dir: &TempDir, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_easymesh-cli"))
        .args(args)
        .current_dir(dir.path())
        // The Steam of the machine that runs the tests must not matter.
        .env("EASYMESH_STEAM_ROOTS", dir.path().join(STEAM))
        .output()
        .unwrap()
}

/// A directory holding `room.bsp`.
fn dir_with(map: MapBuilder) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("room.bsp"), map.build()).unwrap();
    dir
}

fn files(path: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn text(bytes: &[u8]) -> &str {
    std::str::from_utf8(bytes).unwrap()
}

fn succeed(dir: &TempDir, args: &[&str]) -> String {
    let out = run(dir, args);
    assert!(out.status.success(), "{}", text(&out.stderr));
    text(&out.stdout).to_owned()
}

/// Exit status 1, nothing on stdout and a single error line, which is returned.
fn fail(dir: &TempDir, args: &[&str]) -> String {
    let out = run(dir, args);
    let stderr = text(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert_eq!(text(&out.stdout), "");
    let errors: Vec<&str> = stderr
        .lines()
        .filter(|l| l.starts_with("error: "))
        .collect();
    assert_eq!(errors.len(), 1, "{stderr}");
    // Only progress may come before it.
    assert_eq!(stderr.lines().last(), Some(errors[0]), "{stderr}");
    assert!(!stderr.contains("panicked"), "{stderr}");
    errors[0].to_owned()
}

/// Checks the summary line: `<counts><seconds>s -> <path>`.
fn assert_summary(line: &str, counts: &str, path: &str) {
    let seconds = line
        .strip_prefix(counts)
        .and_then(|rest| rest.strip_suffix(&format!("s -> {path}")))
        .unwrap_or_else(|| panic!("{line}"));
    let (whole, part) = seconds.split_once('.').unwrap();
    assert!(whole.parse::<u64>().is_ok() && part.len() == 2, "{line}");
}

const FLAT: &str = "1 areas, 0 connections, 0 ladders, 225 nodes in ";
/// Without analysis, for tests that are about something else.
const MESH: &[&str] = &["generate", "room.bsp", "--preset", "mesh"];
const MAGIC: [u8; 4] = [0xCE, 0xFA, 0xED, 0xFE];
const NO_PROPS: &str = "props: 0 static, 0 dynamic, 0 loose";
const NOT_FOUND: &str = "game content: not found (props without packed models are ignored)";

#[test]
fn generate_writes_a_nav_next_to_the_map() {
    let dir = dir_with(flat_room());
    let stdout = succeed(
        &dir,
        &["generate", "room.bsp", "--no-game", "--preset", "mesh"],
    );
    let [line, props] = stdout.lines().collect::<Vec<_>>()[..] else {
        panic!("{stdout}");
    };
    assert_summary(line, FLAT, "room.nav");
    assert_eq!(props, NO_PROPS);
    let nav = fs::read(dir.path().join("room.nav")).unwrap();
    assert_eq!(nav[..4], MAGIC);
}

#[test]
fn progress_goes_to_stderr_one_line_per_phase() {
    let dir = dir_with(flat_room());
    let out = run(
        &dir,
        &["generate", "room.bsp", "--no-game", "--preset", "mesh"],
    );
    let lines: Vec<&str> = text(&out.stderr)
        .lines()
        .filter(|l| !l.starts_with("sampling: "))
        .collect();
    assert_eq!(
        lines,
        [NOT_FOUND, "sampling", "creating areas", "finishing"]
    );
}

#[test]
fn existing_nav_is_backed_up_not_overwritten() {
    let dir = dir_with(flat_room());
    fs::write(dir.path().join("room.nav"), b"old").unwrap();
    let backups = || {
        let mut names = files(dir.path());
        names.retain(|n| n.starts_with("room.nav.") && n.ends_with(".bak"));
        names
    };

    succeed(
        &dir,
        &["generate", "room.bsp", "--no-game", "--preset", "mesh"],
    );
    let first = backups();
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!(fs::read(dir.path().join(&first[0])).unwrap(), b"old");

    succeed(
        &dir,
        &["generate", "room.bsp", "--no-game", "--preset", "mesh"],
    );
    assert_eq!(backups().len(), 2);
    assert_eq!(fs::read(dir.path().join(&first[0])).unwrap(), b"old");
}

#[test]
fn no_tmp_file_is_left_behind() {
    let dir = dir_with(flat_room());
    fs::write(dir.path().join("bad.bsp"), b"nonsense").unwrap();
    succeed(
        &dir,
        &["generate", "room.bsp", "--no-game", "--preset", "mesh"],
    );
    fail(&dir, &["generate", "bad.bsp", "--no-game"]);
    let names = files(dir.path());
    assert!(!names.iter().any(|n| n.contains(".tmp")), "{names:?}");
}

/// It is not known whose it is, so it is neither used nor removed.
#[test]
fn a_tmp_file_that_is_already_there_is_left_alone() {
    let dir = dir_with(flat_room());
    fs::write(dir.path().join("room.nav.tmp"), b"mine").unwrap();
    succeed(
        &dir,
        &["generate", "room.bsp", "--no-game", "--preset", "mesh"],
    );
    assert_eq!(fs::read(dir.path().join("room.nav.tmp")).unwrap(), b"mine");
    let nav = fs::read(dir.path().join("room.nav")).unwrap();
    assert_eq!(nav[..4], MAGIC);
    assert_eq!(files(dir.path()), ["room.bsp", "room.nav", "room.nav.tmp"]);
}

#[test]
fn failure_leaves_the_existing_nav_alone() {
    let dir = dir_with(empty_room());
    fs::write(dir.path().join("room.nav"), b"old").unwrap();
    let error = fail(&dir, &["generate", "room.bsp", "--no-game"]);
    assert_eq!(error, NO_SPAWN);
    assert_eq!(fs::read(dir.path().join("room.nav")).unwrap(), b"old");
    assert_eq!(files(dir.path()), ["room.bsp", "room.nav"]);
}

#[test]
fn info_reports_counts() {
    let dir = dir_with(flat_room());
    succeed(
        &dir,
        &["generate", "room.bsp", "--no-game", "--preset", "mesh"],
    );
    let size = fs::metadata(dir.path().join("room.bsp")).unwrap().len();
    let stdout = succeed(&dir, &["info", "room.nav"]);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines[..13],
        [
            "version 16",
            "subversion 0",
            &format!("bsp_size {size}"),
            "analyzed 0",
            "areas 1",
            "connections 0",
            "ladders 0",
            "hiding_spots 0",
            "sniper_spots 0",
            "encounters 0",
            "visibility_areas 0",
            "visibility_entries 0",
            "visibility_inherited 0",
        ]
    );
    let bounds: Vec<f32> = lines[13]
        .strip_prefix("bounds ")
        .unwrap()
        .split(' ')
        .map(|n| n.parse().unwrap())
        .collect();
    let [min_x, min_y, min_z, max_x, max_y, max_z] = bounds[..] else {
        panic!("{stdout}");
    };
    assert!(min_x < -150.0 && min_y < -150.0 && max_x > 150.0 && max_y > 150.0);
    // The floor is at 0; traces come to rest a little above it.
    assert!(min_z.abs() < 0.1 && max_z.abs() < 0.1, "{stdout}");
    assert_eq!(lines.len(), 14);
}

#[test]
fn info_leaves_out_the_bounds_of_no_areas() {
    let dir = tempfile::tempdir().unwrap();
    let mesh = easymesh_core::NavMesh {
        bsp_size: 7,
        analyzed: true,
        places: vec![],
        areas: vec![],
        ladders: vec![],
    };
    let mut bytes = Vec::new();
    easymesh_core::write_nav(&mesh, &mut bytes).unwrap();
    fs::write(dir.path().join("empty.nav"), bytes).unwrap();
    assert_eq!(
        succeed(&dir, &["info", "empty.nav"]),
        "version 16\nsubversion 0\nbsp_size 7\nanalyzed 1\nareas 0\nconnections 0\nladders 0\n\
         hiding_spots 0\nsniper_spots 0\nencounters 0\nvisibility_areas 0\n\
         visibility_entries 0\nvisibility_inherited 0\n"
    );
}

#[test]
fn info_on_something_else_is_a_clean_error() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("x.nav"), b"not a nav").unwrap();
    assert!(fail(&dir, &["info", "x.nav"]).contains("not a nav file"));
    assert!(fail(&dir, &["info", "missing.nav"]).contains("missing.nav"));
}

#[test]
fn not_a_bsp_is_a_clean_error() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("notes.bsp"), "just some text\n").unwrap();
    let out = run(&dir, &["generate", "notes.bsp", "--no-game"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        text(&out.stderr),
        "error: notes.bsp: not a Source BSP file\n"
    );
    assert_eq!(files(dir.path()), ["notes.bsp"]);
}

#[test]
fn ladders_are_found_when_asked_for() {
    let dir = dir_with(ladder_room(128.0));
    let stdout = succeed(
        &dir,
        &[
            "generate",
            "room.bsp",
            "--no-game",
            "--preset",
            "mesh",
            "--ladders",
        ],
    );
    assert!(stdout.contains(" 1 ladders, "), "{stdout}");
    assert!(succeed(&dir, &["info", "room.nav"]).contains("\nladders 1\n"));
    let stdout = succeed(
        &dir,
        &["generate", "room.bsp", "--no-game", "--preset", "mesh"],
    );
    assert!(stdout.contains(" 0 ladders, "), "{stdout}");
}

#[test]
fn an_invalid_option_value_changes_nothing() {
    let dir = dir_with(flat_room());
    fs::write(dir.path().join("room.nav"), b"old").unwrap();
    for (args, name) in [
        (
            ["--max-area-size", "0"],
            "--max-area-size must be 1 to 200, not 0",
        ),
        (
            ["--slope-limit", "-0.5"],
            "--slope-limit must be above 0 and at most 1, not -0.5",
        ),
        (
            ["--max-view-distance", "-1"],
            "--max-view-distance must be 100 to 100000, not -1",
        ),
        (["--threads", "257"], "--threads must be 0 to 256, not 257"),
    ] {
        let error = fail(
            &dir,
            &["generate", "room.bsp", "--no-game", args[0], args[1]],
        );
        assert_eq!(error, format!("error: invalid options: {name}"));
    }
    assert_eq!(fs::read(dir.path().join("room.nav")).unwrap(), b"old");
    assert_eq!(files(dir.path()), ["room.bsp", "room.nav"]);
}

#[test]
fn the_generation_flags_are_accepted() {
    let dir = dir_with(flat_room());
    let stdout = succeed(
        &dir,
        &[
            "generate",
            "room.bsp",
            "--no-game",
            "--preset",
            "mesh",
            "--no-brush-entities",
            "--no-spawn-fallback",
            "--no-fence-tops",
            "--slope-limit",
            "0.8",
            "--max-area-size",
            "5",
        ],
    );
    // Areas of at most 5 steps cannot cover the room with one.
    assert!(!stdout.starts_with("1 areas,"), "{stdout}");
}

#[test]
fn output_can_go_to_another_directory() {
    let dir = dir_with(flat_room());
    fs::create_dir(dir.path().join("maps")).unwrap();
    let path = Path::new("maps").join("other.nav");
    let path = path.to_str().unwrap();
    let stdout = succeed(
        &dir,
        &[
            "generate",
            "room.bsp",
            "--no-game",
            "--preset",
            "mesh",
            "-o",
            path,
        ],
    );
    assert_summary(stdout.lines().next().unwrap(), FLAT, path);
    assert_eq!(files(&dir.path().join("maps")), ["other.nav"]);
    assert_eq!(files(dir.path()), ["maps", "room.bsp"]);
}

#[test]
fn a_missing_output_directory_is_a_clean_error() {
    let dir = dir_with(flat_room());
    let error = fail(
        &dir,
        &[
            "generate",
            "room.bsp",
            "--no-game",
            "-o",
            "nowhere/room.nav",
        ],
    );
    assert!(error.contains("nowhere"), "{error}");
    assert_eq!(files(dir.path()), ["room.bsp"]);
}

#[test]
fn a_directory_is_not_replaced_by_the_output() {
    let dir = dir_with(flat_room());
    fs::create_dir(dir.path().join("maps")).unwrap();
    let error = fail(&dir, &["generate", "room.bsp", "--no-game", "-o", "maps"]);
    assert!(error.contains("is a directory"), "{error}");
    assert_eq!(files(dir.path()), ["maps", "room.bsp"]);
}

#[test]
fn each_kind_of_missing_start_has_its_own_error() {
    let start = |origin| [("classname", "info_player_start"), ("origin", origin)];
    let post = MapBuilder::new().solid_box(vec3(-20., -20., -16.), vec3(20., 20., 0.));
    for (map, expected) in [
        (empty_room(), NO_SPAWN),
        (
            empty_room().entity(&start("5000 5000 0")),
            "error: no walkable ground was found under the map's spawn points \
             (first tried: info_player_start)",
        ),
        (
            post.entity(&start("0 0 1")),
            "error: nothing walkable was found from the map's spawn point",
        ),
    ] {
        let dir = dir_with(map);
        let error = fail(&dir, &["generate", "room.bsp", "--no-game"]);
        assert_eq!(error, expected);
        assert_eq!(files(dir.path()), ["room.bsp"]);
    }
}

#[test]
fn a_fallback_spawn_is_reported() {
    let spawn = [
        ("classname", "info_player_terrorist"),
        ("origin", "-100 0 1"),
    ];
    let dir = dir_with(empty_room().entity(&spawn));
    let stdout = succeed(
        &dir,
        &["generate", "room.bsp", "--no-game", "--preset", "mesh"],
    );
    let [summary, note, props] = stdout.lines().collect::<Vec<_>>()[..] else {
        panic!("{stdout}");
    };
    assert_eq!(props, NO_PROPS);
    assert_summary(summary, FLAT, "room.nav");
    assert_eq!(
        note,
        "started from info_player_terrorist (no info_player_start)"
    );
    let error = fail(
        &dir,
        &["generate", "room.bsp", "--no-game", "--no-spawn-fallback"],
    );
    assert_eq!(error, NO_SPAWN);
}

/// Runs `generate` in a way that would replace the map, and checks that it is
/// refused and that the directory and the map are as they were.
fn assert_refused(dir: &TempDir, map: &str, args: &[&str]) {
    let before = fs::read(dir.path().join(map)).unwrap();
    let names = files(dir.path());
    let error = fail(dir, &[&["generate", map, "--no-game"], args].concat());
    assert_eq!(error, "error: the output would overwrite the map itself");
    assert_eq!(fs::read(dir.path().join(map)).unwrap(), before);
    assert_eq!(files(dir.path()), names);
}

#[test]
fn the_map_is_not_overwritten_by_its_own_nav() {
    // Not named .bsp, so that only the comparison of paths can tell.
    let dir = dir_with(flat_room());
    fs::rename(dir.path().join("room.bsp"), dir.path().join("room.map")).unwrap();
    fs::create_dir(dir.path().join("sub")).unwrap();
    let absolute = dir.path().join("room.map");
    let absolute = absolute.to_str().unwrap();
    assert_refused(&dir, "room.map", &["-o", "room.map"]);
    assert_refused(&dir, "room.map", &["-o", "./sub/../room.map"]);
    assert_refused(&dir, "room.map", &["-o", absolute]);

    // The default output of a map named .nav is the map.
    fs::rename(absolute, dir.path().join("room.nav")).unwrap();
    assert_refused(&dir, "room.nav", &[]);
}

#[test]
fn no_nav_is_written_over_any_bsp() {
    let dir = dir_with(flat_room());
    fs::write(dir.path().join("other.BSP"), b"another map").unwrap();
    assert_refused(&dir, "room.bsp", &["-o", "room.bsp"]);
    assert_refused(&dir, "room.bsp", &["-o", "other.BSP"]);
    assert_refused(&dir, "room.bsp", &["-o", "new.Bsp"]);
    assert_eq!(
        fs::read(dir.path().join("other.BSP")).unwrap(),
        b"another map"
    );
}

#[test]
fn usage_errors_exit_with_2() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(run(&dir, &["generate"]).status.code(), Some(2));
    assert_eq!(run(&dir, &["frobnicate"]).status.code(), Some(2));
}

// Names that no real install has, so that one cannot change the results.
const PILLAR: &str = "models/easymesh_test/pillar.mdl";
const BROKEN: &str = "models/easymesh_test/broken.mdl";
const MISSING: &str = "models/easymesh_test/missing.mdl";
const CHECKSUM: i32 = 77;
/// The name of the fake install, relative to the directory of a test.
const GAME: &str = "GarrysMod";

/// 64 wide, 64 deep and 128 high.
fn pillar() -> ConvexPiece {
    box_piece(vec3(-32., -32., 0.), vec3(32., 32., 128.))
}

/// The two files of a model that collides as `pieces`.
fn model_files(path: &str, pieces: Vec<ConvexPiece>) -> [(String, Vec<u8>); 2] {
    let mdl = write_mdl(vec3(-32., -32., 0.), vec3(32., 32., 128.), CHECKSUM);
    let phy = write_phy(CHECKSUM, &[pieces]);
    [(path.to_owned(), mdl), (path.replace(".mdl", ".phy"), phy)]
}

/// Makes a Garry's Mod folder at `root` whose archive holds `files`.
fn install(root: &Path, files: &[(String, Vec<u8>)]) -> PathBuf {
    let garrysmod = root.join("garrysmod");
    fs::create_dir_all(&garrysmod).unwrap();
    let files: Vec<(&str, &[u8])> = files.iter().map(|(p, b)| (&p[..], &b[..])).collect();
    write_vpk(&garrysmod, "garrysmod", 2, &files, None);
    root.to_owned()
}

/// A directory holding `room.bsp` and an install with the pillar model.
fn dir_with_game(map: MapBuilder) -> TempDir {
    let dir = dir_with(map);
    install(&dir.path().join(GAME), &model_files(PILLAR, vec![pillar()]));
    dir
}

fn static_prop(map: MapBuilder, model: &str) -> MapBuilder {
    map.static_prop(model, Vec3::ZERO, Vec3::ZERO, 6)
}

fn entity_prop(class: &str, model: &str) -> MapBuilder {
    let pairs = [
        ("classname", class),
        ("model", model),
        ("solid", "6"),
        ("origin", "0 0 0"),
    ];
    flat_room().entity(&pairs)
}

/// Generates the mesh alone, and returns the lines of stdout and of stderr
/// without progress.
fn generate(dir: &TempDir, args: &[&str]) -> (Vec<String>, Vec<String>) {
    let out = run(dir, &[MESH, args].concat());
    assert!(out.status.success(), "{}", text(&out.stderr));
    let lines = |bytes| text(bytes).lines().map(str::to_owned).collect::<Vec<_>>();
    let mut errors = lines(&out.stderr);
    errors.retain(|l| !l.starts_with("sampling") && l != "creating areas" && l != "finishing");
    (lines(&out.stdout), errors)
}

fn areas(stdout: &[String]) -> usize {
    stdout[0].split_once(" areas, ").unwrap().0.parse().unwrap()
}

#[test]
fn generate_with_a_game_folder_collides_with_props() {
    let dir = dir_with_game(static_prop(flat_room(), PILLAR));
    let (stdout, stderr) = generate(&dir, &["--game", GAME]);
    assert!(areas(&stdout) > 1, "{stdout:?}");
    assert_eq!(stdout[1..], ["props: 1 static, 0 dynamic, 0 loose"]);
    assert!(stderr.is_empty(), "{stderr:?}");
}

#[test]
fn no_game_gives_the_plain_mesh_and_says_so() {
    let dir = dir_with_game(static_prop(flat_room(), PILLAR));
    let (stdout, stderr) = generate(&dir, &["--no-game"]);
    assert_eq!(areas(&stdout), 1);
    assert_eq!(
        stdout[1..],
        [
            NO_PROPS,
            "skipped: 1 props across 1 models (run \"easymesh-cli props\" for the list)",
        ]
    );
    assert_eq!(stderr, [NOT_FOUND]);
}

#[test]
fn without_a_steam_install_generate_says_so_once() {
    let dir = dir_with(flat_room());
    let (stdout, stderr) = generate(&dir, &[]);
    assert_eq!(areas(&stdout), 1);
    assert_eq!(stderr, [NOT_FOUND]);
}

#[test]
fn the_models_packed_into_the_map_need_no_game() {
    let mut map = static_prop(flat_room(), PILLAR);
    for (path, bytes) in model_files(PILLAR, vec![pillar()]) {
        map = map.packed_file(&path, &bytes);
    }
    let dir = dir_with(map);
    let (stdout, _) = generate(&dir, &["--no-game"]);
    assert!(areas(&stdout) > 1, "{stdout:?}");
    assert_eq!(stdout[1..], ["props: 1 static, 0 dynamic, 0 loose"]);
}

#[test]
fn prop_switches_change_what_blocks() {
    let check = |map: MapBuilder, flags: &[&str], blocked: bool, counts: &str| {
        let dir = dir_with_game(map);
        let (stdout, _) = generate(&dir, &[&["--game", GAME], flags].concat());
        assert_eq!(areas(&stdout) > 1, blocked, "{flags:?} {stdout:?}");
        assert_eq!(stdout[1], format!("props: {counts}"), "{flags:?}");
    };
    let none = "0 static, 0 dynamic, 0 loose";
    let fixed = || static_prop(flat_room(), PILLAR);
    check(fixed(), &["--no-static-props"], false, none);

    let dynamic = || entity_prop("prop_dynamic", PILLAR);
    check(dynamic(), &[], false, none);
    check(dynamic(), &["--loose-props"], false, none);
    check(
        dynamic(),
        &["--dynamic-props"],
        true,
        "0 static, 1 dynamic, 0 loose",
    );

    let loose = || entity_prop("prop_physics", PILLAR);
    check(loose(), &[], false, none);
    check(loose(), &["--dynamic-props"], false, none);
    check(
        loose(),
        &["--loose-props"],
        true,
        "0 static, 0 dynamic, 1 loose",
    );
}

#[test]
fn skipped_props_are_summarised() {
    let map = static_prop(static_prop(flat_room(), MISSING), BROKEN)
        .static_prop(MISSING, Vec3::ONE, Vec3::ZERO, 6)
        // The same model for another reason is not another model.
        .static_prop(MISSING, vec3(f32::NAN, 0., 0.), Vec3::ZERO, 6);
    let dir = dir_with_game(map);
    let (stdout, stderr) = generate(&dir, &["--game", GAME]);
    assert_eq!(
        stdout[1..],
        [
            NO_PROPS,
            "skipped: 4 props across 2 models (run \"easymesh-cli props\" for the list)",
        ]
    );
    assert!(stderr.is_empty(), "{stderr:?}");
}

#[test]
fn damaged_models_are_counted_and_warned_about() {
    let flat = ConvexPiece {
        points: vec![Vec3::ZERO; 4],
        triangles: vec![[0, 1, 2]],
    };
    let dir = dir_with(static_prop(flat_room(), PILLAR));
    let files = model_files(PILLAR, vec![pillar(), flat]);
    install(&dir.path().join(GAME), &files);
    let (stdout, stderr) = generate(&dir, &["--game", GAME]);
    assert_eq!(
        stdout[2..],
        ["damaged: 1 models lost part of their collision"]
    );
    assert_eq!(
        stderr,
        ["warning: parts of the collision shape of 1 model are missing or damaged"]
    );
    let listed = succeed(&dir, &["props", "room.bsp", "--game", GAME]);
    let line = format!("1\tstatic\tok 1 pieces (damaged)\t{PILLAR}\t[garrysmod_dir.vpk]");
    assert_eq!(listed.lines().next(), Some(&line[..]));
}

/// The data of the archive is gone, so no model in it can be read, and after
/// enough failures it is not asked for the rest.
#[test]
fn a_source_that_keeps_failing_is_named_in_a_warning() {
    let mut map = flat_room();
    let mut files = Vec::new();
    for i in 0..10 {
        let path = format!("models/easymesh_test/gone{i:02}.mdl");
        map = static_prop(map, &path);
        files.push((path, vec![1; 8]));
    }
    let dir = dir_with(map);
    let garrysmod = dir.path().join(GAME).join("garrysmod");
    fs::create_dir_all(&garrysmod).unwrap();
    let files: Vec<(&str, &[u8])> = files.iter().map(|(p, b)| (&p[..], &b[..])).collect();
    write_vpk(&garrysmod, "garrysmod", 2, &files, Some(100));
    fs::remove_file(garrysmod.join("garrysmod_000.vpk")).unwrap();

    let (stdout, stderr) = generate(&dir, &["--game", GAME]);
    assert_eq!(
        stdout[2..],
        ["skipped: 10 props across 10 models (run \"easymesh-cli props\" for the list)",]
    );
    let warning = "warning: garrysmod_dir.vpk was not asked for more files after 8 failed reads; \
                   the first was: could not read game content: garrysmod_000.vpk: ";
    assert!(stderr[0].starts_with(warning), "{stderr:?}");
    assert_eq!(stderr.len(), 1);
    let listed = succeed(&dir, &["props", "room.bsp", "--game", GAME]);
    assert_eq!(
        listed.lines().last(),
        Some("10 models, 10 placements: 0 ok, 10 skipped, 0 left out")
    );
    assert!(listed.contains("\tcould not be read: "), "{listed}");
}

/// The limit is on how many files are looked for, found or not.
#[test]
fn props_left_out_at_a_limit_are_counted_and_warned_about() {
    let map = (0..16_390).fold(flat_room(), |map, i| {
        static_prop(map, &format!("models/easymesh_test/{i}.mdl"))
    });
    let dir = dir_with(map);
    let (stdout, stderr) = generate(&dir, &["--no-game"]);
    assert_eq!(
        stdout[2..],
        [
            "skipped: 16384 props across 16384 models (run \"easymesh-cli props\" for the list)",
            "left out: 6 props (limits reached; see warnings)",
        ]
    );
    let warning = "warning: 6 props were left out, because the props of this map need more model \
                   files than is allowed";
    assert_eq!(stderr.last().map(String::as_str), Some(warning));
    let listed = succeed(&dir, &["props", "room.bsp", "--no-game"]);
    assert_eq!(
        listed.lines().last(),
        Some("16390 models, 16390 placements: 0 ok, 16384 skipped, 6 left out")
    );
    assert!(listed.contains("\tleft out (see warnings)\t"));
}

#[test]
fn unreadable_static_props_are_a_warning() {
    let dir = dir_with(static_prop(flat_room(), PILLAR));
    let path = dir.path().join("room.bsp");
    let mut bytes = fs::read(&path).unwrap();
    // The length of the static props, after their id, flags, version and
    // offset. One byte less leaves a record size that no version has.
    let at = bytes.windows(4).position(|w| w == b"prps").unwrap();
    bytes[at + 12] -= 1;
    fs::write(&path, bytes).unwrap();
    for args in [&["generate"][..], &["props"]] {
        let out = run(&dir, &[args, &["room.bsp", "--no-game"]].concat());
        let stderr = text(&out.stderr);
        assert!(out.status.success(), "{stderr}");
        assert!(
            stderr
                .lines()
                .any(|l| l.starts_with("warning: ") && l.contains("-byte records is not supported")),
            "{stderr}"
        );
    }
}

#[test]
fn damaged_archives_are_warnings() {
    let mut map = flat_room().packed_file("a.txt", b"a").build();
    // The record that ends the archive.
    let at = map.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap();
    map[at + 3] = 9;
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("room.bsp"), map).unwrap();
    let game = install(&dir.path().join(GAME), &[]);
    fs::write(game.join("garrysmod/bad_dir.vpk"), "not a vpk").unwrap();

    for command in ["generate", "props"] {
        let out = run(&dir, &[command, "room.bsp", "--game", GAME]);
        let stderr = text(&out.stderr);
        assert!(out.status.success(), "{stderr}");
        let warned = |what: &str| {
            let mut lines = stderr.lines();
            lines.any(|l| l.starts_with("warning: ") && l.contains(what))
        };
        assert!(warned("the files packed into the map"), "{stderr}");
        assert!(warned("bad_dir.vpk was skipped"), "{stderr}");
    }
}

/// The damaged archive would be warned about if it were opened.
#[test]
fn game_content_is_not_opened_if_no_props_are_wanted() {
    let dir = dir_with(static_prop(flat_room(), PILLAR));
    let game = install(&dir.path().join(GAME), &[]);
    fs::write(game.join("garrysmod/bad_dir.vpk"), "not a vpk").unwrap();
    for args in [&["--game", GAME][..], &[]] {
        let (_, stderr) = generate(&dir, &[&["--no-static-props"], args].concat());
        assert!(stderr.is_empty(), "{stderr:?}");
    }
    let all = ["--game", GAME, "--no-static-props", "--loose-props"];
    let (_, stderr) = generate(&dir, &all);
    assert!(stderr[0].contains("bad_dir.vpk was skipped"), "{stderr:?}");
}

#[test]
fn props_lists_models_with_reasons() {
    let map = static_prop(static_prop(flat_room(), PILLAR), MISSING)
        .static_prop(PILLAR, Vec3::ONE, Vec3::ZERO, 6)
        .static_prop(PILLAR, Vec3::ONE, Vec3::ZERO, 2)
        // Props of every kind are listed without being asked for.
        .entity(&[
            ("classname", "prop_dynamic"),
            ("model", PILLAR),
            ("solid", "6"),
        ])
        .entity(&[("classname", "prop_physics"), ("model", BROKEN)])
        // A name that would break the columns.
        .entity(&[("classname", "prop_physics"), ("model", "a\tb/../c.mdl")]);
    let dir = dir_with_game(map);
    let stdout = succeed(&dir, &["props", "room.bsp", "--game", GAME]);
    let vpk = "[garrysmod_dir.vpk]";
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        [
            format!("2\tstatic\tok 1 pieces\t{PILLAR}\t{vpk}"),
            "1\tloose\tmodel not found\ta?b/../c.mdl\t[-]".to_owned(),
            format!("1\tloose\tmodel not found\t{BROKEN}\t[-]"),
            format!("1\tstatic\tmodel not found\t{MISSING}\t[-]"),
            format!("1\tstatic\tok 1 pieces (bounding box)\t{PILLAR}\t{vpk}"),
            format!("1\tdynamic\tok 1 pieces\t{PILLAR}\t{vpk}"),
            String::new(),
            "4 models, 7 placements: 4 ok, 3 skipped, 0 left out".to_owned(),
        ]
    );
    // Nothing is generated.
    assert_eq!(files(dir.path()), [GAME, "room.bsp"]);
}

#[test]
fn props_says_when_there_is_no_game() {
    let dir = dir_with(flat_room());
    let out = run(&dir, &["props", "room.bsp", "--no-game"]);
    assert!(out.status.success());
    assert_eq!(text(&out.stderr), format!("{NOT_FOUND}\n"));
    assert_eq!(
        text(&out.stdout),
        "\n0 models, 0 placements: 0 ok, 0 skipped, 0 left out\n"
    );
}

#[test]
fn where_reports_the_picked_install() {
    let dir = dir_with_game(flat_room());
    let stdout = succeed(&dir, &["where", "--game", GAME]);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines[0], format!("garrysmod: {GAME}"));
    // The loose folder and the archive.
    assert_eq!(lines[1..], ["sources: 2"]);
}

#[test]
fn where_without_steam_says_what_was_tried() {
    let dir = tempfile::tempdir().unwrap();
    let out = run(&dir, &["where"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines[..3],
        ["garrysmod: not found", "sources: 0", "looked in:"]
    );
    let home = dir.path().to_str().unwrap();
    let tried = &lines[3..];
    assert!(!tried.is_empty());
    assert!(
        tried.iter().all(|l| l.starts_with(&format!("  {home}"))),
        "{stdout}"
    );
    assert!(stdout.contains("appmanifest_4000.acf"), "{stdout}");
}

/// Puts a Steam in `dir` where `run` has it looked for, with a second library
/// that has Counter-Strike: Source and, if asked for, Garry's Mod.
fn steam(dir: &Path, with_gmod: bool) -> (PathBuf, PathBuf) {
    let (main, games) = (dir.join(STEAM), dir.join("games"));
    let manifest = |library: &Path, id: u32, name: &str| {
        let steamapps = library.join("steamapps");
        fs::create_dir_all(steamapps.join("common").join(name)).unwrap();
        let text = format!("\"AppState\" {{ \"installdir\" \"{name}\" }}");
        fs::write(steamapps.join(format!("appmanifest_{id}.acf")), text).unwrap();
        steamapps.join("common").join(name)
    };
    fs::create_dir_all(main.join("steamapps")).unwrap();
    let list = format!(
        "\"libraryfolders\" {{ \"1\" \"{}\" }}",
        games.to_str().unwrap().replace('\\', "\\\\")
    );
    fs::write(main.join("steamapps/libraryfolders.vdf"), list).unwrap();
    let css = manifest(&games, 240, "Counter-Strike Source");
    fs::create_dir_all(css.join("cstrike")).unwrap();
    if with_gmod {
        let root = manifest(&games, 4000, GAME);
        install(&root, &model_files(PILLAR, vec![pillar()]));
    }
    (main, games)
}

#[test]
fn where_lists_the_detected_install_libraries_and_games() {
    let dir = tempfile::tempdir().unwrap();
    let (main, games) = steam(dir.path(), true);
    let common = games.join("steamapps").join("common");
    let found = [
        format!("garrysmod: {}", common.join(GAME).display()),
        format!("library: {}", main.display()),
        format!("library: {}", games.display()),
        format!(
            "game: Counter-Strike: Source ({})",
            common.join("Counter-Strike Source").display()
        ),
        "sources: 3".to_owned(),
    ];
    let stdout = succeed(&dir, &["where"]);
    assert_eq!(stdout.lines().collect::<Vec<_>>(), found);
}

/// A folder that is picked has the libraries that Steam knows of too.
#[test]
fn a_picked_folder_outside_the_libraries_still_finds_other_games() {
    let dir = dir_with(flat_room());
    let (main, games) = steam(dir.path(), false);
    let stdout = succeed(&dir, &["where"]);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines[..5],
        [
            "garrysmod: not found".to_owned(),
            format!("library: {}", main.display()),
            format!("library: {}", games.display()),
            "sources: 0".to_owned(),
            "looked in:".to_owned(),
        ]
    );

    install(&dir.path().join(GAME), &[]);
    let stdout = succeed(&dir, &["where", "--game", GAME]);
    assert!(
        stdout.contains("game: Counter-Strike: Source ("),
        "{stdout}"
    );
    assert!(stdout.ends_with("sources: 3\n"), "{stdout}");
}

#[test]
fn a_wrong_game_folder_is_a_clean_error() {
    let dir = dir_with(flat_room());
    fs::create_dir(dir.path().join("empty")).unwrap();
    for args in [
        &["generate", "room.bsp"][..],
        &["props", "room.bsp"],
        &["where"],
    ] {
        let error = fail(&dir, &[args, &["--game", "empty"]].concat());
        assert_eq!(
            error,
            "error: empty is not a Garry's Mod folder (expected garrysmod/garrysmod_dir.vpk \
             inside it)"
        );
    }
    assert_eq!(files(dir.path()), ["empty", "room.bsp"]);
}

#[test]
fn game_and_no_game_cannot_both_be_given() {
    let dir = dir_with(flat_room());
    for command in ["generate", "props"] {
        let out = run(&dir, &[command, "room.bsp", "--game", "x", "--no-game"]);
        assert_eq!(out.status.code(), Some(2));
        assert!(text(&out.stderr).contains("cannot be used with"));
    }
    assert_eq!(files(dir.path()), ["room.bsp"]);
}

/// A walled floor of 3600 by 400. It takes four areas in a row, so there is a
/// way through those in the middle, and its corners are far enough apart for snipers.
fn hall() -> MapBuilder {
    let start = [("classname", "info_player_start"), ("origin", "-1700 0 1")];
    MapBuilder::new()
        .solid_box(vec3(-1816., -216., -16.), vec3(1816., 216., 0.))
        .solid_box(vec3(-1816., -216., 0.), vec3(-1800., 216., 256.))
        .solid_box(vec3(1800., -216., 0.), vec3(1816., 216., 256.))
        .solid_box(vec3(-1800., -216., 0.), vec3(1800., -200., 256.))
        .solid_box(vec3(-1800., 200., 0.), vec3(1800., 216., 256.))
        .entity(&start)
}

/// The number that `info` prints for `key`.
fn info(dir: &TempDir, key: &str) -> usize {
    let stdout = succeed(dir, &["info", "room.nav"]);
    let mut values = stdout
        .lines()
        .filter_map(|l| l.strip_prefix(key)?.strip_prefix(' '));
    let value = values.next().unwrap_or_else(|| panic!("{key}: {stdout}"));
    value.parse().unwrap()
}

/// Generates with `flags` and tells, going by what `info` says of the file,
/// whether there are hiding spots, sniper spots, encounters and visibility, and
/// whether the file is marked as analyzed.
fn analysis(dir: &TempDir, flags: &[&str]) -> [bool; 5] {
    succeed(
        dir,
        &[&["generate", "room.bsp", "--no-game"], flags].concat(),
    );
    [
        "hiding_spots",
        "sniper_spots",
        "encounters",
        "visibility_areas",
        "analyzed",
    ]
    .map(|key| info(dir, key) > 0)
}

const GMOD: [bool; 5] = [true, false, false, true, true];
const FULL: [bool; 5] = [true; 5];

#[test]
fn each_preset_runs_its_steps() {
    let dir = dir_with(hall());
    assert_eq!(analysis(&dir, &[]), GMOD);
    let default = fs::read(dir.path().join("room.nav")).unwrap();
    assert_eq!(analysis(&dir, &["--preset", "gmod"]), GMOD);
    assert_eq!(fs::read(dir.path().join("room.nav")).unwrap(), default);
    assert_eq!(analysis(&dir, &["--preset", "mesh"]), [false; 5]);
    assert_eq!(analysis(&dir, &["--preset", "full"]), FULL);

    let out = run(&dir, &["generate", "room.bsp", "--preset", "hiding"]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn switches_adjust_the_preset_both_ways() {
    let dir = dir_with(hall());
    for (flags, expected) in [
        (
            &["--preset", "mesh", "--hiding-spots"][..],
            [true, false, false, false, false],
        ),
        (
            &["--preset", "mesh", "--visibility"],
            [false, false, false, true, false],
        ),
        (&["--sniper-spots"], [true, true, false, true, true]),
        (&["--encounter-spots"], [true, false, true, true, true]),
        (&["--no-visibility"], [true, false, false, false, false]),
        (&["--no-hiding-spots"], [false, false, false, true, false]),
        (
            &["--preset", "full", "--no-sniper-spots"],
            [true, false, true, true, true],
        ),
        (
            &["--preset", "full", "--no-encounter-spots"],
            [true, true, false, true, true],
        ),
        // What the preset does already.
        (&["--hiding-spots", "--no-sniper-spots"], GMOD),
    ] {
        assert_eq!(analysis(&dir, flags), expected, "{flags:?}");
    }
}

#[test]
fn a_switch_and_its_opposite_cannot_both_be_given() {
    let dir = dir_with(flat_room());
    for step in [
        "hiding-spots",
        "sniper-spots",
        "encounter-spots",
        "visibility",
    ] {
        let (on, off) = (format!("--{step}"), format!("--no-{step}"));
        let out = run(&dir, &["generate", "room.bsp", &on, &off]);
        assert_eq!(out.status.code(), Some(2));
        assert!(text(&out.stderr).contains("cannot be used with"));
    }
    assert_eq!(files(dir.path()), ["room.bsp"]);
}

#[test]
fn spots_that_need_hiding_spots_are_refused_without_them() {
    let dir = dir_with(flat_room());
    for (flags, name) in [
        (&["--preset", "mesh", "--sniper-spots"][..], "sniper spots"),
        (
            &["--preset", "mesh", "--encounter-spots"],
            "encounter spots",
        ),
        (
            &["--preset", "full", "--no-hiding-spots"],
            "encounter spots",
        ),
    ] {
        let args = [&["generate", "room.bsp", "--no-game"], flags].concat();
        let expected = format!("error: invalid options: {name} need hiding spots");
        assert_eq!(fail(&dir, &args), expected);
    }
    assert_eq!(files(dir.path()), ["room.bsp"]);
}

/// Looking for the game and reading the map would both fail here.
#[test]
fn options_are_checked_before_anything_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let args = ["generate", "none.bsp", "--game", "nowhere"];
    let options = ["--no-hiding-spots", "--sniper-spots"];
    assert_eq!(
        fail(
            &dir,
            &[args, ["--threads", "257", "--preset", "mesh"]].concat()
        ),
        "error: invalid options: --threads must be 0 to 256, not 257"
    );
    assert_eq!(
        fail(&dir, &[&args[..], &options].concat()),
        "error: invalid options: sniper spots need hiding spots"
    );
}

#[test]
fn analysis_is_summarised_and_reported() {
    let dir = dir_with(hall());
    let out = run(&dir, &["generate", "room.bsp", "--no-game"]);
    let stdout: Vec<&str> = text(&out.stdout).lines().collect();
    assert!(stdout[0].starts_with("4 areas, "), "{stdout:?}");
    assert_eq!(
        stdout[1..],
        [
            "hiding spots: 4",
            "visibility: computed for 4 areas",
            "the map has no usable visibility data, so visibility took longer and may list more areas",
            NO_PROPS
        ]
    );
    let progress: Vec<&str> = text(&out.stderr)
        .lines()
        .filter(|l| !l.starts_with("sampling: "))
        .collect();
    assert_eq!(
        progress,
        [
            NOT_FOUND,
            "sampling",
            "creating areas",
            "analysing",
            "finishing"
        ]
    );
}

#[test]
fn info_describes_the_analysis() {
    let dir = dir_with(hall());
    succeed(
        &dir,
        &["generate", "room.bsp", "--no-game", "--preset", "full"],
    );
    let nav = fs::read(dir.path().join("room.nav")).unwrap();
    let areas = easymesh_core::read_nav(&nav).unwrap().areas;
    let entries: usize = areas.iter().map(|a| a.visible.len()).sum();
    let inherited = areas.iter().filter(|a| a.inherit_visibility_from != 0);
    let expected = format!(
        "analyzed 1\nareas 4\nconnections 6\nladders 0\nhiding_spots 4\nsniper_spots 4\n\
         encounters 4\nvisibility_areas 4\nvisibility_entries {entries}\n\
         visibility_inherited {}\nbounds ",
        inherited.clone().count()
    );
    let stdout = succeed(&dir, &["info", "room.nav"]);
    assert!(stdout.contains(&expected), "{stdout}");
    assert!(entries > 0 && inherited.count() > 0, "{stdout}");
}

#[test]
fn the_view_distance_limits_what_is_visible() {
    let dir = dir_with(hall());
    let entries = |distance: &[&str]| {
        analysis(&dir, distance);
        let nav = fs::read(dir.path().join("room.nav")).unwrap();
        let areas = easymesh_core::read_nav(&nav).unwrap().areas;
        areas.iter().map(|a| a.visible.len()).sum::<usize>()
    };
    let near = entries(&["--max-view-distance", "100"]);
    let default = entries(&[]);
    assert!(near < default, "{near} {default}");
    let far = fs::read(dir.path().join("room.nav")).unwrap();
    entries(&["--max-view-distance", "6000"]);
    assert_eq!(fs::read(dir.path().join("room.nav")).unwrap(), far);
}

#[test]
fn threads_do_not_change_the_file() {
    // Enough areas and spots that several threads have work.
    let mut map = MapBuilder::new()
        .solid_box(vec3(-1200., -1200., -16.), vec3(1200., 1200., 0.))
        .entity(&[("classname", "info_player_start"), ("origin", "0 0 1")]);
    for x in -2..=2 {
        for y in -2..=2 {
            // Two walls that cross, so with four corners to hide in.
            let at = vec3(x as f32 * 400., y as f32 * 400. + 200., 100.);
            for half in [vec3(100., 10., 100.), vec3(10., 100., 100.)] {
                map = map.solid_box(at - half, at + half);
            }
        }
    }
    let dir = dir_with(map);
    let written = |threads| {
        analysis(&dir, &["--preset", "full", "--threads", threads]);
        fs::read(dir.path().join("room.nav")).unwrap()
    };
    let one = written("1");
    assert!(one == written("4"));
    assert!(one == written("0"));
    let (areas, spots) = (info(&dir, "areas"), info(&dir, "hiding_spots"));
    assert!(areas > 64 && spots > 64, "{areas} areas, {spots} spots");
}

#[test]
fn seeding_everywhere_needs_no_spawn() {
    let dir = dir_with(empty_room());
    let args = ["generate", "room.bsp", "--no-game", "--preset", "mesh"];
    assert_eq!(fail(&dir, &args), NO_SPAWN);
    let stdout = succeed(&dir, &[&args[..], &["--seed-all"]].concat());
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines[1..],
        [
            "started from all walkable ground (no usable spawn)",
            NO_PROPS
        ]
    );
}

#[test]
fn seeding_everywhere_says_which_spawn_was_used_too() {
    for (class, line) in [
        (
            "info_player_start",
            "started from info_player_start and all walkable ground",
        ),
        (
            "info_player_terrorist",
            "started from info_player_terrorist and all walkable ground (no info_player_start)",
        ),
    ] {
        let spawn = [("classname", class), ("origin", "-100 0 1")];
        let dir = dir_with(empty_room().entity(&spawn));
        let (stdout, _) = generate(&dir, &["--no-game", "--seed-all"]);
        assert_eq!(stdout[1], line);
    }
}

#[test]
fn an_island_is_removed_when_asked_for() {
    // A post too high to climb or to jump down from, with a small top.
    let dir = dir_with(flat_room().solid_box(vec3(40., 40., 0.), vec3(100., 100., 500.)));
    let kept = generate(&dir, &["--no-game", "--seed-all"]).0;
    let cleaned = generate(&dir, &["--no-game", "--seed-all", "--clean-tiny-areas"]).0;
    assert!(!kept.iter().any(|l| l.starts_with("removed")), "{kept:?}");
    let removed = areas(&kept) - areas(&cleaned);
    assert!(removed > 0);
    assert_eq!(cleaned[2], format!("removed: {removed} tiny areas"));

    // Nothing to remove, so nothing is said.
    let (stdout, _) = generate(&dir, &["--no-game", "--clean-tiny-areas"]);
    assert_eq!(stdout[1..], [NO_PROPS]);
}
