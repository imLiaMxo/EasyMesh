//! Runs the built binary on maps in a temporary directory.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use easymesh_core::bsp::MapBuilder;
use easymesh_core::testmaps::{empty_room, flat_room, ladder_room};
use tempfile::TempDir;

fn run(dir: &TempDir, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_easymesh-cli"))
        .args(args)
        .current_dir(dir.path())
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
const MAGIC: [u8; 4] = [0xCE, 0xFA, 0xED, 0xFE];

#[test]
fn generate_writes_a_nav_next_to_the_map() {
    let dir = dir_with(flat_room());
    let stdout = succeed(&dir, &["generate", "room.bsp"]);
    let [line] = stdout.lines().collect::<Vec<_>>()[..] else {
        panic!("{stdout}");
    };
    assert_summary(line, FLAT, "room.nav");
    let nav = fs::read(dir.path().join("room.nav")).unwrap();
    assert_eq!(nav[..4], MAGIC);
}

#[test]
fn progress_goes_to_stderr_one_line_per_phase() {
    let dir = dir_with(flat_room());
    let out = run(&dir, &["generate", "room.bsp"]);
    let lines: Vec<&str> = text(&out.stderr)
        .lines()
        .filter(|l| !l.starts_with("sampling: "))
        .collect();
    assert_eq!(lines, ["sampling", "creating areas", "finishing"]);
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

    succeed(&dir, &["generate", "room.bsp"]);
    let first = backups();
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!(fs::read(dir.path().join(&first[0])).unwrap(), b"old");

    succeed(&dir, &["generate", "room.bsp"]);
    assert_eq!(backups().len(), 2);
    assert_eq!(fs::read(dir.path().join(&first[0])).unwrap(), b"old");
}

#[test]
fn no_tmp_file_is_left_behind() {
    let dir = dir_with(flat_room());
    fs::write(dir.path().join("bad.bsp"), b"nonsense").unwrap();
    succeed(&dir, &["generate", "room.bsp"]);
    fail(&dir, &["generate", "bad.bsp"]);
    let names = files(dir.path());
    assert!(!names.iter().any(|n| n.contains(".tmp")), "{names:?}");
}

/// It is not known whose it is, so it is neither used nor removed.
#[test]
fn a_tmp_file_that_is_already_there_is_left_alone() {
    let dir = dir_with(flat_room());
    fs::write(dir.path().join("room.nav.tmp"), b"mine").unwrap();
    succeed(&dir, &["generate", "room.bsp"]);
    assert_eq!(fs::read(dir.path().join("room.nav.tmp")).unwrap(), b"mine");
    let nav = fs::read(dir.path().join("room.nav")).unwrap();
    assert_eq!(nav[..4], MAGIC);
    assert_eq!(files(dir.path()), ["room.bsp", "room.nav", "room.nav.tmp"]);
}

#[test]
fn failure_leaves_the_existing_nav_alone() {
    let dir = dir_with(empty_room());
    fs::write(dir.path().join("room.nav"), b"old").unwrap();
    let error = fail(&dir, &["generate", "room.bsp"]);
    assert!(error.contains("no usable spawn point"), "{error}");
    assert_eq!(fs::read(dir.path().join("room.nav")).unwrap(), b"old");
    assert_eq!(files(dir.path()), ["room.bsp", "room.nav"]);
}

#[test]
fn info_reports_counts() {
    let dir = dir_with(flat_room());
    succeed(&dir, &["generate", "room.bsp"]);
    let size = fs::metadata(dir.path().join("room.bsp")).unwrap().len();
    let stdout = succeed(&dir, &["info", "room.nav"]);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines[..7],
        [
            "version 16",
            "subversion 0",
            &format!("bsp_size {size}"),
            "analyzed 0",
            "areas 1",
            "connections 0",
            "ladders 0",
        ]
    );
    let bounds: Vec<f32> = lines[7]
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
    assert_eq!(lines.len(), 8);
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
        "version 16\nsubversion 0\nbsp_size 7\nanalyzed 1\nareas 0\nconnections 0\nladders 0\n"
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
    let out = run(&dir, &["generate", "notes.bsp"]);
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
    let stdout = succeed(&dir, &["generate", "room.bsp", "--ladders"]);
    assert!(stdout.contains(" 1 ladders, "), "{stdout}");
    assert!(succeed(&dir, &["info", "room.nav"]).contains("\nladders 1\n"));
    let stdout = succeed(&dir, &["generate", "room.bsp"]);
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
    ] {
        let error = fail(&dir, &["generate", "room.bsp", args[0], args[1]]);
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
    let stdout = succeed(&dir, &["generate", "room.bsp", "-o", path]);
    assert_summary(stdout.trim_end(), FLAT, path);
    assert_eq!(files(&dir.path().join("maps")), ["other.nav"]);
    assert_eq!(files(dir.path()), ["maps", "room.bsp"]);
}

#[test]
fn a_missing_output_directory_is_a_clean_error() {
    let dir = dir_with(flat_room());
    let error = fail(&dir, &["generate", "room.bsp", "-o", "nowhere/room.nav"]);
    assert!(error.contains("nowhere"), "{error}");
    assert_eq!(files(dir.path()), ["room.bsp"]);
}

#[test]
fn a_directory_is_not_replaced_by_the_output() {
    let dir = dir_with(flat_room());
    fs::create_dir(dir.path().join("maps")).unwrap();
    let error = fail(&dir, &["generate", "room.bsp", "-o", "maps"]);
    assert!(error.contains("is a directory"), "{error}");
    assert_eq!(files(dir.path()), ["maps", "room.bsp"]);
}

#[test]
fn a_fallback_spawn_is_reported() {
    let spawn = [
        ("classname", "info_player_terrorist"),
        ("origin", "-100 0 1"),
    ];
    let dir = dir_with(empty_room().entity(&spawn));
    let stdout = succeed(&dir, &["generate", "room.bsp"]);
    let [summary, note] = stdout.lines().collect::<Vec<_>>()[..] else {
        panic!("{stdout}");
    };
    assert_summary(summary, FLAT, "room.nav");
    assert_eq!(
        note,
        "started from info_player_terrorist (no info_player_start)"
    );
    let error = fail(&dir, &["generate", "room.bsp", "--no-spawn-fallback"]);
    assert!(error.contains("no usable spawn point"), "{error}");
}

/// Runs `generate` in a way that would replace the map, and checks that it is
/// refused and that the directory and the map are as they were.
fn assert_refused(dir: &TempDir, map: &str, args: &[&str]) {
    let before = fs::read(dir.path().join(map)).unwrap();
    let names = files(dir.path());
    let error = fail(dir, &[&["generate", map], args].concat());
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
