//! Finds Steam's libraries, the Garry's Mod install and other installed Source
//! games, and assembles their content into one search path.
//!
//! Everything read here (library lists, manifests, archives) is untrusted: a
//! file that is missing or damaged is passed over, never an error.

use std::borrow::Cow;
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::content::{
    absent_as_none, is_plain_addon, parse_kv, ContentError, DirSource, GmaSource, Kv, SearchPath,
    Source, VpkSource, MAX_KV_TEXT,
};
use crate::load::{self, Cancelled, LoadControl, LoadStep, NoLoadControl};

const GMOD_APP_ID: u32 = 4000;

/// Most libraries used. Each costs several lookups on disk, and nobody has
/// more than one or two per drive.
const MAX_LIBRARIES: usize = 256;

/// Other Source games, in the order they are searched: app id, name and game
/// folder.
const OTHER_GAMES: [(u32, &str, &str); 11] = [
    (240, "Counter-Strike: Source", "cstrike"),
    (220, "Half-Life 2", "hl2"),
    (380, "Episode One", "episodic"),
    (420, "Episode Two", "ep2"),
    (320, "Half-Life 2: Deathmatch", "hl2mp"),
    (340, "Lost Coast", "lostcoast"),
    (440, "Team Fortress 2", "tf"),
    (300, "Day of Defeat: Source", "dod"),
    (400, "Portal", "portal"),
    (280, "Half-Life: Source", "hl1"),
    (360, "Half-Life Deathmatch: Source", "hl1mp"),
];

/// The result of looking for Garry's Mod.
#[derive(Clone, Debug)]
pub struct Detection {
    pub gmod: Option<GmodInstall>,
    /// Every Steam library that is there, whether or not Garry's Mod is in one.
    pub libraries: Vec<PathBuf>,
    /// Every place looked in, for a "not found" message.
    pub tried: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GmodInstall {
    /// The `GarrysMod` folder, which holds `garrysmod/`.
    pub root: PathBuf,
    /// The Steam libraries searched for workshop addons and other games.
    pub libraries: Vec<PathBuf>,
}

/// An installed Source game other than Garry's Mod.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OtherGame {
    pub app_id: u32,
    pub name: &'static str,
    pub root: PathBuf,
    /// The folder in `root` that holds the game's content.
    pub game_dir: &'static str,
}

/// What a content source is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceKind {
    /// The `garrysmod` folder.
    Game,
    /// `garrysmod/download`, for what servers sent.
    Download,
    /// One of Garry's Mod's own VPKs.
    GameArchive,
    /// A folder in `garrysmod/addons`.
    FolderAddon,
    /// A `.gma` file that is not where the workshop puts them.
    AddonFile,
    Workshop {
        id: u64,
    },
    /// The content that Garry's Mod has from the engine and Half-Life 2.
    Engine,
    OtherGame {
        app_id: u32,
        name: &'static str,
    },
}

/// Where a content source comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceInfo {
    pub kind: SourceKind,
    /// The folder's name for [`SourceKind::FolderAddon`]. For others, the name that
    /// the source goes by in reports, such as `garrysmod_dir.vpk`.
    pub name: String,
    /// The addon's own title, for a `.gma` file that has one.
    pub title: Option<String>,
    /// The folder or file.
    pub location: PathBuf,
}

/// The content of an install, opened and ready to be read.
#[derive(Clone, Default)]
pub struct Content {
    pub path: SearchPath,
    /// Describes the sources of `path`, in the same order.
    pub sources: Vec<SourceInfo>,
    /// What had to be left out.
    pub warnings: Vec<String>,
}

/// Looks for Garry's Mod wherever Steam is normally installed on this system.
pub fn detect() -> Detection {
    let mut tried = Vec::new();
    let mut steam_roots = registry_roots(&mut tried);
    steam_roots.extend(standard_roots());
    // Without a home folder there are paths relative to nothing in particular.
    steam_roots.retain(|root| root.is_absolute());
    let found = detect_from(&steam_roots);
    tried.extend(found.tried);
    Detection {
        gmod: found.gmod,
        libraries: found.libraries,
        tried,
    }
}

/// Where the registry says Steam is.
#[cfg(windows)]
fn registry_roots(tried: &mut Vec<String>) -> Vec<PathBuf> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let read = |hive, key: &str, value: &str| -> Option<String> {
        let key = RegKey::predef(hive).open_subkey(key).ok()?;
        key.get_value(value).ok()
    };
    tried.push(r"HKLM\SOFTWARE\WOW6432Node\Valve\Steam\InstallPath".to_owned());
    tried.push(r"HKCU\Software\Valve\Steam\SteamPath".to_owned());
    let machine = read(
        HKEY_LOCAL_MACHINE,
        r"SOFTWARE\WOW6432Node\Valve\Steam",
        "InstallPath",
    );
    let user = read(HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath");
    roots_from_registry(machine, user)
}

/// The Steam folders of the registry, given the values for the machine and for the
/// user. Both name the same folder as a rule, but Steam writes the second one in
/// lower case, and the first of two spellings is the one that is shown.
#[cfg(any(windows, test))]
fn roots_from_registry(machine: Option<String>, user: Option<String>) -> Vec<PathBuf> {
    let values = machine.into_iter().chain(user);
    values
        .map(|value| as_windows_writes(&value).into_owned().into())
        .collect()
}

/// A Windows path with a drive letter with `\` in place of `/`, which Windows takes
/// as well and Steam uses in places. Any other path stays as it is.
fn as_windows_writes(path: &str) -> Cow<'_, str> {
    match path.as_bytes() {
        [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic() && path.contains('/') => {
            path.replace('/', "\\").into()
        }
        _ => path.into(),
    }
}

/// Only Windows has a registry.
#[cfg(not(windows))]
fn registry_roots(_tried: &mut Vec<String>) -> Vec<PathBuf> {
    Vec::new()
}

/// Where Steam is installed unless told otherwise.
fn standard_roots() -> Vec<PathBuf> {
    if cfg!(windows) {
        return vec![PathBuf::from(r"C:\Program Files (x86)\Steam")];
    }
    let in_home: &[&str] = if cfg!(target_os = "macos") {
        &["Library/Application Support/Steam"]
    } else {
        &[
            ".steam/steam",
            ".local/share/Steam",
            ".var/app/com.valvesoftware.Steam/.local/share/Steam",
        ]
    };
    let home = std::env::home_dir().unwrap_or_default();
    in_home.iter().map(|path| home.join(path)).collect()
}

/// Looks for Garry's Mod in the libraries of the given Steam folders.
pub fn detect_from(steam_roots: &[PathBuf]) -> Detection {
    let mut tried = Vec::new();
    let libraries = libraries_of(steam_roots, &mut tried);
    let root = libraries
        .iter()
        .find_map(|library| app_folder(library, GMOD_APP_ID, is_gmod_root, &mut tried));
    // The given folders are listed whether or not they exist.
    let found = libraries.iter().filter(|l| l.is_dir()).cloned().collect();
    Detection {
        gmod: root.map(|root| GmodInstall { root, libraries }),
        libraries: found,
        tried,
    }
}

