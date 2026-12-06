//! Whether a page of the stream pool that no alias view shows is free
//! (`VICTORY_POOL_FREE_CHECK=1`; off by default; counts only, nothing here
//! changes what the layer does).
//!
//! Why: pages of the pool shown by two views or more (the title's one view
//! of the whole pool and an alias of one or a few pages) add up to the
//! title's own count of the pool in use, to the MB. So the unmapping of a
//! page's last alias looks like the title freeing it, and giving its commit
//! back there would need no hook in the title. Before anything is built on
//! that, these counts say whether such a page is really unused: when its
//! last alias goes, a fingerprint of its 64 KiB is kept; when an alias shows
//! it again, before the title can write through the new alias, it is taken
//! again. Changed: something wrote the page while no alias showed it (the
//! title through its whole-pool view, DirectStorage, the GPU side copying
//! back), so "no alias" is not "free". Unchanged and not all zeros, and still
//! unchanged when that alias goes: the title used the old bytes again, which
//! a page given back (and so zeroed) would have lost. DirectStorage writes
//! into pool pages are counted by what showed the page then.
//!
//! Only allocations of 1 GiB and more (the pool; cut into chunks, the books
//! are the pool's, not a chunk's). The fingerprints are taken
//! under the lock of the views' books, about 5 microseconds a page; the
//! time is counted and logged.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use super::{PAGE, Section};

/// Whether pages are checked (`VICTORY_POOL_FREE_CHECK=1`).
pub(super) fn on() -> bool {
    static ON: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("VICTORY_POOL_FREE_CHECK").is_some_and(|v| v == "1"));
    *ON
}

/// Whether freed pages are zeroed, as a page given back and committed
/// again would be (`VICTORY_POOL_FREE_ZERO=1`, with the check on; a picture
/// test, not a fix: what used a freed page's old bytes now sees zeros).
pub(super) fn zeroing() -> bool {
    static ON: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("VICTORY_POOL_FREE_ZERO").is_some_and(|v| v == "1"));
    on() && *ON
}

/// Whether a section is checked: the switch is on and it is the pool's size.
pub(super) fn checks(section: &Section) -> bool {
    on() && section.is_pool()
}

/// A page's 64 KiB, as a fingerprint and whether all of it is zero.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Print {
    hash: u64,
    zero: bool,
}

/// A fingerprint of `words` (four lanes, so it is not one long chain of
/// multiplications).
pub(super) fn print(words: &[u64]) -> Print {
    const K: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut lanes = [K, K ^ 1, K ^ 2, K ^ 3];
    let mut any = 0u64;
    let mut chunks = words.chunks_exact(4);
    for c in &mut chunks {
        for (lane, &w) in lanes.iter_mut().zip(c) {
            *lane = (*lane ^ w).wrapping_mul(K).rotate_left(29);
            any |= w;
        }
    }
    for &w in chunks.remainder() {
        lanes[0] = (lanes[0] ^ w).wrapping_mul(K).rotate_left(29);
        any |= w;
    }
    let hash = lanes.iter().fold(words.len() as u64, |h, &l| {
        (h ^ l).wrapping_mul(K).rotate_left(31)
    });
    Print {
        hash,
        zero: any == 0,
    }
}

/// The page's fingerprint, read through the section's own view; a page not
/// committed holds zeros. `None` where the section has no view of ours.
fn page_print(section: &Section, index: usize) -> Option<Print> {
    if index >= section.pages {
        return None;
    }
    let base = section.window_base()?;
    let bits = section.bits();
    if bits[index / 64].load(std::sync::atomic::Ordering::Acquire) >> (index % 64) & 1 == 0 {
        return Some(Print {
            hash: 0,
            zero: true,
        });
    }
    // SAFETY: a committed page of the section's view, which the section
    // holds; 64 KiB on a 64 KiB boundary is aligned for u64s. Others may
    // write it meanwhile, as on the console: a torn read only makes a
    // fingerprint that differs, which the counts then call "changed".
    let words =
        unsafe { std::slice::from_raw_parts((base + index * PAGE) as *const u64, PAGE / 8) };
    Some(print(words))
}

