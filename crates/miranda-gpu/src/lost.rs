//! Which draws and dispatches were dropped because their host pipeline was
//! not made yet, and which of them did not run afterwards
//! (`MIRANDA_LOST_WORK=1`; off by default). It only looks and logs: nothing
//! it knows changes what is drawn.
//!
//! `crate::pipeline`'s `make` drops a draw or dispatch whose pipeline is not
//! ready within its budget. Most draws come again in the next frame; what the
//! title does once does not. The frame line counts all drops together (some
//! 310 a frame in good runs too, most of them for other reasons), which does
//! not tell the two apart.
//!
//! A piece of work is its pipeline, its kind, its targets (resource, size and
//! format), its depth target and its first viewport. One that has not run
//! [`LOST_AFTER_MS`] after its last drop is said, once ("not run since"), and
//! said again if it runs after all within [`WATCH_MS`] of that drop.
//!
//! What it cannot tell:
//! - "Not run since" is not proof of a fault: the title may not have wanted
//!   it again, or has a new texture for the same purpose.
//! - "Ran later" is not proof that nothing was lost: one of several draws
//!   into the same place may have been the one dropped. So each dropped
//!   dispatch (whose targets are not known here) and each dropped character
//!   bake is also said on its own, as it happens.
//! - Work dropped for any other reason is not here.
//!
//! Draws of pipelines with work waited for take a lock, so it costs some time
//! while pipelines are late: runs compared with each other must all have it
//! on, or all off.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

/// How long after its last drop a piece of work that has not run is said.
const LOST_AFTER_MS: u64 = 10_000;
/// How long after its last drop a piece of work is looked out for.
const WATCH_MS: u64 = 60_000;
/// The most pieces of work kept, and the most lines of each kind; what is
/// over them is counted in the summary.
const MOST_WORKS: usize = 20_000;
const MOST_LINES: u64 = 2_000;

/// Whether the log is on (`MIRANDA_LOST_WORK=1`).
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MIRANDA_LOST_WORK").is_some_and(|v| v == "1"))
}

/// A target: the title's resource, its width, height and format (0 if not
/// known).
pub(crate) type Target = (usize, u64, u32, u32);

/// What a piece of work is known by.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) struct Work {
    /// The address of its pipeline's counter (kept alive by [`Entry`]).
    pipeline: usize,
    kind: &'static str,
    targets: Vec<Target>,
    depth: usize,
    viewport: [i32; 4],
}

impl Work {
    pub(crate) fn new(
        waited: &Arc<AtomicU32>,
        kind: &'static str,
        targets: Vec<Target>,
        depth: usize,
        viewport: [i32; 4],
    ) -> Self {
        Self { pipeline: Arc::as_ptr(waited) as usize, kind, targets, depth, viewport }
    }

    fn text(&self) -> String {
        let targets: Vec<String> =
            self.targets.iter().map(|(at, w, h, format)| format!("{w}x{h} f{format} {at:#x}")).collect();
        format!(
            "{} into [{}]{} viewport {:?}",
            self.kind,
            targets.join(", "),
            if self.depth == 0 { "" } else { " with depth" },
            self.viewport
        )
    }
}

struct Entry {
    /// Its pipeline's count of works looked out for: one is this one's while
    /// `waiting`.
    waited: Arc<AtomicU32>,
    shaders: String,
    first_frame: u64,
    last_frame: u64,
    last_ms: u64,
    drops: u64,
    waiting: bool,
    said: bool,
}

/// What was dropped, and what became of it.
#[derive(Default)]
struct Book {
    works: HashMap<Work, Entry>,
    /// Since the start: drops, drops over [`MOST_WORKS`], works that ran
    /// after their last drop, works said as not run since, and of those the
    /// ones that ran after all.
    drops: u64,
    over: u64,
    ran: u64,
    lost: u64,
    ran_after_all: u64,
}

impl Book {
    fn dropped(&mut self, work: Work, waited: &Arc<AtomicU32>, shaders: impl FnOnce() -> String, frame: u64, ms: u64) {
        self.drops += 1;
        if let Some(e) = self.works.get_mut(&work) {
            e.drops += 1;
            e.last_frame = frame;
            e.last_ms = ms;
            if !e.waiting {
                e.waiting = true;
                e.said = false;
                e.waited.fetch_add(1, Relaxed);
            }
            return;
        }
        if self.works.len() >= MOST_WORKS {
            self.over += 1;
            return;
        }
        waited.fetch_add(1, Relaxed);
        let entry = Entry {
            waited: waited.clone(),
            shaders: shaders(),
            first_frame: frame,
            last_frame: frame,
            last_ms: ms,
            drops: 1,
            waiting: true,
            said: false,
        };
        self.works.insert(work, entry);
    }

