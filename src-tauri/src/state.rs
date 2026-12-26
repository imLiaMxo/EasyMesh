//! What the shell keeps between commands, and the slot that lets one piece of
//! work run at a time.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use easymesh_app::{JobError, Progress, Session, SessionView, Settings, Stage, Summary};
use serde::Serialize;
use time::OffsetDateTime;

#[derive(Default)]
pub struct Shell {
    /// `None` until the game's folders have been read once.
    pub session: Mutex<Option<Session>>,
    pub settings: Mutex<Settings>,
    /// What was ignored in the settings file.
    pub notes: Mutex<Vec<String>>,
    /// Why the game's folders could not be read the last time, if so.
    pub load_error: Mutex<Option<JobError>>,
    /// The last job with this session, for a page that is loaded again.
    pub job: Mutex<Option<JobView>>,
    /// Where the last mesh was saved. The window can show it for longer than `job`
    /// has it.
    pub saved_to: Mutex<Option<String>>,
    pub slot: Slot,
}

/// How a job stands.
#[derive(Clone, Serialize)]
pub struct JobView {
    pub map: u32,
    pub progress: Option<Progress>,
    pub finished: Option<Finished>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Finished {
    Ok(Box<Summary>),
    Error(JobError),
}

/// All that a page has to know when it is loaded.
#[derive(Serialize)]
pub struct Loaded {
    settings: Settings,
    notes: Vec<String>,
    session: Option<SessionView>,
    error: Option<JobError>,
    job: Option<JobView>,
}

impl Shell {
    pub fn as_it_stands(&self) -> Loaded {
        Loaded {
            settings: lock(&self.settings).clone(),
            notes: lock(&self.notes).clone(),
            session: lock(&self.session).as_ref().map(Session::view),
            error: lock(&self.load_error).clone(),
            job: lock(&self.job).clone(),
        }
    }

    /// Takes the maps of a new session. The last job was with one of the old ones.
    pub fn replace_session(&self, session: Session) {
        *lock(&self.job) = None;
        *lock(&self.session) = Some(session);
    }

    /// Changes what is known of the job that runs.
    pub fn update_job(&self, change: impl FnOnce(&mut JobView)) {
        if let Some(job) = &mut *lock(&self.job) {
            change(job);
        }
    }

    /// What the job that runs is doing. `None` if there is none.
    pub fn running_stage(&self) -> Option<Stage> {
        let job = lock(&self.job);
        let running = job.as_ref().filter(|job| job.finished.is_none())?;
        running.progress.map(|progress| progress.stage)
    }
}

/// Locks, even if a thread panicked with the lock: each value is replaced as a
/// whole, so none is ever half changed.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    Job,
    Load,
}

struct Running {
    work: Work,
    cancel: Arc<AtomicBool>,
}

/// Holds the work that is running, if any. Copies are the same slot.
#[derive(Clone, Default)]
pub struct Slot(Arc<Mutex<Option<Running>>>);

impl Slot {
    /// Takes the slot, or says what is in it.
    pub fn start(&self, work: Work) -> Result<Busy, JobError> {
        let mut running = lock(&self.0);
        if let Some(running) = &*running {
            let what = match running.work {
                Work::Job => "A mesh is being generated.",
                Work::Load => "The game's folders are being read.",
            };
            return Err(JobError::Failed(format!(
                "{what} Wait for that to finish, or cancel it."
            )));
        }
        let cancel = Arc::new(AtomicBool::new(false));
        *running = Some(Running {
            work,
            cancel: Arc::clone(&cancel),
        });
        Ok(Busy {
            slot: self.clone(),
            cancel,
        })
    }

    /// Asks the running work to stop. Without any, nothing happens.
    pub fn cancel(&self) {
        if let Some(running) = &*lock(&self.0) {
            running.cancel.store(true, Ordering::Relaxed);
        }
    }

    pub fn is_free(&self) -> bool {
        lock(&self.0).is_none()
    }

    pub fn is_loading(&self) -> bool {
        matches!(&*lock(&self.0), Some(running) if running.work == Work::Load)
    }
}

/// The right to work. The slot is free again once this is gone.
pub struct Busy {
    slot: Slot,
    cancel: Arc<AtomicBool>,
}

impl Busy {
    /// Does the work. A panic becomes an error. The slot is not free before this is
    /// dropped, which has to be before the window is told of the result: it can start
    /// the next work at once.
    pub fn run<T>(
        &self,
        work: impl FnOnce(&AtomicBool) -> Result<T, JobError>,
    ) -> Result<T, JobError> {
        catch_unwind(AssertUnwindSafe(|| work(&self.cancel))).unwrap_or_else(|_| {
            Err(JobError::Failed(
                "This stopped because of a mistake in EasyMesh itself.".to_owned(),
            ))
        })
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        *lock(&self.slot.0) = None;
    }
}

/// The local time as it is put in the name of a backup.
pub fn stamp_now() -> String {
    stamp(OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc()))
}

