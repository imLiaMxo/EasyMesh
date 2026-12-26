//! What still has to happen when the window is closed.

use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use easymesh_app::Stage;
use tauri::{Manager, Window};

use crate::state::Shell;

/// The window saves its settings a moment after they change, or on `pagehide`, but
/// closing it does not send that. If nothing waits to be saved, nothing is.
const SAVE_SETTINGS: &str = "window.dispatchEvent(new Event('pagehide'))";

/// How long the page has to answer, and its settings to arrive after that.
const PAGE: Duration = Duration::from_millis(500);
const SETTINGS: Duration = Duration::from_millis(150);
/// How long the work has to stop. Saving cannot be stopped, so it has all the time that
/// it takes: the file could be large and the disk slow.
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
        let start = Instant::now();
        while !shell.slot.is_free() && may_go_on(shell.running_stage(), start.elapsed()) {
            thread::sleep(Duration::from_millis(20));
        }
        let _ = window.destroy();
    });
}

/// Whether to wait any longer for work that is at `stage` after having `waited`.
fn may_go_on(stage: Option<Stage>, waited: Duration) -> bool {
    stage == Some(Stage::Saving) || waited < WORK
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_saving_is_waited_for_without_an_end() {
        let hour = Duration::from_secs(3600);
        for stage in [None, Some(Stage::Sampling), Some(Stage::Analyzing)] {
            assert!(may_go_on(stage, Duration::ZERO));
            assert!(may_go_on(stage, WORK - Duration::from_millis(1)));
            assert!(!may_go_on(stage, WORK));
        }
        assert!(may_go_on(Some(Stage::Saving), WORK));
        assert!(may_go_on(Some(Stage::Saving), hour));
    }
}