    /// `work` ran: the entry, if it was said as not run since.
    fn ran(&mut self, work: &Work) -> Option<&Entry> {
        let e = self.works.get_mut(work)?;
        if !e.waiting {
            return None;
        }
        e.waiting = false;
        e.waited.fetch_sub(1, Relaxed);
        self.ran += 1;
        if !e.said {
            return None;
        }
        self.ran_after_all += 1;
        Some(e)
    }

    /// The works to say now as not run since their last drop; those looked
    /// out for long enough are looked out for no more.
    fn settle(&mut self, ms: u64) -> Vec<(&Work, &Entry)> {
        let mut now = Vec::new();
        for (work, e) in &mut self.works {
            if !e.waiting {
                continue;
            }
            let since = ms.saturating_sub(e.last_ms);
            if since >= LOST_AFTER_MS && !e.said {
                e.said = true;
                self.lost += 1;
                now.push(work.clone());
            }
            if since >= WATCH_MS {
                e.waiting = false;
                e.waited.fetch_sub(1, Relaxed);
            }
        }
        now.iter().filter_map(|w| self.works.get_key_value(w)).collect()
    }

    fn waiting(&self) -> usize {
        self.works.values().filter(|e| e.waiting).count()
    }
}

static BOOK: Mutex<Option<Book>> = Mutex::new(None);
/// What a single drop of a character bake is said as ([`dropped`]).
pub(crate) const BAKE: &str = "a character bake";

/// Lines said and left out: of works not run since, of single dispatches and
/// of single character bakes. The last two each have their own limit: in run
/// L1 (2026-11-28) the dispatches had used up a common one, so it could not
/// say whether a bake was dropped.
static LINES: [[std::sync::atomic::AtomicU64; 2]; 3] =
    [const { [const { std::sync::atomic::AtomicU64::new(0) }; 2] }; 3];

/// Which of [`LINES`] a single drop said as `what` is of.
fn single_kind(what: &str) -> usize {
    if what == BAKE { 2 } else { 1 }
}

/// Whether another line of `kind` may be said (counted either way).
fn line(kind: usize) -> bool {
    let ok = LINES[kind][0].load(Relaxed) < MOST_LINES;
    LINES[kind][usize::from(!ok)].fetch_add(1, Relaxed);
    ok
}

fn now_ms() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64
}

/// `work` was dropped: its pipeline, whose count of works looked out for is
/// `waited`, was not made yet. `single`: what to call it if this drop is said
/// on its own.
pub(crate) fn dropped(work: Work, waited: &Arc<AtomicU32>, shaders: impl Fn() -> String, single: Option<&str>) {
    let frame = crate::frame::current();
    if let Some(what) = single
        && line(single_kind(what))
    {
        tracing::info!(frame, what, shaders = shaders(), work = work.text(), "dropped, its pipeline not made yet (MIRANDA_LOST_WORK)");
    }
    let mut book = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    book.get_or_insert_with(Book::default).dropped(work, waited, shaders, frame, now_ms());
}

/// `work`, of a pipeline with works looked out for, ran.
pub(crate) fn ran(work: &Work) {
    let mut book = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(book) = book.as_mut() else { return };
    if let Some(e) = book.ran(work)
        && line(0)
    {
        tracing::info!(
            frame = crate::frame::current(),
            last_drop = e.last_frame,
            shaders = e.shaders,
            work = work.text(),
            "ran after all, after it was said as not run since (MIRANDA_LOST_WORK)"
        );
    }
}