/// Whether this is a `GarrysMod` folder with the game in it.
pub fn is_gmod_root(dir: &Path) -> bool {
    let garrysmod = dir.join("garrysmod");
    garrysmod.is_dir() && garrysmod.join("garrysmod_dir.vpk").is_file()
}

/// The libraries of the given Steam folders, each once, in the order found. A
/// Steam folder is itself a library, ahead of those it lists.
fn libraries_of(steam_roots: &[PathBuf], tried: &mut Vec<String>) -> Vec<PathBuf> {
    let mut libraries = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |library: &Path| {
        let is_new = libraries.len() < MAX_LIBRARIES && seen.insert(identity(library));
        if is_new {
            libraries.push(library.to_path_buf());
        }
    };
    let mut seen_roots = HashSet::new();
    for root in steam_roots {
        // Often the registry gives the usual place, if spelled differently.
        if !seen_roots.insert(identity(root)) {
            continue;
        }
        add(root);
        let mut folders = steamapps_folders(root);
        folders.push(root.join("config"));
        for folder in folders {
            let file = folder.join("libraryfolders.vdf");
            tried.push(file.display().to_string());
            let Some(list) = read_kv(&file) else {
                continue;
            };
            for library in listed_libraries(&list) {
                let library = as_windows_writes(library);
                let library = Path::new(&*library);
                if library.is_absolute() {
                    add(library);
                }
            }
        }
    }
    libraries
}

/// What makes two paths the same library: where they lead, so that the links
/// Steam makes on Linux do not count twice. On Windows case makes no difference, nor
/// which of the two slashes is used, also if the path leads nowhere.
fn identity(library: &Path) -> PathBuf {
    let real = fs::canonicalize(library).unwrap_or_else(|_| library.to_path_buf());
    if cfg!(windows) {
        real.to_string_lossy()
            .to_lowercase()
            .replace('/', "\\")
            .into()
    } else {
        real
    }
}

/// The paths in a `libraryfolders.vdf`. Each library is a numbered key, holding
/// the path itself in old files and a block with a `path` in newer ones.
fn listed_libraries(file: &Kv) -> Vec<&str> {
    if !file.key.eq_ignore_ascii_case("libraryfolders") {
        return Vec::new();
    }
    let is_numbered = |entry: &&Kv| entry.key.parse::<u32>().is_ok();
    let numbered = file.children().iter().filter(is_numbered);
    numbered
        .filter_map(|entry| entry.text().or_else(|| entry.get("path")?.text()))
        .collect()
}

/// The `steamapps` folders of a library, whatever their case (old installs on
/// Linux have `SteamApps`). If there are none, the usual path, for reports.
fn steamapps_folders(library: &Path) -> Vec<PathBuf> {
    const USUAL: &str = "steamapps";
    let entries = fs::read_dir(library).into_iter().flatten().flatten();
    let mut names: Vec<OsString> = entries
        .map(|entry| entry.file_name())
        .filter(|name| name.eq_ignore_ascii_case(USUAL))
        .collect();
    if names.is_empty() {
        names.push(USUAL.into());
    }
    names.sort_by_key(|name| (name != USUAL, name.clone()));
    names.iter().map(|name| library.join(name)).collect()
}

/// The folder of an app installed in a library, if `is_valid` accepts it.
fn app_folder(
    library: &Path,
    app_id: u32,
    is_valid: impl Fn(&Path) -> bool,
    tried: &mut Vec<String>,
) -> Option<PathBuf> {
    steamapps_folders(library)
        .into_iter()
        .find_map(|steamapps| {
            let manifest = steamapps.join(format!("appmanifest_{app_id}.acf"));
            tried.push(manifest.display().to_string());
            let manifest = read_kv(&manifest)?;
            if !manifest.key.eq_ignore_ascii_case("AppState") {
                return None;
            }
            let name = manifest.get("installdir")?.text()?;
            if !is_folder_name(name) {
                return None;
            }
            let folder = steamapps.join("common").join(name);
            tried.push(folder.display().to_string());
            is_valid(&folder).then_some(folder)
        })
}

/// Whether a name from a manifest names a folder directly inside another, on
/// any system. Windows ignores dots and spaces at the end of a name, so one of
/// nothing else could mean the folder itself or its parent.
fn is_folder_name(name: &str) -> bool {
    !name.trim_matches(['.', ' ']).is_empty()
        && !name.contains(|c: char| matches!(c, '/' | '\\' | ':') || c.is_control())
}

