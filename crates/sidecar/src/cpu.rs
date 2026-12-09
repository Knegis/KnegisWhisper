//! How many threads a CPU inference sidecar is told to use.
//!
//! `whisper-server`, `sherpa-onnx-offline` and sherpa's speaker diarizer each
//! fall back to a small fixed count when none is given: 4, 2 and 1 threads,
//! read from their own `--help` on 2026-12-09. On an 8-core machine that left
//! half the cores idle while whisper transcribed, and seven of eight while
//! speaker labels were worked out. The measurements behind the count chosen
//! here are in `docs/ENGINEERING_LOG.md` (2026-12-09).
//!
//! **Physical cores, not logical ones.** Two hyperthreads share one core's
//! arithmetic units, and inference is bound by those. Measured: whisper on 16
//! threads of an 8-core, 16-thread machine was slower than on 8.
//!
//! **At most [`MAX_THREADS`].** That is the largest count measured. Whether a
//! machine with more cores gains from more threads is not known, so the count
//! stops where the evidence does. The diarizer is capped lower again, at
//! `kw_meeting_core::diarization::USEFUL_THREADS`, past which it measured no
//! faster.

use std::num::NonZeroUsize;
use std::sync::OnceLock;

/// The largest count handed to a sidecar. See the module doc.
pub const MAX_THREADS: u32 = 8;

/// The count used when the machine's cores can't be read at all: whisper's own
/// default, so a failure to read them changes nothing for whisper.
const FALLBACK: u32 = 4;

/// The thread count for one CPU inference sidecar on this machine.
///
/// Read once per process: the core count does not change while the
/// application runs, and every sidecar start asks.
#[must_use]
pub fn inference_threads() -> u32 {
    static THREADS: OnceLock<u32> = OnceLock::new();
    *THREADS.get_or_init(|| {
        choose(
            sysinfo::System::new().physical_core_count(),
            std::thread::available_parallelism()
                .ok()
                .map(NonZeroUsize::get),
        )
    })
}

/// The count for a machine with `physical` cores and `logical` threads, either
/// of which may be unknown.
///
/// Without a physical count, half the logical one: two threads per core is the
/// common case, and over-counting is the mistake that costs (see the module
/// doc), so halving errs the safe way on a machine without hyperthreading.
fn choose(physical: Option<usize>, logical: Option<usize>) -> u32 {
    let cores = physical
        .filter(|&n| n > 0)
        .or_else(|| logical.map(|n| n / 2));
    match cores {
        Some(n) => u32::try_from(n)
            .unwrap_or(MAX_THREADS)
            .clamp(1, MAX_THREADS),
        None => FALLBACK,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_gets_one_thread_per_physical_core() {
        assert_eq!(choose(Some(8), Some(16)), 8);
        assert_eq!(choose(Some(6), Some(12)), 6);
        assert_eq!(choose(Some(4), Some(4)), 4);
    }

    #[test]
    fn the_count_stops_at_the_largest_one_measured() {
        assert_eq!(choose(Some(12), Some(24)), MAX_THREADS);
        assert_eq!(choose(Some(64), Some(128)), MAX_THREADS);
    }

    #[test]
    fn without_a_physical_count_half_the_logical_threads_are_used() {
        assert_eq!(choose(None, Some(16)), 8);
        assert_eq!(choose(None, Some(6)), 3);
        assert_eq!(choose(Some(0), Some(8)), 4);
    }

    #[test]
    fn a_single_threaded_machine_still_gets_one_thread() {
        assert_eq!(choose(None, Some(1)), 1);
        assert_eq!(choose(Some(1), Some(1)), 1);
    }

    #[test]
    fn a_machine_whose_cores_cannot_be_read_keeps_whispers_default() {
        assert_eq!(choose(None, None), FALLBACK);
    }

    #[test]
    fn this_machine_gets_a_usable_count() {
        let threads = inference_threads();
        assert!((1..=MAX_THREADS).contains(&threads), "{threads}");
    }
}
