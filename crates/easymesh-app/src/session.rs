//! The game that was found, its content and the maps to choose from.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use easymesh_core::maps::{
    default_nav_path, entry_for_file, list_maps, MapEntry, MapGroup, MapOrigin, NavStatus,
};
use easymesh_core::steam::{self, Content, Detection, GmodInstall};
use easymesh_core::{Cancelled, LoadControl};
use serde::Serialize;

use crate::settings::{SaveTo, Settings};
use crate::summary::sentence;

/// A map as the window lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MapRow {
    /// Stays the same as long as the session does.
    pub id: u32,
    pub name: String,
    /// The heading that it goes under.
    pub group: String,
    /// `has nav`, `has nav (in addon)` or nothing.
    pub nav: String,
    pub size: Option<u64>,
}

/// What the window shows of a session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionView {
    pub game_folder: Option<String>,
    /// If the game was not found, where it was looked for.
    pub looked_in: Vec<String>,
    pub maps: Vec<MapRow>,
    pub warnings: Vec<String>,
    /// Other installed games whose content is used.
    pub other_games: Vec<String>,
}

/// The game, if it was found, with its content and maps. Copies are cheap enough
/// to give one to each job.
#[derive(Clone)]
pub struct Session {
    install: Option<GmodInstall>,
    looked_in: Vec<String>,
    content: Arc<Content>,
    /// The id of a map is its place in here, so none is ever removed.
    maps: Vec<MapEntry>,
    warnings: Vec<String>,
    other_games: Vec<String>,
}

/// Whether Garry's Mod is in a folder that the user picked, which can also be the
/// `garrysmod` folder itself.
pub fn is_game_folder(folder: &Path) -> bool {
    let nothing_known = Detection {
        gmod: None,
        libraries: Vec::new(),
        tried: Vec::new(),
    };
    GmodInstall::with_libraries(folder.to_owned(), &nothing_known).is_some()
}

/// The Steam folders in the environment variable `EASYMESH_STEAM_ROOTS`, separated
/// as in `PATH`. It is a hook for tests, which the command-line tool has too: if it
/// is set, this machine's own Steam is not looked for.
fn steam_roots_for_tests() -> Option<Vec<PathBuf>> {
    let roots = std::env::var_os("EASYMESH_STEAM_ROOTS")?;
    Some(std::env::split_paths(&roots).collect())
}

impl Session {
    /// Finds the game, opens its content and lists its maps. That it is not there is
    /// no error: maps can still be added one by one.
    pub fn open(settings: &Settings, ctl: &mut dyn LoadControl) -> Result<Session, Cancelled> {
        Session::open_with(steam_roots_for_tests().as_deref(), settings, ctl)
    }

    /// [`Session::open`], looking for Steam only in `steam_roots` if those are given.
    pub fn open_with(
        steam_roots: Option<&[PathBuf]>,
        settings: &Settings,
        ctl: &mut dyn LoadControl,
    ) -> Result<Session, Cancelled> {
        let detected = match steam_roots {
            Some(roots) => steam::detect_from(roots),
            None => steam::detect(),
        };
        let mut warnings = Vec::new();
        let picked = settings.game_folder.as_ref().and_then(|folder| {
            let install = GmodInstall::with_libraries(folder.clone(), &detected);
            if install.is_none() {
                warnings.push(format!(
                    "{} is not a Garry's Mod folder, so it was ignored.",
                    folder.display()
                ));
            }
            install
        });
        let Some(install) = picked.or(detected.gmod) else {
            let mut seen = HashSet::new();
            let mut looked_in = detected.tried;
            looked_in.retain(|place| seen.insert(place.clone()));
            return Ok(Session {
                install: None,
                looked_in,
                content: Arc::default(),
                maps: Vec::new(),
                warnings,
                other_games: Vec::new(),
            });
        };
        let content = install.content(ctl)?;
        let (maps, unlisted) = list_maps(&install, &content);
        if ctl.cancelled() {
            return Err(Cancelled);
        }
        warnings.extend(
            content
                .warnings
                .iter()
                .chain(&unlisted)
                .map(|w| sentence(w)),
        );
        let other_games = install.other_games();
        Ok(Session {
            install: Some(install),
            looked_in: Vec::new(),
            content: Arc::new(content),
            maps,
            warnings,
            other_games: other_games.iter().map(|g| g.name.to_owned()).collect(),
        })
    }

