//! Work shared out over threads.

use std::cell::Cell;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use rayon::prelude::*;
use rayon::{ThreadPool, ThreadPoolBuilder};

use super::Tick;
use crate::gen::GenError;

/// How many pieces of work are started before the results of all of them are put
/// away. Enough to keep many threads busy, and few enough that results waiting
/// for their turn take little memory.
const BATCH: usize = 64;

/// How often the calling thread reports while it waits for a batch. One piece can
/// take seconds, and nobody should have to wait that long for a cancel.
const REPORT_INTERVAL: Duration = Duration::from_millis(50);

/// Asked now and then by a piece of work that takes long: whether to stop.
pub(super) type Stop<'a> = &'a mut dyn FnMut() -> bool;

/// A piece of work, by its number. It has to give up soon after it is told to
/// stop, by returning `None`, which it must not do otherwise.
type Work<'a, T> = &'a (dyn Fn(usize, Stop) -> Option<T> + Sync);

/// The threads of one step of the analysis. None if the system had none to give:
/// then the calling thread does the work.
pub(super) struct Workers<'a>(Option<&'a ThreadPool>);

/// Calls `run` with `threads` threads to give work to, 0 being as many as suit the
/// machine. They have ended when this returns.
pub(super) fn with_workers<R>(threads: usize, mut run: impl FnMut(Workers) -> R) -> R {
    let on_pool = ThreadPoolBuilder::new()
        .num_threads(threads)
        .build_scoped(|thread| thread.run(), |pool| run(Workers(Some(pool))));
    on_pool.unwrap_or_else(|_| run(Workers(None)))
}

impl Workers<'_> {
    /// The results of `work` for 0 to `count`, in that order. For `report`, see
    /// `for_each`.
    pub fn map<T: Send>(
        &self,
        count: usize,
        report: Tick,
        work: Work<T>,
    ) -> Result<Vec<T>, GenError> {
        let mut results = Vec::with_capacity(count);
        self.for_each(count, report, work, |_, result| results.push(result))?;
        Ok(results)
    }

    /// Does `work` for 0 to `count` and passes each number and result to `put`, in
    /// that order, on this thread.
    ///
    /// `report` is called on this thread too, with how many pieces are done: every
    /// `REPORT_INTERVAL`, and after every `BATCH` pieces. The number never goes
    /// down. If `report` fails, so does this, as soon as the work under way has
    /// noticed.
    pub fn for_each<T: Send>(
        &self,
        count: usize,
        report: Tick,
        work: Work<T>,
        mut put: impl FnMut(usize, T),
    ) -> Result<(), GenError> {
        for start in (0..count).step_by(BATCH) {
            let batch = start..(start + BATCH).min(count);
            let results = match self.0 {
                Some(pool) => batch_on_pool(pool, batch.clone(), report, work),
                None => batch_here(batch.clone(), report, work),
            }?;
            for (i, result) in batch.clone().zip(results) {
                put(i, result);
            }
            report(batch.end)?;
        }
        Ok(())
    }
}

