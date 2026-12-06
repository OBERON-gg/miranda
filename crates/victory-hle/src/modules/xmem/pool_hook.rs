//! Counts the title's own calls that hand out memory of its stream pool and
//! take it back (`VICTORY_POOL_HOOK_COUNT=1`; off by default; counts only:
//! each hook calls the title's function and changes nothing).
//!
//! Why: the title maps one view of the whole pool at the start and keeps it
//! (a page shown by no view is never so), so the only word that a page is
//! free is the title's own release. The pager hands out and takes back
//! through two functions, each called as `(commands, map)`. `map` is a
//! resource map: a count of virtual (CPU) chunks at +0 and of physical
//! (GPU) chunks at +1, a page count at +2 (u16), then 24-byte chunks from
//! +16, each `{source, destination, size}` as u64s. The hand-out writes each
//! chunk's destination, the pool address of its memory; the release reads
//! them. A chunk of up to 61,440 bytes takes 4 KiB slots (up to sixteen of
//! one 64 KiB page, shared with other small chunks); a bigger one takes 64
//! KiB pages. All of this is from another review of this build, and not yet
//! checked here: the line says how what the calls do fits the title's own
//! count of the pool, which is how we will know these are the right calls.
//!
//! The hooks run on the title's threads, inside its own locks: nothing here
//! allocates or takes a lock. The counts are atomics; the first calls are
//! kept in a fixed table, which the line logs.

use std::sync::OnceLock;
use std::sync::atomic::{
    AtomicBool, AtomicI64, AtomicU64, AtomicUsize,
    Ordering::{Acquire, Relaxed},
};

/// Whether the calls are counted (`VICTORY_POOL_HOOK_COUNT=1`).
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_POOL_HOOK_COUNT").is_some_and(|v| v == "1"))
}

/// Where the chunks start in a map, and how long each is.
const CHUNKS_FROM: usize = 16;
const CHUNK_BYTES: usize = 24;
/// The size of a slot of a small chunk.
const SLOT: u64 = 4096;
/// The first calls kept in detail.
const EVENTS: usize = 20;
/// The most chunks a map holds (a count each of virtual and physical, in a byte).
const MOST_CHUNKS: usize = 510;

/// Whether a chunk of `size` bytes takes slots, as the title's own test:
/// its size and 4095 do not reach 64 KiB.
fn is_small(size: u64) -> bool {
    size.wrapping_add(4095) < 0x1_0000
}

