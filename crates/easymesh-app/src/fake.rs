//! A Steam folder with Garry's Mod in it, for tests.

use std::fs;
use std::path::{Path, PathBuf};

use easymesh_core::content::{write_gma, write_vpk};
use easymesh_core::props::{write_mdl, write_phy};
use easymesh_core::testmaps::box_piece;
use easymesh_core::NoLoadControl;
use glam::vec3;
use tempfile::TempDir;

use crate::session::Session;
use crate::settings::Settings;

/// The model that `Fake` has: a pillar 64 wide, 64 deep and 128 high.
pub const PILLAR: &str = "models/easymesh_test/pillar.mdl";
/// A model that is nowhere.
pub const MISSING: &str = "models/easymesh_test/missing.mdl";

const GMOD: &str = "steam/steamapps/common/GarrysMod";

pub struct Fake {
    dir: TempDir,
}

impl Fake {
    pub fn new() -> Fake {
        let fake = Fake::without_game();
        fake.put(
            "steam/steamapps/appmanifest_4000.acf",
            b"\"AppState\" { \"installdir\" \"GarrysMod\" }",
        );
        fake.make_game(GMOD);
        fake
    }

    /// Only the folder that Steam would be in.
    pub fn without_game() -> Fake {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("steam/steamapps")).unwrap();
        Fake { dir }
    }

    /// Makes a `GarrysMod` folder.
    pub fn make_game(&self, relative: &str) -> PathBuf {
        let root = self.path(relative);
        let garrysmod = root.join("garrysmod");
        fs::create_dir_all(garrysmod.join("maps")).unwrap();
        let (mins, maxs) = (vec3(-32., -32., 0.), vec3(32., 32., 128.));
        let mdl = write_mdl(mins, maxs, 7);
        let phy = write_phy(7, &[vec![box_piece(mins, maxs)]]);
        let files: [(&str, &[u8]); 2] = [(PILLAR, &mdl), (&PILLAR.replace(".mdl", ".phy"), &phy)];
        write_vpk(&garrysmod, "garrysmod", 2, &files, None);
        root
    }

    pub fn root(&self) -> PathBuf {
        self.path(GMOD)
    }

    pub fn steam_roots(&self) -> Vec<PathBuf> {
        vec![self.path("steam")]
    }

    pub fn path(&self, relative: &str) -> PathBuf {
        let mut path = self.dir.path().to_owned();
        // With the system's own separators, as tests compare paths as text.
        path.extend(relative.split('/'));
        path
    }

    pub fn put(&self, relative: &str, bytes: &[u8]) -> PathBuf {
        let file = self.path(relative);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, bytes).unwrap();
        file
    }

    /// Writes a file in the `garrysmod` folder.
    pub fn game(&self, relative: &str, bytes: &[u8]) -> PathBuf {
        self.put(&format!("{GMOD}/garrysmod/{relative}"), bytes)
    }

    pub fn workshop(&self, id: u64, title: &str, files: &[(&str, &[u8])]) -> PathBuf {
        let content = "steam/steamapps/workshop/content/4000";
        let file = self.put(&format!("{content}/{id}/addon.gma"), b"");
        write_gma(&file, title, files);
        file
    }

    pub fn open(&self) -> Session {
        self.open_with(&Settings::default())
    }

    pub fn open_with(&self, settings: &Settings) -> Session {
        Session::open_with(Some(&self.steam_roots()), settings, &mut NoLoadControl).unwrap()
    }

    /// Every file and folder there is, with its size.
    pub fn listing(&self) -> Vec<(PathBuf, u64)> {
        fn add(folder: &Path, found: &mut Vec<(PathBuf, u64)>) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                let is_folder = path.is_dir();
                let size = if is_folder {
                    0
                } else {
                    path.metadata().unwrap().len()
                };
                found.push((path.clone(), size));
                if is_folder {
                    add(&path, found);
                }
            }
        }
        let mut found = Vec::new();
        add(self.dir.path(), &mut found);
        found.sort();
        found
    }
}
