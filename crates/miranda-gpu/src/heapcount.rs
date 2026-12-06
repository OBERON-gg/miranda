//! The process's global allocator, with the Rust heap counted when
//! `MIRANDA_HEAP_COUNT=1` (off by default): the bytes and blocks alive,
//! by size of block, the most bytes there were, and the allocations made in
//! all, in the memory-pools thread's lines (`crate::memacct`).
//!
//! Why: of the process's commit, what the pools of `crate::memacct` name is
//! the host's memory; the rest is the title's own memory, the driver's and
//! the runtime's, and ours. The memory map's "process heap segments" and
//! "other private allocations" do not say which blocks are ours. This says:
//! the blocks of 1 to 32 MB that stayed unexplained (about 460 MB) are
//! either in the class "1 to 32 MiB" here or they are not ours.
//!
//! The counts are what the code asked for (`Layout::size`), not what the
//! system's heap took: its own rounding and headers are not seen.
//!
//! With the switch off an allocation costs one load of a flag more (read
//! from the environment on the first one, with no allocation). With it on,
//! two atomic additions in a set of counters of the thread's own (as
//! `crate::copystat`'s), and for a block of 256 KiB or more a sum of the
//! sets to keep the most. Diagnostics builds also tell `crate::copystat`
//! of every block (it counts them for its own lines); this module holds the
//! one global allocator the process may have.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU8, AtomicU64, AtomicUsize, Ordering::Relaxed};

/// Classes of blocks by size: under 4 KiB, to 64 KiB, to 1 MiB, to 32 MiB,
/// larger.
const CLASSES: usize = 5;

/// The class a block of `size` bytes counts in.
pub(crate) fn class_of(size: usize) -> usize {
    match size {
        0..0x1000 => 0,
        0x1000..0x1_0000 => 1,
        0x1_0000..0x10_0000 => 2,
        0x10_0000..0x200_0000 => 3,
        _ => 4,
    }
}

/// The names of the classes, for the line.
const NAMES: [&str; CLASSES] = [
    "under 4 KiB",
    "to 64 KiB",
    "to 1 MiB",
    "1 to 32 MiB",
    "32 MiB and more",
];

/// A block of this size or more makes the counter look at the most.
const LOOK: usize = 256 << 10;

/// The sets of counters.
const BANKS: usize = 32;

/// One set, in lines of the processor's memory of its own: a set for all
/// threads would have them wait for each other's lines at every allocation.
#[repr(align(64))]
struct Bank {
    /// Bytes and blocks alive by class (a block made by one thread and
    /// released by another leaves one set below zero: the sum is right).
    bytes: [AtomicU64; CLASSES],
    blocks: [AtomicU64; CLASSES],
    /// Allocations made in all.
    made: AtomicU64,
}

impl Bank {
    const fn new() -> Bank {
        Bank {
            bytes: [const { AtomicU64::new(0) }; CLASSES],
            blocks: [const { AtomicU64::new(0) }; CLASSES],
            made: AtomicU64::new(0),
        }
    }
}

/// What the counters say, all sets together.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Totals {
    /// Bytes and blocks alive, by class.
    pub(crate) bytes: [i64; CLASSES],
    pub(crate) blocks: [i64; CLASSES],
    pub(crate) made: u64,
    /// The most bytes alive that a look saw.
    pub(crate) peak: u64,
}

impl Totals {
    pub(crate) fn live(&self) -> i64 {
        self.bytes.iter().sum()
    }
}

/// The counters: one for the process ([`COUNTS`]), one for each test.
pub(crate) struct Counts {
    banks: [Bank; BANKS],
    peak: AtomicU64,
}

impl Counts {
    pub(crate) const fn new() -> Counts {
        Counts {
            banks: [const { Bank::new() }; BANKS],
            peak: AtomicU64::new(0),
        }
    }

    /// A block of `size` bytes was made (`made`) or released, in set `bank`.
    #[inline]
    pub(crate) fn note(&self, bank: usize, size: usize, made: bool) {
        let b = &self.banks[bank % BANKS];
        let class = class_of(size);
        if made {
            b.bytes[class].fetch_add(size as u64, Relaxed);
            b.blocks[class].fetch_add(1, Relaxed);
            b.made.fetch_add(1, Relaxed);
        } else {
            b.bytes[class].fetch_sub(size as u64, Relaxed);
            b.blocks[class].fetch_sub(1, Relaxed);
        }
    }