fn stamp(now: OffsetDateTime) -> String {
    format!(
        "{:04}-{:02}-{:02}_{:02}{:02}",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use easymesh_app::SaveTo;
    use serde_json::json;

    fn message<T>(result: Result<T, JobError>) -> String {
        result.err().expect("an error").to_string()
    }

    #[test]
    fn a_second_piece_of_work_is_refused() {
        let slot = Slot::default();
        let job = slot.start(Work::Job).unwrap();
        for work in [Work::Job, Work::Load] {
            assert_eq!(
                message(slot.start(work)),
                "A mesh is being generated. Wait for that to finish, or cancel it."
            );
        }
        drop(job);
        let _load = slot.start(Work::Load).unwrap();
        assert_eq!(
            message(slot.start(Work::Job)),
            "The game's folders are being read. Wait for that to finish, or cancel it."
        );
    }

    #[test]
    fn the_slot_is_free_after_a_result_and_after_an_error() {
        let slot = Slot::default();
        let ok = slot.start(Work::Job).unwrap().run(|_| Ok(7));
        assert_eq!(ok, Ok(7));
        assert!(slot.is_free());
        let error = slot.start(Work::Job).unwrap().run::<()>(|_| {
            assert!(!slot.is_free());
            Err(JobError::NoAreas)
        });
        assert_eq!(error, Err(JobError::NoAreas));
        assert!(slot.is_free());
    }

    #[test]
    fn cancelling_reaches_the_work_that_runs_and_no_later_one() {
        let slot = Slot::default();
        slot.cancel();
        for work in [Work::Job, Work::Load] {
            let result = slot.start(work).unwrap().run::<()>(|cancel| {
                assert!(!cancel.load(Ordering::Relaxed));
                slot.cancel();
                assert!(cancel.load(Ordering::Relaxed));
                Err(JobError::Cancelled)
            });
            assert_eq!(result, Err(JobError::Cancelled));
            assert!(slot.is_free());
        }
    }

    #[test]
    fn a_panic_is_an_error_and_frees_the_slot() {
        let slot = Slot::default();
        let busy = slot.start(Work::Job).unwrap();
        // On a thread, as in the app, so that the test's output has no panic message.
        let result = std::thread::spawn(move || {
            busy.run::<()>(|_| std::panic::resume_unwind(Box::new("a mistake")))
        })
        .join()
        .unwrap();
        assert_eq!(
            message(result),
            "This stopped because of a mistake in EasyMesh itself."
        );
        assert!(slot.start(Work::Job).is_ok());
    }

    #[test]
    fn a_lock_survives_a_panic() {
        let mutex = Mutex::new(1);
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _held = lock(&mutex);
            std::panic::resume_unwind(Box::new("a mistake"));
        }));
        assert_eq!(*lock(&mutex), 1);
    }

    #[test]
    fn stamps_have_the_date_and_the_minute() {
        // 2026-03-04 05:06:07 UTC
        let now = OffsetDateTime::from_unix_timestamp(1_772_600_767).unwrap();
        assert_eq!(stamp(now), "2026-03-04_0506");
        assert_eq!(stamp_now().len(), "2026-03-04_0506".len());
    }

    #[test]
    fn it_is_known_whether_the_folders_are_being_read() {
        let slot = Slot::default();
        assert!(!slot.is_loading());
        let job = slot.start(Work::Job).unwrap();
        assert!(!slot.is_loading());
        drop(job);
        let _load = slot.start(Work::Load).unwrap();
        assert!(slot.is_loading());
    }

    /// The shape is `Loaded` in `ui/src/lib/types.ts`.
    #[test]
    fn a_page_that_is_loaded_again_gets_the_job() {
        let empty = || {
            let (none, settings) = (Some(&[][..]), Settings::default());
            Session::open_with(none, &settings, &mut easymesh_app::NoLoadControl).unwrap()
        };
        let shell = Shell::default();
        *lock(&shell.notes) = vec!["A note.".to_owned()];
        *lock(&shell.load_error) = Some(JobError::Cancelled);
        let view = json!(shell.as_it_stands());
        assert_eq!(view["settings"], json!(Settings::default()));
        assert_eq!(view["notes"], json!(["A note."]));
        assert_eq!(view["session"], json!(null));
        assert_eq!(view["error"]["kind"], "cancelled");
        assert_eq!(view["job"], json!(null));

        shell.replace_session(empty());
        assert_eq!(json!(shell.as_it_stands())["session"]["maps"], json!([]));
        assert_eq!(shell.running_stage(), None);
        // Without a job there is nothing to update.
        shell.update_job(|_| panic!("there is no job"));
        *lock(&shell.job) = Some(JobView {
            map: 3,
            progress: None,
            finished: None,
        });
        let job = || json!(shell.as_it_stands())["job"].clone();
        assert_eq!(
            job(),
            json!({ "map": 3, "progress": null, "finished": null })
        );
        assert_eq!(shell.running_stage(), None);
        let saving = Progress {
            stage: Stage::Saving,
            current: 0,
            total: None,
            seconds: 1.0,
        };
        shell.update_job(|job| job.progress = Some(saving));
        assert_eq!(shell.running_stage(), Some(Stage::Saving));
        shell.update_job(|job| job.finished = Some(Finished::Error(JobError::NoAreas)));
        assert_eq!(shell.running_stage(), None);
        assert_eq!(job()["finished"]["error"]["kind"], "noAreas");
        // Its map may have another number in the next session.
        shell.replace_session(empty());
        assert_eq!(job(), json!(null));
    }

    #[test]
    fn save_to_is_read_as_the_window_sends_it() {
        let read = |value| serde_json::from_value::<SaveTo>(value).ok();
        assert_eq!(read(json!("gameMaps")), Some(SaveTo::GameMaps));
        assert_eq!(read(json!("besideMap")), Some(SaveTo::BesideMap));
        assert_eq!(
            read(json!({ "folder": "E:\\navs" })),
            Some(SaveTo::Folder("E:\\navs".to_owned()))
        );
        assert_eq!(read(json!("elsewhere")), None);
        assert_eq!(read(json!(null)), None);
    }
}