/// Reads a KeyValues file; `None` if it is missing, too large or malformed.
fn read_kv(path: &Path) -> Option<Kv> {
    // Opening something else, such as a pipe, could wait forever.
    if !path.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    let file = File::open(path).ok()?;
    // One byte more than is accepted, so that a longer file is refused.
    file.take(MAX_KV_TEXT as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    parse_kv(&String::from_utf8_lossy(&bytes))
}

impl GmodInstall {
    /// The install in a folder the user picked, or `None` if Garry's Mod is not
    /// directly in it.
    ///
    /// The library it is in, if any, is worked out from where it is. Others are
    /// known only if that library is the main one, which lists them.
    pub fn from_root(root: PathBuf) -> Option<GmodInstall> {
        if !is_gmod_root(&root) {
            return None;
        }
        let library = enclosing_library(&root);
        let libraries = libraries_of(library.as_slice(), &mut Vec::new());
        Some(GmodInstall { root, libraries })
    }

    /// [`GmodInstall::from_root`], with the libraries that were detected as well,
    /// below that of the folder itself. The `garrysmod` folder inside the one with
    /// the game is accepted too.
    pub fn with_libraries(root: PathBuf, detected: &Detection) -> Option<GmodInstall> {
        let mut install = GmodInstall::from_root(root.clone())
            .or_else(|| GmodInstall::from_root(outer(&root)?))?;
        install.add_libraries(&detected.libraries);
        Some(install)
    }

    /// Adds libraries known from elsewhere, below those already there. One
    /// that is there already is not added again.
    pub fn add_libraries(&mut self, more: &[PathBuf]) {
        let mut seen: HashSet<PathBuf> = self.libraries.iter().map(|l| identity(l)).collect();
        for library in more {
            if self.libraries.len() < MAX_LIBRARIES && seen.insert(identity(library)) {
                self.libraries.push(library.clone());
            }
        }
    }

    /// The other Source games installed in the libraries.
    pub fn other_games(&self) -> Vec<OtherGame> {
        let find = |&(app_id, name, game_dir): &(u32, &'static str, &'static str)| {
            let has_game = |root: &Path| root.join(game_dir).is_dir();
            let root = self
                .libraries
                .iter()
                .find_map(|library| app_folder(library, app_id, has_game, &mut Vec::new()))?;
            Some(OtherGame {
                app_id,
                name,
                root,
                game_dir,
            })
        };
        OTHER_GAMES.iter().filter_map(find).collect()
    }

    /// Everything the game can read, in priority order, with warnings about
    /// what had to be left out.
    ///
    /// This reads the file list of every archive, so it can take a while.
    pub fn search_path(&self) -> (SearchPath, Vec<String>) {
        let content = load::uncancelled(self.content(&mut NoLoadControl));
        (content.path, content.warnings)
    }

    /// [`GmodInstall::search_path`] with a description of each source, which tells
    /// `ctl` about each before opening it and can be cancelled by it between them.
    pub fn content(&self, ctl: &mut dyn LoadControl) -> Result<Content, Cancelled> {
        load::check(ctl)?;
        let Candidates {
            found,
            mut warnings,
        } = self.candidates();
        let mut content = Content::default();
        let total = found.len();
        let mut packed = 0;
        for (index, candidate) in found.into_iter().enumerate() {
            load::check(ctl)?;
            ctl.step(LoadStep::OpeningSource {
                name: &candidate.name,
                index,
                total,
            });
            load::check(ctl)?;
            match candidate.open() {
                Ok(Some(Opened { source, title })) => {
                    content.path.push(source);
                    content.sources.push(candidate.describe(title));
                }
                Ok(None) => packed += 1,
                Err(error) => {
                    let path = candidate.path.display();
                    warnings.push(format!("{path} was skipped: {error}"));
                }
            }
        }
        load::check(ctl)?;
        if packed > 0 {
            warnings.push(match packed {
                1 => "1 addon in the old compressed format was skipped".to_owned(),
                n => format!("{n} addons in the old compressed format were skipped"),
            });
        }
        // A folder can be looked at for more than one kind of content.
        let mut seen = HashSet::new();
        warnings.retain(|warning| seen.insert(warning.clone()));
        content.warnings = warnings;
        Ok(content)
    }

    /// The sources that exist, in priority order, without opening any.
    fn candidates(&self) -> Candidates {
        let mut all = Candidates::default();
        let garrysmod = self.root.join("garrysmod");
        let addons = garrysmod.join("addons");

        all.add_loose(&garrysmod, "garrysmod".to_owned(), SourceKind::Game);
        all.add_loose(
            &garrysmod.join("download"),
            "garrysmod/download".to_owned(),
            SourceKind::Download,
        );
        all.add_vpks(&garrysmod, SourceKind::GameArchive);
        for folder in all.entries(&addons, Entry::Folder, |_| true) {
            let name = format!("garrysmod/addons/{}", file_name(&folder));
            all.add_loose(&folder, name, SourceKind::FolderAddon);
        }
        all.add_addons(&addons, &[".gma"], "addon ", SourceKind::AddonFile);
        // Where the game keeps unpacked copies of legacy workshop downloads.
        // Not verified against a real install.
        all.add_addons(
            &garrysmod.join("cache").join("workshop"),
            &[".gma"],
            "addon ",
            SourceKind::AddonFile,
        );
        self.add_workshop(&mut all);

        let sourceengine = self.root.join("sourceengine");
        all.add_loose(&sourceengine, "sourceengine".to_owned(), SourceKind::Engine);
        all.add_vpks(&sourceengine, SourceKind::Engine);
        all.add_vpks(&self.root.join("platform"), SourceKind::Engine);
        for game in self.other_games() {
            let folder = game.root.join(game.game_dir);
            let kind = SourceKind::OtherGame {
                app_id: game.app_id,
                name: game.name,
            };
            all.add_loose(&folder, game.game_dir.to_owned(), kind.clone());
            all.add_vpks(&folder, kind);
        }
        all
    }

    /// Adds the workshop downloads of every library, together in order of id.
    fn add_workshop(&self, all: &mut Candidates) {
        let mut items = Vec::new();
        for library in &self.libraries {
            for steamapps in steamapps_folders(library) {
                let content = steamapps.join("workshop").join("content");
                let folder = content.join(GMOD_APP_ID.to_string());
                let is_id = |name: &OsStr| workshop_id(name).is_some();
                let found = all.entries(&folder, Entry::Folder, is_id);
                let with_id = |item: PathBuf| Some((workshop_id(item.file_name()?)?, item));
                items.extend(found.into_iter().filter_map(with_id));
            }
        }
        items.sort_by_key(|&(id, _)| id);
        for (id, item) in items {
            // Most downloads have the same few file names.
            let prefix = format!("workshop {}/", file_name(&item));
            let kind = SourceKind::Workshop { id };
            all.add_addons(&item, &[".gma", ".bin"], &prefix, kind);
        }
    }
}

/// The last part of a path, as text.
fn file_name(path: &Path) -> Cow<'_, str> {
    path.file_name().unwrap_or_default().to_string_lossy()
}

/// The folder that a `garrysmod` folder is in.
fn outer(inner: &Path) -> Option<PathBuf> {
    // It may have been given as `.`.
    let inner = std::path::absolute(inner).ok()?;
    let name = inner.file_name()?;
    let is_inner = name.eq_ignore_ascii_case("garrysmod");
    is_inner.then(|| inner.parent().map(Path::to_path_buf))?
}

/// The library that an app's folder is in: the one above `steamapps/common/`.
fn enclosing_library(app: &Path) -> Option<PathBuf> {
    let app = std::path::absolute(app).ok()?;
    let common = app.parent()?;
    let steamapps = common.parent()?;
    let is_named = |folder: &Path, name| {
        let found = folder.file_name();
        found.is_some_and(|found| found.eq_ignore_ascii_case(name))
    };
    if !is_named(common, "common") || !is_named(steamapps, "steamapps") {
        return None;
    }
    steamapps.parent().map(Path::to_path_buf)
}

fn workshop_id(name: &OsStr) -> Option<u64> {
    name.to_str()?.parse().ok()
}

/// A source that has been found but not opened.
struct Candidate {
    path: PathBuf,
    /// What the source is called in reports.
    name: String,
    kind: SourceKind,
    form: Form,
}

#[derive(Clone, Copy)]
enum Form {
    Loose,
    Vpk,
    Addon,
}

struct Opened {
    source: Box<dyn Source>,
    /// What an addon calls itself.
    title: Option<String>,
}

impl Candidate {
    /// `None` for an addon that would have to be held in memory unpacked:
    /// a collection of those could use it all up.
    fn open(&self) -> Result<Option<Opened>, ContentError> {
        let name = self.name.clone();
        let untitled = |source| Opened {
            source,
            title: None,
        };
        Ok(match self.form {
            Form::Loose => Some(untitled(Box::new(DirSource::new(self.path.clone(), name)))),
            Form::Vpk => Some(untitled(Box::new(VpkSource::open(&self.path)?))),
            Form::Addon if is_plain_addon(&self.path)? => {
                let addon = GmaSource::open_as(&self.path, name)?;
                let title = addon.title().trim();
                let title = (!title.is_empty()).then(|| title.to_owned());
                Some(Opened {
                    source: Box::new(addon),
                    title,
                })
            }
            Form::Addon => None,
        })
    }

