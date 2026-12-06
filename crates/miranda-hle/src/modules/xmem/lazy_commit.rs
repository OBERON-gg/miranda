//! The title's big pools of physical pages, committed when first touched
//! (`VICTORY_POOL_LAZY_COMMIT=1`; off by default: every page a view shows is
//! committed when the view is mapped, as before).
//!
//! Why: the title's stream pool is one section of 6,236 MB
//! (`XMemAllocatePhysicalPages`), and it maps views over all of it, so all
//! of it was committed, while the title's own count says it used at most
//! 3,645 MB in a run. The peak commit of the process was 31-32 GB on a PC of
//! 32 GB. A section made with `SEC_RESERVE` takes no commit until a page of
//! it is committed, and a page committed through one view is committed for
//! every view of the section; so here a view of a big section is mapped with
//! its pages still reserved, and the first access to one (a fault, taken by
//! the handler of `miranda_gpu`'s `watch`, [`fault`]) commits that 64 KiB
//! page and goes on. What touches a page with no exception to give us the
//! chance (the kernel's writes into title memory, our own view of the
//! section) commits it first ([`commit_range`], called by `miranda_gpu`
//! before such a touch). Pages stay committed once they are (as before: commit
//! is never taken back before the section goes).
//!
//! Which sections: those of at least `VICTORY_POOL_LAZY_MIN_MB` MB (1024
//! unless set). Below that the saving is small, and the small ones
//! (the title's 185 MB heap for 32-bit graphics memory) are read and opened
//! as host heaps by the GPU side, which want committed pages.
//!
//! What the handler may do: it runs in the first exception handler of the
//! process, on whatever thread faulted, and the faulting thread may hold any
//! lock. So it takes none and allocates nothing. It finds the page by
//! address in a table of atomics ([`TABLE`]: a word for each 64 KiB of
//! address space a view of such a section shows, made when the view is
//! mapped, cleared when it is unmapped), then checks with Windows that the
//! page is a reserved page of a view (`VirtualQuery`) before committing
//! it: committing a page that is committed already would change its
//! protection back to read-write, and the GPU side guards committed pages
//! read-only.
//!
//! What this does not cover: a call of the title into Windows that makes the
//! kernel read or write a reserved page of such a pool (a `WriteFile` from
//! pool memory, `recv` into it) fails, as a kernel write to any
//! page that is not there does. Reads of the file system into title memory
//! (`ReadFile`, `fread`, DirectStorage) are covered, and so are the title's
//! `VirtualQuery` and `VirtualProtect` (which then see committed pages).

use std::alloc::{Layout, alloc_zeroed, dealloc};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Once, OnceLock};

use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_MAPPED, MEM_RESERVE, MEMORY_BASIC_INFORMATION, PAGE_READWRITE, VirtualAlloc,
    VirtualQuery,
};

use super::PAGE;

/// Whether big pools are committed on first touch (`VICTORY_POOL_LAZY_COMMIT=1`).
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_POOL_LAZY_COMMIT").is_some_and(|v| v == "1"))
}

/// The smallest section committed on first touch, in MB, unless
/// `VICTORY_POOL_LAZY_MIN_MB` says another (0: all of them).
const DEFAULT_MIN_MB: usize = 1024;

/// [`DEFAULT_MIN_MB`], or the setting, in bytes.
fn min_from(setting: Option<&str>) -> usize {
    setting
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_MIN_MB)
        .saturating_mul(1 << 20)
}

fn min_bytes() -> usize {
    static MIN: OnceLock<usize> = OnceLock::new();
    *MIN.get_or_init(|| min_from(std::env::var("VICTORY_POOL_LAZY_MIN_MB").ok().as_deref()))
}

/// Whether a section of `size` bytes is committed on first touch, with the
/// switch `on` and the smallest size `min`.
fn qualifies(size: usize, on: bool, min: usize) -> bool {
    on && size >= min
}

/// Whether a new section of `size` bytes is committed on first touch. (Under
/// Wine sections are committed whole, and stay so.)
pub(super) fn wanted(size: usize) -> bool {
    !super::on_wine() && qualifies(size, on(), min_bytes())
}

/// The 64 KiB pages `[at, at + len)` touches, as page numbers (address over
/// [`PAGE`]); none for no bytes. Cut off at the end of the address space.
fn page_span(at: usize, len: usize) -> std::ops::Range<usize> {
    if len == 0 {
        return 0..0;
    }
    let first = (at / PAGE).min(MAX_PAGE);
    let last = at.saturating_add(len).div_ceil(PAGE).min(MAX_PAGE);
    first..last.max(first)
}

// What a page of address space is: of which section, and which of its
// pages. One word for each 64 KiB, in pieces of 4 GiB made when first
// needed, never freed (the title's views lie in a few GiB of address space).

