//! What the slow frames spend their time on, against the usual ones
//! (`MIRANDA_SLOW_FRAMES=1`; count only, off by default).
//!
//! The frame-rate line gives each part's average per frame, which hides
//! where a slow frame's time goes. At each present this notes how much each
//! part's running total grew since the present before (the totals other
//! lines read and empty every second; this only reads them), and every ten
//! seconds sorts those frames by their time and logs each part for the
//! slowest tenth, the frames over 50 ms and the middle fifth. A part counts
//! in the frame where its time was added: a long piece of work that ends a
//! frame late is counted in the later one.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// How many parts.
const N: usize = 22;

/// The parts, as `sample` reads them, and what turns a part's total into
/// what is logged (microseconds and bytes to ms and MB, counts as they are).
const PARTS: [(&str, f64); N] = [
    ("preparing submissions", 1e-3),
    ("copies", 1e-3),
    ("the submitting thread's lists' steps", 1e-6),
    ("its refreshes", 1e-6),
    ("its write-watch asks", 1e-6),
    ("its waits for the heaps' records", 1e-6),
    ("the heaps' records, rounds", 1e-3),
    ("texture refreshes, all threads", 1e-3),
    ("the submit thread worked", 1e-3),
    ("the title waited at presents", 1e-3),
    ("the card with nothing of ours", 1e-3),
    ("texture refreshes: waiting for a texture's own lock", 1e-3),
    ("asking the write watch and the guards", 1e-3),
    ("waiting for title memory to hold still", 1e-3),
    ("on the submitting thread", 1e-3),
    ("in the refreshes that read", 1e-3),
    ("detiling", 1e-3),
    ("refreshes (count)", 1.0),
    ("that read (count)", 1.0),
    ("MB read", 1e-6),
    ("first refreshes of a texture (count)", 1.0),
    ("MB read by those", 1e-6),
];

/// Running totals of texture refreshes, never emptied: microseconds on the
/// submitting thread, in refreshes that read, detiling; refreshes, those
/// that read, bytes read, first refreshes of a texture, bytes they read.
static TEXTURES: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

thread_local! {
    /// The refresh under way on this thread is its texture's first (nothing
    /// asked, hashed or read for it before): set by the refresh.
    pub(crate) static FIRST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether this is on.
pub(crate) fn on() -> bool {
    static AT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *AT.get_or_init(|| std::env::var("MIRANDA_SLOW_FRAMES").is_ok_and(|v| v == "1"))
}

/// A texture refresh took `took` and read `read` bytes of title memory.
pub(crate) fn texture_refreshed(took: std::time::Duration, read: usize) {
    let us = took.as_micros() as u64;
    if std::thread::current().name() == Some("miranda-submit") {
        TEXTURES[0].fetch_add(us, Relaxed);
    }
    TEXTURES[3].fetch_add(1, Relaxed);
    if read > 0 {
        TEXTURES[1].fetch_add(us, Relaxed);
        TEXTURES[4].fetch_add(1, Relaxed);
        TEXTURES[5].fetch_add(read as u64, Relaxed);
    }
    if FIRST.take() {
        TEXTURES[6].fetch_add(1, Relaxed);
        TEXTURES[7].fetch_add(read as u64, Relaxed);
    }
}

/// A refresh detiled what it read, in `took`.
pub(crate) fn texture_detiled(took: std::time::Duration) {
    TEXTURES[2].fetch_add(took.as_micros() as u64, Relaxed);
}

/// The running totals, in their own units (see [`PARTS`]).
fn sample() -> [u64; N] {
    let split = |i: usize| crate::host::submit_split(i);
    let [busy, at_present] = crate::queue::slow_frame_parts();
    let waits = |i: usize| crate::texture::REFRESH_WAITS[i].load(Relaxed);
    let t = |i: usize| TEXTURES[i].load(Relaxed);
    [
        crate::host::submission_us(),
        crate::host::PREPARING[0].load(Relaxed),
        split(2),
        split(6),
        split(0),
        split(14) + split(15),
        crate::descriptor::SYNCED[3].load(Relaxed),
        waits(3),
        busy,
        at_present,
        crate::host::card_idle_us(),
        waits(0),
        waits(1),
        waits(2),
        t(0),
        t(1),
        t(2),
        t(3),
        t(4),
        t(5),
        t(6),
        t(7),
    ]
}

struct Book {
    before: [u64; N],
    /// Each frame: its time in ms and each part's growth.
    frames: Vec<(f32, [u64; N])>,
    since: std::time::Instant,
}

static BOOK: std::sync::Mutex<Option<Book>> = std::sync::Mutex::new(None);

/// A frame was presented after `ms`. Before the frame-rate line.
pub(crate) fn frame(ms: f32) {
    let now = sample();
    let mut book = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    let book = book.get_or_insert_with(|| Book { before: now, frames: Vec::with_capacity(1024), since: std::time::Instant::now() });
    let grew: [u64; N] = std::array::from_fn(|i| now[i].saturating_sub(book.before[i]));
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

fn line(frames: &mut Vec<(f32, [u64; N])>) {
    frames.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let n = frames.len();
    let group = |picked: &[(f32, [u64; N])]| -> String {
        if picked.is_empty() {
            return "none".to_owned();
        }
        let count = picked.len() as f64;
        let ms = picked.iter().map(|f| f64::from(f.0)).sum::<f64>() / count;
        let parts: Vec<String> = PARTS
            .iter()
            .enumerate()
            .map(|(i, (name, scale))| {
                let sum: f64 = picked.iter().map(|f| f.1[i] as f64).sum();
                format!("{name} {:.2}", sum * scale / count)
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
        "slow frames against the usual, a frame (MIRANDA_SLOW_FRAMES=1, count only; ms unless named), {n} frames: the middle \
         fifth {middle}; the slowest tenth {slowest}; over 50 ms {over50}"
    );
    frames.clear();
}
