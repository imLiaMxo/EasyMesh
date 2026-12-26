//! What still has to happen when the window is closed.

use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use tauri::{Manager, Window};

use crate::state::Shell;

/// The window saves its settings a moment after they change, or on `pagehide`, but
/// closing it does not send that. If nothing waits to be saved, nothing is.
const SAVE_SETTINGS: &str = "window.dispatchEvent(new Event('pagehide'))";

/// How long the page has to answer, and its settings to arrive after that.
const PAGE: Duration = Duration::from_millis(500);
const SETTINGS: Duration = Duration::from_millis(150);
/// How long the work has to stop.
const WORK: Duration = Duration::from_secs(10);

/// Hides the window, saves its settings and stops the work, so that no half written
/// file stays, and then closes it. This does not wait for that.
pub fn finish(window: &Window) {
    let _ = window.hide();
    let window = window.clone();
    thread::spawn(move || {
        let shell = window.state::<Shell>();
        shell.slot.cancel();
        if let Some(page) = window.get_webview_window(window.label()) {
            let (done, answer) = mpsc::channel();
            let asked = page.eval_with_callback(SAVE_SETTINGS, move |_| {
                let _ = done.send(());
            });
            if asked.is_ok() && answer.recv_timeout(PAGE).is_ok() {
                thread::sleep(SETTINGS);
            }
        }
        let end = Instant::now() + WORK;
        while !shell.slot.is_free() && Instant::now() < end {
            thread::sleep(Duration::from_millis(20));
        }
        let _ = window.destroy();
    });
}
