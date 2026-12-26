//! Opening the window, and saying so if it cannot be opened.

use std::fmt::Display;

use easymesh_app::Theme;
use tauri::{App, AppHandle, Manager, WebviewWindowBuilder};

/// Opens the window that `tauri.conf.json` describes. Tauri would do that by itself
/// if it did not have `"create": false` there, but ends without a word if it fails.
pub fn open(app: &App) -> tauri::Result<()> {
    for config in &app.config().app.windows {
        WebviewWindowBuilder::from_config(app, config)?.build()?;
    }
    Ok(())
}

/// Tells the user why there is no window, and ends the app.
pub fn give_up(error: &dyn Display) -> ! {
    show(&message(error));
    std::process::exit(1)
}

fn message(error: &dyn Display) -> String {
    format!(
        "EasyMesh could not open its window.\n\n\
         It needs the Microsoft Edge WebView2 Runtime, which is part of Windows 11. On \
         Windows 10 it may be missing: the EasyMesh installer fetches it, and Microsoft \
         offers it for download.\n\n\
         The error was: {error}"
    )
}

/// A release build has no console, so anything printed would be lost.
#[cfg(windows)]
fn show(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONERROR, MB_OK, MB_SETFOREGROUND,
    };

    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
    let (text, title) = (wide(message), wide("EasyMesh"));
    let style = MB_OK | MB_ICONERROR | MB_SETFOREGROUND;
    // SAFETY: both texts end in a zero and are there until the box is closed. A box
    // without a window that it belongs to is allowed.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), style) };
}

#[cfg(not(windows))]
fn show(message: &str) {
    eprintln!("{message}");
}

/// Makes the title bar go with the page.
pub fn use_theme(app: &AppHandle, theme: Theme) {
    let theme = match theme {
        Theme::System => None,
        Theme::Light => Some(tauri::Theme::Light),
        Theme::Dark => Some(tauri::Theme::Dark),
    };
    for window in app.webview_windows().values() {
        // Only the look would be off.
        let _ = window.set_theme(theme);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_message_says_what_is_missing_and_what_went_wrong() {
        let message = message(&"the runtime is not there (0x80070002)");
        assert!(message.starts_with("EasyMesh could not open its window.\n"));
        assert!(message.contains("Microsoft Edge WebView2 Runtime"));
        assert!(message.contains("installer"));
        assert!(message.ends_with("The error was: the runtime is not there (0x80070002)"));
        assert!(!message.contains("  "), "{message}");
    }
}