/// Entries in a piece: the 64 KiB pages of 4 GiB.
const ENTRIES: usize = 1 << 16;
/// Pieces: 4 GiB each, to the end of the address space of a process (128 TiB).
const PIECES: usize = 1 << 15;
const MAX_PAGE: usize = PIECES * ENTRIES;

struct Table {
    pieces: [AtomicPtr<AtomicU64>; PIECES],
}

static TABLE: Table = Table {
    pieces: [const { AtomicPtr::new(std::ptr::null_mut()) }; PIECES],
};

/// An entry that holds something.
const LIVE: u64 = 1 << 63;

/// An entry: the section's slot ([`CORES`], 16 bits) and which page of it
/// (40 bits).
fn encode(slot: usize, index: usize) -> u64 {
    LIVE | (slot as u64 & 0xffff) << 40 | index as u64
}

/// `(slot, page of the section)`, if the entry holds something.
fn decode(entry: u64) -> Option<(usize, usize)> {
    if entry & LIVE == 0 {
        return None;
    }
    Some((
        (entry >> 40 & 0xffff) as usize,
        (entry & ((1 << 40) - 1)) as usize,
    ))
}

impl Table {
    /// The entry of page number `page`, if its piece exists.
    fn entry(&self, page: usize) -> Option<&AtomicU64> {
        let piece = self.pieces.get(page / ENTRIES)?.load(Ordering::Acquire);
        if piece.is_null() {
            return None;
        }
        // SAFETY: a piece made by `make`: `ENTRIES` words, never freed.
        unsafe { piece.add(page % ENTRIES).as_ref() }
    }

    /// The entry of page number `page`, its piece made if need be.
    fn make(&self, page: usize) -> Option<&AtomicU64> {
        let at = self.pieces.get(page / ENTRIES)?;
        let mut piece = at.load(Ordering::Acquire);
        if piece.is_null() {
            let layout = Layout::array::<AtomicU64>(ENTRIES).ok()?;
            // SAFETY: a layout of a size that is not 0; zero is an entry that holds nothing.
            let fresh = unsafe { alloc_zeroed(layout) }.cast::<AtomicU64>();
            if fresh.is_null() {
                return None;
            }
            piece = match at.compare_exchange(
                std::ptr::null_mut(),
                fresh,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => fresh,
                Err(other) => {
                    // SAFETY: made above, shown to no one.
                    unsafe { dealloc(fresh.cast(), layout) };
                    other
                }
            };
        }
        // SAFETY: a piece made here or by another call: `ENTRIES` words, never freed.
        unsafe { piece.add(page % ENTRIES).as_ref() }
    }

    /// The pages of `[base, base + len)` (whole 64 KiB pages) show pages
    /// `first..` of the section in `slot`, in order. False, with nothing
    /// left set, if they cannot be noted.
    fn set(&self, base: usize, len: usize, slot: usize, first: usize) -> bool {
        if !base.is_multiple_of(PAGE) || !len.is_multiple_of(PAGE) {
            return false;
        }
        let pages = page_span(base, len);
        if pages.len() != len / PAGE {
            return false;
        }
        for (k, page) in pages.enumerate() {
            let Some(entry) = self.make(page) else {
                self.clear(base, k * PAGE);
                return false;
            };
            entry.store(encode(slot, first + k), Ordering::Release);
        }
        true
    }

    fn clear(&self, base: usize, len: usize) {
        for page in page_span(base, len) {
            if let Some(entry) = self.entry(page) {
                entry.store(0, Ordering::Release);
            }
        }
    }

    /// What page number `page` shows.
    fn get(&self, page: usize) -> Option<(usize, usize)> {
        decode(self.entry(page)?.load(Ordering::Acquire))
    }

    /// Calls `f(page number, slot, page of the section)` for each page of
    /// `pages` that shows a page of a section, in order; whole pieces that
    /// were never made are passed over at once.
    fn each(&self, pages: std::ops::Range<usize>, mut f: impl FnMut(usize, usize, usize)) {
        let mut page = pages.start;
        while page < pages.end {
            let piece = page / ENTRIES;
            let next = ((piece + 1) * ENTRIES).min(pages.end);
            if self
                .pieces
                .get(piece)
                .is_some_and(|p| !p.load(Ordering::Acquire).is_null())
            {
                for page in page..next {
                    if let Some((slot, index)) = self.get(page) {
                        f(page, slot, index);
                    }
                }
            }
            page = next;
        }
    }
}

/// The addresses `[base, base + len)` show pages `first..` of the section in
/// `slot` from now on: a fault there is a first touch ([`fault`]). Before the
/// view is mapped. False if they cannot be noted (the caller commits the
/// pages at once, as before).
pub(super) fn register(base: usize, len: usize, slot: usize, first: usize) -> bool {
    TABLE.set(base, len, slot, first)
}

