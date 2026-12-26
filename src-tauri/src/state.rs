//! What the shell keeps between commands, and the slot that lets one piece of
//! work run at a time.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use easymesh_app::{JobError, Session, Settings};
use time::OffsetDateTime;

#[derive(Default)]
pub struct Shell {
    /// `None` until the game's folders have been read once.
    pub session: Mutex<Option<Session>>,
    pub settings: Mutex<Settings>,
    pub slot: Slot,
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
}

/// The right to work. The slot is free again once this is gone.
pub struct Busy {
    slot: Slot,
    cancel: Arc<AtomicBool>,
}

impl Busy {
    /// Does the work and frees the slot, so whoever is told of the result can start
    /// the next work at once. A panic becomes an error.
    pub fn run<T>(
        self,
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