    /// The counts now, with the most seen kept up to date.
    pub(crate) fn look(&self) -> Totals {
        let mut t = Totals::default();
        for b in &self.banks {
            for c in 0..CLASSES {
                t.bytes[c] = t.bytes[c].wrapping_add(b.bytes[c].load(Relaxed) as i64);
                t.blocks[c] = t.blocks[c].wrapping_add(b.blocks[c].load(Relaxed) as i64);
            }
            t.made = t.made.wrapping_add(b.made.load(Relaxed));
        }
        let live = t.live().max(0) as u64;
        t.peak = self.peak.fetch_max(live, Relaxed).max(live);
        t
    }
}

/// The process's heap.
static COUNTS: Counts = Counts::new();

/// 0: not asked yet; 1: off; 2: on.
static STATE: AtomicU8 = AtomicU8::new(0);

/// Whether the heap is counted (`MIRANDA_HEAP_COUNT=1`; off by default).
#[inline]
pub(crate) fn on() -> bool {
    match STATE.load(Relaxed) {
        1 => false,
        2 => true,
        _ => ask(),
    }
}

/// `MIRANDA_HEAP_COUNT` as the system's wide characters.
const NAME: [u16; 19] = {
    let ascii = b"MIRANDA_HEAP_COUNT\0";
    let mut wide = [0u16; 19];
    let mut i = 0;
    while i < 19 {
        wide[i] = ascii[i] as u16;
        i += 1;
    }
    wide
};

/// Whether `value`, a variable's characters, is `1`.
pub(crate) fn is_on(value: &[u16]) -> bool {
    value == [u16::from(b'1')]
}

/// Reads the switch, once: with no allocation, since it is asked for from
/// the allocator.
#[cold]
fn ask() -> bool {
    use windows_sys::Win32::System::Environment::GetEnvironmentVariableW;
    let mut buffer = [0u16; 8];
    // SAFETY: the name ends in 0, and the buffer is of the size given.
    let n =
        unsafe { GetEnvironmentVariableW(NAME.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) };
    let on = (n as usize) < buffer.len() && is_on(&buffer[..n as usize]);
    STATE.store(if on { 2 } else { 1 }, Relaxed);
    on
}

/// This thread's set.
#[inline]
fn bank() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    thread_local!(static MINE: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) });
    // (Asked by the allocator: nothing here allocates.)
    MINE.try_with(|mine| {
        if mine.get() == usize::MAX {
            mine.set(NEXT.fetch_add(1, Relaxed) % BANKS);
        }
        mine.get()
    })
    .unwrap_or(0)
}

/// A block of `size` bytes was made at `at`, or released there.
#[inline]
fn note(at: *mut u8, size: usize, made: bool) {
    #[cfg(feature = "diagnostics")]
    {
        crate::copystat::own(size, made);
        crate::copystat::big(at, size, made);
    }
    #[cfg(not(feature = "diagnostics"))]
    let _ = at;
    if on() {
        COUNTS.note(bank(), size, made);
        if made && size >= LOOK {
            COUNTS.look();
        }
    }
}

/// The system's allocator, with each block told to [`note`].
struct Counting;

// SAFETY: every call goes to the system's allocator unchanged; only
// counters are kept beside it.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract, passed on.
        let at = unsafe { System.alloc(layout) };
        if !at.is_null() {
            note(at, layout.size(), true);
        }
        at
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract, passed on.
        let at = unsafe { System.alloc_zeroed(layout) };
        if !at.is_null() {
            note(at, layout.size(), true);
        }
        at
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        note(at, layout.size(), false);
        // SAFETY: the caller's contract, passed on.
        unsafe { System.dealloc(at, layout) };
    }

    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: the caller's contract, passed on.
        let moved = unsafe { System.realloc(at, layout, size) };
        if !moved.is_null() {
            note(at, layout.size(), false);
            note(moved, size, true);
        }
        moved
    }
}

#[global_allocator]
static HEAP: Counting = Counting;

fn mb(bytes: i64) -> i64 {
    bytes >> 20
}

/// The line for the memory-pools thread (`MIRANDA_HEAP_COUNT=1`).
pub(crate) fn line() -> Option<String> {
    on().then(|| text(&COUNTS.look()))
}