enum State {
    /// No alias shows it since `at`; its bytes then.
    Free { print: Print, at: Instant },
    /// An alias shows it again; its bytes then, whether they were those it
    /// had when it was freed (and not zero), whether they had changed, and
    /// whether DirectStorage wrote it since.
    Shown {
        print: Print,
        kept: bool,
        changed: bool,
        ds: bool,
    },
}

#[derive(Default)]
struct Book {
    pages: HashMap<(usize, usize), State>,
}

static BOOK: LazyLock<Mutex<Book>> = LazyLock::new(Default::default);

/// How long a page went without an alias, by bucket.
const GAPS: [(u128, &str); 8] = [
    (0, "under 1 ms"),
    (1, "1-10 ms"),
    (10, "10-100 ms"),
    (100, "0.1-1 s"),
    (1000, "1-10 s"),
    (10_000, "10-30 s"),
    (30_000, "30-60 s"),
    (60_000, "60 s and over"),
];

/// Chunk sizes, in pages, whose wholly free MB the line gives: what a pool
/// cut into sections of that size could give back now.
const CHUNKS: [(usize, &str); 4] = [(16, "1 MB"), (64, "4 MB"), (256, "16 MB"), (1024, "64 MB")];

/// The pages of the largest section checked.
static SECTION_PAGES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// For each of [`CHUNKS`], the pages in chunks of which every page is free.
pub(super) fn wholly_free(free: &[bool]) -> [usize; CHUNKS.len()] {
    CHUNKS.map(|(size, _)| {
        free.chunks_exact(size)
            .filter(|c| c.iter().all(|&f| f))
            .count()
            * size
    })
}

fn gap_class(ms: u128) -> usize {
    GAPS.iter().rposition(|&(from, _)| ms >= from).unwrap_or(0)
}

#[derive(Clone, Copy)]
enum C {
    /// Last aliases unmapped (pages freed, as it looks).
    Freed,
    /// Of those, pages all zero then.
    FreedZero,
    /// Pages shown by an alias again after being freed.
    Again,
    /// Of those, changed while freed.
    Changed,
    /// Unchanged, all zero.
    SameZero,
    /// Unchanged, not all zero.
    Same,
    /// Of `Same`, still unchanged when that alias went: with a DirectStorage
    /// write meanwhile (the same bytes loaded again), and without one (old
    /// bytes used again, or the page never used).
    Reused,
    ReusedNoDs,
    /// Pages zeroed when freed (`VICTORY_POOL_FREE_ZERO=1`).
    Zeroed,
    /// Of `Changed`, changed again before that alias went (written while shown).
    WrittenShown,
    /// Pages shown by an alias for the first time (none freed before).
    First,
    /// DirectStorage writes of pool pages: freed, shown, not yet aliased ever.
    DsFree,
    DsShown,
    DsNever,
    /// Nanoseconds spent taking fingerprints.
    Nanos,
    Prints,
}

const FIELDS: usize = C::Prints as usize + 1;
static COUNTS: [AtomicU64; FIELDS] = [const { AtomicU64::new(0) }; FIELDS];
/// Pages found changed and unchanged (not zero), by how long they were free.
static CHANGED_GAP: [AtomicU64; GAPS.len()] = [const { AtomicU64::new(0) }; GAPS.len()];
static SAME_GAP: [AtomicU64; GAPS.len()] = [const { AtomicU64::new(0) }; GAPS.len()];

fn add(c: C, n: u64) {
    COUNTS[c as usize].fetch_add(n, Relaxed);
}

fn get(c: C) -> u64 {
    COUNTS[c as usize].load(Relaxed)
}

fn timed_print(section: &Section, index: usize) -> Option<Print> {
    SECTION_PAGES.fetch_max(section.group_pages, Relaxed);
    let t = Instant::now();
    let p = page_print(section, index);
    add(C::Nanos, t.elapsed().as_nanos() as u64);
    add(C::Prints, 1);
    p
}

