//! Who waits, and for what, when the runtime changes what title memory shows
//! (`MIRANDA_POOL_RECYCLE=1`, `MIRANDA_MEMORY_POOLS=1`): counts, milliseconds,
//! the longest and bytes by cause, and, for each, the threads that paid most.
//!
//! What is counted is what a run of the title with the pool recycled in
//! chunks may cost the frames that a run with it in one section does not: a
//! thread blocked on the runtime's locks while the recycler holds or wants
//! them, a read of title memory in place that was refused for the same
//! reason, a page committed again after its chunk was given back (in the
//! system call, and by whom), views of ours made again, DirectStorage's
//! writes through a buffer, and the parts of a swap. Each is a few atomic
//! additions where it happens, and only where a thread would have waited or
//! a call was made that is not made without recycling, so a run that does not
//! recycle shows the same figures for what it waits for in any case (the
//! views' lock, the mapping lock), to compare.
//!
//! Safe to call from the fault handler: no allocation, no lock; a thread
//! unknown to the table of 64 is counted in the totals only.

use std::cell::Cell;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

/// What is counted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
pub enum Cat {
    /// Blocked on the runtime's lock of its views: the recycler's own wait;
    /// another thread's wait while a pass was under way or wanted its locks;
    /// any other wait.
    PhysicalRecycler,
    PhysicalBehind,
    PhysicalOther,
    /// The same for the lock a change of mapping takes alone
    /// ([`crate::title_memory_remapping`]).
    MapWriteRecycler,
    MapWriteBehind,
    MapWriteOther,
    /// A read of title memory in place that had to wait for it
    /// ([`crate::title_memory_reading`]).
    MapReadBehind,
    MapReadOther,
    /// A read in place that was refused at once, to be done the other way
    /// (`title_memory_reading_now`): a count only.
    MapRefusedBehind,
    MapRefusedOther,
    /// The system call that committed a page of a recycled chunk again, by
    /// what asked: a fault through the title's long view, through an alias
    /// view, a commit ahead of a touch with no exception (the GPU side's
    /// reads and writes, the kernel's), the title's `VirtualProtect`,
    /// DirectStorage's write, its window, anything else.
    CommitFaultPiece,
    CommitFaultAlias,
    CommitRange,
    CommitProtect,
    CommitWrite,
    CommitPage,
    CommitOther,
    /// The same system call for a page of a section that was never given
    /// back: with a pool committed on first touch, what the first touches
    /// cost (and, without, what the commit when a window is made costs).
    CommitFirst,
    /// Our own view of a whole chunk made (the section's window); the GPU
    /// side's view of a whole section made beside the title's.
    WindowMade,
    BesideMade,
    /// A write beside the title's view that could not be made because the
    /// range lies in more than one section (bytes: the range).
    BesideScattered,
    /// DirectStorage's request written through a buffer and copied in
    /// (bytes, and the time of the buffer and the copy).
    DsBuffer,
    /// Why a DirectStorage request had no window: its pages lie in more than
    /// one chunk of a pool (bytes: the request), or are not consecutive pages of
    /// one section.
    DsSpanning,
    DsSplit,
    /// The title's `VirtualQuery` and `VirtualProtect`, as the runtime's
    /// hooks answer them.
    HookQuery,
    HookProtect,
    /// The parts of a swap: a new section made, the views of the title
    /// remapped and the GPU side told (these with the locks held); then, with
    /// none held, our window unmapped, the GPU side let go of the old
    /// section, the old handle closed (the commit goes back there).
    SwapCreate,
    SwapRemap,
    SwapWindow,
    SwapGpu,
    SwapClose,
    SwapGone,
}

/// How many causes there are.
pub const CATS: usize = 32;

const _: () = assert!(Cat::SwapGone as usize + 1 == CATS);

/// Count, nanoseconds, the longest, bytes: since the start.
static TOTAL: [[AtomicU64; 4]; CATS] = [const { [const { AtomicU64::new(0) }; 4] }; CATS];

struct Slot {
    tid: AtomicU32,
    /// Count and nanoseconds by cause.
    by: [[AtomicU64; 2]; CATS],
}

impl Slot {
    const fn new() -> Slot {
        Slot {
            tid: AtomicU32::new(0),
            by: [const { [const { AtomicU64::new(0) }; 2] }; CATS],
        }
    }
}

const SLOTS: usize = 64;

static THREADS: [Slot; SLOTS] = [const { Slot::new() }; SLOTS];

