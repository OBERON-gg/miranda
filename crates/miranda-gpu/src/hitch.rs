//! Running totals of work that may stall a frame, kept for the slow-frame
//! lines (`MIRANDA_SLOW_FRAMES=1`): pipelines made and waited for, and the
//! streaming of the title's files (counted by the HLE side). Nothing is
//! counted with that switch off.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// What is counted ([`add`]).
#[derive(Clone, Copy)]
pub enum Part {
    /// Microseconds making title pipelines, on any thread.
    PipelinesMadeUs,
    /// Title pipelines that took 200 ms or more to make.
    PipelinesSlow,
    /// Microseconds draws and dispatches waited for their pipelines.
    PipelineWaitUs,
    /// Streaming requests done.
    StreamRequests,
    /// Bytes they put out.
    StreamBytes,
    /// Microseconds workers spent on them (reading, unpacking, decoding).
    StreamWorkUs,
    /// Microseconds of that reading files.
    StreamReadUs,
    /// Times a request waited for room in the staging buffer.
    StreamStagingWaits,
}

/// How many [`Part`]s.
pub(crate) const PARTS: usize = 8;

static TOTALS: [AtomicU64; PARTS] = [const { AtomicU64::new(0) }; PARTS];
/// Streaming requests waiting for a worker, as last seen.
static STREAM_WAITING: AtomicU64 = AtomicU64::new(0);

/// Whether anything is counted.
pub fn on() -> bool {
    crate::slow_frames::on()
}

/// Adds `value` to `part`'s running total.
pub fn add(part: Part, value: u64) {
    if on() {
        TOTALS[part as usize].fetch_add(value, Relaxed);
    }
}

/// `n` streaming requests wait for a worker now.
pub fn stream_waiting(n: u64) {
    if on() {
        STREAM_WAITING.store(n, Relaxed);
    }
}

/// The running total of the part numbered `i`.
pub(crate) fn total(i: usize) -> u64 {
    TOTALS[i].load(Relaxed)
}

/// Streaming requests waiting, as last seen.
pub(crate) fn waiting() -> u64 {
    STREAM_WAITING.load(Relaxed)
}

/// Frames presented so far, for a watcher of long gaps between them.
pub fn presented() -> u64 {
    crate::queue::presented()
}
