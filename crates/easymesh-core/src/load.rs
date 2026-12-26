//! Progress and cancelling while the content of a game is indexed and the props
//! of a map are loaded.

/// How far the loading is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadStep<'a> {
    /// The next of `total` content sources is about to be opened. `index` counts
    /// from 0.
    OpeningSource {
        name: &'a str,
        index: usize,
        total: usize,
    },
    /// `done` of `total` props have been dealt with, whether or not they could be
    /// placed.
    LoadingProps { done: usize, total: usize },
}

/// Watches the loading, and can stop it.
pub trait LoadControl {
    fn step(&mut self, _step: LoadStep<'_>) {}

    /// Asked after every step. Once this is true, the loading ends with
    /// [`Cancelled`].
    fn cancelled(&self) -> bool {
        false
    }
}

/// Ignores the progress and never cancels.
pub struct NoLoadControl;

impl LoadControl for NoLoadControl {}

/// The loading was stopped by its [`LoadControl`]. Nothing of it is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("cancelled")]
pub struct Cancelled;

/// Ends the loading if that is asked for.
pub(crate) fn check(control: &dyn LoadControl) -> Result<(), Cancelled> {
    if control.cancelled() {
        return Err(Cancelled);
    }
    Ok(())
}

/// What was loaded with [`NoLoadControl`].
pub(crate) fn uncancelled<T>(result: Result<T, Cancelled>) -> T {
    result.unwrap_or_else(|Cancelled| unreachable!("NoLoadControl never cancels"))
}