/// The addresses `[base, base + len)` show no section's pages any more.
pub(super) fn unregister(base: usize, len: usize) {
    TABLE.clear(base, len);
}

// What a section keeps for the handler: which of its pages are committed,
// and how many it committed itself. Never freed, so that the handler has no
// section to keep alive; a slot is not given twice.

struct Core {
    /// A bit per page: committed. The section's own books ([`super::Section::bits`]).
    bits: Box<[AtomicU64]>,
    pages: usize,
    /// Pages the handler and [`commit_range`] committed.
    committed: AtomicU64,
    /// Counts the times the section's pages were given back
    /// ([`forget_committed`]): a commit that began before one is not noted
    /// after it (see [`take_page`]).
    epoch: AtomicU64,
    /// The section's pages were given back once or more ([`forget_committed`]).
    again: AtomicBool,
    /// Pages of the section that a short view shows now (the books of
    /// [`super::Section::short`]): a fault of a recycled section's page with
    /// none is a touch through the title's one long view.
    short: AtomicUsize,
}

/// The most whole sections committed on first touch in one run.
const WHOLE_SLOTS: usize = 32;

/// The most chunks of pools ([`take_chunk_slots`]) in one run: 16 GiB of
/// chunks of 1 MB.
pub(super) const CHUNK_SLOTS: usize = 1 << 14;

/// All the slots: the whole sections' first, then the chunks'.
const SLOTS: usize = WHOLE_SLOTS + CHUNK_SLOTS;

static CORES: [OnceLock<Core>; SLOTS] = [const { OnceLock::new() }; SLOTS];
static NEXT: AtomicUsize = AtomicUsize::new(0);
static NEXT_CHUNK: AtomicUsize = AtomicUsize::new(WHOLE_SLOTS);

/// A slot for a section of `pages` pages; none once all are given out.
pub(super) fn take_slot(pages: usize) -> Option<usize> {
    let Ok(slot) = NEXT.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
        (n < WHOLE_SLOTS).then_some(n + 1)
    }) else {
        static SAID: Once = Once::new();
        SAID.call_once(|| tracing::warn!(slots = WHOLE_SLOTS, "pools committed on first touch: no slot left, this section is committed when mapped"));
        return None;
    };
    set_core(slot, pages);
    Some(slot)
}

fn set_core(slot: usize, pages: usize) {
    let core = Core {
        bits: (0..pages.div_ceil(64)).map(|_| AtomicU64::new(0)).collect(),
        pages,
        committed: AtomicU64::new(0),
        epoch: AtomicU64::new(0),
        again: AtomicBool::new(false),
        short: AtomicUsize::new(0),
    };
    let _ = CORES[slot].set(core);
}

/// Slots for `chunks` sections of a pool cut into chunks, `pages(k)` pages
/// the `k`th: all or none (`None` when too few are left), consecutive from
/// the returned one.
pub(super) fn take_chunk_slots(chunks: usize, pages: impl Fn(usize) -> usize) -> Option<usize> {
    let first = NEXT_CHUNK
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            (n + chunks <= SLOTS).then_some(n + chunks)
        })
        .ok()?;
    for k in 0..chunks {
        set_core(first + k, pages(k));
    }
    Some(first)
}

/// The pages of the section in `slot` are given back to the system, all of
/// them, and its books say none is committed: returns how many were. The
/// caller has put new pages (a new section's view) in place of the old
/// before this; a commit of the handler that began before is undone when it
/// ends ([`take_page`]).
pub(super) fn forget_committed(slot: usize) -> u64 {
    let Some(core) = CORES.get(slot).and_then(|c| c.get()) else {
        return 0;
    };
    let was = core
        .bits
        .iter()
        .map(|w| u64::from(w.swap(0, Ordering::AcqRel).count_ones()))
        .sum();
    core.again.store(true, Ordering::Relaxed);
    core.epoch.fetch_add(1, Ordering::SeqCst);
    was
}

/// The section in `slot` has `n` pages that a short view shows
/// ([`Core::short`]).
pub(super) fn set_short(slot: usize, n: usize) {
    if let Some(core) = CORES.get(slot).and_then(|c| c.get()) {
        core.short.store(n, Ordering::Relaxed);
    }
}

/// What [`bits`] says of a slot that was never given out.
static NO_BITS: [AtomicU64; 0] = [];

/// The bits of the section in `slot`: a page committed or not.
pub(super) fn bits(slot: usize) -> &'static [AtomicU64] {
    CORES
        .get(slot)
        .and_then(|c| c.get())
        .map_or(&NO_BITS[..], |c| &c.bits[..])
}

