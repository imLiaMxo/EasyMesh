//! Listing installed maps, reading them and finding their content, on fake
//! installs in a temporary directory.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use common::*;
use easymesh_core::bsp::MapBuilder;
use easymesh_core::content::{write_gma, write_vpk, ContentPath};
use easymesh_core::maps::{
    content_for_map, default_nav_path, entry_for_file, list_maps, read_map, MapEntry, MapGroup,
    MapOrigin, MapReadError, NavStatus, MAX_MAP_FILE,
};
use easymesh_core::steam::{Content, GmodInstall};
use easymesh_core::{Bsp, NoLoadControl};
use tempfile::TempDir;

const WORKSHOP: &str = "steam/steamapps/workshop/content/4000";

/// A Steam library with Garry's Mod in it.
struct Fake {
    dir: TempDir,
    install: GmodInstall,
}

impl Fake {
    fn new() -> Fake {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("steam/steamapps/common/GarrysMod");
        fs::create_dir_all(root.join("garrysmod")).unwrap();
        write_vpk(&root.join("garrysmod"), "garrysmod", 2, &[], None);
        let install = GmodInstall {
            root,
            libraries: vec![dir.path().join("steam")],
        };
        Fake { dir, install }
    }

    fn put(&self, relative: &str, bytes: &[u8]) -> PathBuf {
        let file = self.dir.path().join(relative);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, bytes).unwrap();
        file
    }

    /// Writes a file in the `garrysmod` folder.
    fn game(&self, relative: &str, bytes: &[u8]) -> PathBuf {
        let garrysmod = "steam/steamapps/common/GarrysMod/garrysmod";
        self.put(&format!("{garrysmod}/{relative}"), bytes)
    }

    fn workshop(&self, id: u64, title: &str, files: &[(&str, &[u8])]) -> PathBuf {
        let file = self.put(&format!("{WORKSHOP}/{id}/addon.gma"), b"");
        write_gma(&file, title, files);
        file
    }

    fn css(&self) -> PathBuf {
        self.put(
            "steam/steamapps/appmanifest_240.acf",
            br#""AppState" { "installdir" "CSS" }"#,
        );
        let folder = self.dir.path().join("steam/steamapps/common/CSS/cstrike");
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn content(&self) -> Content {
        self.install.content(&mut NoLoadControl).unwrap()
    }

    fn list(&self) -> (Vec<MapEntry>, Vec<String>) {
        list_maps(&self.install, &self.content())
    }
}

fn workshop(id: u64, title: &str) -> MapGroup {
    MapGroup::Workshop {
        id,
        title: title.to_owned(),
    }
}

fn addon(name: &str) -> MapGroup {
    MapGroup::Addon(name.to_owned())
}

fn found(maps: &[MapEntry], name: &str) -> MapEntry {
    let mut with_name = maps.iter().filter(|m| m.name == name);
    let entry = with_name.next().expect(name);
    assert!(with_name.next().is_none(), "{name}");
    entry.clone()
}

/// The text of `path` in the content of a map.
fn text_of(bsp: &Bsp, entry: &MapEntry, content: Option<&Content>, path: &str) -> Option<String> {
    let (search, warning) = content_for_map(bsp, entry, content);
    assert_eq!(warning, None);
    let found = search.read(&ContentPath::new(path).unwrap()).unwrap();
    found.map(|(bytes, _)| String::from_utf8(bytes).unwrap())
}

