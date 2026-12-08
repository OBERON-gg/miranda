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
const N: usize = 22 + BUCKETS;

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
    ("MB watched and written", 1e-6),
    ("MB read without the lock", 1e-6),
    ("MB read through the kernel", 1e-6),
    ("MB exact, through the kernel", 1e-6),
    ("MB another way", 1e-6),
    ("MB partly mapped, unguarded", 1e-6),
    ("MB partly mapped, written", 1e-6),
    ("MB partly mapped, hot", 1e-6),
    ("MB partly mapped, its turn", 1e-6),
    ("MB partly mapped, exact", 1e-6),
    ("MB through our copy, unguarded", 1e-6),
    ("MB through our copy, written", 1e-6),
    ("MB through our copy, hot", 1e-6),
    ("MB through our copy, its turn", 1e-6),
    ("MB through our copy, exact", 1e-6),
    ("MB whole in place, unguarded", 1e-6),
    ("MB whole in place, written", 1e-6),
    ("MB whole in place, hot", 1e-6),
    ("MB whole in place, its turn", 1e-6),
    ("MB whole in place, exact", 1e-6),
];

/// Ways a refresh reads a texture ([`path`]); the last three go by the
/// [`reason`] too.
pub(crate) const P_WATCHED: u8 = 0;
pub(crate) const P_LOCKLESS: u8 = 1;
pub(crate) const P_UNLOCKED: u8 = 2;
pub(crate) const P_EXACT_UNLOCKED: u8 = 3;
pub(crate) const P_OTHER: u8 = 4;
pub(crate) const P_PARTIAL: u8 = 5;
pub(crate) const P_SOFT: u8 = 6;
pub(crate) const P_WHOLE: u8 = 7;

/// Why the guards let a refresh read: they do not watch the texture, saw a
/// write, it is hot, its turn to be hashed, or an exact refresh.
pub(crate) const R_UNGUARDED: u8 = 0;
pub(crate) const R_WRITTEN: u8 = 1;
pub(crate) const R_HOT: u8 = 2;
pub(crate) const R_TURN: u8 = 3;
pub(crate) const R_EXACT: u8 = 4;

/// Refreshes that read at their turn ([`R_TURN`]) by the frame's number
/// modulo eight: how many, then bytes. Emptied by each line.
static TURNS: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];

/// Bytes read so far by each way and reason ([`bucket`]).
const BUCKETS: usize = 20;
static READ_BY: [AtomicU64; BUCKETS] = [const { AtomicU64::new(0) }; BUCKETS];

fn bucket(path: u8, reason: u8) -> usize {
    match path {
        P_PARTIAL | P_SOFT | P_WHOLE => 5 + usize::from(path - P_PARTIAL) * 5 + usize::from(reason.min(4)),
        _ => usize::from(path.min(P_OTHER)),
    }
}

/// The refresh under way on this thread reads its texture this way.
pub(crate) fn path(way: u8) {
    if on() {
        PATH.set(way);
    }
}

/// The guards let the refresh under way on this thread read for `why`; the
/// way is unknown yet.
pub(crate) fn reason(why: u8) {
    REASON.set(why);
    PATH.set(P_OTHER);
}

/// Running totals of texture refreshes, never emptied: microseconds on the
/// submitting thread, in refreshes that read, detiling; refreshes, those
/// that read, bytes read, first refreshes of a texture, bytes they read.
static TEXTURES: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

thread_local! {
    /// The refresh under way on this thread is its texture's first (nothing
    /// asked, hashed or read for it before): set by the refresh.
    pub(crate) static FIRST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PATH: std::cell::Cell<u8> = const { std::cell::Cell::new(P_OTHER) };
    static REASON: std::cell::Cell<u8> = const { std::cell::Cell::new(R_UNGUARDED) };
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
        READ_BY[bucket(PATH.get(), REASON.get())].fetch_add(read as u64, Relaxed);
        if REASON.get() == R_TURN {
            let at = (crate::frame::current() % 8) as usize;
            TURNS[at].fetch_add(1, Relaxed);
            TURNS[8 + at].fetch_add(read as u64, Relaxed);
        }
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
    let mut all = [0; N];
    let first = [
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
    ];
    all[..22].copy_from_slice(&first);
    for (to, from) in all[22..].iter_mut().zip(&READ_BY) {
        *to = from.load(Relaxed);
    }
    all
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
    let turns: [u64; 16] = std::array::from_fn(|i| TURNS[i].swap(0, Relaxed));
    let by: Vec<String> = (0..8).map(|i| format!("{} {:.0} MB", turns[i], turns[8 + i] as f64 / 1e6)).collect();
    tracing::info!(
        target: "miranda_gpu::slow_frames",
        "textures read at their turn, by the frame's number modulo 8 (MIRANDA_TURN_SPREAD={}): {}",
        if std::env::var("MIRANDA_TURN_SPREAD").is_ok_and(|v| v == "1") { "1" } else { "unset" },
        by.join(", ")
    );
}