/// Pages the section in `slot` had committed by the handler or ahead of a
/// touch ([`commit_range`]).
pub(super) fn committed_pages(slot: usize) -> u64 {
    CORES
        .get(slot)
        .and_then(|c| c.get())
        .map_or(0, |c| c.committed.load(Ordering::Relaxed))
}

/// What is counted, since the start.
#[derive(Clone, Copy)]
enum Stat {
    /// Faults that committed a page, and of them those of code in the title's
    /// image, of our own copies, and writes.
    Faults,
    ByTitle,
    ByOurs,
    Writes,
    /// Pages those faults committed (a thread may find another's page done).
    Pages,
    /// Pages committed ahead of a touch with no exception, and the calls that
    /// committed any.
    RangePages,
    RangeCalls,
    /// Nanoseconds in the handler's work, commit included.
    Nanos,
    /// Pages found committed when the handler looked (by a way that does not
    /// keep the books), the pages the host would not commit, and faults at a
    /// page that was no reserved page of a view any more (unmapped meanwhile).
    Stale,
    Refused,
    Gone,
    /// Pages committed for the title's `VirtualProtect` calls, and those calls.
    ProtectPages,
    ProtectCalls,
    /// Pages committed through the section's own view of ours, by what asked
    /// ([`By`]), and the pages of the biggest call that committed some ahead.
    ByWrite,
    ByPage,
    ByMap,
    ByRange,
    ByView,
    BiggestRange,
}

const STATS: usize = 19;

static COUNTS: [AtomicU64; STATS] = [const { AtomicU64::new(0) }; STATS];

fn add(what: Stat, n: u64) {
    COUNTS[what as usize].fetch_add(n, Ordering::Relaxed);
}

/// What asked for pages to be committed through the section's own view of
/// ours, or a view of ours made for a write.
#[derive(Clone, Copy)]
pub(super) enum By {
    /// A DirectStorage write into pages.
    Write,
    /// A window on pages for DirectStorage to decode into.
    Page,
    /// A view noted in the books alone (nothing is committed for it here).
    Map,
    /// A read of the GPU side from such a view (nothing is committed for it here).
    Read,
    /// A commit ahead of a touch with no exception, for such a view.
    Range,
    /// A view of ours mapped for a write (`View::map`).
    View,
}

/// `pages` pages were committed by `who`.
pub(super) fn note_pages(who: By, pages: u64) {
    let stat = match who {
        By::Write => Stat::ByWrite,
        By::Page => Stat::ByPage,
        By::Map => Stat::ByMap,
        By::Read => return,
        By::Range => Stat::ByRange,
        By::View => Stat::ByView,
    };
    add(stat, pages);
}

/// What asked for a page to be committed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Asked {
    Fault,
    Range,
    /// The title's own `VirtualProtect` (a range of any size it gives).
    Protect,
}

/// What came of committing a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    /// Committed now.
    Committed,
    /// Committed already (and readable and writable: whether an access that
    /// faulted just before can be made again).
    Already(bool),
    /// Not a reserved page of a view any more.
    Gone,
    /// The host would not commit it.
    Refused,
}

/// Commits the 64 KiB page at `page` if it is a reserved page of a view; not
/// otherwise (a page committed is left as it is: committing it again would make
/// it read-write, and the GPU side may have made it read-only). No lock, no allocation.
fn commit_reserved(page: usize) -> Outcome {
    // SAFETY: plain data filled in by the query.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer of the right size.
    if unsafe { VirtualQuery(page as *const c_void, &mut info, size_of_val(&info)) } == 0 {
        return Outcome::Gone;
    }
    if info.State == MEM_COMMIT {
        return Outcome::Already(info.Protect == PAGE_READWRITE);
    }
    if info.State != MEM_RESERVE || info.Type != MEM_MAPPED {
        return Outcome::Gone;
    }
    for tries in 0..3 {
        // SAFETY: a reserved page of a view of a section of ours.
        if !unsafe { VirtualAlloc(page as *const c_void, PAGE, MEM_COMMIT, PAGE_READWRITE) }
            .is_null()
        {
            return Outcome::Committed;
        }
        // A host short of commit for a moment (the paging file grows): a
        // little later it may give it, where a refusal ends the title's thread.
        const NO_SYSTEM_RESOURCES: i32 = 1450;
        const COMMITMENT_LIMIT: i32 = 1455;
        if !matches!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(NO_SYSTEM_RESOURCES | COMMITMENT_LIMIT)
        ) {
            break;
        }
        if tries < 2 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    Outcome::Refused
}

