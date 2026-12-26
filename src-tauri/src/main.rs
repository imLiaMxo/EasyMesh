#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! The window of EasyMesh. All that it does is in the library `easymesh-app`;
//! here are only commands, events, threads and dialogs.

mod closing;
mod commands;
mod state;
mod window;

use tauri::WindowEvent;

fn main() {
    // Asked first, since Tauri has a message of its own for this.
    if let Err(error) = tauri::webview_version() {
        window::give_up(&error);
    }
    let ended = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(state::Shell::default())
        .invoke_handler(tauri::generate_handler![
            commands::load,
            commands::set_game_folder,
            commands::refresh,
            commands::pick_game_folder,
            commands::pick_map_file,
            commands::pick_folder,
            commands::add_map_file,
            commands::save_settings,
            commands::save_path,
            commands::generate,
            commands::cancel,
            commands::open_folder,
        ])
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                closing::finish(window);
            }
        })
        .setup(|app| {
            // An error from here would end the app without a word.
            window::open(app).unwrap_or_else(|error| window::give_up(&error));
            Ok(())
        })
        .run(tauri::generate_context!());
    if let Err(error) = ended {
        window::give_up(&error);
    }
}
