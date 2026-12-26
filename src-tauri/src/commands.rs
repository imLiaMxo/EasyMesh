//! What the window can call. Its side is `ui/src/lib/backend.tauri.ts`.
//!
//! All are `async`, so none runs on the thread that the window is on. Failures
//! arrive as `{ kind, message }`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use easymesh_app::{
    is_game_folder, run_job, JobError, LoadControl, LoadStep, MapRow, NoLoadControl, Options,
    SaveTo, Session, SessionView, Settings, Summary,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, FileDialogBuilder, FilePath};
use tauri_plugin_opener::OpenerExt;

use crate::state::{lock, stamp_now, Shell, Work};

type Answer<T> = Result<T, JobError>;

#[derive(Serialize)]
pub struct Loaded {
    settings: Settings,
    session: SessionView,
    notes: Vec<String>,
}

#[derive(Clone, Serialize)]
struct SessionProgress<'a> {
    name: &'a str,
    index: usize,
    total: usize,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
enum Finished {
    Ok(Box<Summary>),
    Error(JobError),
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

/// Reads the game's folders. The previous session stays if this fails.
async fn open_session(app: AppHandle, settings: Settings) -> Answer<SessionView> {
    let busy = app.state::<Shell>().slot.start(Work::Load)?;
    let opening = tauri::async_runtime::spawn_blocking(move || {
        busy.run(|cancel| {
            let session = Session::open(&settings, &mut Watch { app: &app, cancel })?;
            let view = session.view();
            *lock(&app.state::<Shell>().session) = Some(session);
            Ok(view)
        })
    });
    opening
        .await
        .unwrap_or_else(|e| Err(failed("The maps could not be read", e)))
}

#[tauri::command]
pub async fn load(app: AppHandle) -> Answer<Loaded> {
    let (settings, notes) = easymesh_app::load_settings(&config_dir(&app)?);
    *lock(&app.state::<Shell>().settings) = settings.clone();
    let session = open_session(app, settings.clone()).await?;
    Ok(Loaded {
        settings,
        session,
        notes,
    })
}

/// Without a path, the game is looked for again.
#[tauri::command]
pub async fn set_game_folder(app: AppHandle, path: Option<PathBuf>) -> Answer<SessionView> {
    if let Some(folder) = path.as_ref().filter(|folder| !is_game_folder(folder)) {
        return Err(JobError::Failed(format!(
            "{} is not a Garry's Mod folder.",
            folder.display()
        )));
    }
    let mut settings = lock(&app.state::<Shell>().settings).clone();
    settings.game_folder = path.clone();
    let view = open_session(app.clone(), settings).await?;
    let shell = app.state::<Shell>();
    // The other settings may have changed meanwhile.
    let mut settings = lock(&shell.settings);
    settings.game_folder = path;
    // The folder is in use either way. The window saves it too, and says if it cannot.
    if let Ok(dir) = config_dir(&app) {
        let _ = easymesh_app::save_settings(&dir, &settings);
    }
    Ok(view)
}

#[tauri::command]
pub async fn refresh(app: AppHandle) -> Answer<SessionView> {
    let settings = lock(&app.state::<Shell>().settings).clone();
    open_session(app, settings).await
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

#[tauri::command]
pub async fn add_map_file(shell: State<'_, Shell>, path: PathBuf) -> Answer<MapRow> {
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
    let window = app.clone();
    let job = move || {
        let result = busy.run(|cancel| {
            run_job(
                &session,
                map,
                &options,
                &save_to,
                &stamp_now(),
                cancel,
                &mut |progress| {
                    let _ = window.emit("progress", progress);
                },
            )
        });
        let finished =
            result.map_or_else(Finished::Error, |summary| Finished::Ok(Box::new(summary)));
        let _ = window.emit("finished", finished);
    };
    thread::Builder::new()
        .name("job".to_owned())
        .spawn(job)
        .map(drop)
        .map_err(|e| failed("The job could not be started", e))
}

/// Stops the job or the reading of the game's folders, whichever runs.
#[tauri::command]
pub async fn cancel(shell: State<'_, Shell>) -> Answer<()> {
    shell.slot.cancel();
    Ok(())
}

/// Shows a file in the file manager, or at least the folder that it is in.
#[tauri::command]
pub async fn open_folder(app: AppHandle, path: PathBuf) -> Answer<()> {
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
}
