//! Work shared out over threads.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use crate::gen::GenError;

/// The results of `work` for 0 to `count`, in that order. It is done by up to
/// `threads` threads at once, 0 being as many as suit the machine.
///
/// After every `batch` pieces, and at the end, `report` is called on this thread
/// with the number that are done. If it fails, so does this.
pub(super) fn map_in_batches<T: Send>(
    count: usize,
    batch: usize,
    threads: usize,
    work: impl Fn(usize) -> T + Sync,
    mut report: impl FnMut(usize) -> Result<(), GenError>,
) -> Result<Vec<T>, GenError> {
    let threads = match threads {
        0 => thread::available_parallelism().map_or(1, NonZeroUsize::get),
        chosen => chosen,
    };
    let mut results = Vec::with_capacity(count);
    while results.len() < count {
        let end = (results.len() + batch).min(count);
        let next = AtomicUsize::new(results.len());
        let take_turns = || {
            let mut done = Vec::new();
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= end {
                    return done;
                }
                done.push((i, work(i)));
            }
        };
        let helpers = threads.min(end - results.len()) - 1;
        let mut done = thread::scope(|scope| {
            // Without helpers, this thread just has more to do.
            let start = |_| thread::Builder::new().spawn_scoped(scope, take_turns).ok();
            let helpers: Vec<_> = (0..helpers).filter_map(start).collect();
            let mut done = take_turns();
            for helper in helpers {
                match helper.join() {
                    Ok(more) => done.extend(more),
                    Err(panic) => std::panic::resume_unwind(panic),
                }
            }
            done
        });
        done.sort_unstable_by_key(|&(i, _)| i);
        results.extend(done.into_iter().map(|(_, result)| result));
        report(results.len())?;
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_are_in_order_for_any_number_of_threads() {
        for threads in [0, 1, 3, 50] {
            let mut reports = Vec::new();
            let report = |done| {
                reports.push(done);
                Ok(())
            };
            let squares = map_in_batches(10, 4, threads, |i| i * i, report).unwrap();
            assert_eq!(squares, [0, 1, 4, 9, 16, 25, 36, 49, 64, 81]);
            assert_eq!(reports, [4, 8, 10]);
        }
    }

    #[test]
    fn a_failed_report_ends_the_work() {
        let started = AtomicUsize::new(0);
        let work = |_| started.fetch_add(1, Ordering::Relaxed);
        let result = map_in_batches(100, 4, 2, work, |_| Err(GenError::Cancelled));
        assert!(matches!(result, Err(GenError::Cancelled)));
        assert_eq!(started.into_inner(), 4);
    }

    #[test]
    fn no_work_is_fine() {
        let nothing = map_in_batches(0, 4, 0, |i| i, |_| Ok(())).unwrap();
        assert!(nothing.is_empty());
    }
}