/// The calling thread's place in the table (made when first asked for), or
/// none if the table is full.
fn slot() -> Option<&'static Slot> {
    // SAFETY: plain call, no arguments.
    let tid = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    for step in 0..SLOTS {
        let at = &THREADS[(tid as usize + step) % SLOTS];
        match at.tid.load(Relaxed) {
            t if t == tid => return Some(at),
            0 => {
                if at.tid.compare_exchange(0, tid, Relaxed, Relaxed).is_ok() {
                    return Some(at);
                }
                if at.tid.load(Relaxed) == tid {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

/// `cat` happened once, and took `ns` nanoseconds on this thread.
pub fn note(cat: Cat, ns: u64) {
    let total = &TOTAL[cat as usize];
    total[0].fetch_add(1, Relaxed);
    total[1].fetch_add(ns, Relaxed);
    total[2].fetch_max(ns, Relaxed);
    if let Some(slot) = slot() {
        let by = &slot.by[cat as usize];
        by[0].fetch_add(1, Relaxed);
        by[1].fetch_add(ns, Relaxed);
    }
}

/// `bytes` more bytes of `cat`.
pub fn note_bytes(cat: Cat, bytes: u64) {
    TOTAL[cat as usize][3].fetch_add(bytes, Relaxed);
}

/// `cat`'s count, nanoseconds, longest and bytes, since the start.
pub fn figures(cat: Cat) -> [u64; 4] {
    TOTAL[cat as usize].each_ref().map(|n| n.load(Relaxed))
}

/// Passes of the recycler that hold or want the runtime's locks now.
static PASSES: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static RECYCLER: Cell<bool> = const { Cell::new(false) };
}

/// Held by the recycler for the whole of a pass: from before it asks for the
/// locks until it has let go of them.
pub struct Recycling(());

impl Recycling {
    pub fn begin() -> Recycling {
        PASSES.fetch_add(1, Relaxed);
        RECYCLER.with(|r| r.set(true));
        Recycling(())
    }
}

impl Drop for Recycling {
    fn drop(&mut self) {
        RECYCLER.with(|r| r.set(false));
        PASSES.fetch_sub(1, Relaxed);
    }
}

/// Who a thread that waited is, to the recycler.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Who {
    /// This thread is the recycler, in a pass.
    Recycler,
    /// A pass was under way (or asking for the locks) when it began to wait.
    Behind,
    Other,
}

/// What the calling thread is, now, to the recycler.
pub fn who() -> Who {
    if RECYCLER.with(Cell::get) {
        Who::Recycler
    } else if PASSES.load(Relaxed) != 0 {
        Who::Behind
    } else {
        Who::Other
    }
}

/// A thread's name as the system has it, with its number.
pub fn thread_name(tid: u32) -> String {
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree};
    use windows_sys::Win32::System::Threading::{
        GetThreadDescription, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
    };
    let mut text = String::new();
    // SAFETY: a handle opened and closed here; the name is the system's,
    // freed as asked.
    unsafe {
        let thread = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, tid);
        if !thread.is_null() {
            let mut name = std::ptr::null_mut();
            if GetThreadDescription(thread, &mut name) >= 0 && !name.is_null() {
                let len = (0..).take_while(|&i| *name.add(i) != 0).count();
                text = String::from_utf16_lossy(std::slice::from_raw_parts(name, len));
                LocalFree(name.cast());
            }
            CloseHandle(thread);
        }
    }
    if text.is_empty() {
        format!("thread {tid}")
    } else {
        format!("thread {tid} \"{text}\"")
    }
}

/// The threads that spent most nanoseconds on `cats` together, at most `n`:
/// (thread number, count, nanoseconds).
pub fn top(cats: &[Cat], n: usize) -> Vec<(u32, u64, u64)> {
    let mut all: Vec<(u32, u64, u64)> = THREADS
        .iter()
        .filter_map(|slot| {
            let tid = slot.tid.load(Relaxed);
            let (mut count, mut ns) = (0, 0);
            for &cat in cats {
                count += slot.by[cat as usize][0].load(Relaxed);
                ns += slot.by[cat as usize][1].load(Relaxed);
            }
            (tid != 0 && count > 0).then_some((tid, count, ns))
        })
        .collect();
    all.sort_by_key(|&(_, count, ns)| std::cmp::Reverse((ns, count)));
    all.truncate(n);
    all
}

/// "`count` (`ms` ms, longest `ms`)" for `cat`.
pub fn text(cat: Cat) -> String {
    let [count, ns, longest, _] = figures(cat);
    format!(
        "{count} ({:.1} ms, longest {:.2} ms)",
        ns as f64 / 1e6,
        longest as f64 / 1e6
    )
}

/// The threads that spent most on `cats`, as words, or "none".
pub fn threads_text(cats: &[Cat], n: usize) -> String {
    let top = top(cats, n);
    if top.is_empty() {
        return "none".to_owned();
    }
    top.iter()
        .map(|&(tid, count, ns)| {
            format!("{} {:.1} ms in {count}", thread_name(tid), ns as f64 / 1e6)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Counts and the threads that made them; a thread that is the
    /// recycler, or runs while a pass does, is told apart from another.
    #[test]
    fn waits_are_counted_by_cause_and_thread() {
        let before = figures(Cat::MapReadBehind);
        assert_eq!(who(), Who::Other);
        {
            let _pass = Recycling::begin();
            assert_eq!(who(), Who::Recycler);
            std::thread::scope(|s| {
                s.spawn(|| {
                    assert_eq!(who(), Who::Behind);
                    note(Cat::MapReadBehind, 2_000_000);
                })
                .join()
                .unwrap();
            });
        }
        assert_eq!(who(), Who::Other);
        let after = figures(Cat::MapReadBehind);
        assert!(after[0] > before[0] && after[1] >= before[1] + 2_000_000 && after[2] >= 2_000_000);
        note_bytes(Cat::BesideScattered, 100);
        assert!(figures(Cat::BesideScattered)[3] >= 100);
        let top = top(&[Cat::MapReadBehind], 3);
        assert!(
            top.iter()
                .any(|&(_, count, ns)| count >= 1 && ns >= 2_000_000),
            "{top:?}"
        );
        assert!(text(Cat::MapReadBehind).contains("longest"));
        assert!(threads_text(&[Cat::MapReadBehind], 2).contains("thread"));
    }
}