    pub fn view(&self) -> SessionView {
        let root = self.install.as_ref().map(|install| &install.root);
        SessionView {
            game_folder: root.map(|root| root.display().to_string()),
            looked_in: self.looked_in.clone(),
            maps: (0..)
                .zip(&self.maps)
                .map(|(id, map)| row(id, map))
                .collect(),
            warnings: self.warnings.clone(),
            other_games: self.other_games.clone(),
        }
    }

    /// Adds a map that the user picked. If it was added before, it keeps its id. What
    /// is wrong with the file, if anything, is said when it is used.
    pub fn add_file(&mut self, path: &Path) -> MapRow {
        // The current folder may be another one later.
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
        let entry = entry_for_file(&path, self.install.as_ref());
        let known = self.maps.iter().position(|map| match &map.origin {
            MapOrigin::File(known) => *known == path || is_same_file(known, &path),
            MapOrigin::Source { .. } => false,
        });
        let index = known.unwrap_or(self.maps.len());
        match self.maps.get_mut(index) {
            // It may have changed since.
            Some(map) => *map = entry,
            None => self.maps.push(entry),
        }
        // Nobody opens four billion maps.
        row(index as u32, &self.maps[index])
    }

    /// Where the mesh of a map goes. `None` if there is no such map, if it is inside
    /// an archive and so has no place beside it, or if the folder is not a full path.
    pub fn save_path(&self, map: u32, save_to: &SaveTo) -> Option<PathBuf> {
        let map = self.map(map)?;
        match save_to {
            SaveTo::GameMaps => Some(default_nav_path(self.install.as_ref(), map)),
            SaveTo::BesideMap => match &map.origin {
                MapOrigin::File(path) => Some(path.with_extension("nav")),
                MapOrigin::Source { .. } => self.nav_in_source(map).filter(|nav| {
                    // In an archive, the path goes on where the file ends.
                    nav.parent().is_some_and(Path::is_dir)
                }),
            },
            SaveTo::Folder(folder) => {
                let folder = Path::new(folder);
                let name = format!("{}.nav", map.name);
                folder.is_absolute().then(|| folder.join(name))
            }
        }
    }

    pub(crate) fn map(&self, id: u32) -> Option<&MapEntry> {
        self.maps.get(usize::try_from(id).ok()?)
    }

    pub(crate) fn content(&self) -> &Content {
        &self.content
    }

    /// Where a nav mesh next to a map is on disk, if the map's source is a folder.
    pub(crate) fn nav_in_source(&self, map: &MapEntry) -> Option<PathBuf> {
        let MapOrigin::Source { index, path } = &map.origin else {
            return None;
        };
        let mut nav = self.content.sources.get(*index)?.location.clone();
        nav.extend(path.with_extension("nav").as_str().split('/'));
        Some(nav)
    }
}

