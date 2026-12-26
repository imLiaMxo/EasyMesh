//! What the window can call. Its side is `ui/src/lib/backend.tauri.ts`.
//!
//! All are `async`, so none runs on the thread that the window is on. Failures
//! arrive as `{ kind, message }`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use easymesh_app::{
    is_game_folder, run_job, JobError, LoadControl, LoadStep, MapRow, NoLoadControl, Options,
    SaveTo, Session, SessionView, Settings,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, FileDialogBuilder, FilePath};
use tauri_plugin_opener::OpenerExt;

use crate::state::{lock, stamp_now, Busy, Finished, JobView, Loaded, Shell, Work};
use crate::window::use_theme;

type Answer<T> = Result<T, JobError>;

#[derive(Clone, Serialize)]
struct SessionProgress<'a> {
    name: &'a str,
    index: usize,
    total: usize,
}

fn failed(what: &str, why: impl std::fmt::Display) -> JobError {
    JobError::Failed(format!("{what}: {why}"))
}

fn config_dir(app: &AppHandle) -> Answer<PathBuf> {
    app.path()
        .app_config_dir()
        .map_err(|e| failed("The folder for settings was not found", e))
}

/// Tells the window what is being read, and stops when that is asked for.
struct Watch<'a> {
    app: &'a AppHandle,
    cancel: &'a AtomicBool,
}

impl LoadControl for Watch<'_> {
    fn step(&mut self, step: LoadStep<'_>) {
        if let LoadStep::OpeningSource { name, index, total } = step {
            // Only fails if the window is gone.
            let _ = self
                .app
                .emit("session_progress", SessionProgress { name, index, total });
        }
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// Does work that waits for the disk, on a thread for that.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Answer<T> + Send + 'static,
) -> Answer<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .unwrap_or_else(|e| Err(failed("The maps could not be read", e)))
}

/// Does work that ends in a new session, and keeps why it failed.
fn read_folders<T>(
    app: &AppHandle,
    busy: Busy,
    work: impl FnOnce(&AtomicBool) -> Answer<T>,
) -> Answer<T> {
    let result = busy.run(work);
    *lock(&app.state::<Shell>().load_error) = result.as_ref().err().cloned();
    result
}

/// Reads the game's folders. The previous session stays if this fails.
fn open_session(app: &AppHandle, settings: &Settings, cancel: &AtomicBool) -> Answer<SessionView> {
    let session = Session::open(settings, &mut Watch { app, cancel })?;
    let view = session.view();
    app.state::<Shell>().replace_session(session);
    Ok(view)
}

/// What a page needs at its start. The first reads the settings and the game's
/// folders. One that was loaded again, although the window keeps the keys for that
/// from it, finds the work that runs: a job as it stands, or the reading of the
/// folders, whose end it waits for.
#[tauri::command]
pub async fn load(app: AppHandle) -> Answer<Loaded> {
    let shell = app.state::<Shell>();
    let had_job = lock(&shell.job).is_some();
    // Taken before anything else, so that it can be cancelled from the start.
    let busy = if had_job {
        None
    } else {
        shell.slot.start(Work::Load).ok()
    };
    let app = app.clone();
    blocking(move || {
        let shell = app.state::<Shell>();
        if let Some(busy) = busy {
            // The answer has the error in it, beside the settings.
            let _ = read_folders(&app, busy, |cancel| {
                let (settings, notes) = match config_dir(&app) {
                    Ok(dir) => easymesh_app::load_settings(&dir),
                    Err(error) => (Settings::default(), vec![error.to_string()]),
                };
                use_theme(&app, settings.theme);
                *lock(&shell.settings) = settings.clone();
                *lock(&shell.notes) = notes;
                open_session(&app, &settings, cancel)
            });
        }
        while shell.slot.is_loading() {
            thread::sleep(Duration::from_millis(20));
        }
        Ok(shell.as_it_stands())
    })
    .await
}

