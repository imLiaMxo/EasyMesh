//! Writes a Steam folder with a small Garry's Mod in it, for `e2e/run.mjs`:
//! `cargo run -p easymesh-core --example write_fake_steam -- <folder>`

use std::fs;
use std::path::PathBuf;

use easymesh_core::content::{write_gma, write_vpk};
use easymesh_core::testmaps::{empty_room, flat_room};

fn main() {
    let steam = PathBuf::from(std::env::args_os().nth(1).expect("a folder to write to"));
    let apps = steam.join("steamapps");
    let garrysmod = apps.join("common/GarrysMod/garrysmod");
    let maps = garrysmod.join("maps");
    fs::create_dir_all(&maps).unwrap();
    // A backslash is written twice in such a file.
    let library = steam.display().to_string().replace('\\', "\\\\");
    fs::write(
        apps.join("libraryfolders.vdf"),
        format!("\"libraryfolders\" {{ \"0\" {{ \"path\" \"{library}\" }} }}"),
    )
    .unwrap();
    fs::write(
        apps.join("appmanifest_4000.acf"),
        "\"AppState\" { \"installdir\" \"GarrysMod\" }",
    )
    .unwrap();
    write_vpk(
        &garrysmod,
        "garrysmod",
        2,
        &[("scripts/nothing.txt", b"nothing")],
        None,
    );
    fs::write(maps.join("flat_room.bsp"), flat_room().build()).unwrap();
    fs::write(maps.join("no_spawn.bsp"), empty_room().build()).unwrap();
    // Copied many times by the test, to make a game that takes a while to read.
    write_gma(
        &steam.join("addon.gma"),
        "Test addon",
        &[("lua/nothing.lua", b"--")],
    );
}
