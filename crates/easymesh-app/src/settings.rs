//! What the app remembers between runs.

use std::fs::{self, File};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

use easymesh_core::steam::is_gmod_root;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::options::Options;

const FILE_NAME: &str = "settings.json";

/// The version of the file's format.
const VERSION: u32 = 1;

/// Far more than the settings take. A larger file is something else.
const MAX_FILE_SIZE: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

/// Where meshes are saved.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SaveTo {
    /// `garrysmod/maps`, where the game looks for them.
    #[default]
    GameMaps,
    BesideMap,
    Folder(String),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// The `GarrysMod` folder that the user picked. `None` is the one that Steam
    /// has.
    #[serde(serialize_with = "as_text")]
    pub game_folder: Option<PathBuf>,
    pub theme: Theme,
    pub options: Options,
    pub save_to: SaveTo,
}

/// A path that is not Unicode would otherwise keep everything from being saved.
fn as_text<S: Serializer>(path: &Option<PathBuf>, serializer: S) -> Result<S::Ok, S::Error> {
    path.as_ref()
        .map(|path| path.to_string_lossy())
        .serialize(serializer)
}

/// Reads the settings in the folder `dir`. What is missing or cannot be used has
/// its default, and a note for the user says what was ignored. There is no note
/// if there is no file, as on the first run.
pub fn load_settings(dir: &Path) -> (Settings, Vec<String>) {
    let mut notes = Vec::new();
    let settings = match read_file(&dir.join(FILE_NAME)) {
        Ok(None) => Settings::default(),
        Ok(Some(bytes)) => read_settings(&bytes, &mut notes),
        Err(error) => {
            notes.push(format!(
                "The settings file could not be read, so the defaults are used: {error}."
            ));
            Settings::default()
        }
    };
    (settings, notes)
}