#[test]
fn maps_of_every_group_are_listed_in_order() {
    let fake = Fake::new();
    fake.game("maps/gm_zebra.bsp", b"12345");
    fake.game("maps/GM_Construct.bsp", b"1");
    let nav = fake.game("maps/gm_construct.nav", b"nav");
    fake.game("maps/notes.txt", b"");
    fake.game("addons/zoo/maps/zoo.bsp", b"12");
    fake.game("addons/Apple/maps/shared.bsp", b"123");
    fake.game("addons/Apple/maps/shared.nav", b"nav");
    let map: &[(&str, &[u8])] = &[("maps/shared.bsp", b"1234")];
    fake.workshop(30, "beta", map);
    fake.workshop(9, "Same", map);
    fake.workshop(10, "Same", map);
    fake.workshop(
        20,
        "Alpha",
        &[("maps/other.bsp", b""), ("maps/OTHER.nav", b"nav")],
    );
    fake.workshop(5, "", &[("maps/untitled.bsp", b"")]);
    fs::write(
        {
            let maps = fake.css().join("maps");
            fs::create_dir_all(&maps).unwrap();
            maps.join("cs_office.bsp")
        },
        b"css",
    )
    .unwrap();
    write_vpk(
        &fake.css(),
        "cstrike_pak",
        2,
        &[("maps/de_dust.bsp", b"dust")],
        None,
    );

    let (maps, warnings) = fake.list();
    assert!(warnings.is_empty(), "{warnings:?}");
    let listed: Vec<_> = maps
        .iter()
        .map(|m| (m.group.clone(), m.name.as_str(), m.size.unwrap()))
        .collect();
    let css = MapGroup::OtherGame("Counter-Strike: Source");
    assert_eq!(
        listed,
        [
            (MapGroup::Game, "gm_construct", 1),
            (MapGroup::Game, "gm_zebra", 5),
            (addon("Apple"), "shared", 3),
            (addon("zoo"), "zoo", 2),
            (workshop(20, "Alpha"), "other", 0),
            (workshop(30, "beta"), "shared", 4),
            (workshop(9, "Same"), "shared", 4),
            (workshop(10, "Same"), "shared", 4),
            (workshop(5, "Workshop item 5"), "untitled", 0),
            (css.clone(), "cs_office", 3),
            (css, "de_dust", 4),
        ]
    );
    let navs: Vec<_> = maps.iter().map(|m| m.nav.clone()).collect();
    assert_eq!(navs[0], NavStatus::Loose(nav));
    assert_eq!(navs[1], NavStatus::None);
    assert_eq!(navs[2], NavStatus::InSource);
    assert_eq!(navs[4], NavStatus::InSource);
    assert_eq!(navs[5], NavStatus::None);
    // The origin leads back to the source.
    let content = fake.content();
    for map in &maps {
        let MapOrigin::Source { index, path } = &map.origin else {
            panic!("{map:?}");
        };
        let source = content.path.sources().nth(*index).unwrap();
        assert_eq!(source.size(path), map.size, "{map:?}");
    }
}

#[test]
fn a_loose_nav_goes_before_one_in_the_maps_own_addon() {
    let fake = Fake::new();
    fake.workshop(1, "t", &[("maps/a.b.bsp", b""), ("maps/a.b.nav", b"")]);
    assert_eq!(found(&fake.list().0, "a.b").nav, NavStatus::InSource);
    let nav = fake.game("maps/a.b.nav", b"");
    assert_eq!(found(&fake.list().0, "a.b").nav, NavStatus::Loose(nav));
}

#[test]
fn an_install_without_maps_gives_an_empty_list() {
    assert_eq!(Fake::new().list(), (Vec::new(), Vec::new()));
}

/// An addon file directly in `addons` goes by its title.
#[test]
fn an_addon_file_is_an_addon() {
    let fake = Fake::new();
    let map: &[(&str, &[u8])] = &[("maps/m.bsp", b"")];
    write_gma(&fake.game("addons/a.gma", b""), "Nice Map", map);
    write_gma(&fake.game("addons/b.gma", b""), "", map);
    let groups: Vec<_> = fake.list().0.into_iter().map(|m| m.group).collect();
    assert_eq!(groups, [addon("b.gma"), addon("Nice Map")]);
}

/// Uses a link that leads only to itself, which not even root can follow.
#[cfg(unix)]
#[test]
fn a_maps_folder_that_cannot_be_listed_gives_a_warning() {
    let fake = Fake::new();
    fake.game("maps/good.bsp", b"");
    let addon = fake.game("addons/broken/addon.json", b"");
    let maps = addon.with_file_name("maps");
    std::os::unix::fs::symlink(&maps, &maps).unwrap();
    let (list, warnings) = fake.list();
    assert_eq!(list.len(), 1);
    found(&list, "good");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("broken"), "{warnings:?}");
}