    fn describe(self, title: Option<String>) -> SourceInfo {
        let name = match self.kind {
            SourceKind::FolderAddon => file_name(&self.path).into_owned(),
            _ => self.name,
        };
        SourceInfo {
            kind: self.kind,
            name,
            title,
            location: self.path,
        }
    }
}

#[derive(Clone, Copy)]
enum Entry {
    File,
    Folder,
}

/// Collects candidates in order, and warnings about folders that are there but
/// cannot be read.
#[derive(Default)]
struct Candidates {
    found: Vec<Candidate>,
    warnings: Vec<String>,
}

impl Candidates {
    fn warn(&mut self, path: &Path, error: &io::Error) {
        let path = path.display();
        self.warnings
            .push(format!("{path} could not be read: {error}"));
    }

    /// Adds a folder if it exists. [`DirSource`] takes one that it cannot
    /// resolve for empty, so that is checked here.
    fn add_loose(&mut self, folder: &Path, name: String, kind: SourceKind) {
        let listing = fs::canonicalize(folder).and_then(fs::read_dir);
        match absent_as_none(listing) {
            Ok(Some(_)) => self.found.push(Candidate {
                path: folder.to_path_buf(),
                name,
                kind,
                form: Form::Loose,
            }),
            Ok(None) => {}
            Err(error) => self.warn(folder, &error),
        }
    }

    /// Adds every VPK directory file in a folder.
    fn add_vpks(&mut self, folder: &Path, kind: SourceKind) {
        self.add_files(folder, &["_dir.vpk"], "", kind, Form::Vpk);
    }

    /// Adds every file in a folder with one of these (lower-case) extensions.
    /// `prefix` goes before the file's name in that of the source.
    fn add_addons(&mut self, folder: &Path, extensions: &[&str], prefix: &str, kind: SourceKind) {
        self.add_files(folder, extensions, prefix, kind, Form::Addon);
    }

    fn add_files(
        &mut self,
        folder: &Path,
        endings: &[&str],
        prefix: &str,
        kind: SourceKind,
        form: Form,
    ) {
        let is_wanted = |name: &OsStr| {
            let name = name.to_ascii_lowercase();
            let name = name.as_encoded_bytes();
            endings.iter().any(|end| name.ends_with(end.as_bytes()))
        };
        for path in self.entries(folder, Entry::File, is_wanted) {
            self.found.push(Candidate {
                name: format!("{prefix}{}", file_name(&path)),
                path,
                kind: kind.clone(),
                form,
            });
        }
    }