/// Commits page `index` of `core`, which `page` (an address) shows, unless it is
/// committed: what [`commit_reserved`] says, with the books kept.
fn take_page(core: &Core, index: usize, page: usize, asked: Asked) -> Outcome {
    let (word, bit) = (&core.bits[index / 64], 1u64 << (index % 64));
    if word.load(Ordering::Acquire) & bit != 0 {
        return Outcome::Already(true);
    }
    let epoch = core.epoch.load(Ordering::SeqCst);
    // The system call is timed, by whom and whether the section was given
    // back once: what the first touches cost, and what a recycle costs the
    // threads that commit again, and which threads.
    let began = std::time::Instant::now();
    let outcome = commit_reserved(page);
    if outcome == Outcome::Committed {
        use miranda_gpu::blame::{Cat, note};
        note(
            match (
                core.again.load(Ordering::Relaxed),
                asked,
                core.short.load(Ordering::Relaxed) == 0,
            ) {
                (false, _, _) => Cat::CommitFirst,
                (_, Asked::Fault, true) => Cat::CommitFaultPiece,
                (_, Asked::Fault, false) => Cat::CommitFaultAlias,
                (_, Asked::Range, _) => Cat::CommitRange,
                (_, Asked::Protect, _) => Cat::CommitProtect,
            },
            began.elapsed().as_nanos() as u64,
        );
    }
    if matches!(outcome, Outcome::Committed | Outcome::Already(_)) {
        let was = word.fetch_or(bit, Ordering::AcqRel);
        if core.epoch.load(Ordering::SeqCst) != epoch {
            // The section's pages were given back while this one was
            // committed: what was committed is gone, and the bit is no truth.
            word.fetch_and(!bit, Ordering::AcqRel);
        } else if outcome == Outcome::Committed && was & bit == 0 {
            if core.again.load(Ordering::Relaxed) {
                use super::recycle::{Stat, count};
                count(
                    match (asked, core.short.load(Ordering::Relaxed) == 0) {
                        (Asked::Fault, true) => Stat::AgainFaultPiece,
                        (Asked::Fault, false) => Stat::AgainFaultAlias,
                        (Asked::Range, _) => Stat::AgainRange,
                        (Asked::Protect, _) => Stat::AgainProtect,
                    },
                    1,
                );
            }
            core.committed.fetch_add(1, Ordering::Relaxed);
            add(
                match asked {
                    Asked::Fault => Stat::Pages,
                    Asked::Range => Stat::RangePages,
                    Asked::Protect => Stat::ProtectPages,
                },
                1,
            );
        }
    }
    outcome
}

/// An access to `at` faulted (`how`: [`miranda_gpu::POOL_FAULT_WRITE`],
/// [`miranda_gpu::POOL_FAULT_OURS`]; `code`: where). If `at` is a page of a view
/// of a section committed on first touch that is not committed, it is, and the
/// access can be made again. Runs in the fault handler of `miranda_gpu`.
pub(super) fn fault(at: usize, code: usize, how: u32) -> bool {
    let Some((slot, index)) = TABLE.get(at / PAGE) else {
        return false;
    };
    let Some(core) = CORES.get(slot).and_then(|c| c.get()) else {
        return false;
    };
    // Committed already: a fault of another kind (a guard of the GPU side's).
    if index >= core.pages || core.bits[index / 64].load(Ordering::Acquire) >> (index % 64) & 1 != 0
    {
        return false;
    }
    let began = std::time::Instant::now();
    let outcome = take_page(core, index, at & !(PAGE - 1), Asked::Fault);
    add(Stat::Nanos, began.elapsed().as_nanos() as u64);
    match outcome {
        Outcome::Committed => {
            add(Stat::Faults, 1);
            if how & miranda_gpu::POOL_FAULT_WRITE != 0 {
                add(Stat::Writes, 1);
            }
            if how & miranda_gpu::POOL_FAULT_OURS != 0 {
                add(Stat::ByOurs, 1);
            } else if super::title_code(code) {
                add(Stat::ByTitle, 1);
            }
            true
        }
        // Committed by something else between the fault and the look: the
        // access can be made again if the page is plainly writable.
        Outcome::Already(writable) => {
            add(Stat::Stale, 1);
            writable
        }
        Outcome::Gone => {
            add(Stat::Gone, 1);
            false
        }
        Outcome::Refused => {
            add(Stat::Refused, 1);
            // Said once, from a thread that is about to be ended by it anyway
            // (the one place here that allocates).
            static SAID: Once = Once::new();
            SAID.call_once(|| {
                super::commit_refused(
                    PAGE,
                    "a page of a pool on first touch",
                    std::io::Error::last_os_error(),
                )
            });
            false
        }
    }
}

/// Commits the pages of such sections that `[at, at + len)` touches, which
/// are not committed yet: ahead of a touch that raises no exception (the
/// kernel's writes, our own views of the pages), and for the title's own
/// calls that ask about pages (`VirtualQuery`, `VirtualProtect`). One page
/// at a time; the caller is about to touch the whole range.
pub(super) fn commit_range(at: usize, len: usize) {
    commit_pages(at, len, Asked::Range);
}