/// `None` if there is no such file.
fn read_file(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::metadata(path) {
        Ok(found) if !found.is_file() => Err(io::Error::other("it is not a file")),
        Ok(found) if found.len() > MAX_FILE_SIZE => Err(io::Error::other("it is too large")),
        Ok(_) => fs::read(path).map(Some),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn read_settings(bytes: &[u8], notes: &mut Vec<String>) -> Settings {
    let Ok(Value::Object(found)) = serde_json::from_slice(bytes) else {
        notes.push("The settings file is damaged, so the defaults are used.".to_owned());
        return Settings::default();
    };
    // Compared as a float, since the number may be anything.
    let version = found.get("version").and_then(Value::as_f64);
    if version.is_some_and(|version| version > f64::from(VERSION)) {
        notes.push(
            "The settings are from a newer version of EasyMesh, so the defaults are used."
                .to_owned(),
        );
        return Settings::default();
    }
    // Only for the note if it is no number at all.
    field::<u32>(&found, "version", notes);

    let mut game_folder: Option<PathBuf> = field(&found, "gameFolder", notes).unwrap_or_default();
    if let Some(folder) = game_folder.take_if(|folder| !is_gmod_root(folder)) {
        notes.push(format!(
            "Garry's Mod is not in {} any more, so that folder was ignored.",
            folder.display()
        ));
    }
    let options = field::<Map<_, _>>(&found, "options", notes).unwrap_or_default();
    Settings {
        game_folder,
        theme: field(&found, "theme", notes).unwrap_or_default(),
        options: read_options(&options, notes),
        save_to: field(&found, "saveTo", notes).unwrap_or_default(),
    }
}

/// A field, if it is there and of the right type.
fn field<T: DeserializeOwned>(
    found: &Map<String, Value>,
    name: &str,
    notes: &mut Vec<String>,
) -> Option<T> {
    let value = T::deserialize(found.get(name)?);
    value.inspect_err(|_| notes.push(unusable(name))).ok()
}

fn unusable(name: &str) -> String {
    format!("The setting \"{name}\" could not be used, so it has its default.")
}

/// The defaults with each of the fields that `found` has right.
fn read_options(found: &Map<String, Value>, notes: &mut Vec<String>) -> Options {
    let mut options = Options::default();
    let Ok(Value::Object(mut fields)) = serde_json::to_value(&options) else {
        unreachable!("options are an object of plain values");
    };
    let names: Vec<String> = fields.keys().cloned().collect();
    for name in names {
        let Some(value) = found.get(&name) else {
            continue;
        };
        // It would become infinite.
        let too_large = value.as_f64().is_some_and(|v| (v as f32).is_infinite());
        let default = fields.insert(name.clone(), value.clone());
        match Options::deserialize(&fields) {
            Ok(changed) if !too_large => options = changed,
            _ => {
                notes.push(unusable(&name));
                fields.extend(default.map(|default| (name, default)));
            }
        }
    }
    options
}

/// Writes the settings into the folder `dir`, which is made if it is not there.
/// If this fails, the settings that were there stay as they are.
pub fn save_settings(dir: &Path, settings: &Settings) -> io::Result<()> {
    #[derive(Serialize)]
    struct Versioned<'a> {
        version: u32,
        #[serde(flatten)]
        settings: &'a Settings,
    }
    let mut text = serde_json::to_vec_pretty(&Versioned {
        version: VERSION,
        settings,
    })?;
    text.push(b'\n');

    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{FILE_NAME}.tmp"));
    let write = || {
        let mut file = File::create(&tmp)?;
        file.write_all(&text)?;
        file.sync_all()
    };
    write()
        .and_then(|()| fs::rename(&tmp, dir.join(FILE_NAME)))
        .inspect_err(|_| {
            // The first error is the one to report.
            let _ = fs::remove_file(&tmp);
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::Fake;
    use crate::options::Preset;
    use serde_json::json;
    use tempfile::TempDir;

    fn load(text: &str) -> (Settings, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE_NAME), text).unwrap();
        load_settings(dir.path())
    }

    fn all_changed(fake: &Fake) -> Settings {
        Settings {
            game_folder: Some(fake.root()),
            theme: Theme::Dark,
            options: Options {
                slope_limit: 0.65,
                threads: 3,
                ..Options::for_preset(Preset::Full)
            },
            save_to: SaveTo::Folder("E:\\navs".to_owned()),
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let entries = fs::read_dir(dir).unwrap();
        let name = |entry: io::Result<fs::DirEntry>| entry.unwrap().file_name();
        entries.map(|e| name(e).into_string().unwrap()).collect()
    }

    #[test]
    fn settings_come_back_as_they_were_saved() {
        let fake = Fake::new();
        // Made on the way.
        let dir: TempDir = tempfile::tempdir().unwrap();
        let dir = dir.path().join("config/easymesh");
        for settings in [all_changed(&fake), Settings::default()] {
            save_settings(&dir, &settings).unwrap();
            assert_eq!(load_settings(&dir), (settings, vec![]));
            assert_eq!(names(&dir), [FILE_NAME]);
        }
    }

    #[test]
    fn settings_that_cannot_be_saved_leave_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join(FILE_NAME)).unwrap();
        save_settings(dir.path(), &Settings::default()).unwrap_err();
        assert_eq!(names(dir.path()), [FILE_NAME]);
        let (settings, notes) = load_settings(dir.path());
        assert_eq!(settings, Settings::default());
        assert_eq!(
            notes,
            ["The settings file could not be read, so the defaults are used: it is not a file."]
        );
    }

    #[test]
    fn the_first_run_has_defaults_and_nothing_to_say() {
        let dir = tempfile::tempdir().unwrap();
        for dir in [dir.path(), &dir.path().join("missing")] {
            assert_eq!(load_settings(dir), (Settings::default(), vec![]));
        }
    }

    #[test]
    fn a_damaged_file_gives_defaults_and_one_note() {
        for text in ["", "{", "[]", "null", "\u{0}\u{1}", "{\"theme\":\"dark\""] {
            let (settings, notes) = load(text);
            assert_eq!(settings, Settings::default(), "{text}");
            assert_eq!(
                notes,
                ["The settings file is damaged, so the defaults are used."]
            );
        }
        // Deep enough to run out of stack if nothing stopped it.
        assert_eq!(load(&"[".repeat(500_000)).1.len(), 1);
        let (settings, notes) = load(&" ".repeat(MAX_FILE_SIZE as usize + 1));
        assert_eq!((settings, notes.len()), (Settings::default(), 1));
    }

    #[test]
    fn a_newer_file_gives_defaults_and_one_note() {
        for version in ["2", "1.5", "1e300"] {
            let text = format!("{{\"version\":{version},\"theme\":\"dark\"}}");
            let (settings, notes) = load(&text);
            assert_eq!(settings, Settings::default());
            assert_eq!(notes.len(), 1);
            assert!(notes[0].contains("newer version"), "{notes:?}");
        }
    }

    #[test]
    fn unknown_and_missing_fields_are_passed_over() {
        let (settings, notes) =
            load(r#"{"extra":[1],"theme":"light","options":{"what":1,"ladders":true}}"#);
        let mut expected = Settings {
            theme: Theme::Light,
            ..Settings::default()
        };
        expected.options.ladders = true;
        assert_eq!((settings, notes), (expected, vec![]));
    }

    #[test]
    fn a_field_of_the_wrong_type_has_its_default_and_a_note() {
        let good = json!({
            "version": 1,
            "gameFolder": null,
            "theme": "dark",
            "saveTo": "besideMap",
            "options": { "slopeLimit": 0.5, "ladders": true, "threads": 2, "areaMaxSize": 9 },
        });
        let (expected, notes) = load(&good.to_string());
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(expected.options.slope_limit, 0.5);

        type Change = fn(&mut Settings);
        let cases: [(&str, Value, Change); 11] = [
            ("/version", json!("one"), |_| {}),
            ("/gameFolder", json!(5), |_| {}),
            ("/theme", json!("purple"), |s| s.theme = Theme::System),
            ("/saveTo", json!({ "folder": 7 }), |s| {
                s.save_to = SaveTo::GameMaps
            }),
            ("/options", json!("fast"), |s| {
                s.options = Options::default()
            }),
            ("/options/slopeLimit", json!("steep"), |s| {
                s.options.slope_limit = 0.7
            }),
            ("/options/slopeLimit", json!(1e300), |s| {
                s.options.slope_limit = 0.7
            }),
            ("/options/slopeLimit", json!(null), |s| {
                s.options.slope_limit = 0.7
            }),
            ("/options/ladders", json!(1), |s| s.options.ladders = false),
            ("/options/threads", json!(-1), |s| s.options.threads = 0),
            ("/options/areaMaxSize", json!(9.5), |s| {
                s.options.area_max_size = 50
            }),
        ];
        for (pointer, value, change) in cases {
            let mut bad = good.clone();
            *bad.pointer_mut(pointer).unwrap() = value;
            let mut wanted = expected.clone();
            change(&mut wanted);
            let (settings, notes) = load(&bad.to_string());
            assert_eq!(settings, wanted, "{bad}");
            let name = pointer.rsplit('/').next().unwrap();
            assert_eq!(notes, [unusable(name)]);
        }
    }

    #[test]
    fn a_game_folder_that_is_gone_is_dropped_with_a_note() {
        let fake = Fake::new();
        let settings = all_changed(&fake);
        let dir = tempfile::tempdir().unwrap();
        save_settings(dir.path(), &settings).unwrap();
        fs::remove_dir_all(fake.root()).unwrap();
        let (loaded, notes) = load_settings(dir.path());
        let expected = Settings {
            game_folder: None,
            ..settings
        };
        assert_eq!(loaded, expected);
        assert_eq!(notes.len(), 1, "{notes:?}");
        let folder = fake.root().display().to_string();
        assert!(notes[0].contains(&folder), "{notes:?}");
    }

    #[test]
    fn the_json_of_settings_is_pinned() {
        let settings = Settings {
            game_folder: Some("D:\\Games\\GarrysMod".into()),
            ..Settings::default()
        };
        let expected = json!({
            "gameFolder": "D:\\Games\\GarrysMod",
            "theme": "system",
            "options": Options::default(),
            "saveTo": "gameMaps",
        });
        assert_eq!(json!(settings), expected);
        assert_eq!(json!(Settings::default())["gameFolder"], json!(null));
        let back: Settings = serde_json::from_value(expected).unwrap();
        assert_eq!(back, settings);
        assert_eq!(
            json!([Theme::System, Theme::Light, Theme::Dark]),
            json!(["system", "light", "dark"])
        );
        let places = [
            SaveTo::GameMaps,
            SaveTo::BesideMap,
            SaveTo::Folder("E:\\navs".to_owned()),
        ];
        let expected = json!(["gameMaps", "besideMap", { "folder": "E:\\navs" }]);
        assert_eq!(json!(places), expected);
        let back: [SaveTo; 3] = serde_json::from_value(expected).unwrap();
        assert_eq!(back, places);
    }

    /// The window does not get the version.
    #[test]
    fn the_file_has_a_version_and_is_easy_to_read() {
        let dir = tempfile::tempdir().unwrap();
        save_settings(dir.path(), &Settings::default()).unwrap();
        let text = fs::read_to_string(dir.path().join(FILE_NAME)).unwrap();
        let start = "{\n  \"version\": 1,\n  \"gameFolder\": null,\n";
        assert!(text.starts_with(start), "{text}");
        assert!(text.contains("    \"slopeLimit\": 0.7,\n"), "{text}");
    }
}
