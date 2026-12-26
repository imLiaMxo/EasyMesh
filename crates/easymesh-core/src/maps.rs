//! The maps of an install: finding them, reading them, and where the nav mesh of
//! each is or goes.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::bsp::Bsp;
use crate::content::{map_search_path, ContentError, ContentPath, SearchPath, Source};
use crate::steam::{Content, GmodInstall, SourceInfo, SourceKind};

/// Largest map that is read. Offsets in a map are signed 32-bit numbers, so the
/// engine has no use for a larger one either.
pub const MAX_MAP_FILE: u64 = 2 * 1024 * 1024 * 1024;

/// What a map belongs to, for showing maps in groups.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MapGroup {
    /// Garry's Mod itself, with what it downloaded from servers.
    Game,
    /// An addon that is not from the workshop: the name of its folder, or the title
    /// (without one, the name) of its file.
    Addon(String),
    Workshop {
        id: u64,
        title: String,
    },
    /// Another installed game.
    OtherGame(&'static str),
    /// A file that the user picked.
    File,
}

/// Where a map is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MapOrigin {
    File(PathBuf),
    /// In a source of a [`Content`], which has to be the one that the map was listed
    /// from: `index` is the source's position there.
    Source {
        index: usize,
        path: ContentPath,
    },
}

/// Whether a map has a nav mesh already.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NavStatus {
    None,
    /// In `garrysmod/maps`, where the game looks first.
    Loose(PathBuf),
    /// Next to a map that is a file of its own.
    BesideMap(PathBuf),
    /// In the source that the map is in, such as its addon.
    InSource,
    /// Packed into the map. That takes reading the map to know, so nothing in this
    /// module says it.
    InMap,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapEntry {
    /// The name of the file without `.bsp`.
    pub name: String,
    pub group: MapGroup,
    pub origin: MapOrigin,
    /// In bytes, if that is known.
    pub size: Option<u64>,
    pub nav: NavStatus,
}

/// Why a map could not be read.
#[derive(Debug, thiserror::Error)]
pub enum MapReadError {
    #[error("{} could not be read: {error}", path.display())]
    Io { path: PathBuf, error: io::Error },
    #[error("{} is not a file", .0.display())]
    NotAFile(PathBuf),
    #[error("{name} is larger than 2 GB, which is more than a map can be")]
    TooLarge { name: String },
    #[error("{name} is no longer where it was found")]
    Missing { name: String },
    #[error("{0}")]
    Content(ContentError),
}

/// Every map in the content of an install, and warnings about the places that
/// could not be searched for them.
///
/// Garry's Mod comes first, then addons by name, workshop items by title and id,
/// and other games by name; within each, maps are in order of name. A map that is
/// in more than one place is listed for each.
pub fn list_maps(install: &GmodInstall, content: &Content) -> (Vec<MapEntry>, Vec<String>) {
    let mut maps = Vec::new();
    let mut warnings = Vec::new();
    for (index, (source, info)) in content.path.sources().zip(&content.sources).enumerate() {
        let paths = match source.list("maps/", "bsp") {
            Ok(paths) => paths,
            Err(error) => {
                let place = info.location.display();
                warnings.push(format!("{place} could not be searched for maps: {error}"));
                continue;
            }
        };
        let group = group_of(info);
        maps.extend(paths.into_iter().map(|path| {
            let name = map_name(Path::new(path.as_str()));
            MapEntry {
                nav: nav_in_source(install, source, &name, &path),
                name,
                group: group.clone(),
                size: source.size(&path),
                origin: MapOrigin::Source { index, path },
            }
        }));
    }
    // Stable, so that maps of one name in one group stay in order of priority.
    maps.sort_by_cached_key(|map| (GroupOrder::of(&map.group), map.name.clone()));
    (maps, warnings)
}

fn group_of(info: &SourceInfo) -> MapGroup {
    let title = info.title.clone();
    match info.kind {
        SourceKind::Game | SourceKind::Download | SourceKind::GameArchive | SourceKind::Engine => {
            MapGroup::Game
        }
        SourceKind::FolderAddon => MapGroup::Addon(info.name.clone()),
        SourceKind::AddonFile => MapGroup::Addon(title.unwrap_or_else(|| {
            let name = info.location.file_name().unwrap_or_default();
            name.to_string_lossy().into_owned()
        })),
        SourceKind::Workshop { id } => MapGroup::Workshop {
            id,
            title: title.unwrap_or_else(|| format!("Workshop item {id}")),
        },
        SourceKind::OtherGame { name, .. } => MapGroup::OtherGame(name),
    }
}

/// Sorts groups: by kind, then name ignoring case, then what tells apart those
/// that are alike in that.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct GroupOrder {
    kind: u8,
    name: String,
    id: u64,
    exact_name: String,
}

impl GroupOrder {
    fn of(group: &MapGroup) -> GroupOrder {
        let (kind, name, id) = match group {
            MapGroup::Game => (0, "", 0),
            MapGroup::Addon(name) => (1, name.as_str(), 0),
            MapGroup::Workshop { id, title } => (2, title.as_str(), *id),
            MapGroup::OtherGame(name) => (3, *name, 0),
            MapGroup::File => (4, "", 0),
        };
        GroupOrder {
            kind,
            name: name.to_lowercase(),
            id,
            exact_name: name.to_owned(),
        }
    }
}