/// [`commit_range`] for the title's `VirtualProtect`, counted apart: its range
/// may be as big as the title likes.
pub(super) fn commit_protected(at: usize, len: usize) {
    commit_pages(at, len, Asked::Protect);
}

fn commit_pages(at: usize, len: usize, asked: Asked) {
    if !armed() {
        return;
    }
    let mut got = 0u64;
    TABLE.each(page_span(at, len), |page, slot, index| {
        let Some(core) = CORES.get(slot).and_then(|c| c.get()) else {
            return;
        };
        if index < core.pages && take_page(core, index, page * PAGE, asked) == Outcome::Committed {
            got += 1;
        }
    });
    if got > 0 {
        COUNTS[Stat::BiggestRange as usize].fetch_max(got, Ordering::Relaxed);
        add(
            if asked == Asked::Protect {
                Stat::ProtectCalls
            } else {
                Stat::RangeCalls
            },
            1,
        );
    }
    // Pages of views in the books alone, which have no address of the host's in
    // the table: through the sections' own views.
    super::commit_soft(at, len);
}

/// Whether the page at `at` is noted as a page of a view of a section
/// committed on first touch (for tests of the books around it).
#[cfg(test)]
pub(super) fn noted(at: usize) -> bool {
    TABLE.get(at / PAGE).is_some()
}

static ARMED: AtomicBool = AtomicBool::new(false);

/// Whether a section committed on first touch was made: the hooks of the GPU
/// side are set.
pub(super) fn armed() -> bool {
    ARMED.load(Ordering::Acquire)
}

/// Tells the GPU side's fault handler and its touches of title memory about
/// pools committed on first touch, once, before the first such section has a
/// view.
pub(super) fn arm() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        miranda_gpu::use_pool_commit(miranda_gpu::PoolCommit { fault, commit: commit_range });
        ARMED.store(true, Ordering::Release);
        tracing::info!(
            min_mb = min_bytes() >> 20,
            "pools of physical pages of at least this size are committed when first touched (VICTORY_POOL_LAZY_COMMIT=1, VICTORY_POOL_LAZY_MIN_MB)"
        );
    });
}

/// What the memory line says of it, once a section is committed on first
/// touch.
pub(super) fn line() -> Option<String> {
    armed().then(|| {
        text(
            &std::array::from_fn(|i| COUNTS[i].load(Ordering::Relaxed)),
            miranda_gpu::hole_asks(),
            NEXT.load(Ordering::Relaxed),
            min_bytes() >> 20,
        )
    })
}