/// The last alias of page `index` of `section` was unmapped. Called under
/// the lock of the views' books.
///
/// `shown_at`: the addresses that still show it (the title's whole-pool
/// view), told of the write when pages are zeroed.
pub(super) fn freed(section: &Section, index: usize, shown_at: &[usize]) {
    let key = section.pool_key(index);
    let Some(mut print) = timed_print(section, index) else {
        return;
    };
    let mut book = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(State::Shown {
        print: then,
        kept,
        changed,
        ds,
    }) = book.pages.get(&key)
    {
        if *then == print && *kept {
            add(if *ds { C::Reused } else { C::ReusedNoDs }, 1);
        } else if *then != print && *changed {
            add(C::WrittenShown, 1);
        }
    }
    add(C::Freed, 1);
    if print.zero {
        add(C::FreedZero, 1);
    } else if zeroing() && zero_page(section, index) {
        add(C::Zeroed, 1);
        print = timed_print(section, index).unwrap_or(print);
        TELL.lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend_from_slice(shown_at);
    }
    book.pages.insert(
        key,
        State::Free {
            print,
            at: Instant::now(),
        },
    );
}

/// Addresses of zeroed pages the GPU side is to be told of, outside the
/// views' lock (it must not be called under it): told at the next line,
/// every five seconds; a freed page is not shown again for 30 s and more.
static TELL: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Zeroes a committed page through the section's own view.
fn zero_page(section: &Section, index: usize) -> bool {
    let Some(base) = section.window_base() else {
        return false;
    };
    let bits = section.bits();
    if bits[index / 64].load(std::sync::atomic::Ordering::Acquire) >> (index % 64) & 1 == 0 {
        return false;
    }
    // SAFETY: a committed page of the section's view, which the section holds.
    unsafe { std::ptr::write_bytes((base + index * PAGE) as *mut u8, 0, PAGE) };
    true
}

/// An alias shows page `index` of `section` and none did just before.
/// Called under the lock of the views' books, before the title can write
/// through the new alias.
pub(super) fn shown(section: &Section, index: usize) {
    let key = section.pool_key(index);
    let Some(print) = timed_print(section, index) else {
        return;
    };
    let mut book = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    let (kept, changed) = match book.pages.get(&key) {
        Some(State::Free { print: then, at }) => {
            add(C::Again, 1);
            let gap = gap_class(at.elapsed().as_millis());
            if *then != print {
                add(C::Changed, 1);
                CHANGED_GAP[gap].fetch_add(1, Relaxed);
                (false, true)
            } else if print.zero {
                add(C::SameZero, 1);
                (false, false)
            } else {
                add(C::Same, 1);
                SAME_GAP[gap].fetch_add(1, Relaxed);
                (true, false)
            }
        }
        // Shown already (another alias came first and our books lost the
        // order): nothing to say.
        Some(State::Shown { .. }) => return,
        None => {
            add(C::First, 1);
            (false, false)
        }
    };
    book.pages.insert(
        key,
        State::Shown {
            print,
            kept,
            changed,
            ds: false,
        },
    );
}

/// DirectStorage writes pages `index..index + n` of `section`.
pub(super) fn written(section: &Section, index: usize, n: usize) {
    if !checks(section) {
        return;
    }
    let mut book = BOOK.lock().unwrap_or_else(|e| e.into_inner());
    for p in index..index + n {
        match book.pages.get_mut(&section.pool_key(p)) {
            Some(State::Free { .. }) => add(C::DsFree, 1),
            Some(State::Shown { ds, .. }) => {
                *ds = true;
                add(C::DsShown, 1);
            }
            None => add(C::DsNever, 1),
        }
    }
}