/// Looks at the counts, to keep the most up to date between lines.
pub(crate) fn sample() {
    if on() {
        COUNTS.look();
    }
}

/// The live bytes of the Rust heap now, if it is counted.
pub(crate) fn live() -> Option<i64> {
    on().then(|| COUNTS.look().live())
}

/// The line: what is alive and its most, by class of block.
pub(crate) fn text(t: &Totals) -> String {
    let classes: Vec<String> = (0..CLASSES)
        .map(|c| {
            format!(
                "{} {} MB in {} blocks",
                NAMES[c],
                mb(t.bytes[c]),
                t.blocks[c]
            )
        })
        .collect();
    format!(
        "memory pools, the Rust heap (MIRANDA_HEAP_COUNT=1; what the code asked for, not the system heap's rounding): {} MB alive in {} blocks, the most {} MB as looked at (each second and at each block of 256 KiB or more), {} allocations since the start; by size of block: {}",
        mb(t.live()),
        t.blocks.iter().sum::<i64>(),
        mb(t.peak as i64),
        t.made,
        classes.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Blocks count in the class of their size.
    #[test]
    fn blocks_count_in_their_class() {
        assert_eq!(class_of(1), 0);
        assert_eq!(class_of(0xfff), 0);
        assert_eq!(class_of(0x1000), 1);
        assert_eq!(class_of(0xffff), 1);
        assert_eq!(class_of(0x1_0000), 2);
        assert_eq!(class_of(0xf_ffff), 2);
        assert_eq!(class_of(1 << 20), 3);
        assert_eq!(class_of((32 << 20) - 1), 3);
        assert_eq!(class_of(32 << 20), 4);
    }

    /// Only the value 1 turns the count on.
    #[test]
    fn only_one_turns_it_on() {
        let wide = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
        assert!(is_on(&wide("1")));
        for off in ["", "0", "11", "true", " 1"] {
            assert!(!is_on(&wide(off)), "{off:?}");
        }
    }

    /// What is made is alive until released; a block released by another
    /// set than it was made in still balances; the most is kept after the
    /// bytes are gone; what was made stays counted.
    #[test]
    fn the_counts_follow_blocks_made_and_released() {
        let c = Counts::new();
        c.note(0, 100, true);
        c.note(1, 2 << 20, true);
        c.note(2, 40 << 20, true);
        let t = c.look();
        assert_eq!(t.bytes, [100, 0, 0, 2 << 20, 40 << 20]);
        assert_eq!(t.blocks, [1, 0, 0, 1, 1]);
        assert_eq!(t.live(), 100 + (42 << 20));
        c.note(5, 40 << 20, false);
        c.note(7, 2 << 20, false);
        let t = c.look();
        assert_eq!((t.live(), t.made), (100, 3));
        assert_eq!(
            t.blocks,
            [1, 0, 0, 0, 0],
            "released in other sets than they were made in"
        );
        assert_eq!(t.peak, 100 + (42 << 20), "the most stays");
        c.note(0, 100, false);
        assert_eq!(c.look().live(), 0);
    }

    /// The line names every class and says what is alive and the most.
    #[test]
    fn the_line_names_the_classes() {
        let c = Counts::new();
        c.note(0, 5 << 20, true);
        c.note(0, 10, true);
        let line = text(&c.look());
        assert!(
            line.contains("5 MB alive in 2 blocks, the most 5 MB"),
            "{line}"
        );
        assert!(line.contains("1 to 32 MiB 5 MB in 1 blocks"), "{line}");
        assert!(line.contains("under 4 KiB 0 MB in 1 blocks"), "{line}");
        assert!(line.contains("2 allocations since the start"), "{line}");
    }

    /// The process's allocator counts when it is on: a block made and
    /// released through it moves the process's counts and no others.
    #[test]
    fn the_global_allocator_notes_blocks() {
        // The switch is read from the environment once; with it off the
        // allocator counts nothing, and this has nothing to check.
        if !on() {
            return;
        }
        let before = COUNTS.look();
        let block = vec![1u8; 3 << 20];
        let during = COUNTS.look();
        assert!(during.bytes[3] - before.bytes[3] >= 3 << 20);
        drop(block);
    }
}