#[test]
fn a_map_is_read_from_a_file() {
    let fake = Fake::new();
    let file = fake.put("elsewhere/My.Map.bsp", b"the map");
    let entry = entry_for_file(&file, None);
    let expected = MapEntry {
        name: "My.Map".to_owned(),
        group: MapGroup::File,
        origin: MapOrigin::File(file.clone()),
        size: Some(7),
        nav: NavStatus::None,
    };
    assert_eq!(entry, expected);
    assert_eq!(read_map(&entry, None).unwrap(), b"the map");

    let beside = fake.put("elsewhere/My.Map.nav", b"");
    assert_eq!(
        entry_for_file(&file, Some(&fake.install)).nav,
        NavStatus::BesideMap(beside)
    );
    let loose = fake.game("maps/My.Map.nav", b"");
    assert_eq!(
        entry_for_file(&file, Some(&fake.install)).nav,
        NavStatus::Loose(loose)
    );

    fs::remove_file(&file).unwrap();
    let error = read_map(&entry, None).unwrap_err();
    assert!(matches!(error, MapReadError::Io { .. }), "{error:?}");
    assert!(error.to_string().contains("My.Map.bsp"), "{error}");
    assert_eq!(entry_for_file(&file, None).size, None);

    // A folder is not a map.
    let folder = entry_for_file(file.parent().unwrap(), None);
    assert!(read_map(&folder, None).is_err());
}

#[test]
fn a_map_is_read_from_inside_an_addon() {
    let fake = Fake::new();
    let map = flat_room().build();
    fake.workshop(7, "t", &[("lua/x.lua", b"x"), ("maps/room.bsp", &map)]);
    let content = fake.content();
    let entry = found(&list_maps(&fake.install, &content).0, "room");
    assert_eq!(entry.size, Some(map.len() as u64));
    assert_eq!(read_map(&entry, Some(&content)).unwrap(), map);

    let error = read_map(&entry, None).unwrap_err();
    assert!(matches!(error, MapReadError::Missing { .. }), "{error:?}");
    // Content that was indexed again and no longer has it there.
    fs::remove_dir_all(fake.dir.path().join(WORKSHOP)).unwrap();
    let error = read_map(&entry, Some(&fake.content())).unwrap_err();
    assert!(matches!(error, MapReadError::Missing { .. }), "{error:?}");
    // The addon is gone but its list is still in memory.
    let error = read_map(&entry, Some(&content)).unwrap_err();
    assert!(matches!(error, MapReadError::Content(_)), "{error:?}");
}

#[test]
fn a_map_over_the_cap_is_refused_unread() {
    let fake = Fake::new();
    let archive = fake.workshop(7, "t", &[("maps/huge.bsp", b"HUGE")]);
    // The size in the file list comes after the name.
    let mut bytes = fs::read(&archive).unwrap();
    let name = b"maps/huge.bsp\0";
    let at = bytes.windows(name.len()).position(|w| w == name).unwrap() + name.len();
    let size = MAX_MAP_FILE + 1;
    bytes[at..at + 8].copy_from_slice(&size.to_le_bytes());
    fs::write(&archive, bytes).unwrap();
    let content = fake.content();
    let entry = found(&list_maps(&fake.install, &content).0, "huge");
    assert_eq!(entry.size, Some(size));
    let error = read_map(&entry, Some(&content)).unwrap_err();
    assert!(matches!(error, MapReadError::TooLarge { .. }), "{error:?}");
    assert!(error.to_string().contains("huge"), "{error}");
}

/// The file takes no space on disk. Elsewhere it might really be given it.
#[cfg(target_os = "linux")]
#[test]
fn a_map_file_over_the_cap_is_refused_unread() {
    let fake = Fake::new();
    let file = fake.put("huge.bsp", b"");
    let handle = fs::OpenOptions::new().write(true).open(&file).unwrap();
    handle.set_len(MAX_MAP_FILE + 1).unwrap();
    let error = read_map(&entry_for_file(&file, None), None).unwrap_err();
    assert!(matches!(error, MapReadError::TooLarge { .. }), "{error:?}");
}

