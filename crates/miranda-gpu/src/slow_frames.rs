//! What the slow frames spend their time on, against the usual ones
//! (`MIRANDA_SLOW_FRAMES=1`; count only, off by default).
//!
//! The frame-rate line gives each part's average per frame, which hides
//! where a slow frame's time goes. At each present this notes how much each
//! part's running total grew since the present before (the totals other
//! lines read and empty every second; this only reads them), and every ten
//! seconds sorts those frames by their time and logs each part for the
//! slowest tenth, the frames over 50 ms and the middle fifth.

use std::sync::atomic::Ordering::Relaxed;

/// The parts, as `sample` reads them, and their units in microseconds.
const PARTS: [(&str, f64); 11] = [
    ("preparing submissions", 1.0),
    ("copies", 1.0),
    ("the submitting thread's lists' steps", 1e-3),
    ("its refreshes", 1e-3),
    ("its write-watch asks", 1e-3),
    ("its waits for the heaps' records", 1e-3),
    ("the heaps' records, rounds", 1.0),
    ("texture refreshes, all threads", 1.0),
    ("the submit thread worked", 1.0),
    ("the title waited at presents", 1.0),
    ("the card with nothing of ours", 1.0),
];

/// Whether this is on.
pub(crate) fn on() -> bool {
    static AT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *AT.get_or_init(|| std::env::var("MIRANDA_SLOW_FRAMES").is_ok_and(|v| v == "1"))
}

/// The running totals, in their own units (see [`PARTS`]).
fn sample() -> [u64; 11] {
    let split = |i: usize| crate::host::submit_split(i);
    let [busy, at_present] = crate::queue::slow_frame_parts();
    [
        crate::host::submission_us(),
        crate::host::PREPARING[0].load(Relaxed),
        split(2),
        split(6),
        split(0),
        split(14) + split(15),
        crate::descriptor::SYNCED[3].load(Relaxed),
        crate::texture::REFRESH_WAITS[3].load(Relaxed),
        busy,
        at_present,
        crate::host::card_idle_us(),
    ]
}

struct Book {
    before: [u64; 11],
    /// Each frame: its time in ms and each part's growth.
    frames: Vec<(f32, [u64; 11])>,
    since: std::time::Instant,
}

static BOOK: std::sync::Mutex<Option<Book>> = std::sync::Mutex::new(None);

/// A frame was presented after `ms`. Before the frame-rate line.
pub(crate) fn frame(ms: f32) {
    let now = sample();
    let mut book = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    let book = book.get_or_insert_with(|| Book { before: now, frames: Vec::with_capacity(1024), since: std::time::Instant::now() });
    let grew: [u64; 11] = std::array::from_fn(|i| now[i].saturating_sub(book.before[i]));
    book.before = now;
    book.frames.push((ms, grew));
    if book.since.elapsed() >= std::time::Duration::from_secs(10) && book.frames.len() >= 20 {
        line(&mut book.frames);
        book.since = std::time::Instant::now();
    }
}

/// After the frame-rate line, which empties the totals: read them again.
pub(crate) fn line_done() {
    let now = sample();
    if let Some(book) = BOOK.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        book.before = now;
    }
}

fn line(frames: &mut Vec<(f32, [u64; 11])>) {
    frames.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let n = frames.len();
    let group = |picked: &[(f32, [u64; 11])]| -> String {
        if picked.is_empty() {
            return "none".to_owned();
        }
        let count = picked.len() as f64;
        let ms = picked.iter().map(|f| f64::from(f.0)).sum::<f64>() / count;
        let parts: Vec<String> = PARTS
            .iter()
            .enumerate()
            .map(|(i, (name, us))| {
                let sum: f64 = picked.iter().map(|f| f.1[i] as f64).sum();
                format!("{name} {:.2}", sum * us / 1000.0 / count)
            })
            .collect();
        format!("{} frames of {ms:.1} ms: {}", picked.len(), parts.join(", "))
    };
    let middle = group(&frames[n * 2 / 5..n * 3 / 5]);
    let slowest = group(&frames[n - (n / 10).max(1)..]);
    let over = frames.partition_point(|f| f.0 <= 50.0);
    let over50 = group(&frames[over..]);
    tracing::info!(
        target: "miranda_gpu::slow_frames",
        "slow frames against the usual, ms a frame (MIRANDA_SLOW_FRAMES=1, count only), {n} frames: the middle fifth {middle}; \
         the slowest tenth {slowest}; over 50 ms {over50}"
    );
    frames.clear();
}