fn batch_on_pool<T: Send>(
    pool: &ThreadPool,
    batch: Range<usize>,
    report: Tick,
    work: Work<T>,
) -> Result<Vec<T>, GenError> {
    let start = batch.start;
    let is_stopped = AtomicBool::new(false);
    let finished = AtomicUsize::new(0);
    let (is_stopped, finished) = (&is_stopped, &finished);
    let mut outcome = Ok(());
    let mut results = None;
    pool.in_place_scope(|scope| {
        let (sender, receiver) = mpsc::channel();
        scope.spawn(move |_| {
            let one = |i| {
                let result = work(i, &mut || is_stopped.load(Ordering::Relaxed));
                finished.fetch_add(1, Ordering::Relaxed);
                result
            };
            // One by one, as one can take as long as all of the others.
            let all: Option<Vec<T>> = batch.into_par_iter().with_max_len(1).map(one).collect();
            // The receiver is there until this scope ends.
            let _ = sender.send(all);
        });
        loop {
            match receiver.recv_timeout(REPORT_INTERVAL) {
                Ok(all) => {
                    results = all;
                    break;
                }
                // A thread panicked, which the scope passes on.
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) if outcome.is_ok() => {
                    outcome = report(start + finished.load(Ordering::Relaxed));
                    is_stopped.store(outcome.is_err(), Ordering::Relaxed);
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    });
    outcome.and(results.ok_or(GenError::Cancelled))
}

fn batch_here<T>(batch: Range<usize>, report: Tick, work: Work<T>) -> Result<Vec<T>, GenError> {
    let mut outcome = Ok(());
    let mut reported = Instant::now();
    let done = Cell::new(batch.start);
    let mut stop = || {
        if outcome.is_ok() && reported.elapsed() >= REPORT_INTERVAL {
            outcome = report(done.get());
            reported = Instant::now();
        }
        outcome.is_err()
    };
    let one = |i| {
        done.set(i);
        work(i, &mut stop)
    };
    let results: Option<Vec<T>> = batch.map(one).collect();
    outcome.and(results.ok_or(GenError::Cancelled))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `test` without a pool, and with pools of several sizes.
    fn with_all_kinds(test: impl Fn(Workers)) {
        test(Workers(None));
        for threads in [0, 1, 3, 50] {
            with_workers(threads, &test);
        }
    }

    #[test]
    fn results_are_in_order_for_any_number_of_threads() {
        with_all_kinds(|workers| {
            let mut reports = Vec::new();
            let mut report = |done| {
                reports.push(done);
                Ok(())
            };
            let count = 2 * BATCH + 10;
            let squares = workers.map(count, &mut report, &|i, _| Some(i * i));
            let expected: Vec<usize> = (0..count).map(|i| i * i).collect();
            assert_eq!(squares.unwrap(), expected);
            assert!(reports.is_sorted(), "{reports:?}");
            for end in [BATCH, 2 * BATCH, count] {
                assert!(reports.contains(&end), "{reports:?}");
            }
        });
    }

    #[test]
    fn a_failed_report_ends_the_work() {
        with_all_kinds(|workers| {
            let started = AtomicUsize::new(0);
            let work = |_, _: Stop| Some(started.fetch_add(1, Ordering::Relaxed));
            let result = workers.map(10 * BATCH, &mut |_| Err(GenError::Cancelled), &work);
            assert!(matches!(result, Err(GenError::Cancelled)));
            assert!(started.into_inner() <= BATCH);
        });
    }

    /// Work that would never end by itself.
    #[test]
    fn a_failed_report_stops_the_work_under_way() {
        with_all_kinds(|workers| {
            let start = Instant::now();
            let mut reports = 0;
            let mut report = |done| {
                assert_eq!(done, 0);
                reports += 1;
                match reports {
                    1 => Ok(()),
                    _ => Err(GenError::Cancelled),
                }
            };
            let work = |_: usize, stop: Stop| -> Option<()> {
                while !stop() {
                    std::thread::yield_now();
                }
                None
            };
            let result = workers.map(8, &mut report, &work);
            assert!(matches!(result, Err(GenError::Cancelled)));
            assert_eq!(reports, 2);
            assert!(start.elapsed() < Duration::from_secs(5));
        });
    }

    /// The last piece of a batch takes until it has been reported that all others
    /// are done.
    #[test]
    fn reports_within_a_batch_count_what_is_done() {
        with_all_kinds(|workers| {
            let others_reported = AtomicBool::new(false);
            let mut report = |done| {
                if done == 4 {
                    others_reported.store(true, Ordering::Relaxed);
                }
                Ok(())
            };
            let work = |i: usize, stop: Stop| {
                while i == 4 && !others_reported.load(Ordering::Relaxed) {
                    assert!(!stop());
                }
                Some(i)
            };
            let results = workers.map(5, &mut report, &work).unwrap();
            assert_eq!(results, [0, 1, 2, 3, 4]);
        });
    }

    #[test]
    fn no_work_is_fine() {
        with_all_kinds(|workers| {
            let nothing = workers.map(0, &mut |_| Ok(()), &|i, _| Some(i)).unwrap();
            assert!(nothing.is_empty());
        });
    }
}