/// The bytes of the pool a chunk of `size` bytes takes, and whether they are
/// slots: a small chunk's slots (one at least, sixteen at most), a bigger
/// one's 64 KiB pages.
pub(super) fn chunk_bytes(size: u64) -> (u64, bool) {
    if is_small(size) {
        ((size.wrapping_add(4095) >> 12).clamp(1, 16) * SLOT, true)
    } else {
        (size.wrapping_add(0xFFFF) & !0xFFFF, false)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Call {
    Alloc,
    Free,
}

#[derive(Clone, Copy)]
enum Stat {
    AllocCalls,
    AllocRefused,
    AllocChunks,
    AllocPages,
    AllocSlots,
    AllocInside,
    AllocOutside,
    DoubleAlloc,
    FreeCalls,
    FreeChunks,
    FreePages,
    FreeSlots,
    FreeInside,
    FreeOutside,
    FreeNotLive,
    Trims,
    Before,
    Nanos,
}

const STATS: usize = 18;

/// The pool's view, and a bit for each 4 KiB of it: live by the calls.
struct Pool {
    base: usize,
    len: usize,
    bits: Box<[AtomicU64]>,
}

/// Sets (or clears) the bits of 4 KiB pages `from..from + n`; says how many
/// were in that state already.
fn apply(bits: &[AtomicU64], from: usize, n: usize, set: bool) -> usize {
    let mut already = 0;
    let (mut at, end) = (from, from + n);
    while at < end {
        let (word, bit) = (at / 64, at % 64);
        let take = (64 - bit).min(end - at);
        let mask = if take == 64 {
            u64::MAX
        } else {
            ((1u64 << take) - 1) << bit
        };
        let Some(w) = bits.get(word) else {
            break;
        };
        let before = if set {
            w.fetch_or(mask, Relaxed)
        } else {
            w.fetch_and(!mask, Relaxed)
        };
        let was = if set { before & mask } else { !before & mask };
        already += was.count_ones() as usize;
        at += take;
    }
    already
}

/// All the counts, which a hook updates.
pub(super) struct Book {
    counts: [AtomicU64; STATS],
    /// Live by the calls inside the pool view: bytes of pages and of slots.
    live: [AtomicI64; 2],
    pool: OnceLock<Pool>,
    /// Calls seen in all, and the first ones in detail: the call and counts,
    /// the thread, the first and the last chunk's destination and size, the
    /// bytes, the bytes inside the pool view.
    calls: AtomicUsize,
    events: [[AtomicU64; 8]; EVENTS],
    logged: AtomicBool,
}

impl Book {
    pub(super) const fn new() -> Book {
        Book {
            counts: [const { AtomicU64::new(0) }; STATS],
            live: [const { AtomicI64::new(0) }; 2],
            pool: OnceLock::new(),
            calls: AtomicUsize::new(0),
            events: [const { [const { AtomicU64::new(0) }; 8] }; EVENTS],
            logged: AtomicBool::new(false),
        }
    }

    fn add(&self, what: Stat, n: u64) {
        self.counts[what as usize].fetch_add(n, Relaxed);
    }

    fn get(&self, what: Stat) -> u64 {
        self.counts[what as usize].load(Relaxed)
    }

    /// The pool's view is at `base`, `len` bytes (the first one is the
    /// pool's). False if it is known already.
    pub(super) fn set_pool(&self, base: usize, len: usize) -> bool {
        let bits = (0..(len / SLOT as usize).div_ceil(64))
            .map(|_| AtomicU64::new(0))
            .collect();
        self.pool.set(Pool { base, len, bits }).is_ok()
    }

    /// One call: the map it was given, and for a hand-out whether it gave
    /// the memory. A hand-out is looked at after the call (the destinations
    /// are written by it), a release before.
    ///
    /// # Safety
    /// `map` is null or a live resource map: its header, and as many chunks
    /// as it counts (at most 510), readable.
    pub(super) unsafe fn note(&self, call: Call, map: *const u8, gave: bool, thread: u32) {
        if map.is_null() {
            return;
        }
        let n = self.calls.fetch_add(1, Relaxed);
        // SAFETY: the header, by the contract.
        let (virtuals, physicals, kept) = unsafe {
            (
                usize::from(map.read()),
                usize::from(map.add(1).read()),
                map.add(2).cast::<u16>().read_unaligned(),
            )
        };
        let count = (virtuals + physicals).min(MOST_CHUNKS);
        let alloc = call == Call::Alloc;
        self.add(
            if alloc {
                Stat::AllocCalls
            } else {
                Stat::FreeCalls
            },
            1,
        );
        let mut event = [0u64; 8];
        event[0] = (u64::from(alloc) << 63)
            | (u64::from(gave) << 62)
            | ((count as u64) << 16)
            | ((virtuals as u64) << 8)
            | physicals as u64;
        event[1] = u64::from(thread) | (u64::from(kept) << 32);
        if alloc && !gave {
            self.add(Stat::AllocRefused, 1);
            self.keep(n, event);
            return;
        }
        let pool = self.pool.get();
        let (mut bytes_in, mut bytes) = (0u64, 0u64);
        for i in 0..count {
            // SAFETY: a chunk of the map, by the contract.
            let (dest, size) = unsafe {
                let chunk = map.add(CHUNKS_FROM + CHUNK_BYTES * i);
                (
                    chunk.add(8).cast::<u64>().read_unaligned(),
                    chunk.add(16).cast::<u64>().read_unaligned(),
                )
            };
            let (len, small) = chunk_bytes(size);
            bytes += len;
            if i == 0 {
                event[2] = dest;
                event[3] = size;
            }
            event[4] = dest;
            event[5] = size;
            self.add(
                if alloc {
                    Stat::AllocChunks
                } else {
                    Stat::FreeChunks
                },
                1,
            );
            self.add(
                match (alloc, small) {
                    (true, false) => Stat::AllocPages,
                    (true, true) => Stat::AllocSlots,
                    (false, false) => Stat::FreePages,
                    (false, true) => Stat::FreeSlots,
                },
                len,
            );
            let inside = pool.filter(|p| {
                let d = dest as usize;
                d >= p.base
                    && d.checked_add(len as usize)
                        .is_some_and(|end| end <= p.base + p.len)
            });
            let Some(pool) = inside else {
                self.add(
                    if alloc {
                        Stat::AllocOutside
                    } else {
                        Stat::FreeOutside
                    },
                    len,
                );
                if pool.is_none() {
                    self.add(Stat::Before, 1);
                }
                continue;
            };
            bytes_in += len;
            self.add(
                if alloc {
                    Stat::AllocInside
                } else {
                    Stat::FreeInside
                },
                len,
            );
            let first = (dest as usize - pool.base) / SLOT as usize;
            let pages = (len / SLOT) as usize;
            let gauge = &self.live[usize::from(small)];
            if alloc {
                gauge.fetch_add(len as i64, Relaxed);
                let twice = apply(&pool.bits, first, pages, true);
                self.add(Stat::DoubleAlloc, twice as u64);
            } else {
                gauge.fetch_sub(len as i64, Relaxed);
                let dead = apply(&pool.bits, first, pages, false);
                self.add(Stat::FreeNotLive, dead as u64);
                // A map with a page count keeps the first slots of its last
                // virtual chunk as a small page (the title's release trims
                // that chunk): they stay live, as slots.
                if kept != 0 && virtuals != 0 && i == virtuals - 1 {
                    self.add(Stat::Trims, 1);
                    let keep = (u64::from(kept) * SLOT).min(len);
                    self.live[1].fetch_add(keep as i64, Relaxed);
                    apply(&pool.bits, first, (keep / SLOT) as usize, true);
                }
            }
        }
        event[6] = bytes;
        event[7] = bytes_in;
        self.keep(n, event);
    }

    fn keep(&self, n: usize, event: [u64; 8]) {
        if let Some(slot) = self.events.get(n) {
            for (cell, value) in slot.iter().zip(event) {
                cell.store(value, Relaxed);
            }
        }
    }

    /// Time the hooks took, in nanoseconds.
    pub(super) fn took(&self, nanos: u64) {
        self.add(Stat::Nanos, nanos);
    }

    /// Bytes live by the calls, counted from the bits.
    fn live_bits(&self) -> u64 {
        self.pool.get().map_or(0, |p| {
            p.bits
                .iter()
                .map(|w| u64::from(w.load(Relaxed).count_ones()))
                .sum::<u64>()
                * SLOT
        })
    }

    /// The line: `used` is the title's own count of the pool.
    pub(super) fn text(&self, used: Option<u64>) -> String {
        let mb = |bytes: u64| bytes >> 20;
        let g = |s: Stat| self.get(s);
        let (pages, slots) = (self.live[0].load(Relaxed), self.live[1].load(Relaxed));
        let live = pages + slots;
        let view = self.pool.get().map_or("not known yet".to_owned(), |p| {
            format!("{:#x} and {} MB", p.base, mb(p.len as u64))
        });
        let theirs = used.map_or("not known".to_owned(), |used| {
            format!("{} MB, which is {:+} MB beside the live 64 KiB pages (the title counts each small page whole)", mb(used), mb(used) as i64 - (pages >> 20))
        });
        format!(
            "memory pools, the title's own pool map calls (VICTORY_POOL_HOOK_COUNT=1, counts only): the pool's view is {view}; \
             handed out: {} calls ({} refused), {} chunks, {} MB in 64 KiB pages and {} MB in 4 KiB slots, {} MB of them inside the pool's view and {} MB outside; \
             taken back: {} calls, {} chunks, {} MB in pages and {} MB in slots, {} MB inside and {} MB outside; \
             live by the calls inside the view: {} MB in pages and {} MB in slots, {} MB in all ({} MB by the bits); \
             the title's own used count: {theirs}; \
             {} 4 KiB pages handed out while live, {} taken back while not live, {} trims (counted by the slots they keep), {} chunks seen before the view was known; \
             {:.1} ms in the hooks in all",
            g(Stat::AllocCalls),
            g(Stat::AllocRefused),
            g(Stat::AllocChunks),
            mb(g(Stat::AllocPages)),
            mb(g(Stat::AllocSlots)),
            mb(g(Stat::AllocInside)),
            mb(g(Stat::AllocOutside)),
            g(Stat::FreeCalls),
            g(Stat::FreeChunks),
            mb(g(Stat::FreePages)),
            mb(g(Stat::FreeSlots)),
            mb(g(Stat::FreeInside)),
            mb(g(Stat::FreeOutside)),
            mb(pages.max(0) as u64),
            mb(slots.max(0) as u64),
            mb(live.max(0) as u64),
            mb(self.live_bits()),
            g(Stat::DoubleAlloc),
            g(Stat::FreeNotLive),
            g(Stat::Trims),
            g(Stat::Before),
            g(Stat::Nanos) as f64 / 1e6,
        )
    }

    /// The first calls, one line each, once there are all or a few lines
    /// have been told.
    fn details(&self, lines_told: usize) -> Option<Vec<String>> {
        let seen = self.calls.load(Relaxed).min(EVENTS);
        if seen == 0 || (seen < EVENTS && lines_told < 4) || self.logged.swap(true, Relaxed) {
            return None;
        }
        let base = self.pool.get().map_or(0, |p| p.base as u64);
        Some(
            self.events[..seen]
                .iter()
                .enumerate()
                .map(|(i, e)| {
                    let e: Vec<u64> = e.iter().map(|c| c.load(Relaxed)).collect();
                    let rel = |at: u64| if base != 0 && at >= base { format!("pool+{:#x}", at - base) } else { format!("{at:#x}") };
                    format!(
                        "memory pools, pool map call {i}: {} on thread {}, {} chunks ({} virtual, {} physical, page count {}); first chunk at {} of {} bytes, last at {} of {} bytes; {} bytes of the pool in all, {} inside its view",
                        match (e[0] >> 63 != 0, (e[0] >> 62) & 1 != 0) {
                            (true, true) => "hand-out",
                            (true, false) => "hand-out refused",
                            (false, _) => "release",
                        },
                        e[1] & 0xFFFF_FFFF,
                        (e[0] >> 16) & 0xFFFF,
                        (e[0] >> 8) & 0xFF,
                        e[0] & 0xFF,
                        e[1] >> 32,
                        rel(e[2]),
                        e[3],
                        rel(e[4]),
                        e[5],
                        e[6],
                        e[7],
                    )
                })
                .collect(),
        )
    }
}

static BOOK: Book = Book::new();
static INSTALLED: AtomicBool = AtomicBool::new(false);
static LINES: AtomicUsize = AtomicUsize::new(0);
static ALLOC_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static FREE_ORIGINAL: AtomicUsize = AtomicUsize::new(0);

type PoolCall = extern "system" fn(usize, *mut u8) -> u64;

fn thread() -> u32 {
    // SAFETY: no arguments.
    unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
}

/// In place of the title's hand-out: the same call, counted.
extern "system" fn alloc_hook(commands: usize, map: *mut u8) -> u64 {
    // SAFETY: the address the detour stored, of the function as it was.
    let original: PoolCall = unsafe { std::mem::transmute(ALLOC_ORIGINAL.load(Acquire)) };
    let result = original(commands, map);
    let began = std::time::Instant::now();
    // SAFETY: the title's map, alive for the call; a bool is in the low byte.
    unsafe { BOOK.note(Call::Alloc, map, result as u8 != 0, thread()) };
    BOOK.took(began.elapsed().as_nanos() as u64);
    result
}

/// In place of the title's release: counted, then the same call.
extern "system" fn free_hook(commands: usize, map: *mut u8) -> u64 {
    let began = std::time::Instant::now();
    // SAFETY: the title's map, alive for the call, before it is changed.
    unsafe { BOOK.note(Call::Free, map, true, thread()) };
    BOOK.took(began.elapsed().as_nanos() as u64);
    // SAFETY: the address the detour stored, of the function as it was.
    let original: PoolCall = unsafe { std::mem::transmute(FREE_ORIGINAL.load(Acquire)) };
    original(commands, map)
}

/// A view of this many bytes or more is taken for the pool's.
pub(super) const POOL_VIEW_FROM: usize = 1 << 30;

/// The title's pool is in a view of `len` bytes at `base` (told by the views'
/// books for each view of a gigabyte or more: the first is the pool's).
pub(super) fn pool_view(base: usize, len: usize) {
    if INSTALLED.load(Acquire) && BOOK.set_pool(base, len) {
        tracing::info!(
            base = format_args!("{base:#x}"),
            mb = len >> 20,
            "the title's pool view, for the pool map call counts (VICTORY_POOL_HOOK_COUNT=1)"
        );
    }
}

/// Puts the counting hooks on the two functions: `(rva, first bytes)` each,
/// from the image at `base`. Both are compared with the image first; if either
/// is other code, neither is hooked. Call before the title runs.
///
/// # Safety
/// `base` is the mapped image the offsets belong to, and no title thread runs.
pub unsafe fn install(base: usize, alloc: (u32, &[u8]), free: (u32, &[u8])) -> Result<(), String> {
    use victory_loader::detour::{detour, is_code};
    for (name, (rva, expect)) in [("the hand-out", alloc), ("the release", free)] {
        // SAFETY: the image is mapped, and the bytes read are its code.
        if !unsafe { is_code(base + rva as usize, expect) } {
            return Err(format!(
                "{name} at title+{rva:#x} is not the code the table names: the pool map calls are not counted"
            ));
        }
    }
    // SAFETY: both compared above; the hooks have the functions' signature.
    unsafe {
        detour(
            base + alloc.0 as usize,
            alloc.1,
            alloc_hook as *const () as usize,
            &ALLOC_ORIGINAL,
        )
        .map_err(|e| format!("the hand-out is not hooked: {e}"))?;
        detour(
            base + free.0 as usize,
            free.1,
            free_hook as *const () as usize,
            &FREE_ORIGINAL,
        )
        .map_err(|e| format!("the release is not hooked: {e}"))?;
    }
    INSTALLED.store(true, std::sync::atomic::Ordering::Release);
    victory_gpu::use_memory_line(super::pool_hook_line);
    tracing::info!("the title's pool map calls are counted (VICTORY_POOL_HOOK_COUNT=1)");
    Ok(())
}

/// The memory line, and the first calls once, as lines of their own.
pub(super) fn line(used: Option<u64>) -> Option<String> {
    if !INSTALLED.load(Acquire) {
        return None;
    }
    let told = LINES.fetch_add(1, Relaxed);
    if let Some(details) = BOOK.details(told) {
        for d in details {
            tracing::info!("{d}");
        }
    }
    Some(BOOK.text(used))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A resource map with `chunks` (destination, size), `virtuals` of them
    /// virtual, and a page count.
    fn map(virtuals: u8, kept: u16, chunks: &[(u64, u64)]) -> Vec<u8> {
        let mut m = vec![0u8; CHUNKS_FROM + CHUNK_BYTES * chunks.len()];
        m[0] = virtuals;
        m[1] = (chunks.len() as u8) - virtuals;
        m[2..4].copy_from_slice(&kept.to_le_bytes());
        for (i, &(dest, size)) in chunks.iter().enumerate() {
            let at = CHUNKS_FROM + CHUNK_BYTES * i;
            m[at + 8..at + 16].copy_from_slice(&dest.to_le_bytes());
            m[at + 16..at + 24].copy_from_slice(&size.to_le_bytes());
        }
        m
    }

    const BASE: usize = 0x18_0000_0000;
    const MB: u64 = 1 << 20;

    fn book() -> Book {
        let b = Book::new();
        assert!(b.set_pool(BASE, 64 << 20));
        assert!(!b.set_pool(BASE + 1, 1 << 30), "the first is the pool's");
        b
    }

    fn note(b: &Book, call: Call, m: &[u8], gave: bool) {
        // SAFETY: a map made above, with all its chunks.
        unsafe { b.note(call, m.as_ptr(), gave, 7) };
    }

    #[test]
    fn chunks_take_slots_or_pages_as_the_title_counts_them() {
        assert_eq!(
            chunk_bytes(0),
            (4096, true),
            "a chunk of no bytes takes a slot"
        );
        assert_eq!(chunk_bytes(1), (4096, true));
        assert_eq!(chunk_bytes(4096), (4096, true));
        assert_eq!(chunk_bytes(4097), (8192, true));
        assert_eq!(chunk_bytes(61_440), (61_440, true));
        assert_eq!(
            chunk_bytes(61_441),
            (65_536, false),
            "from 61,441 bytes, pages"
        );
        assert_eq!(chunk_bytes(65_536), (65_536, false));
        assert_eq!(chunk_bytes(65_537), (131_072, false));
        assert_eq!(
            chunk_bytes(u64::MAX),
            (4096, true),
            "a size that wraps is small, by the title's own test, and does not panic"
        );
    }

    #[test]
    fn bits_are_set_and_cleared_in_runs_and_say_how_many_were_so() {
        let bits: Vec<AtomicU64> = (0..4).map(|_| AtomicU64::new(0)).collect();
        assert_eq!(apply(&bits, 60, 10, true), 0);
        assert_eq!(bits[0].load(Relaxed), 0xF000_0000_0000_0000);
        assert_eq!(bits[1].load(Relaxed), 0x3F);
        assert_eq!(apply(&bits, 62, 4, true), 4, "four of those were set");
        assert_eq!(
            apply(&bits, 0, 256, true),
            10,
            "all 256 bits: the 10 set already (60..70)"
        );
        assert_eq!(
            bits.iter()
                .map(|w| w.load(Relaxed).count_ones())
                .sum::<u32>(),
            256
        );
        assert_eq!(apply(&bits, 64, 128, false), 0, "all were set");
        assert_eq!(apply(&bits, 64, 64, false), 64, "clear already");
        assert_eq!(bits[1].load(Relaxed) | bits[2].load(Relaxed), 0);
        // Past the end: stops, does not panic.
        assert_eq!(apply(&bits, 250, 100, false), 0);
    }

    #[test]
    fn a_hand_out_and_its_release_leave_nothing_live() {
        let b = book();
        // A virtual chunk of 3 pages and a physical one of 6 KiB (2 slots).
        let m = map(
            1,
            0,
            &[
                (BASE as u64, 3 * 65_536 - 5),
                (BASE as u64 + 4 * 65_536, 6000),
            ],
        );
        note(&b, Call::Alloc, &m, true);
        assert_eq!(b.get(Stat::AllocCalls), 1);
        assert_eq!(b.get(Stat::AllocChunks), 2);
        assert_eq!(b.get(Stat::AllocPages), 3 * 65_536);
        assert_eq!(b.get(Stat::AllocSlots), 8192);
        assert_eq!(b.get(Stat::AllocInside), 3 * 65_536 + 8192);
        assert_eq!(
            (b.live[0].load(Relaxed), b.live[1].load(Relaxed)),
            (3 * 65_536, 8192)
        );
        assert_eq!(b.live_bits(), 3 * 65_536 + 8192);
        note(&b, Call::Free, &m, true);
        assert_eq!(b.get(Stat::FreeCalls), 1);
        assert_eq!(b.get(Stat::FreeInside), 3 * 65_536 + 8192);
        assert_eq!((b.live[0].load(Relaxed), b.live[1].load(Relaxed)), (0, 0));
        assert_eq!(b.live_bits(), 0);
        assert_eq!((b.get(Stat::DoubleAlloc), b.get(Stat::FreeNotLive)), (0, 0));
    }

    #[test]
    fn a_refused_hand_out_counts_the_refusal_and_nothing_else() {
        let b = book();
        let m = map(1, 0, &[(BASE as u64, 65_536)]);
        note(&b, Call::Alloc, &m, false);
        assert_eq!(
            (
                b.get(Stat::AllocCalls),
                b.get(Stat::AllocRefused),
                b.get(Stat::AllocChunks)
            ),
            (1, 1, 0)
        );
        assert_eq!(b.live_bits(), 0);
    }

    #[test]
    fn memory_handed_out_twice_or_taken_back_unheld_is_said() {
        let b = book();
        let m = map(1, 0, &[(BASE as u64 + MB, 2 * 65_536)]);
        note(&b, Call::Alloc, &m, true);
        note(&b, Call::Alloc, &m, true);
        assert_eq!(
            b.get(Stat::DoubleAlloc),
            32,
            "2 pages of 16 slots each, twice"
        );
        note(&b, Call::Free, &m, true);
        note(&b, Call::Free, &m, true);
        assert_eq!(b.get(Stat::FreeNotLive), 32);
        assert_eq!(b.live_bits(), 0);
    }

    #[test]
    fn memory_outside_the_view_and_before_the_view_is_known_is_counted_apart() {
        let b = book();
        let m = map(
            2,
            0,
            &[
                (BASE as u64 + (63 << 20), 2 * MB),
                (BASE as u64 - 65_536, 65_536),
            ],
        );
        note(&b, Call::Alloc, &m, true);
        // The first chunk reaches past the view's end, the second lies before it.
        assert_eq!(b.get(Stat::AllocInside), 0);
        assert_eq!(b.get(Stat::AllocOutside), 2 * MB + 65_536);
        assert_eq!(b.get(Stat::Before), 0, "the view was known");
        assert_eq!(b.live_bits(), 0);
        let early = Book::new();
        note(&early, Call::Alloc, &m, true);
        assert_eq!(
            (early.get(Stat::Before), early.get(Stat::AllocOutside)),
            (2, 2 * MB + 65_536)
        );
    }

    #[test]
    fn a_release_with_a_page_count_keeps_the_first_slots_of_its_last_virtual_chunk() {
        let b = book();
        let m = map(1, 0, &[(BASE as u64, 65_536)]);
        note(&b, Call::Alloc, &m, true);
        let trim = map(1, 3, &[(BASE as u64, 65_536)]);
        note(&b, Call::Free, &trim, true);
        assert_eq!(b.get(Stat::Trims), 1);
        assert_eq!(
            (b.live[0].load(Relaxed), b.live[1].load(Relaxed)),
            (0, 3 * 4096)
        );
        assert_eq!(b.live_bits(), 3 * 4096);
    }

    #[test]
    fn the_first_calls_are_kept_and_told_once() {
        let b = book();
        let m = map(1, 0, &[(BASE as u64 + 0x20000, 65_536 * 2)]);
        for _ in 0..3 {
            note(&b, Call::Alloc, &m, true);
        }
        assert!(b.details(0).is_none(), "a few calls wait for a few lines");
        let told = b.details(4).expect("told");
        assert_eq!(told.len(), 3);
        assert!(told[0].contains("pool map call 0: hand-out on thread 7, 1 chunks (1 virtual, 0 physical, page count 0)"), "{}", told[0]);
        assert!(
            told[0].contains("first chunk at pool+0x20000 of 131072 bytes"),
            "{}",
            told[0]
        );
        assert!(b.details(9).is_none(), "once");
    }

    #[test]
    fn the_line_sets_the_calls_beside_the_titles_own_count() {
        let b = book();
        let m = map(1, 0, &[(BASE as u64, 4 * 65_536)]);
        note(&b, Call::Alloc, &m, true);
        let line = b.text(Some(10 * MB));
        for part in [
            "the pool's view is 0x1800000000 and 64 MB",
            "handed out: 1 calls (0 refused), 1 chunks, 0 MB in 64 KiB pages",
            "live by the calls inside the view: 0 MB in pages and 0 MB in slots, 0 MB in all (0 MB by the bits)",
            "the title's own used count: 10 MB, which is +10 MB beside the live 64 KiB pages",
        ] {
            assert!(line.contains(part), "{part}: {line}");
        }
        assert!(
            b.text(None)
                .contains("the title's own used count: not known")
        );
    }

    #[test]
    fn other_code_than_the_tables_is_not_hooked() {
        // A page whose first bytes are neither function's signature.
        let page = vec![0x90u8; 0x2000].into_boxed_slice();
        let base = page.as_ptr() as usize;
        let (alloc, free): (&[u8], &[u8]) = (
            &[0x41, 0x56, 0x56, 0x57, 0x53],
            &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55],
        );
        // SAFETY: readable memory of ours; nothing is written when the bytes differ.
        let said = unsafe { install(base, (0, alloc), (0x1000, free)) }.expect_err("refused");
        assert!(said.contains("is not the code the table names"), "{said}");
        assert!(said.contains("title+0x0"), "{said}");
        assert!(page.iter().all(|&b| b == 0x90), "left as it was");
        assert!(!INSTALLED.load(Acquire));
        // The release is checked too: the hand-out matching is not enough.
        let mut page = page;
        page[..alloc.len()].copy_from_slice(alloc);
        // SAFETY: as above.
        let said = unsafe { install(page.as_ptr() as usize, (0, alloc), (0x1000, free)) }
            .expect_err("refused");
        assert!(said.contains("title+0x1000"), "{said}");
        assert!(
            page[..alloc.len()] == *alloc,
            "the hand-out was not hooked either"
        );
    }
}