fn is_same_file(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn row(id: u32, map: &MapEntry) -> MapRow {
    let nav = match map.nav {
        NavStatus::None => "",
        NavStatus::Loose(_) | NavStatus::BesideMap(_) => "has nav",
        NavStatus::InSource | NavStatus::InMap => "has nav (in addon)",
    };
    MapRow {
        id,
        name: map.name.clone(),
        group: heading(&map.group),
        nav: nav.to_owned(),
        size: map.size,
    }
}

fn heading(group: &MapGroup) -> String {
    match group {
        MapGroup::Game => "Garry's Mod".to_owned(),
        MapGroup::Addon(name) => format!("Addon: {name}"),
        MapGroup::Workshop { title, .. } => format!("Workshop: {title}"),
        MapGroup::OtherGame(name) => (*name).to_owned(),
        MapGroup::File => "Opened files".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Fake;
    use easymesh_core::LoadStep;
    use serde_json::json;
    use std::time::{Duration, Instant};

    /// Name, group and nav status of each map.
    fn listed(view: &SessionView) -> Vec<(&str, &str, &str)> {
        let maps = view.maps.iter();
        maps.map(|m| (&m.name[..], &m.group[..], &m.nav[..]))
            .collect()
    }

    fn picked(folder: PathBuf) -> Settings {
        Settings {
            game_folder: Some(folder),
            ..Settings::default()
        }
    }

    #[test]
    fn a_session_is_the_detected_game_with_its_maps_in_groups() {
        let fake = Fake::new();
        fake.game("maps/gm_a.bsp", b"12345");
        fake.game("maps/gm_b.bsp", b"");
        fake.game("maps/gm_b.nav", b"");
        fake.game("addons/pack/maps/rp_c.bsp", b"");
        fake.workshop(9, "Nice Map", &[("maps/d.bsp", b"1"), ("maps/d.nav", b"")]);
        fake.put(
            "steam/steamapps/appmanifest_240.acf",
            b"\"AppState\" { \"installdir\" \"css\" }",
        );
        fake.put("steam/steamapps/common/css/cstrike/maps/de_e.bsp", b"");

        let view = fake.open().view();
        let root = fake.root().display().to_string();
        assert_eq!(view.game_folder, Some(root));
        assert_eq!(view.other_games, ["Counter-Strike: Source"]);
        assert_eq!(
            listed(&view),
            [
                ("gm_a", "Garry's Mod", ""),
                ("gm_b", "Garry's Mod", "has nav"),
                ("rp_c", "Addon: pack", ""),
                ("d", "Workshop: Nice Map", "has nav (in addon)"),
                ("de_e", "Counter-Strike: Source", ""),
            ]
        );
        assert_eq!(view.maps[0].size, Some(5));
        assert!(view.maps.iter().map(|m| m.id).eq(0..5));
        assert!(view.looked_in.is_empty() && view.warnings.is_empty());
    }

    #[test]
    fn a_picked_folder_goes_before_the_detected_one() {
        let fake = Fake::new();
        fake.game("maps/gm_a.bsp", b"");
        let other = fake.make_game("server/GarrysMod");
        fake.put("server/GarrysMod/garrysmod/maps/gm_other.bsp", b"");
        fake.workshop(9, "t", &[("maps/d.bsp", b"")]);
        // The folder inside it will do too.
        for folder in [other.clone(), other.join("garrysmod")] {
            assert!(is_game_folder(&folder));
            let view = fake.open_with(&picked(folder)).view();
            assert_eq!(view.game_folder, Some(other.display().to_string()));
            // Steam's libraries still count.
            let names: Vec<_> = view.maps.iter().map(|m| &m.name[..]).collect();
            assert_eq!(names, ["gm_other", "d"]);
        }
    }

    #[test]
    fn a_picked_folder_without_the_game_is_ignored_with_a_warning() {
        let fake = Fake::new();
        let folder = fake.path("steam");
        assert!(!is_game_folder(&folder));
        let view = fake.open_with(&picked(folder.clone())).view();
        assert_eq!(view.game_folder, Some(fake.root().display().to_string()));
        assert_eq!(
            view.warnings,
            [format!(
                "{} is not a Garry's Mod folder, so it was ignored.",
                folder.display()
            )]
        );
    }

    #[test]
    fn without_the_game_there_is_where_it_was_looked_for_and_browse_works() {
        let fake = Fake::without_game();
        let mut session = fake.open();
        let view = session.view();
        assert_eq!((view.game_folder, view.maps), (None, vec![]));
        let places = &view.looked_in;
        assert!(
            places.iter().any(|p| p.contains("appmanifest_4000.acf")),
            "{places:?}"
        );
        // The window tells them apart by their text.
        let different: HashSet<_> = places.iter().collect();
        assert_eq!(different.len(), places.len());

        let file = fake.put("downloads/gm_x.bsp", b"123");
        let row = session.add_file(&file);
        assert_eq!((row.id, row.size), (0, Some(3)));
        assert_eq!(session.view().maps, [row]);
        let nav = fake.path("downloads/gm_x.nav");
        assert_eq!(session.save_path(0, &SaveTo::GameMaps), Some(nav.clone()));
        assert_eq!(session.save_path(0, &SaveTo::BesideMap), Some(nav));
    }

    #[test]
    fn a_file_that_is_added_twice_is_one_map() {
        let fake = Fake::new();
        fake.game("maps/gm_a.bsp", b"");
        let mut session = fake.open();
        let file = fake.put("downloads/gm_x.bsp", b"123");
        let row = session.add_file(&file);
        let expected = MapRow {
            id: 1,
            name: "gm_x".to_owned(),
            group: "Opened files".to_owned(),
            nav: String::new(),
            size: Some(3),
        };
        assert_eq!(row, expected);
        assert_eq!(session.add_file(&file), row);
        let roundabout = fake.path("steam/../downloads/gm_x.bsp");
        assert_eq!(session.add_file(&roundabout), row);
        assert_eq!(session.view().maps.len(), 2);

        // One that is not there, twice as well.
        let missing = fake.path("downloads/none.bsp");
        assert_eq!(session.add_file(&missing).id, 2);
        assert_eq!(session.add_file(&missing).id, 2);

        fake.put("downloads/gm_x.nav", b"");
        assert_eq!(session.add_file(&file).nav, "has nav");
        assert_eq!(session.view().maps[0].name, "gm_a");
    }

    #[test]
    fn every_choice_of_where_to_save_has_its_path() {
        let fake = Fake::new();
        fake.game("maps/gm_a.bsp", b"");
        fake.game("addons/pack/maps/b.c.bsp", b"");
        fake.workshop(9, "t", &[("maps/d.bsp", b"")]);
        let mut session = fake.open();
        session.add_file(&fake.put("downloads/x.bsp", b""));
        let garrysmod = fake.root().join("garrysmod");
        let elsewhere = fake.path("elsewhere");
        let folder = SaveTo::Folder(elsewhere.to_str().unwrap().to_owned());
        for (id, name, beside) in [
            (0, "gm_a.nav", Some(garrysmod.join("maps/gm_a.nav"))),
            (
                1,
                "b.c.nav",
                Some(garrysmod.join("addons/pack/maps/b.c.nav")),
            ),
            (2, "d.nav", None),
            (3, "x.nav", Some(fake.path("downloads/x.nav"))),
        ] {
            let path = |save_to: &SaveTo| session.save_path(id, save_to);
            let game = garrysmod.join("maps").join(name);
            assert_eq!(path(&SaveTo::GameMaps), Some(game));
            assert_eq!(path(&SaveTo::BesideMap), beside);
            assert_eq!(path(&folder), Some(elsewhere.join(name)));
            for not_full in ["", "maps"] {
                assert_eq!(path(&SaveTo::Folder(not_full.to_owned())), None);
            }
        }
        assert_eq!(session.save_path(4, &SaveTo::GameMaps), None);
        assert_eq!(session.save_path(u32::MAX, &folder), None);
    }

    #[test]
    fn an_addon_that_cannot_be_opened_is_a_warning_and_the_rest_is_listed() {
        let fake = Fake::new();
        fake.game("maps/gm_a.bsp", b"");
        let broken = fake.workshop(9, "t", &[("maps/d.bsp", b"")]);
        fs::write(&broken, b"GMAD\x03").unwrap();
        let view = fake.open().view();
        assert_eq!(listed(&view), [("gm_a", "Garry's Mod", "")]);
        assert_eq!(view.warnings.len(), 1, "{:?}", view.warnings);
        assert!(view.warnings[0].contains(broken.to_str().unwrap()));
        assert!(view.warnings[0].ends_with('.'));
    }

    /// Uses a link that leads only to itself, which not even root can follow.
    #[cfg(unix)]
    #[test]
    fn a_maps_folder_that_cannot_be_read_is_a_warning() {
        let fake = Fake::new();
        fake.game("maps/gm_a.bsp", b"");
        let maps = fake.game("addons/broken/x", b"").with_file_name("maps");
        std::os::unix::fs::symlink(&maps, &maps).unwrap();
        let view = fake.open().view();
        assert_eq!(listed(&view), [("gm_a", "Garry's Mod", "")]);
        assert_eq!(view.warnings.len(), 1, "{:?}", view.warnings);
        assert!(view.warnings[0].contains("broken"));
    }

    #[test]
    fn opening_can_be_cancelled_at_every_step() {
        #[derive(Default)]
        struct StopAt {
            step: Option<usize>,
            seen: Vec<String>,
        }
        impl LoadControl for StopAt {
            fn step(&mut self, step: LoadStep<'_>) {
                let LoadStep::OpeningSource { name, index, total } = step else {
                    panic!("{step:?}");
                };
                assert!(index == self.seen.len() && index < total);
                self.seen.push(name.to_owned());
            }
            fn cancelled(&self) -> bool {
                self.step.is_some_and(|step| self.seen.len() >= step)
            }
        }
        let fake = Fake::new();
        fake.workshop(9, "t", &[("maps/d.bsp", b"")]);
        let roots = fake.steam_roots();
        let open = |step| {
            let mut ctl = StopAt {
                step,
                ..StopAt::default()
            };
            let session = Session::open_with(Some(&roots), &Settings::default(), &mut ctl);
            (session.map(|_| ()), ctl.seen.len())
        };
        let (opened, steps) = open(None);
        assert_eq!((opened, steps), (Ok(()), 3));
        for step in 0..=steps {
            assert_eq!(open(Some(step)), (Err(Cancelled), step));
        }
    }

    #[test]
    fn five_thousand_maps_are_shown_at_once() {
        let fake = Fake::new();
        let names: Vec<String> = (0..5000).map(|n| format!("maps/gm_{n}.bsp")).collect();
        let files: Vec<(&str, &[u8])> = names.iter().map(|n| (&n[..], &b""[..])).collect();
        for (id, files) in files.chunks(100).enumerate() {
            fake.workshop(id as u64 + 1, "Pack", files);
        }
        let session = fake.open();
        let start = Instant::now();
        let view = session.view();
        let json = serde_json::to_string(&view).unwrap();
        let took = start.elapsed();
        assert_eq!(view.maps.len(), 5000);
        assert!(json.len() > 5000);
        println!("the view of 5,000 maps took {took:?}");
        assert!(took < Duration::from_secs(1), "{took:?}");
    }

    /// The shell shares it between threads.
    #[test]
    fn a_session_can_be_used_from_any_thread() {
        fn check<T: Send + Sync + Clone + 'static>() {}
        check::<Session>();
    }

    #[test]
    fn the_json_of_a_view_is_pinned() {
        let row = |id, nav: &str, size| MapRow {
            id,
            name: "gm_a".to_owned(),
            group: "Garry's Mod".to_owned(),
            nav: nav.to_owned(),
            size,
        };
        let view = SessionView {
            game_folder: Some("D:\\GarrysMod".to_owned()),
            looked_in: vec!["C:\\Steam".to_owned()],
            maps: vec![row(0, "has nav", Some(1234)), row(1, "", None)],
            warnings: vec!["Something was skipped.".to_owned()],
            other_games: vec!["Half-Life 2".to_owned()],
        };
        assert_eq!(
            serde_json::to_string(&view).unwrap(),
            "{\"gameFolder\":\"D:\\\\GarrysMod\",\"lookedIn\":[\"C:\\\\Steam\"],\"maps\":[\
             {\"id\":0,\"name\":\"gm_a\",\"group\":\"Garry's Mod\",\"nav\":\"has nav\",\
             \"size\":1234},{\"id\":1,\"name\":\"gm_a\",\"group\":\"Garry's Mod\",\"nav\":\"\",\
             \"size\":null}],\"warnings\":[\"Something was skipped.\"],\
             \"otherGames\":[\"Half-Life 2\"]}"
        );
        let missing = SessionView {
            game_folder: None,
            ..view
        };
        assert_eq!(json!(missing)["gameFolder"], json!(null));
    }
}