/// Without a path, the game is looked for again.
#[tauri::command]
pub async fn set_game_folder(app: AppHandle, path: Option<PathBuf>) -> Answer<SessionView> {
    let busy = app.state::<Shell>().slot.start(Work::Load)?;
    blocking(move || {
        let shell = app.state::<Shell>();
        read_folders(&app, busy, |cancel| {
            if let Some(folder) = path.as_ref().filter(|folder| !is_game_folder(folder)) {
                return Err(JobError::Failed(format!(
                    "{} is not a Garry's Mod folder.",
                    folder.display()
                )));
            }
            let mut settings = lock(&shell.settings).clone();
            settings.game_folder = path.clone();
            let view = open_session(&app, &settings, cancel)?;
            // The other settings may have changed meanwhile.
            let mut settings = lock(&shell.settings);
            settings.game_folder = path;
            // The folder is in use either way. The window saves it too, and says if it cannot.
            if let Ok(dir) = config_dir(&app) {
                let _ = easymesh_app::save_settings(&dir, &settings);
            }
            Ok(view)
        })
    })
    .await
}

#[tauri::command]
pub async fn refresh(app: AppHandle) -> Answer<SessionView> {
    let busy = app.state::<Shell>().slot.start(Work::Load)?;
    blocking(move || {
        let settings = lock(&app.state::<Shell>().settings).clone();
        read_folders(&app, busy, |cancel| open_session(&app, &settings, cancel))
    })
    .await
}

fn dialog(window: &WebviewWindow, title: &str) -> FileDialogBuilder<tauri::Wry> {
    window.dialog().file().set_title(title).set_parent(window)
}

fn chosen(path: Option<FilePath>) -> Answer<Option<PathBuf>> {
    path.map(FilePath::into_path)
        .transpose()
        .map_err(|e| failed("This cannot be used", e))
}

#[tauri::command]
pub async fn pick_game_folder(window: WebviewWindow) -> Answer<Option<PathBuf>> {
    chosen(dialog(&window, "Choose the GarrysMod folder").blocking_pick_folder())
}

#[tauri::command]
pub async fn pick_map_file(window: WebviewWindow) -> Answer<Option<PathBuf>> {
    let dialog = dialog(&window, "Choose a map").add_filter("Source engine maps", &["bsp"]);
    chosen(dialog.blocking_pick_file())
}

#[tauri::command]
pub async fn pick_folder(window: WebviewWindow) -> Answer<Option<PathBuf>> {
    chosen(dialog(&window, "Choose where to save nav meshes").blocking_pick_folder())
}

/// The dialog lets any path be typed.
fn check_map_file(path: &Path) -> Answer<()> {
    let is_map = path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("bsp"));
    let why = if !path.is_file() {
        "is not there, or is not a file"
    } else if !is_map {
        "is not a map. The names of map files end in .bsp"
    } else {
        return Ok(());
    };
    Err(JobError::Failed(format!("{} {why}.", path.display())))
}

#[tauri::command]
pub async fn add_map_file(shell: State<'_, Shell>, path: PathBuf) -> Answer<MapRow> {
    check_map_file(&path)?;
    let mut session = lock(&shell.session);
    // A map can also be opened after the reading of the game's folders was
    // cancelled. It then has no content but its own, as when there is no game.
    let session = match &mut *session {
        Some(session) => session,
        none => none.insert(Session::open_with(
            Some(&[]),
            &Settings::default(),
            &mut NoLoadControl,
        )?),
    };
    Ok(session.add_file(&path))
}

#[tauri::command]
pub async fn save_settings(app: AppHandle, settings: Settings) -> Answer<()> {
    let dir = config_dir(&app)?;
    let shell = app.state::<Shell>();
    // Held while writing, so that two saves are not mixed.
    let mut kept = lock(&shell.settings);
    use_theme(&app, settings.theme);
    *kept = settings;
    easymesh_app::save_settings(&dir, &kept).map_err(|e| JobError::Failed(e.to_string()))
}

#[tauri::command]
pub async fn save_path(
    shell: State<'_, Shell>,
    map: u32,
    save_to: SaveTo,
) -> Answer<Option<PathBuf>> {
    let session = lock(&shell.session);
    Ok(session.as_ref().and_then(|s| s.save_path(map, &save_to)))
}