#[test]
fn a_maps_content_is_its_own_files_then_its_own_addon_then_the_rest() {
    const PACKED: &str = "models/packed.mdl";
    const OWN: &str = "models/own.mdl";
    const REST: &str = "models/rest.mdl";
    let fake = Fake::new();
    let map: MapBuilder = flat_room().packed_file(PACKED, b"packed");
    let map = map.build();
    // The game comes before addons, and the first addon before the second.
    for file in [PACKED, OWN, REST] {
        fake.game(file, b"game");
    }
    fake.workshop(1, "other", &[(PACKED, b"other"), (OWN, b"other")]);
    let files: &[(&str, &[u8])] = &[("maps/room.bsp", &map), (PACKED, b"own"), (OWN, b"own")];
    fake.workshop(2, "own", files);
    let content = fake.content();
    let entry = found(&list_maps(&fake.install, &content).0, "room");
    let bsp = Bsp::parse(&map).unwrap();

    let text = |entry: &MapEntry, content, path| text_of(&bsp, entry, content, path);
    let all = Some(&content);
    assert_eq!(text(&entry, all, PACKED).as_deref(), Some("packed"));
    assert_eq!(text(&entry, all, OWN).as_deref(), Some("own"));
    assert_eq!(text(&entry, all, REST).as_deref(), Some("game"));
    let (search, _) = content_for_map(&bsp, &entry, all);
    let names: Vec<_> = search.sources().map(|s| s.name()).collect();
    let expected = [
        "map",
        "workshop 2/addon.gma",
        "garrysmod",
        "garrysmod_dir.vpk",
        "workshop 1/addon.gma",
    ];
    assert_eq!(names, expected);

    // A map that is a file has no addon.
    let file = entry_for_file(&fake.put("room.bsp", &map), Some(&fake.install));
    assert_eq!(text(&file, all, PACKED).as_deref(), Some("packed"));
    assert_eq!(text(&file, all, OWN).as_deref(), Some("game"));

    for entry in [&entry, &file] {
        assert_eq!(text(entry, None, PACKED).as_deref(), Some("packed"));
        assert_eq!(text(entry, None, OWN), None);
    }
}

#[test]
fn a_nav_goes_to_the_game_or_else_beside_the_map() {
    let fake = Fake::new();
    let maps = fake.install.root.join("garrysmod").join("maps");
    fake.workshop(1, "t", &[("maps/a.b.bsp", b"")]);
    let inside = found(&fake.list().0, "a.b");
    let install = Some(&fake.install);
    assert_eq!(default_nav_path(install, &inside), maps.join("a.b.nav"));

    let file = entry_for_file(Path::new("some/dir/c.d.bsp"), None);
    assert_eq!(default_nav_path(install, &file), maps.join("c.d.nav"));
    assert_eq!(default_nav_path(None, &file), Path::new("some/dir/c.d.nav"));
    assert_eq!(default_nav_path(None, &inside), Path::new("a.b.nav"));
}

/// Run with `cargo test --release --test maps -- --ignored --nocapture`.
#[test]
#[ignore = "takes a while, and only prints times"]
fn listing_many_maps_is_fast() {
    const SOURCES: usize = 300;
    const MAPS: usize = 5000;
    let fake = Fake::new();
    let files: Vec<Vec<String>> = (0..SOURCES)
        .map(|source| {
            let mine = (source..MAPS).step_by(SOURCES);
            let maps = mine.map(|n| format!("maps/gm_map_{n}.bsp"));
            let others = (0..200).map(|n| format!("materials/set_{source}/{n}.vmt"));
            maps.chain(others).collect()
        })
        .collect();
    // A third are folders and the rest are workshop items.
    for (source, files) in files.iter().enumerate() {
        if source % 3 == 0 {
            for file in files {
                fake.game(&format!("addons/addon_{source}/{file}"), b"x");
            }
        } else {
            let files: Vec<(&str, &[u8])> = files.iter().map(|f| (f.as_str(), &b"x"[..])).collect();
            fake.workshop(source as u64, &format!("Addon {source}"), &files);
        }
    }

    for round in ["first", "second"] {
        let start = Instant::now();
        let (search, _) = fake.install.search_path();
        let search_path = start.elapsed();
        assert_eq!(search.sources().count(), SOURCES + 2);
        let start = Instant::now();
        let content = fake.content();
        let indexing = start.elapsed();
        let start = Instant::now();
        let (maps, warnings) = list_maps(&fake.install, &content);
        let listing = start.elapsed();
        assert_eq!((maps.len(), warnings.len()), (MAPS, 0));
        println!(
            "{round}: search_path {search_path:?}, content {indexing:?}, list_maps {listing:?}"
        );
    }
}
