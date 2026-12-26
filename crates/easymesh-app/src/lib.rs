//! What the desktop app does, apart from its window: settings, options and
//! presets, finding the game and its maps, and generating a mesh.
//!
//! Types that the window sees are serialised with camelCase names. Its side of
//! them is in `ui/src/lib/types.ts`.

mod job;
mod options;
mod session;
mod settings;
mod summary;

#[cfg(test)]
mod fake;

pub use job::{run_job, JobError, Progress, Stage};
pub use options::{Options, Preset};
pub use session::{is_game_folder, MapRow, Session, SessionView};
pub use settings::{load_settings, save_settings, SaveTo, Settings, Theme};
pub use summary::{AreaRect, SkippedModel, Summary};

// What opening a session takes.
pub use easymesh_core::{Cancelled, LoadControl, LoadStep, NoLoadControl};