/// Once a second: the works not run since their last drop, and every ten
/// seconds a summary, also when nothing was dropped.
pub(crate) fn report() {
    if !on() {
        return;
    }
    static SAID_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);
    let ms = now_ms();
    let mut book = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    let book = book.get_or_insert_with(Book::default);
    for (work, e) in book.settle(ms) {
        if line(0) {
            tracing::info!(
                first_drop = e.first_frame,
                last_drop = e.last_frame,
                drops = e.drops,
                shaders = e.shaders,
                work = work.text(),
                "dropped, its pipeline not made yet, and not run since (MIRANDA_LOST_WORK)"
            );
        }
    }
    let last = SAID_MS.load(Relaxed);
    if last != u64::MAX && ms < last + 10_000 {
        return;
    }
    SAID_MS.store(ms, Relaxed);
    let [works, dispatches, bakes] = [0, 1, 2].map(|kind| [0, 1].map(|n: usize| LINES[kind][n].load(Relaxed)));
    tracing::info!(
        drops = book.drops,
        dispatch_drops = dispatches[0] + dispatches[1],
        bake_drops = bakes[0] + bakes[1],
        works = book.works.len(),
        waiting = book.waiting(),
        ran_later = book.ran,
        not_run_since = book.lost,
        of_them_ran_after_all = book.ran_after_all,
        lines_left_out = works[1] + dispatches[1] + bakes[1],
        drops_not_kept = book.over,
        "work dropped because its pipeline was not made yet, since the start (MIRANDA_LOST_WORK=1)"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// However many dispatches are dropped, the bakes keep their lines.
    #[test]
    fn dispatches_do_not_use_up_the_lines_of_bakes() {
        assert_ne!(single_kind("a dispatch"), single_kind(BAKE));
        let bakes = single_kind(BAKE);
        while line(single_kind("a dispatch")) {}
        assert!(LINES[single_kind("a dispatch")][1].load(Relaxed) >= 1);
        assert!(line(bakes));
        assert_eq!(LINES[bakes][1].load(Relaxed), 0);
    }

    fn work(waited: &Arc<AtomicU32>, target: usize) -> Work {
        Work::new(waited, "draw", vec![(target, 512, 512, 28)], 0, [0, 0, 512, 512])
    }

    fn drop_it(book: &mut Book, waited: &Arc<AtomicU32>, target: usize, ms: u64) {
        book.dropped(work(waited, target), waited, || "pixel abc".into(), ms / 10, ms);
    }

    /// Another target of the same pipeline running does not make up for the
    /// one that was dropped.
    #[test]
    fn work_is_told_apart_by_its_target() {
        let (mut book, waited) = (Book::default(), Arc::new(AtomicU32::new(0)));
        drop_it(&mut book, &waited, 1, 0);
        drop_it(&mut book, &waited, 2, 0);
        assert_eq!(waited.load(Relaxed), 2);
        assert!(book.ran(&work(&waited, 2)).is_none());
        assert_eq!((waited.load(Relaxed), book.ran, book.waiting()), (1, 1, 1));
        let lost = book.settle(LOST_AFTER_MS);
        assert_eq!(lost.len(), 1);
        assert_eq!(lost[0].0, &work(&waited, 1));
        assert_eq!(lost[0].1.drops, 1);
    }

    /// Said once, only so long after the last drop, and again if it runs
    /// after all.
    #[test]
    fn work_not_run_since_is_said_once_and_when_it_runs_after_all() {
        let (mut book, waited) = (Book::default(), Arc::new(AtomicU32::new(0)));
        drop_it(&mut book, &waited, 1, 0);
        drop_it(&mut book, &waited, 1, 5_000);
        assert!(book.settle(LOST_AFTER_MS).is_empty(), "its last drop was at 5 s");
        assert_eq!(book.settle(5_000 + LOST_AFTER_MS).len(), 1);
        assert!(book.settle(6_000 + LOST_AFTER_MS).is_empty(), "said once");
        assert_eq!(book.ran(&work(&waited, 1)).map(|e| e.drops), Some(2));
        assert_eq!((book.lost, book.ran_after_all, waited.load(Relaxed)), (1, 1, 0));
        // Dropped anew: looked out for, and said, anew.
        drop_it(&mut book, &waited, 1, 40_000);
        assert_eq!(waited.load(Relaxed), 1);
        assert_eq!(book.settle(40_000 + LOST_AFTER_MS).len(), 1);
        assert_eq!(book.lost, 2);
    }

    /// Work is not looked out for for ever, and the pipeline's count comes
    /// back to 0, so its draws take no lock any more.
    #[test]
    fn work_is_looked_out_for_only_so_long() {
        let (mut book, waited) = (Book::default(), Arc::new(AtomicU32::new(0)));
        drop_it(&mut book, &waited, 1, 0);
        assert_eq!(book.settle(WATCH_MS).len(), 1, "said, if it was not yet");
        assert_eq!((waited.load(Relaxed), book.waiting()), (0, 0));
        assert!(book.ran(&work(&waited, 1)).is_none());
        assert_eq!((waited.load(Relaxed), book.ran), (0, 0));
    }

    /// Work that was never dropped is nothing to the book.
    #[test]
    fn work_that_was_not_dropped_is_not_kept() {
        let (mut book, waited) = (Book::default(), Arc::new(AtomicU32::new(0)));
        assert!(book.ran(&work(&waited, 1)).is_none());
        assert!(book.settle(WATCH_MS).is_empty());
        assert_eq!((book.drops, book.ran, book.lost, waited.load(Relaxed)), (0, 0, 0, 0));
    }
}