fn text(c: &[u64; STATS], holes: [u64; 3], sections: usize, min_mb: usize) -> String {
    let mb = |pages: u64| (pages * PAGE as u64) >> 20;
    let other = c[Stat::Faults as usize]
        .saturating_sub(c[Stat::ByTitle as usize] + c[Stat::ByOurs as usize]);
    format!(
        "pools committed on first touch (VICTORY_POOL_LAZY_COMMIT=1, sections of {min_mb} MB and over): {sections} sections; \
         {} pages ({} MB) committed by {} faults ({} of the title's code, {} of other code, {} of our own copies; {} writes), \
         {} more ({} MB) ahead of kernel calls and our own views in {} calls, {} found committed already, {} faults at pages no longer mapped, {} refused by the host; \
         {} more ({} MB) in {} calls of the title's VirtualProtect; \
         the guards asked Windows {} times about holes of views, found {} blocks filled, in {:.1} ms; \
         the pages committed through our own view of the sections: {} MB by DirectStorage writes, {} MB by windows for it to decode into, {} MB ahead of calls for views in the books alone, {} MB by views mapped for writes, {} MB when views were noted (none is meant); \
         the biggest call that committed pages ahead: {} pages; \
         {:.1} ms in the fault handler in all",
        c[Stat::Pages as usize],
        mb(c[Stat::Pages as usize]),
        c[Stat::Faults as usize],
        c[Stat::ByTitle as usize],
        other,
        c[Stat::ByOurs as usize],
        c[Stat::Writes as usize],
        c[Stat::RangePages as usize],
        mb(c[Stat::RangePages as usize]),
        c[Stat::RangeCalls as usize],
        c[Stat::Stale as usize],
        c[Stat::Gone as usize],
        c[Stat::Refused as usize],
        c[Stat::ProtectPages as usize],
        mb(c[Stat::ProtectPages as usize]),
        c[Stat::ProtectCalls as usize],
        holes[0],
        holes[1],
        holes[2] as f64 / 1e6,
        mb(c[Stat::ByWrite as usize]),
        mb(c[Stat::ByPage as usize]),
        mb(c[Stat::ByRange as usize]),
        mb(c[Stat::ByView as usize]),
        mb(c[Stat::ByMap as usize]),
        c[Stat::BiggestRange as usize],
        c[Stat::Nanos as usize] as f64 / 1e6,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Addresses past anything a process maps (2^46), for books that touch no memory.
    const FAR: usize = 1 << 46;

    #[test]
    fn only_big_sections_are_lazy_and_only_when_asked() {
        let mb = 1usize << 20;
        assert_eq!(min_from(None), 1024 * mb);
        assert_eq!(min_from(Some(" 2048 ")), 2048 * mb);
        assert_eq!(min_from(Some("0")), 0);
        assert_eq!(
            min_from(Some("many")),
            1024 * mb,
            "a setting that is no number is no setting"
        );
        let min = min_from(None);
        // The title's pager pool: 6,236 MB.
        assert!(qualifies(6236 * mb, true, min));
        assert!(qualifies(1024 * mb, true, min), "the smallest is included");
        assert!(!qualifies(1024 * mb - 1, true, min));
        // The 32-bit graphics heap: 185 MB.
        assert!(!qualifies(185 * mb, true, min));
        assert!(!qualifies(6236 * mb, false, min), "off: none");
        assert!(qualifies(PAGE, true, 0));
    }

    #[test]
    fn a_range_is_the_pages_it_touches() {
        assert_eq!(page_span(0, 0), 0..0);
        assert_eq!(page_span(5 * PAGE, 0), 0..0, "no bytes, no page");
        assert_eq!(page_span(0, 1), 0..1);
        assert_eq!(page_span(PAGE - 1, 1), 0..1);
        assert_eq!(page_span(PAGE - 1, 2), 0..2);
        assert_eq!(page_span(PAGE, PAGE), 1..2);
        assert_eq!(page_span(3 * PAGE + 7, 2 * PAGE), 3..6);
        // A length that is the title's, saturated: to the end of the address space, no further.
        assert_eq!(page_span(PAGE, usize::MAX), 1..MAX_PAGE);
        assert_eq!(page_span(usize::MAX - 5, 100), MAX_PAGE..MAX_PAGE);
    }

    #[test]
    fn an_entry_holds_a_slot_and_a_page() {
        assert_eq!(decode(0), None);
        assert_eq!(decode(encode(0, 0)), Some((0, 0)));
        assert_eq!(decode(encode(SLOTS - 1, 99_775)), Some((SLOTS - 1, 99_775)));
        assert_eq!(decode(encode(7, (1 << 40) - 1)), Some((7, (1 << 40) - 1)));
    }

    #[test]
    fn views_are_noted_by_address_and_forgotten() {
        let base = FAR + 3 * PAGE;
        assert!(register(base, 4 * PAGE, 5, 100));
        let at = |k: usize| TABLE.get((base + k * PAGE) / PAGE);
        assert_eq!((at(0), at(3)), (Some((5, 100)), Some((5, 103))));
        assert_eq!(TABLE.get((base - PAGE) / PAGE), None);
        assert_eq!(TABLE.get((base + 4 * PAGE) / PAGE), None);
        // Any address of a page is the page's.
        assert_eq!(TABLE.get((base + 2 * PAGE + 4095) / PAGE), Some((5, 102)));
        // Another view shows the same pages elsewhere.
        let other = FAR + 10 * PAGE;
        assert!(register(other, 2 * PAGE, 5, 101));
        assert_eq!(TABLE.get(other / PAGE), Some((5, 101)));
        // The middle of the first is unmapped: the rest stays.
        unregister(base + PAGE, 2 * PAGE);
        assert_eq!(
            (at(0), at(1), at(2), at(3)),
            (Some((5, 100)), None, None, Some((5, 103)))
        );
        unregister(base, 4 * PAGE);
        unregister(other, 2 * PAGE);
        assert_eq!((at(0), at(3), TABLE.get(other / PAGE)), (None, None, None));
        // What is not whole pages is not noted.
        assert!(!register(base + 1, PAGE, 5, 0));
        assert!(!register(base, PAGE + 1, 5, 0));
        assert_eq!(at(0), None);
    }

    #[test]
    fn a_view_across_the_end_of_a_piece_is_noted_whole() {
        // Pieces are 4 GiB: a view of 8 pages over the edge of two.
        let edge = FAR + (4 << 30);
        let base = edge - 3 * PAGE;
        assert!(register(base, 8 * PAGE, 2, 40));
        for k in 0..8 {
            assert_eq!(
                TABLE.get((base + k * PAGE) / PAGE),
                Some((2, 40 + k)),
                "page {k}"
            );
        }
        let mut seen = Vec::new();
        TABLE.each(base / PAGE - 2..base / PAGE + 10, |page, slot, index| {
            seen.push((page - base / PAGE, slot, index))
        });
        assert_eq!(seen, (0..8).map(|k| (k, 2, 40 + k)).collect::<Vec<_>>());
        unregister(base, 8 * PAGE);
        let mut left = 0;
        TABLE.each(base / PAGE..base / PAGE + 8, |_, _, _| left += 1);
        assert_eq!(left, 0);
    }

    #[test]
    fn a_huge_range_passes_over_pieces_nobody_made() {
        // The title's lengths are saturated: this must not walk 2^31 pages.
        let began = std::time::Instant::now();
        let mut seen = 0;
        TABLE.each(page_span(PAGE, usize::MAX), |_, _, _| seen += 1);
        assert!(
            began.elapsed() < std::time::Duration::from_secs(2),
            "{:?}",
            began.elapsed()
        );
        // (Other tests' views may be noted: none of these.)
        let _ = seen;
    }

    #[test]
    fn slots_have_their_own_bits() {
        let (a, b) = (
            take_slot(130).expect("a slot"),
            take_slot(1).expect("a slot"),
        );
        assert_ne!(a, b);
        assert_eq!((bits(a).len(), bits(b).len()), (3, 1));
        bits(a)[2].fetch_or(1 << 1, Ordering::AcqRel);
        assert_eq!(
            (
                bits(a)[2].load(Ordering::Acquire),
                bits(b)[0].load(Ordering::Acquire)
            ),
            (2, 0)
        );
        assert_eq!(committed_pages(a), 0);
        assert_eq!(bits(SLOTS).len(), 0, "no such slot, no bits");
    }

    #[test]
    fn the_line_says_what_was_committed_and_how() {
        let mut c = [0u64; STATS];
        c[Stat::Faults as usize] = 100;
        c[Stat::Pages as usize] = 100;
        c[Stat::ByTitle as usize] = 60;
        c[Stat::ByOurs as usize] = 30;
        c[Stat::Writes as usize] = 70;
        c[Stat::RangePages as usize] = 32;
        c[Stat::RangeCalls as usize] = 4;
        c[Stat::ProtectPages as usize] = 16;
        c[Stat::ProtectCalls as usize] = 2;
        c[Stat::ByWrite as usize] = 32;
        c[Stat::BiggestRange as usize] = 9;
        c[Stat::Nanos as usize] = 2_500_000;
        let line = text(&c, [3, 2, 1_500_000], 1, 1024);
        for part in [
            "sections of 1024 MB and over): 1 sections",
            "100 pages (6 MB) committed by 100 faults (60 of the title's code, 10 of other code, 30 of our own copies; 70 writes)",
            "32 more (2 MB) ahead of kernel calls and our own views in 4 calls",
            "16 more (1 MB) in 2 calls of the title's VirtualProtect",
            "the guards asked Windows 3 times about holes of views, found 2 blocks filled, in 1.5 ms",
            "2 MB by DirectStorage writes",
            "the biggest call that committed pages ahead: 9 pages",
            "2.5 ms in the fault handler",
        ] {
            assert!(line.contains(part), "{part}: {line}");
        }
    }

    #[test]
    fn chunk_slots_are_taken_together_and_given_back_all_at_once() {
        let first = take_chunk_slots(3, |k| [64, 130, 1][k]).expect("slots");
        assert!(first >= WHOLE_SLOTS);
        assert_eq!(
            (
                bits(first).len(),
                bits(first + 1).len(),
                bits(first + 2).len()
            ),
            (1, 3, 1)
        );
        bits(first + 1)[2].fetch_or(0b101, Ordering::AcqRel);
        bits(first + 1)[0].fetch_or(1, Ordering::AcqRel);
        set_short(first + 1, 4);
        assert!(CORES[first + 1].get().is_some_and(
            |c| !c.again.load(Ordering::Relaxed) && c.short.load(Ordering::Relaxed) == 4
        ));
        // Given back: the books say none is committed, how many were is told, and a
        // commit that began before it is no truth after it (the epoch).
        let epoch = CORES[first + 1]
            .get()
            .map(|c| c.epoch.load(Ordering::SeqCst))
            .unwrap_or(0);
        assert_eq!(forget_committed(first + 1), 3);
        assert!(
            bits(first + 1)
                .iter()
                .all(|w| w.load(Ordering::Acquire) == 0)
        );
        assert!(CORES[first + 1].get().is_some_and(
            |c| c.again.load(Ordering::Relaxed) && c.epoch.load(Ordering::SeqCst) == epoch + 1
        ));
        assert_eq!(forget_committed(first + 1), 0, "nothing left to give back");
        assert_eq!(forget_committed(SLOTS), 0, "no such slot");
        // Too many at once: none are taken.
        assert!(take_chunk_slots(CHUNK_SLOTS + 1, |_| 1).is_none());
        // An entry holds a chunk's slot, above the whole sections'.
        assert_eq!(decode(encode(first + 2, 7)), Some((first + 2, 7)));
    }
}