    /// The files or folders directly inside `folder` with a wanted name, sorted
    /// by lower-cased name.
    fn entries(
        &mut self,
        folder: &Path,
        kind: Entry,
        is_wanted: impl Fn(&OsStr) -> bool,
    ) -> Vec<PathBuf> {
        let listing = match absent_as_none(fs::read_dir(folder)) {
            Ok(listing) => listing,
            Err(error) => {
                self.warn(folder, &error);
                None
            }
        };
        let mut names = Vec::new();
        for entry in listing.into_iter().flatten() {
            let name = match entry {
                Ok(entry) => entry.file_name(),
                Err(error) => {
                    self.warn(folder, &error);
                    break;
                }
            };
            if !is_wanted(&name) {
                continue;
            }
            let path = folder.join(&name);
            match absent_as_none(fs::metadata(&path)) {
                Ok(Some(found)) => {
                    let matches = match kind {
                        Entry::File => found.is_file(),
                        Entry::Folder => found.is_dir(),
                    };
                    if matches {
                        names.push(name);
                    }
                }
                // A link that leads nowhere.
                Ok(None) => {}
                Err(error) => self.warn(&path, &error),
            }
        }
        // Names that differ only in case still need a fixed order.
        names.sort_by_cached_key(|name| (name.to_ascii_lowercase(), name.clone()));
        names.iter().map(|name| folder.join(name)).collect()
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::content::{write_gma, write_gma_with, write_vpk, ContentPath};

    const FILE: &str = "x.txt";
    const VDF: &str = "steamapps/libraryfolders.vdf";

    /// A folder to build a fake Steam in.
    struct Tree(TempDir);

    impl Tree {
        fn new() -> Tree {
            Tree(tempfile::tempdir().unwrap())
        }

        fn path(&self, relative: &str) -> PathBuf {
            self.0.path().join(relative)
        }

        /// The path of a file about to be written, with its folder made.
        fn slot(&self, relative: &str) -> PathBuf {
            let file = self.path(relative);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            file
        }

        fn put(&self, relative: &str, contents: impl AsRef<[u8]>) {
            fs::write(self.slot(relative), contents).unwrap();
        }

        fn vpk(&self, folder: &str, base: &str, contents: &str) {
            let folder = self.path(folder);
            fs::create_dir_all(&folder).unwrap();
            write_vpk(&folder, base, 2, &[(FILE, contents.as_bytes())], None);
        }

        fn gma(&self, relative: &str, contents: &str) {
            write_gma(&self.slot(relative), "t", &[(FILE, contents.as_bytes())]);
        }

        /// Lists `libraries` in the file of the Steam in the folder `steam`.
        fn library_file(&self, steam: &str, libraries: &[&Path]) {
            let blocks: String = (0..)
                .zip(libraries)
                .map(|(i, l)| format!("\"{i}\" {{ \"path\" \"{}\" }}\n", escaped(l)))
                .collect();
            self.put(
                &format!("{steam}/{VDF}"),
                format!("\"libraryfolders\" {{ {blocks} }}"),
            );
        }

        fn manifest(&self, library: &str, id: u32, installdir: &str) {
            self.put(
                &format!("{library}/steamapps/appmanifest_{id}.acf"),
                manifest_text(installdir),
            );
        }

        /// Installs Garry's Mod in a library and returns its folder.
        fn gmod(&self, library: &str) -> PathBuf {
            self.manifest(library, 4000, "GarrysMod");
            let root = format!("{library}/steamapps/common/GarrysMod");
            self.vpk(&format!("{root}/garrysmod"), "garrysmod", "garrysmod vpk");
            self.path(&root)
        }

        fn detect(&self, steam: &str) -> Detection {
            detect_from(&[self.path(steam)])
        }
    }

    fn escaped(path: &Path) -> String {
        path.to_str().unwrap().replace('\\', "\\\\")
    }

    fn manifest_text(installdir: &str) -> String {
        let installdir = escaped(Path::new(installdir));
        format!("\"AppState\" {{ \"appid\" \"1\" \"installdir\" \"{installdir}\" }}")
    }

    fn read(search: &SearchPath) -> Option<String> {
        let found = search.read(&ContentPath::new(FILE).unwrap()).unwrap();
        found.map(|(bytes, _)| String::from_utf8(bytes).unwrap())
    }

    fn source_names(search: &SearchPath) -> Vec<&str> {
        search.sources().map(|s| s.name()).collect()
    }

    fn remove(path: &Path) {
        if path.is_dir() {
            fs::remove_dir_all(path).unwrap();
        } else {
            fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn kv_parses_library_folders() {
        let modern = r#""libraryfolders"
            {
                "contentstatsid" "-123"
                "0" { "path" "/steam" "label" "" "apps" { "4000" "1" } }
                "1" { "path" "/games" }
            }"#;
        let old = r#""LibraryFolders"
            {
                "TimeNextStatsReport" "1234"
                "ContentStatsID" "-123"
                "1" "D:\\Games"
                "2" "/games"
            }"#;
        let paths = |text| {
            let file = parse_kv(text).unwrap();
            listed_libraries(&file)
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        assert_eq!(paths(modern), ["/steam", "/games"]);
        assert_eq!(paths(old), [r"D:\Games", "/games"]);
        assert!(paths("other { 1 /games }").is_empty());
    }

    #[test]
    fn windows_paths_with_escaped_backslashes_are_understood() {
        let text = r#""libraryfolders" { "1" { "path" "D:\\SteamLibrary" } }"#;
        assert_eq!(
            listed_libraries(&parse_kv(text).unwrap()),
            [r"D:\SteamLibrary"]
        );
    }

    #[test]
    fn paths_with_a_drive_letter_get_backslashes() {
        for (path, expected) in [
            (
                "c:/program files (x86)/steam",
                r"c:\program files (x86)\steam",
            ),
            (r"D:\Games/Steam", r"D:\Games\Steam"),
            (r"D:\SteamLibrary", r"D:\SteamLibrary"),
            ("E:/", r"E:\"),
            // None of these has a drive letter and a slash after it.
            ("/home/me/.steam/steam", "/home/me/.steam/steam"),
            ("c:steam/x", "c:steam/x"),
            ("1:/steam", "1:/steam"),
            ("//server/steam", "//server/steam"),
            ("", ""),
        ] {
            assert_eq!(as_windows_writes(path), expected);
        }
    }

    #[test]
    fn the_registry_value_with_the_proper_spelling_goes_first() {
        let machine = || Some(r"C:\Program Files (x86)\Steam".to_owned());
        let user = || Some("c:/program files (x86)/steam".to_owned());
        let proper = PathBuf::from(r"C:\Program Files (x86)\Steam");
        let lower = PathBuf::from(r"c:\program files (x86)\steam");
        assert_eq!(
            roots_from_registry(machine(), user()),
            [proper, lower.clone()]
        );
        assert_eq!(roots_from_registry(None, user()), [lower]);
        assert!(roots_from_registry(None, None).is_empty());
    }

    /// Whether or not there is such a folder.
    #[cfg(windows)]
    #[test]
    fn two_spellings_of_a_windows_path_are_one_library() {
        let there = std::env::temp_dir();
        let missing = PathBuf::from(r"C:\Not There\Steam");
        for path in [there, missing] {
            let other = path.to_str().unwrap().to_lowercase().replace('\\', "/");
            assert_eq!(identity(&path), identity(Path::new(&other)));
            let found = libraries_of(&[path.clone(), other.into()], &mut Vec::new());
            assert_eq!(found, [path]);
        }
    }

    #[test]
    fn gmod_is_found_in_a_second_library() {
        let tree = Tree::new();
        tree.library_file("steam", &[&tree.path("steam"), &tree.path("games")]);
        let root = tree.gmod("games");

        let gmod = tree.detect("steam").gmod.unwrap();
        assert_eq!(gmod.root, root);
        assert_eq!(gmod.libraries, [tree.path("steam"), tree.path("games")]);
    }

    #[test]
    fn the_library_file_may_be_in_the_config_folder() {
        let tree = Tree::new();
        let text = format!(
            "libraryfolders {{ 1 \"{}\" }}",
            escaped(&tree.path("games"))
        );
        tree.put("steam/config/libraryfolders.vdf", text);
        let root = tree.gmod("games");
        assert_eq!(tree.detect("steam").gmod.unwrap().root, root);
    }

    #[test]
    fn nothing_found_lists_what_was_tried() {
        let tree = Tree::new();
        let detection = tree.detect("");
        assert!(detection.gmod.is_none());
        for wanted in ["libraryfolders.vdf", "appmanifest_4000.acf"] {
            assert!(
                detection.tried.iter().any(|t| t.contains(wanted)),
                "{wanted} in {:?}",
                detection.tried
            );
        }
        assert!(detect_from(&[]).gmod.is_none());
    }

    #[test]
    fn a_steam_folder_given_twice_is_looked_in_once() {
        let tree = Tree::new();
        fs::create_dir_all(tree.path("steam")).unwrap();
        for folder in ["steam", "not there"] {
            let once = detect_from(&[tree.path(folder)]);
            assert_eq!(once.tried.len(), 3, "{:?}", once.tried);
            let twice = detect_from(&[tree.path(folder), tree.path(folder)]);
            assert_eq!(twice.tried, once.tried);
        }
    }

    #[test]
    fn a_manifest_pointing_at_a_missing_folder_is_not_an_install() {
        let tree = Tree::new();
        tree.manifest("steam", 4000, "GarrysMod");
        let detection = tree.detect("steam");
        assert!(detection.gmod.is_none());
        // Joined one by one for the separators that Windows would use.
        let folder = tree.path("steam").join("steamapps").join("common");
        let folder = folder.join("GarrysMod").display().to_string();
        assert!(detection.tried.contains(&folder), "{:?}", detection.tried);

        // The folder alone, left behind by an uninstall, is not one either.
        fs::create_dir_all(folder).unwrap();
        assert!(tree.detect("steam").gmod.is_none());
    }

    #[test]
    fn an_install_folder_must_be_a_single_name() {
        let tree = Tree::new();
        tree.gmod("steam");
        let copy = tree.path("steam/steamapps/GarrysMod/garrysmod");
        fs::create_dir_all(&copy).unwrap();
        write_vpk(&copy, "garrysmod", 2, &[], None);
        // Each of these leads to a real install.
        let absolute = tree.path("steam/steamapps/common/GarrysMod");
        for bad in [
            "../GarrysMod",
            "../common/GarrysMod",
            "GarrysMod/.",
            "GarrysMod/",
            absolute.to_str().unwrap(),
        ] {
            tree.manifest("steam", 4000, bad);
            assert!(tree.detect("steam").gmod.is_none(), "{bad}");
        }
        for bad in ["", ".", "..", ".. ", "a/b", r"a\b", r"..\a", "C:", "a\0"] {
            assert!(!is_folder_name(bad), "{bad:?}");
        }
        assert!(is_folder_name("Half-Life 2"));
    }

    #[test]
    fn malformed_library_file_falls_back_to_the_root_library() {
        let tree = Tree::new();
        let root = tree.gmod("steam");
        for bad in ["\"libraryfolders\" {", "", "\u{0}\u{1}{}{}", "a b"] {
            tree.put(&format!("steam/{VDF}"), bad);
            let gmod = tree.detect("steam").gmod.unwrap();
            assert_eq!(gmod.root, root);
            assert_eq!(gmod.libraries, [tree.path("steam")]);
        }
    }

    #[test]
    fn libraries_are_listed_once_in_the_order_seen() {
        let tree = Tree::new();
        let [a, b] = ["a", "b"].map(|name| tree.path(name));
        tree.library_file("steam", &[&b, &tree.path("steam"), &a, &b]);
        tree.library_file("other", &[&a, &tree.path("other")]);
        tree.gmod("a");
        let steam_roots = ["steam", "other", "steam"].map(|name| tree.path(name));

        let gmod = detect_from(&steam_roots).gmod.unwrap();
        assert_eq!(
            gmod.libraries,
            [tree.path("steam"), b, a, tree.path("other")]
        );
    }

    #[test]
    fn relative_library_paths_are_ignored() {
        let tree = Tree::new();
        tree.gmod("steam");
        tree.library_file("steam", &[Path::new("games"), Path::new("")]);
        let gmod = tree.detect("steam").gmod.unwrap();
        assert_eq!(gmod.libraries, [tree.path("steam")]);
    }

    #[cfg(unix)]
    #[test]
    fn a_library_reached_through_a_symlink_is_the_same_library() {
        let tree = Tree::new();
        tree.gmod("steam");
        std::os::unix::fs::symlink(tree.path("steam"), tree.path("link")).unwrap();
        let gmod = detect_from(&[tree.path("link"), tree.path("steam")]).gmod;
        assert_eq!(gmod.unwrap().libraries, [tree.path("link")]);
    }

    #[test]
    fn the_old_spelling_of_steamapps_is_understood() {
        let tree = Tree::new();
        tree.gmod("games");
        tree.gma("games/steamapps/workshop/content/4000/5/a.gma", "workshop");
        fs::rename(tree.path("games/steamapps"), tree.path("games/SteamApps")).unwrap();
        tree.library_file("steam", &[&tree.path("games")]);
        fs::rename(tree.path("steam/steamapps"), tree.path("steam/SteamApps")).unwrap();

        let gmod = tree.detect("steam").gmod.unwrap();
        assert_eq!(gmod.root, tree.path("games/SteamApps/common/GarrysMod"));
        let (search, warnings) = gmod.search_path();
        assert_eq!(source_names(&search)[2..], ["workshop 5/a.gma"]);
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn picked_folder_is_validated() {
        let tree = Tree::new();
        let root = tree.gmod("steam");
        let gmod = GmodInstall::from_root(root.clone()).unwrap();
        assert_eq!(gmod.root, root);
        assert_eq!(gmod.libraries, [tree.path("steam")]);
        assert!(GmodInstall::from_root(root.parent().unwrap().to_path_buf()).is_none());
        assert!(GmodInstall::from_root(root.join("garrysmod")).is_none());
        assert!(GmodInstall::from_root(tree.path("missing")).is_none());

        // A copy outside any library is an install without libraries.
        fs::rename(&root, tree.path("copy")).unwrap();
        let gmod = GmodInstall::from_root(tree.path("copy")).unwrap();
        assert!(gmod.libraries.is_empty());
    }

    #[test]
    fn a_picked_folder_in_the_main_library_finds_the_others() {
        let tree = Tree::new();
        let root = tree.gmod("steam");
        tree.library_file("steam", &[&tree.path("games")]);
        let gmod = GmodInstall::from_root(root).unwrap();
        assert_eq!(gmod.libraries, [tree.path("steam"), tree.path("games")]);
    }

    #[test]
    fn other_games_need_their_game_folder() {
        let tree = Tree::new();
        tree.gmod("steam");
        tree.library_file("steam", &[&tree.path("games")]);
        // Installed; without its game folder; and without a manifest.
        tree.manifest("games", 240, "Counter-Strike Source");
        let css = "games/steamapps/common/Counter-Strike Source";
        fs::create_dir_all(tree.path(css).join("cstrike")).unwrap();
        tree.manifest("steam", 440, "Team Fortress 2");
        fs::create_dir_all(tree.path("steam/steamapps/common/Team Fortress 2")).unwrap();
        fs::create_dir_all(tree.path("steam/steamapps/common/Portal/portal")).unwrap();
        // Two that share a folder.
        tree.manifest("steam", 420, "Half-Life 2");
        tree.manifest("steam", 220, "Half-Life 2");
        let hl2 = "steam/steamapps/common/Half-Life 2";
        fs::create_dir_all(tree.path(hl2).join("hl2")).unwrap();
        fs::create_dir_all(tree.path(hl2).join("ep2")).unwrap();

        let games = tree.detect("steam").gmod.unwrap().other_games();
        let game = |app_id, name, root: &str, game_dir| OtherGame {
            app_id,
            name,
            root: tree.path(root),
            game_dir,
        };
        assert_eq!(
            games,
            [
                game(240, "Counter-Strike: Source", css, "cstrike"),
                game(220, "Half-Life 2", hl2, "hl2"),
                game(420, "Episode Two", hl2, "ep2"),
            ]
        );
    }

    #[test]
    fn search_path_order_is_as_documented() {
        let tree = Tree::new();
        tree.gmod("steam");
        tree.library_file("steam", &[&tree.path("games")]);
        let root = "steam/steamapps/common/GarrysMod";
        let workshop = "steamapps/workshop/content/4000";
        let common = "games/steamapps/common";
        tree.manifest("games", 240, "CSS");
        tree.manifest("games", 380, "HL2");

        enum Kind {
            Loose,
            Vpk,
            Gma,
        }
        use Kind::*;
        // Best first: what holds the file, and the name the source should have.
        let layers = [
            (Loose, format!("{root}/garrysmod"), "garrysmod"),
            (
                Loose,
                format!("{root}/garrysmod/download"),
                "garrysmod/download",
            ),
            (Vpk, format!("{root}/garrysmod/a"), "a_dir.vpk"),
            (Vpk, format!("{root}/garrysmod/B"), "B_dir.vpk"),
            (
                Loose,
                format!("{root}/garrysmod/addons/a"),
                "garrysmod/addons/a",
            ),
            (
                Loose,
                format!("{root}/garrysmod/addons/B"),
                "garrysmod/addons/B",
            ),
            (Gma, format!("{root}/garrysmod/addons/a.gma"), "addon a.gma"),
            (Gma, format!("{root}/garrysmod/addons/B.gma"), "addon B.gma"),
            (
                Gma,
                format!("{root}/garrysmod/cache/workshop/1.gma"),
                "addon 1.gma",
            ),
            // By number, whichever library it is in.
            (Gma, format!("games/{workshop}/9/z.gma"), "workshop 9/z.gma"),
            (
                Gma,
                format!("steam/{workshop}/10/c.bin"),
                "workshop 10/c.bin",
            ),
            (
                Gma,
                format!("steam/{workshop}/10/D.gma"),
                "workshop 10/D.gma",
            ),
            (Loose, format!("{root}/sourceengine"), "sourceengine"),
            (Vpk, format!("{root}/sourceengine/hl2"), "hl2_dir.vpk"),
            (Vpk, format!("{root}/platform/p"), "p_dir.vpk"),
            (Loose, format!("{common}/CSS/cstrike"), "cstrike"),
            (Vpk, format!("{common}/CSS/cstrike/css"), "css_dir.vpk"),
            (Loose, format!("{common}/HL2/episodic"), "episodic"),
            (Vpk, format!("{common}/HL2/episodic/ep1"), "ep1_dir.vpk"),
        ];
        let mut holders = Vec::new();
        for (kind, path, name) in &layers {
            holders.push(match kind {
                Loose => {
                    tree.put(&format!("{path}/{FILE}"), name);
                    tree.path(path).join(FILE)
                }
                Vpk => {
                    let (folder, base) = path.rsplit_once('/').unwrap();
                    tree.vpk(folder, base, name);
                    tree.path(&format!("{path}_dir.vpk"))
                }
                Gma => {
                    tree.gma(path, name);
                    tree.path(path)
                }
            });
        }
        // Things that belong to no source.
        tree.put(&format!("{root}/garrysmod/addons/readme.txt"), "x");
        tree.put(&format!("{root}/garrysmod/a_000.vpk"), "x");
        tree.put(&format!("{root}/platform/{FILE}"), "x");
        tree.gma(&format!("steam/{workshop}/other/a.gma"), "x");
        tree.put(&format!("steam/{workshop}/10/a.txt"), "x");
        let gmod = tree.detect("steam").gmod.unwrap();
        remove(&gmod.root.join("garrysmod/garrysmod_dir.vpk"));

        let (search, warnings) = gmod.search_path();
        let names = layers.each_ref().map(|(_, _, name)| *name);
        assert_eq!(source_names(&search), names);
        assert!(warnings.is_empty(), "{warnings:?}");
        for (name, holder) in names.iter().zip(&holders) {
            let (search, _) = gmod.search_path();
            assert_eq!(read(&search).as_deref(), Some(*name));
            remove(holder);
        }
        assert_eq!(read(&gmod.search_path().0), None);
    }

    #[test]
    fn an_unreadable_archive_is_skipped_with_a_warning() {
        let tree = Tree::new();
        let root = tree.gmod("steam");
        let garrysmod = "steam/steamapps/common/GarrysMod/garrysmod";
        tree.put(&format!("{garrysmod}/bad_dir.vpk"), "not a vpk");
        tree.put(&format!("{garrysmod}/addons/bad.gma"), "GMAD");
        tree.gma(&format!("{garrysmod}/addons/good.gma"), "good");

        let (search, warnings) = GmodInstall::from_root(root).unwrap().search_path();
        assert_eq!(
            source_names(&search),
            ["garrysmod", "garrysmod_dir.vpk", "addon good.gma"]
        );
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains("bad_dir.vpk"), "{warnings:?}");
        assert!(warnings[1].contains("bad.gma"), "{warnings:?}");
        assert!(warnings[1].contains("cut short"), "{warnings:?}");
    }

    #[test]
    fn legacy_compressed_addons_are_counted_not_opened() {
        let tree = Tree::new();
        let root = tree.gmod("steam");
        let packed = |path: &str| {
            let files: &[(&str, &[u8])] = &[(FILE, b"packed")];
            write_gma_with(&tree.slot(path), "t", files, 3, true);
        };
        packed("steam/steamapps/workshop/content/4000/5/a_legacy.bin");
        packed("steam/steamapps/common/GarrysMod/garrysmod/addons/b.gma");
        // A .bin that is not compressed is used.
        tree.gma("steam/steamapps/workshop/content/4000/6/plain.bin", "plain");

        let gmod = GmodInstall::from_root(root).unwrap();
        let (search, warnings) = gmod.search_path();
        assert_eq!(
            warnings,
            ["2 addons in the old compressed format were skipped"]
        );
        assert_eq!(source_names(&search)[2..], ["workshop 6/plain.bin"]);

        remove(&gmod.root.join("garrysmod/addons/b.gma"));
        let (_, warnings) = gmod.search_path();
        assert_eq!(
            warnings,
            ["1 addon in the old compressed format was skipped"]
        );
    }

    /// Uses links that lead only to themselves, which not even root can read.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_resolved_is_warned_about_once() {
        let tree = Tree::new();
        let root = tree.gmod("steam");
        for folder in ["garrysmod/download", "sourceengine"] {
            let folder = root.join(folder);
            std::os::unix::fs::symlink(&folder, &folder).unwrap();
        }
        let (search, warnings) = GmodInstall::from_root(root).unwrap().search_path();
        assert_eq!(source_names(&search), ["garrysmod", "garrysmod_dir.vpk"]);
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains("garrysmod/download"), "{warnings:?}");
        assert!(warnings[1].contains("sourceengine"), "{warnings:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_without_permission_is_warned_about() {
        use std::os::unix::fs::PermissionsExt;

        let tree = Tree::new();
        let root = tree.gmod("steam");
        let addon = root.join("garrysmod/addons/secret");
        fs::create_dir_all(&addon).unwrap();
        let set_mode = |mode| fs::set_permissions(&addon, fs::Permissions::from_mode(mode));
        set_mode(0o000).unwrap();
        if fs::read_dir(&addon).is_ok() {
            println!("skipped: this user can read any folder");
            return;
        }
        let (search, warnings) = GmodInstall::from_root(root).unwrap().search_path();
        set_mode(0o755).unwrap();
        assert_eq!(source_names(&search), ["garrysmod", "garrysmod_dir.vpk"]);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("secret"), "{warnings:?}");
    }

    #[test]
    fn detection_lists_the_libraries_that_are_there() {
        let tree = Tree::new();
        let [a, gone] = ["a", "gone"].map(|name| tree.path(name));
        tree.library_file("steam", &[&a, &gone]);
        fs::create_dir_all(&a).unwrap();

        // Steam without Garry's Mod.
        let detection = tree.detect("steam");
        assert!(detection.gmod.is_none());
        assert_eq!(detection.libraries, [tree.path("steam"), a.clone()]);

        tree.gmod("a");
        let detection = tree.detect("steam");
        assert!(detection.gmod.is_some());
        assert_eq!(detection.libraries, [tree.path("steam"), a]);

        // No Steam at all.
        assert!(tree.detect("nowhere").libraries.is_empty());
    }

    #[test]
    fn added_libraries_go_below_and_only_once() {
        let tree = Tree::new();
        let root = tree.gmod("own");
        let other = tree.path("other");
        fs::create_dir_all(&other).unwrap();
        let mut gmod = GmodInstall::from_root(root).unwrap();
        gmod.add_libraries(&[other.clone(), tree.path("own"), other.clone()]);
        assert_eq!(gmod.libraries, [tree.path("own"), other]);
    }

    /// Notes what it is told, and cancels once that is `cancel_after` steps.
    #[derive(Default)]
    struct Recorder {
        steps: Vec<(String, usize, usize)>,
        cancel_after: Option<usize>,
    }

    impl LoadControl for Recorder {
        fn step(&mut self, step: LoadStep<'_>) {
            let LoadStep::OpeningSource { name, index, total } = step else {
                panic!("unexpected: {step:?}");
            };
            self.steps.push((name.to_owned(), index, total));
        }

        fn cancelled(&self) -> bool {
            self.cancel_after.is_some_and(|n| self.steps.len() >= n)
        }
    }

    /// An install with a source of every kind.
    fn install_with_everything(tree: &Tree) -> GmodInstall {
        let root = tree.gmod("steam");
        let garrysmod = "steam/steamapps/common/GarrysMod/garrysmod";
        tree.put(&format!("{garrysmod}/download/{FILE}"), "x");
        tree.put(&format!("{garrysmod}/addons/My Maps/{FILE}"), "x");
        write_gma(&root.join("garrysmod/addons/local.gma"), "Local", &[]);
        let item = tree.slot("steam/steamapps/workshop/content/4000/77/m.gma");
        write_gma(&item, "Big City", &[]);
        let item = tree.slot("steam/steamapps/workshop/content/4000/78/n.gma");
        write_gma(&item, " ", &[]);
        fs::create_dir_all(root.join("sourceengine")).unwrap();
        tree.manifest("steam", 240, "CSS");
        tree.vpk("steam/steamapps/common/CSS/cstrike", "css", "x");
        tree.detect("steam").gmod.unwrap()
    }

    #[test]
    fn sources_are_described_in_step_with_the_search_path() {
        let tree = Tree::new();
        let gmod = install_with_everything(&tree);
        let content = gmod.content(&mut NoLoadControl).unwrap();
        assert!(content.warnings.is_empty(), "{:?}", content.warnings);

        let garrysmod = gmod.root.join("garrysmod");
        let workshop = tree.path("steam/steamapps/workshop/content/4000");
        let cstrike = tree.path("steam/steamapps/common/CSS/cstrike");
        let css = SourceKind::OtherGame {
            app_id: 240,
            name: "Counter-Strike: Source",
        };
        let info = |kind: &SourceKind, name: &str, title: Option<&str>, location| SourceInfo {
            kind: kind.clone(),
            name: name.to_owned(),
            title: title.map(str::to_owned),
            location,
        };
        let expected = [
            info(&SourceKind::Game, "garrysmod", None, garrysmod.clone()),
            info(
                &SourceKind::Download,
                "garrysmod/download",
                None,
                garrysmod.join("download"),
            ),
            info(
                &SourceKind::GameArchive,
                "garrysmod_dir.vpk",
                None,
                garrysmod.join("garrysmod_dir.vpk"),
            ),
            info(
                &SourceKind::FolderAddon,
                "My Maps",
                None,
                garrysmod.join("addons").join("My Maps"),
            ),
            info(
                &SourceKind::AddonFile,
                "addon local.gma",
                Some("Local"),
                garrysmod.join("addons").join("local.gma"),
            ),
            info(
                &SourceKind::Workshop { id: 77 },
                "workshop 77/m.gma",
                Some("Big City"),
                workshop.join("77").join("m.gma"),
            ),
            // A blank title is none.
            info(
                &SourceKind::Workshop { id: 78 },
                "workshop 78/n.gma",
                None,
                workshop.join("78").join("n.gma"),
            ),
            info(
                &SourceKind::Engine,
                "sourceengine",
                None,
                gmod.root.join("sourceengine"),
            ),
            info(&css, "cstrike", None, cstrike.clone()),
            info(&css, "css_dir.vpk", None, cstrike.join("css_dir.vpk")),
        ];
        assert_eq!(content.sources, expected);
        // Only a folder addon goes by another name in reports.
        let mut names = expected.each_ref().map(|info| info.name.as_str());
        names[3] = "garrysmod/addons/My Maps";
        assert_eq!(source_names(&content.path), names);

        let (search, warnings) = gmod.search_path();
        assert_eq!(source_names(&search), names);
        assert!(warnings.is_empty());
    }

    #[test]
    fn a_source_that_is_skipped_does_not_shift_the_descriptions() {
        let tree = Tree::new();
        let root = tree.gmod("steam");
        tree.put("steam/steamapps/common/GarrysMod/garrysmod/a_dir.vpk", "?");
        let gmod = GmodInstall::from_root(root).unwrap();
        let mut seen = Recorder::default();
        let content = gmod.content(&mut seen).unwrap();
        let names: Vec<_> = content.sources.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["garrysmod", "garrysmod_dir.vpk"]);
        assert_eq!(names, source_names(&content.path));
        assert_eq!(content.warnings.len(), 1);
        assert_eq!(seen.steps[1], ("a_dir.vpk".to_owned(), 1, 3));
    }

    #[test]
    fn indexing_content_reports_each_source_and_can_be_cancelled_at_any() {
        let tree = Tree::new();
        let gmod = install_with_everything(&tree);
        let mut seen = Recorder::default();
        let content = gmod.content(&mut seen).unwrap();
        let total = content.sources.len();
        let expected: Vec<_> = source_names(&content.path)
            .into_iter()
            .enumerate()
            .map(|(index, name)| (name.to_owned(), index, total))
            .collect();
        assert_eq!(seen.steps, expected);

        for steps in 0..=total {
            let mut control = Recorder {
                cancel_after: Some(steps),
                ..Recorder::default()
            };
            assert_eq!(gmod.content(&mut control).err(), Some(Cancelled));
            assert_eq!(control.steps, expected[..steps]);
        }
    }

    #[test]
    fn a_picked_folder_gets_the_libraries_that_were_detected() {
        let tree = Tree::new();
        let root = tree.gmod("own");
        tree.gmod("steam");
        tree.library_file("steam", &[&tree.path("own"), &tree.path("games")]);
        fs::create_dir_all(tree.path("games")).unwrap();
        let detected = tree.detect("steam");
        assert_eq!(detected.libraries.len(), 3);

        let gmod = GmodInstall::with_libraries(root.clone(), &detected).unwrap();
        assert_eq!(gmod.root, root);
        let libraries = ["own", "steam", "games"].map(|name| tree.path(name));
        assert_eq!(gmod.libraries, libraries);

        // The folder inside it that has the same name.
        let inner = GmodInstall::with_libraries(root.join("garrysmod"), &detected).unwrap();
        assert_eq!(inner, gmod);

        for wrong in [
            root.parent().unwrap().to_path_buf(),
            root.join("garrysmod").join("maps"),
            tree.path("games"),
            tree.path("missing"),
            PathBuf::new(),
        ] {
            let found = GmodInstall::with_libraries(wrong.clone(), &detected);
            assert!(found.is_none(), "{wrong:?}");
        }
    }

    #[test]
    fn detecting_on_this_machine_does_not_panic() {
        detect();
    }
}