/// Starts the job. How it goes is told in `progress` events, and how it ended in
/// one `finished` event.
#[tauri::command]
pub async fn generate(app: AppHandle, map: u32, options: Options, save_to: SaveTo) -> Answer<()> {
    let shell = app.state::<Shell>();
    // Before the session is taken, as a load replaces that.
    let busy = shell.slot.start(Work::Job)?;
    let session = lock(&shell.session)
        .clone()
        .ok_or_else(|| JobError::Failed("The maps have not been read yet.".to_owned()))?;
    *lock(&shell.job) = Some(JobView {
        map,
        progress: None,
        finished: None,
    });
    let window = app.clone();
    let job = move || {
        let shell = window.state::<Shell>();
        let result = busy.run(|cancel| {
            run_job(
                &session,
                map,
                &options,
                &save_to,
                &stamp_now(),
                cancel,
                &mut |progress| {
                    shell.update_job(|job| job.progress = Some(progress));
                    let _ = window.emit("progress", progress);
                },
            )
        });
        if let Ok(summary) = &result {
            *lock(&shell.saved_to) = Some(summary.saved_to.clone());
        }
        let finished =
            result.map_or_else(Finished::Error, |summary| Finished::Ok(Box::new(summary)));
        // Before the slot is free, or this could be taken for the end of the next job.
        shell.update_job(|job| job.finished = Some(finished.clone()));
        drop(busy);
        let _ = window.emit("finished", finished);
    };
    thread::Builder::new()
        .name("job".to_owned())
        .spawn(job)
        .map(drop)
        .map_err(|e| {
            *lock(&shell.job) = None;
            failed("The job could not be started", e)
        })
}

/// Stops the job or the reading of the game's folders, whichever runs.
#[tauri::command]
pub async fn cancel(shell: State<'_, Shell>) -> Answer<()> {
    shell.slot.cancel();
    Ok(())
}

/// The page may only have the folder of the last mesh opened, whatever it asks for.
fn check_saved(shell: &Shell, path: &Path) -> Answer<()> {
    match &*lock(&shell.saved_to) {
        Some(saved) if Path::new(saved) == path => Ok(()),
        _ => Err(JobError::Failed(
            "Only the folder of the last mesh that was saved can be opened.".to_owned(),
        )),
    }
}

/// Shows the last mesh in the file manager, or at least the folder that it is in.
#[tauri::command]
pub async fn open_folder(app: AppHandle, path: PathBuf) -> Answer<()> {
    check_saved(&app.state::<Shell>(), &path)?;
    if app.opener().reveal_item_in_dir(&path).is_ok() {
        return Ok(());
    }
    let folder = path.parent().unwrap_or(Path::new(""));
    if !folder.is_dir() {
        return Err(JobError::Failed(format!(
            "The folder {} is not there any more.",
            folder.display()
        )));
    }
    app.opener()
        .open_path(folder.to_string_lossy(), None::<&str>)
        .map_err(|e| failed("The folder could not be opened", e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_failed_job_has_the_shape_that_the_window_reads() {
        assert_eq!(
            serde_json::to_value(Finished::Error(JobError::Cancelled)).unwrap(),
            json!({ "error": { "kind": "cancelled", "message": "Cancelled. Nothing was saved." } })
        );
    }

    #[test]
    fn only_the_folder_of_the_last_mesh_is_opened() {
        let shell = Shell::default();
        let refused = Err(JobError::Failed(
            "Only the folder of the last mesh that was saved can be opened.".to_owned(),
        ));
        let path = std::env::temp_dir().join("a.nav");
        assert_eq!(check_saved(&shell, &path), refused);
        *lock(&shell.saved_to) = Some(path.display().to_string());
        assert_eq!(check_saved(&shell, &path), Ok(()));
        for other in [
            std::env::temp_dir(),
            path.with_file_name("b.nav"),
            path.join("a.nav"),
            PathBuf::from("a.nav"),
            PathBuf::new(),
        ] {
            assert_eq!(check_saved(&shell, &other), refused, "{other:?}");
        }
    }

    #[test]
    fn only_map_files_that_are_there_are_added() {
        let folder = std::env::temp_dir().join(format!("easymesh-shell-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("folder.bsp")).unwrap();
        for name in ["a.bsp", "B.BSP", "notes.txt", "bsp"] {
            std::fs::write(folder.join(name), "").unwrap();
        }
        let why = |name: &str| {
            let path = folder.join(name);
            let message = check_map_file(&path).err()?.to_string();
            Some(message.replace(&path.display().to_string(), "It"))
        };
        let missing = "It is not there, or is not a file.";
        let other = "It is not a map. The names of map files end in .bsp.";
        for (name, expected) in [
            ("a.bsp", None),
            ("B.BSP", None),
            ("none.bsp", Some(missing)),
            ("folder.bsp", Some(missing)),
            ("notes.txt", Some(other)),
            ("bsp", Some(other)),
        ] {
            assert_eq!(why(name).as_deref(), expected, "{name}");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }
}