/// What the memory line says, if the switch is on.
pub(super) fn line() -> Option<String> {
    if !on() {
        return None;
    }
    let tell = std::mem::take(&mut *TELL.lock().unwrap_or_else(|e| e.into_inner()));
    for at in tell {
        victory_gpu::title_memory_written(at, PAGE, true);
    }
    // A page is free here when its last alias went and none shows it yet;
    // one never aliased is not (it may be about to be).
    let (free_now, chunks) = {
        let book = BOOK.lock().unwrap_or_else(|e| e.into_inner());
        let id = book.pages.keys().next().map_or(0, |k| k.0);
        let free: Vec<bool> = (0..SECTION_PAGES.load(Relaxed))
            .map(|p| matches!(book.pages.get(&(id, p)), Some(State::Free { .. })))
            .collect();
        (free.iter().filter(|&&f| f).count(), wholly_free(&free))
    };
    let chunks = CHUNKS
        .iter()
        .zip(chunks)
        .map(|(&(_, name), pages)| format!("{name} {} MB", (pages * PAGE) >> 20))
        .collect::<Vec<_>>()
        .join(", ");
    let gaps = |of: &[AtomicU64; GAPS.len()]| {
        GAPS.iter()
            .zip(of)
            .map(|(&(_, name), n)| format!("{name} {}", n.load(Relaxed)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let prints = get(C::Prints).max(1);
    Some(format!(
        "memory pools, are pool pages with no alias free (VICTORY_POOL_FREE_CHECK): last aliases unmapped {} pages ({} of them all zero), {} pages ({} MB) without an alias now, in wholly free chunks of {chunks}; \
         shown again {}: changed while without an alias {}, unchanged all zero {}, unchanged with bytes {}; \
         of those unchanged with bytes, still unchanged when that alias went: with a DirectStorage write meanwhile (the same bytes loaded again) {}, without one (old bytes used again, or never used) {}; zeroed when freed {}; of those changed, changed again while shown {}; \
         shown by an alias for the first time {}; \
         changed, by time without an alias: {}; unchanged with bytes, by time without an alias: {}; \
         DirectStorage writes of pool pages, by what showed the page: without an alias {}, an alias {}, never aliased yet {}; \
         fingerprints {} taking {} ms in all ({} us each)",
        get(C::Freed),
        get(C::FreedZero),
        free_now,
        (free_now * PAGE) >> 20,
        get(C::Again),
        get(C::Changed),
        get(C::SameZero),
        get(C::Same),
        get(C::Reused),
        get(C::ReusedNoDs),
        get(C::Zeroed),
        get(C::WrittenShown),
        get(C::First),
        gaps(&CHANGED_GAP),
        gaps(&SAME_GAP),
        get(C::DsFree),
        get(C::DsShown),
        get(C::DsNever),
        get(C::Prints),
        get(C::Nanos) / 1_000_000,
        get(C::Nanos) / prints / 1000,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprints_tell_pages_apart() {
        let zeros = vec![0u64; PAGE / 8];
        let mut one = zeros.clone();
        one[4097] = 1;
        let mut other = zeros.clone();
        other[4098] = 1;
        let (z, a, b) = (print(&zeros), print(&one), print(&other));
        assert!(z.zero && !a.zero && !b.zero);
        assert_ne!(a, b, "the same word at another place differs");
        assert_ne!(z, a);
        assert_eq!(a, print(&one.clone()), "the same bytes, the same print");
        // A remainder past the four lanes counts too.
        assert_ne!(print(&[0, 0, 0, 0, 1]), print(&[0, 0, 0, 0, 2]));
        assert!(print(&[]).zero);
    }

    #[test]
    fn gaps_are_bucketed() {
        assert_eq!(GAPS[gap_class(0)].1, "under 1 ms");
        assert_eq!(GAPS[gap_class(9)].1, "1-10 ms");
        assert_eq!(GAPS[gap_class(10)].1, "10-100 ms");
        assert_eq!(GAPS[gap_class(999)].1, "0.1-1 s");
        assert_eq!(GAPS[gap_class(5000)].1, "1-10 s");
        assert_eq!(GAPS[gap_class(10_000)].1, "10-30 s");
        assert_eq!(GAPS[gap_class(45_000)].1, "30-60 s");
        assert_eq!(GAPS[gap_class(1 << 40)].1, "60 s and over");
    }

    #[test]
    fn wholly_free_chunks_are_counted() {
        // 2048 pages: the first 1024 free, then 64 free pages at 1100..1164,
        // which hold three whole 16-page chunks (1104..1152) and no larger.
        let mut free = vec![false; 2048];
        free[..1024].fill(true);
        free[1100..1164].fill(true);
        let [mb1, mb4, mb16, mb64] = wholly_free(&free);
        assert_eq!(mb64, 1024);
        assert_eq!(mb16, 1024);
        assert_eq!(mb4, 1024, "1100..1164 holds no whole 64-page chunk");
        assert_eq!(mb1, 1024 + 48);
    }
}