/// A map in a file that the user picked, which need not exist.
pub fn entry_for_file(path: &Path, install: Option<&GmodInstall>) -> MapEntry {
    let name = map_name(path);
    let beside = path.with_extension("nav");
    let nav = match install.and_then(|install| loose_nav(install, &name)) {
        Some(loose) => NavStatus::Loose(loose),
        None if beside.is_file() => NavStatus::BesideMap(beside),
        None => NavStatus::None,
    };
    let metadata = fs::metadata(path).ok().filter(|m| m.is_file());
    MapEntry {
        name,
        group: MapGroup::File,
        origin: MapOrigin::File(path.to_path_buf()),
        size: metadata.map(|m| m.len()),
        nav,
    }
}

/// The name of a map's file without its extension.
fn map_name(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default();
    stem.to_string_lossy().into_owned()
}

fn nav_in_source(
    install: &GmodInstall,
    source: &dyn Source,
    name: &str,
    map: &ContentPath,
) -> NavStatus {
    match loose_nav(install, name) {
        Some(loose) => NavStatus::Loose(loose),
        None if source.contains(&map.with_extension("nav")) => NavStatus::InSource,
        None => NavStatus::None,
    }
}

/// The nav mesh in the game's own `maps` folder, if there is one. The disk is
/// asked every time, since this changes when a mesh is saved.
fn loose_nav(install: &GmodInstall, name: &str) -> Option<PathBuf> {
    let path = game_nav_path(install, name);
    path.is_file().then_some(path)
}

fn game_nav_path(install: &GmodInstall, name: &str) -> PathBuf {
    let maps = install.root.join("garrysmod").join("maps");
    // The name can have dots of its own.
    maps.join(format!("{name}.nav"))
}

/// Where the nav mesh of a map should be saved: where the game looks for it, or
/// beside the map if there is no install. For a map inside a source that leaves
/// only its name, without a folder.
pub fn default_nav_path(install: Option<&GmodInstall>, entry: &MapEntry) -> PathBuf {
    match (install, &entry.origin) {
        (Some(install), _) => game_nav_path(install, &entry.name),
        (None, MapOrigin::File(map)) => map.with_extension("nav"),
        (None, MapOrigin::Source { .. }) => PathBuf::from(format!("{}.nav", entry.name)),
    }
}

/// The bytes of a map. `content` is what it was listed from; a map that is a file
/// needs none.
pub fn read_map(entry: &MapEntry, content: Option<&Content>) -> Result<Vec<u8>, MapReadError> {
    let name = || entry.name.clone();
    match &entry.origin {
        MapOrigin::File(path) => read_map_file(path, name),
        MapOrigin::Source { index, path } => {
            let source = content.and_then(|content| content.path.sources().nth(*index));
            let bytes = match source.map(|source| source.read_limited(path, MAX_MAP_FILE)) {
                Some(Ok(bytes)) => bytes,
                Some(Err(ContentError::TooLarge { .. })) => {
                    return Err(MapReadError::TooLarge { name: name() });
                }
                Some(Err(error)) => return Err(MapReadError::Content(error)),
                None => None,
            };
            bytes.ok_or_else(|| MapReadError::Missing { name: name() })
        }
    }
}

fn read_map_file(path: &Path, name: impl Fn() -> String) -> Result<Vec<u8>, MapReadError> {
    let failed = |error| MapReadError::Io {
        path: path.to_path_buf(),
        error,
    };
    // Opening something else, such as a pipe, could wait forever.
    let metadata = fs::metadata(path).map_err(failed)?;
    if !metadata.is_file() {
        return Err(MapReadError::NotAFile(path.to_path_buf()));
    }
    let size = metadata.len();
    if size > MAX_MAP_FILE {
        return Err(MapReadError::TooLarge { name: name() });
    }
    let file = File::open(path).map_err(failed)?;
    let mut bytes = Vec::with_capacity(size as usize);
    // The file may have grown since its size was taken.
    file.take(MAX_MAP_FILE + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    if bytes.len() as u64 > MAX_MAP_FILE {
        return Err(MapReadError::TooLarge { name: name() });
    }
    Ok(bytes)
}

/// What a map can use, best first: the files packed into it, the source that it is
/// in itself, and then the rest of `content`, which is what it was listed from. An
/// addon's map so gets the addon's models, even if another source has some of the
/// same name. The second value is a warning as from [`map_search_path`].
pub fn content_for_map(
    bsp: &Bsp,
    entry: &MapEntry,
    content: Option<&Content>,
) -> (SearchPath, Option<String>) {
    let own = match entry.origin {
        MapOrigin::Source { index, .. } => Some(index),
        MapOrigin::File(_) => None,
    };
    let mut rest = SearchPath::default();
    for (index, source) in content.iter().flat_map(|c| c.path.shared()).enumerate() {
        if own == Some(index) {
            rest.insert(0, source.clone());
        } else {
            rest.push(source.clone());
        }
    }
    map_search_path(bsp, &rest)
}
