//! The stream pool's commit, given back by recycling chunks that are wholly
//! free (`MIRANDA_POOL_RECYCLE=1`; off by default: the pool is one section
//! whose commit stays until the process ends, as before).
//!
//! Why: the title's stream pool is one allocation of 6,236 MB; late in a run
//! about 3.1 GB of it is free at any time (no alias view of 1 to 64 pages
//! shows the page; nothing writes it; a page freed is not shown again for 30
//! s), but the commit of the pages once touched stays (6,215 MB touched
//! against 3,716 MB used at most). Windows takes the commit of a pagefile-backed
//! section back only when every view of it is unmapped and its handle is
//! closed (probe: `VirtualFree` `MEM_DECOMMIT` on a view fails, `MEM_RESET`,
//! `DiscardVirtualMemory` and `OfferVirtualMemory` give none back). So the pool
//! is made of many small sections, its chunks (`MIRANDA_POOL_RECYCLE_MB`, 1 or
//! 4, default 1), and a chunk none of whose pages an alias view shows (only the
//! title's long view of the whole pool, which is a view of each chunk here, and
//! our own whole-chunk view show it) for a while is given a new section: its
//! old one is unmapped everywhere and closed, the long view's piece of it
//! mapped again from the new one at the same address, and the chunk reads as
//! zeros, its pages uncommitted ([`lazy_commit`] commits each on its first
//! touch, whatever touches it).
//!
//! What is relied on (measured with `MIRANDA_POOL_FREE_CHECK=1`, three runs,
//! all that is known; see the notes of the work): a page is in use by the
//! title while an alias view shows it, and free from when the last goes;
//! nothing writes a free page; a freed page is not shown again for at least 30
//! s (`MIRANDA_POOL_RECYCLE_AFTER_MS`, 2,000 by default, is well under); a
//! played run with every freed page zeroed showed no fault in the picture.
//!
//! What a chunk is not recycled with: an alias view of any of its pages, a
//! live window of DirectStorage's on it ([`super::PageWindow`], or a write under
//! way), a write of DirectStorage's since it was freed (it must have been idle
//! for the time), a chunk no alias view ever showed (its pages may hold what
//! DirectStorage wrote before the title mapped them) or one with no committed
//! page. The swap is made with the locks of the title's own mapping calls held
//! and re-checks all of it under them.
//!
//! With `MIRANDA_SOFT_VIEWS` or `MIRANDA_LAZY_VIEWS` (views kept in the books
//! alone: the mode of every real run) a view in the books counts like any
//! other for what makes a chunk in use (an alias in the books shows its
//! pages). A piece of the title's long view that is in the books has no host
//! view to unmap and map again: only the section it shows is replaced, and
//! the GPU side is told as for a real piece. Whatever makes such a view real
//! later maps the new section, and each page commits on its first touch, as
//! in a view that was real all along. What reads the pages (the GPU side's
//! reads through `soft_read`) holds a pin and reads zeros for a page that is
//! not committed. The swap never waits for a pin: it skips the chunk.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::Memory::{
    MEM_PRESERVE_PLACEHOLDER, MEM_REPLACE_PLACEHOLDER, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile3,
    PAGE_READWRITE, UnmapViewOfFile, UnmapViewOfFile2,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use super::{PAGE, SECTIONS, SHOWN, Section, create_section, lazy_commit, soft_view_at};
use miranda_gpu::blame::{self, Cat};

/// Whether the pool is recycled (`MIRANDA_POOL_RECYCLE=1`).
pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MIRANDA_POOL_RECYCLE").is_some_and(|v| v == "1"))
}

/// The chunk size in MB: 1 or 4 (`MIRANDA_POOL_RECYCLE_MB`; anything else is 1).
fn chunk_mb_from(setting: Option<&str>) -> usize {
    match setting.map(str::trim) {
        Some("4") => 4,
        _ => 1,
    }
}

/// How long a chunk must have been idle, in milliseconds
/// (`MIRANDA_POOL_RECYCLE_AFTER_MS`, 2,000 unless set). A freed page is not
/// shown again for 30 s and more.
fn after_from(setting: Option<&str>) -> u64 {
    setting.and_then(|v| v.trim().parse().ok()).unwrap_or(2000)
}

fn after_ms() -> u64 {
    static AFTER: OnceLock<u64> = OnceLock::new();
    *AFTER.get_or_init(|| {
        after_from(
            std::env::var("MIRANDA_POOL_RECYCLE_AFTER_MS")
                .ok()
                .as_deref(),
        )
    })
}

fn chunk_mb() -> usize {
    static MB: OnceLock<usize> = OnceLock::new();
    *MB.get_or_init(|| chunk_mb_from(std::env::var("MIRANDA_POOL_RECYCLE_MB").ok().as_deref()))
}

/// The pages of a chunk, if an allocation of `size` bytes is cut into chunks:
/// the switch is on, the allocation is the pool's size (1 GiB and more) and
/// it is not under Wine. (Views kept in the books alone are no reason not to:
/// see the header.)
pub(super) fn chunk_pages(size: usize) -> Option<usize> {
    if !on() || size < 1 << 30 || super::on_wine() {
        return None;
    }
    Some((chunk_mb() << 20) / PAGE)
}

/// Milliseconds since the first call.
pub(super) fn now_ms() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_millis() as u64
}

/// What is counted, since the start.
#[derive(Clone, Copy)]
pub(super) enum Stat {
    /// Chunks made.
    Chunks,
    /// Chunks recycled, and the pages of commit that gave back.
    Swapped,
    Pages,
    /// Chunks skipped at the swap: a window of DirectStorage's was live;
    /// something changed since they were looked at (an alias view, a write);
    /// the host refused (a section, a view).
    Busy,
    Raced,
    Refused,
    /// Passes that looked at candidates, nanoseconds in them with the
    /// title's mapping locks held, and the longest swap's nanoseconds.
    Passes,
    Nanos,
    Longest,
    /// Pages committed again after a recycle, by what: a fault through the
    /// title's long view; a fault through an alias view; a kernel write or a
    /// read of the GPU side, ahead of it; the title's `VirtualProtect`;
    /// DirectStorage (a write, a window); other (a view of ours, a view
    /// noted).
    AgainFaultPiece,
    AgainFaultAlias,
    AgainRange,
    AgainProtect,
    AgainWrite,
    AgainPage,
    AgainOther,
    /// Windows of DirectStorage's refused because the pages lie in several
    /// chunks (written through a buffer instead).
    SpanningWindows,
    /// Passes left for the next one because the title's mapping lock, or the
    /// views' lock, was not free at once.
    MappingBusy,
    ViewsBusy,
}

const STATS: usize = Stat::ViewsBusy as usize + 1;
static COUNTS: [AtomicU64; STATS] = [const { AtomicU64::new(0) }; STATS];

pub(super) fn count(what: Stat, n: u64) {
    COUNTS[what as usize].fetch_add(n, Ordering::Relaxed);
}

pub(super) fn get(what: Stat) -> u64 {
    COUNTS[what as usize].load(Ordering::Relaxed)
}

/// What a commit by `who` after a recycle is counted as.
pub(super) fn again_by(who: lazy_commit::By) -> Stat {
    match who {
        lazy_commit::By::Write => Stat::AgainWrite,
        lazy_commit::By::Page => Stat::AgainPage,
        lazy_commit::By::Range => Stat::AgainRange,
        lazy_commit::By::Map | lazy_commit::By::Read | lazy_commit::By::View => Stat::AgainOther,
    }
}

/// Whether a chunk may be recycled, from what its books say: some alias view
/// showed it, none does now, the last went (or something last wrote it) at
/// `idle_stamp` (milliseconds since the start plus one; 0: never) and that is
/// `after` milliseconds ago or more at `now`, no pin holds it, and some of its
/// pages are committed.
pub(super) fn ripe(
    used: bool,
    short: usize,
    idle_stamp: u64,
    now: u64,
    after: u64,
    users: usize,
    committed: u64,
) -> bool {
    used && short == 0
        && users == 0
        && committed > 0
        && idle_stamp != 0
        && now.saturating_sub(idle_stamp - 1) >= after
}

/// [`ripe`] for a section, from its books; `pins`: whether a pin that holds
/// it counts (a look from afar leaves them out, so that the swap counts the
/// chunks it found held).
fn ripe_section(section: &Section, now: u64, after: u64, pins: bool) -> bool {
    section.chunked
        && ripe(
            section.used.load(Ordering::SeqCst),
            section.short.load(Ordering::SeqCst),
            section.idle_since.load(Ordering::SeqCst),
            now,
            after,
            if pins {
                section.users.load(Ordering::SeqCst)
            } else {
                0
            },
            section.committed_pages(),
        )
}

/// Starts the thread that recycles, once, with the memory line about it.
pub(super) fn start() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    if !on() {
        // (Chunks made with no switch: by a test, which recycles by hand.)
        return;
    }
    ONCE.call_once(|| {
        miranda_gpu::use_memory_line(line);
        let spawned = std::thread::Builder::new().name("miranda-pool-recycle".into()).spawn(|| {
            loop {
                std::thread::sleep(Duration::from_millis(250));
                pass(after_ms());
            }
        });
        tracing::info!(
            chunk_mb = chunk_mb(),
            after_ms = after_ms(),
            thread = spawned.is_ok(),
            "the stream pool is recycled by chunks wholly free for a while (MIRANDA_POOL_RECYCLE=1, MIRANDA_POOL_RECYCLE_MB, MIRANDA_POOL_RECYCLE_AFTER_MS)"
        );
    });
}

/// The most time a pass holds the title's mapping locks, so that what waits
/// for them (the title's mapping calls, the GPU side's reads) waits for that
/// long at most.
const BUDGET: Duration = Duration::from_millis(15);

/// One look at the chunks: those ripe are recycled, as many as the budget
/// allows. Returns how many were. Safe to call from any thread that holds no
/// lock of the views.
pub(super) fn pass(after: u64) -> usize {
    let now = now_ms();
    let candidates: Vec<Arc<Section>> = SECTIONS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter_map(|s| s.upgrade())
        .filter(|s| ripe_section(s, now, after, false))
        .collect();
    over(&candidates, after)
}

/// [`pass`] over these sections (those of them that are ripe).
pub(super) fn over(candidates: &[Arc<Section>], after: u64) -> usize {
    over_if_free(candidates, after).unwrap_or(0)
}

/// [`over`], but `None` when a pass was left for the next because a lock was
/// not free.
fn over_if_free(candidates: &[Arc<Section>], after: u64) -> Option<usize> {
    let now = now_ms();
    let candidates: Vec<&Arc<Section>> = candidates
        .iter()
        .filter(|s| ripe_section(s, now, after, false))
        .collect();
    if candidates.is_empty() {
        return Some(0);
    }
    // Known to `miranda_gpu::blame` from here to the end: a thread that waits
    // meanwhile is counted as waiting behind the recycler.
    let _recycling = blame::Recycling::begin();
    // Neither is waited for: a thread that waits for a write lock keeps every
    // reader out meanwhile, so a pass that cannot have both at once is left
    // for the next one.
    let Some(changing) = mapping_now() else {
        count(Stat::MappingBusy, 1);
        return None;
    };
    let Some(mut views) = super::physical_now(super::Site::Recycler) else {
        count(Stat::ViewsBusy, 1);
        return None;
    };
    // The time the locks are held, and the budget of it, count from here.
    let began = Instant::now();
    let (mut swapped, mut told, mut left) = (0, Vec::new(), Vec::new());
    for section in candidates {
        if began.elapsed() > BUDGET {
            break;
        }
        let started = Instant::now();
        match swap(&mut views, section, after) {
            Ok((pieces, rest)) => {
                swapped += 1;
                told.extend(pieces);
                left.push(rest);
                COUNTS[Stat::Longest as usize]
                    .fetch_max(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
            }
            Err(Skip::Busy) => count(Stat::Busy, 1),
            Err(Skip::Raced) => count(Stat::Raced, 1),
            Err(Skip::Refused) => count(Stat::Refused, 1),
        }
    }
    count(Stat::Passes, 1);
    count(Stat::Nanos, began.elapsed().as_nanos() as u64);
    drop(views);
    drop(changing);
    // What the swaps left to do, with no lock held ([`Left::finish`]).
    for rest in left {
        rest.finish();
    }
    // What the pieces show is zeros now: told to the GPU side without the
    // views' lock (it must not be called under it).
    for (base, len) in told {
        miranda_gpu::title_memory_written(base, len, true);
    }
    Some(swapped)
}

/// [`over`] for the tests, which run beside others that hold the locks: tries
/// again until a pass is not left for the next.
#[cfg(test)]
pub(super) fn over_when_free(candidates: &[Arc<Section>], after: u64) -> usize {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(swapped) = over_if_free(candidates, after) {
            return swapped;
        }
        assert!(Instant::now() < until, "the locks were never free");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// `what` took `time`: counted for the line of costs ([`blame_line`]).
fn note(what: Cat, time: Duration) {
    blame::note(what, time.as_nanos() as u64);
}

/// Why a chunk was left alone.
#[derive(Debug, PartialEq, Eq)]
enum Skip {
    /// A pin held it (a window of DirectStorage's).
    Busy,
    /// Not ripe any more, or the books of the views did not agree.
    Raced,
    /// The host refused.
    Refused,
}

/// Gives `section`, a chunk, a new section: with the views' lock held (and the
/// remapping of the GPU side). The pieces of the title's long view are mapped
/// again from it, where they were; its own view of ours goes; the books
/// forget its commit. Returns the pieces (address, bytes) whose bytes are
/// zeros now.
fn swap(
    views: &mut super::Held,
    section: &Arc<Section>,
    after: u64,
) -> Result<(Vec<(usize, usize)>, Left), Skip> {
    // The long views that show it ([`super::Shown::long`]) and what the views'
    // books say they are: all of it must agree.
    let id = Arc::as_ptr(section) as usize;
    let pieces: Vec<(usize, usize, usize)> = SHOWN
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .long
        .get(&id)
        .cloned()
        .unwrap_or_default();
    for &(base, len, index) in &pieces {
        let agrees = views.views.get(&base).is_some_and(|(size, slice)| {
            *size == len && slice.index == index && Arc::ptr_eq(&slice.section, section)
        });
        if !agrees {
            return Err(Skip::Raced);
        }
    }
    // Whoever holds a pin now is seen at once: nothing is waited for here.
    if section.users.load(Ordering::SeqCst) != 0 {
        return Err(Skip::Busy);
    }
    let began = Instant::now();
    let new = create_section(section.pages * PAGE);
    note(Cat::SwapCreate, began.elapsed());
    if new.is_null() {
        return Err(Skip::Refused);
    }
    let old = section.handle();
    // Which pieces are views in the books alone: they have no host view, so
    // there is none to unmap and map again (the views' lock is held, which
    // also holds every change of that).
    let soft: Vec<bool> = pieces
        .iter()
        .map(|&(base, _, _)| soft_view_at(base))
        .collect();
    // The GPU side is told the pieces go before anything is done to them, and
    // before the chunk is marked as going: its calls take locks that a thread
    // holding a pin may hold, and that thread must be able to finish.
    let began = Instant::now();
    for &(base, len, _) in &pieces {
        miranda_gpu::title_memory_unmapping(base, len);
    }
    let told_first = began.elapsed();
    // From here no pin is taken: a window of DirectStorage's, or a write
    // under way, would be written into what goes. Whoever came first is seen
    // here, whoever comes after waits (in `Section::pin`) for the end of the
    // host calls below, which take no lock but the kernel's.
    section.retiring.store(true, Ordering::SeqCst);
    let ripe_now = section.users.load(Ordering::SeqCst) == 0;
    if !ripe_now || !ripe_section(section, now_ms(), after, true) {
        section.retiring.store(false, Ordering::SeqCst);
        // SAFETY: the handle made above, shown to no one.
        unsafe { CloseHandle(new) };
        tell_again(&pieces, old);
        return Err(if ripe_now { Skip::Raced } else { Skip::Busy });
    }
    let real: Vec<(usize, usize, usize)> = pieces
        .iter()
        .zip(&soft)
        .filter(|(_, soft)| !**soft)
        .map(|(piece, _)| *piece)
        .collect();
    let began = Instant::now();
    let remapped = remap(&real, old, new);
    note(Cat::SwapRemap, began.elapsed());
    if !remapped {
        section.retiring.store(false, Ordering::SeqCst);
        // SAFETY: the handle made above; its views were unmapped.
        unsafe { CloseHandle(new) };
        tell_again(&pieces, old);
        return Err(Skip::Refused);
    }
    // Our own whole-chunk view of the old section is taken off the section
    // (made again from the new when something asks). It is unmapped later,
    // with no lock held ([`Left::finish`]): a pin of the section is what
    // reads or writes through it, and none is held (checked above) nor taken
    // for the old handle (the handle is the new from here).
    let window = section.window.swap(0, Ordering::AcqRel);
    section.handle.store(new as usize, Ordering::Release);
    // The books forget the commit, with the handle new: a page committed by
    // a handler that began before is undone by the epoch
    // ([`lazy_commit::forget_committed`]).
    let gone = section.lazy.map_or(0, lazy_commit::forget_committed);
    section
        .counts
        .recycled_pages
        .fetch_add(gone, Ordering::Relaxed);
    section.recycled.store(true, Ordering::Relaxed);
    section.retiring.store(false, Ordering::SeqCst);
    // The GPU side knows the new section. The old is let go of, with its
    // window and its handle, by [`Left::finish`] once the locks are dropped:
    // what the GPU side reads in place is of the new from here (the views
    // above), and the old handle stays open until then.
    let began = Instant::now();
    miranda_gpu::title_memory_section(new as usize, (section.pages * PAGE) as u64, false);
    for &(base, len, index) in &pieces {
        miranda_gpu::title_memory_remapped(base, len);
        miranda_gpu::title_memory_view(base, len, new as usize, (index * PAGE) as u64);
    }
    note(Cat::SwapGpu, told_first + began.elapsed());
    count(Stat::Swapped, 1);
    count(Stat::Pages, gone);
    let left = Left {
        old,
        window,
        bytes: section.pages * PAGE,
        lazy: section.lazy.is_some(),
    };
    Ok((
        pieces.iter().map(|&(base, len, _)| (base, len)).collect(),
        left,
    ))
}

/// What a swap leaves to do once the locks are dropped: the old section is
/// let go of. Nothing reaches it any more (the title's views, the GPU side's
/// views and the books show the new section, and our window was taken off the
/// section), so none of this needs a lock, and none of it holds anyone up.
struct Left {
    old: HANDLE,
    /// Our view of the whole old section, or 0 or [`super::NO_WINDOW`].
    window: usize,
    bytes: usize,
    /// The window was entered in the registry of lazily committed views.
    lazy: bool,
}

/// Test only: what [`Left::finish`] did, by old handle: the step, and whether
/// the thread held the views' lock then.
#[cfg(test)]
pub(super) static FINISHED: std::sync::Mutex<Vec<(usize, &'static str, bool)>> =
    std::sync::Mutex::new(Vec::new());

impl Left {
    /// In this order: the GPU side lets go of the old section (its own whole
    /// view of it, the heaps it made of it), our window is unmapped, and the
    /// handle is closed, which gives the commit back (the last view of it
    /// went before).
    fn finish(self) {
        let step = |what: &'static str| {
            #[cfg(test)]
            FINISHED.lock().unwrap_or_else(|e| e.into_inner()).push((
                self.old as usize,
                what,
                super::HOLDING.get(),
            ));
            #[cfg(not(test))]
            let _ = what;
        };
        let began = Instant::now();
        step("let go");
        miranda_gpu::title_memory_section_gone(self.old as usize);
        note(Cat::SwapGone, began.elapsed());
        step("window");
        let began = Instant::now();
        if self.window != 0 && self.window != super::NO_WINDOW {
            if self.lazy {
                lazy_commit::unregister(self.window, self.bytes);
            }
            // SAFETY: our view, taken off the section by the swap; no pin
            // holds it and none can be taken of it.
            unsafe {
                UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
                    Value: self.window as *mut std::ffi::c_void,
                })
            };
        }
        note(Cat::SwapWindow, began.elapsed());
        let began = Instant::now();
        step("close");
        // SAFETY: our handle; every view of the old section is unmapped.
        unsafe { CloseHandle(self.old) };
        note(Cat::SwapClose, began.elapsed());
    }
}

/// [`miranda_gpu::title_memory_remapping`] if it is had at once, or in a few
/// tries a fraction of a millisecond apart (a read in place of a frame ends
/// within that, mostly): not waited for as a writer, which keeps the readers
/// out while it waits.
fn mapping_now() -> Option<miranda_gpu::Remapping> {
    for attempt in 0..4 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_micros(200));
        }
        if let Some(changing) = miranda_gpu::title_memory_remapping_now() {
            return Some(changing);
        }
    }
    None
}

/// The GPU side is told the pieces are views of `handle` again, as they were
/// (a swap that was begun and left).
fn tell_again(pieces: &[(usize, usize, usize)], handle: HANDLE) {
    for &(base, len, index) in pieces {
        miranda_gpu::title_memory_remapped(base, len);
        miranda_gpu::title_memory_view(base, len, handle as usize, (index * PAGE) as u64);
    }
}

/// The pieces, views of the old section at their addresses, unmapped to
/// placeholders and mapped again from `new`. All or none: on a failure
/// what was changed is mapped from `old` again. Whether it was done. (The
/// GPU side is told by the caller.)
fn remap(pieces: &[(usize, usize, usize)], old: HANDLE, new: HANDLE) -> bool {
    let map = |handle: HANDLE, (base, len, index): (usize, usize, usize)| -> bool {
        // SAFETY: maps a section over a placeholder of the right length; acts only on one.
        let view = unsafe {
            MapViewOfFile3(
                handle,
                GetCurrentProcess(),
                base as *const std::ffi::c_void,
                (index * PAGE) as u64,
                len,
                MEM_REPLACE_PLACEHOLDER,
                PAGE_READWRITE,
                std::ptr::null_mut(),
                0,
            )
        };
        view.Value as usize == base
    };
    let unmap = |(base, _, _): (usize, usize, usize)| -> bool {
        // SAFETY: a view of the old section we mapped; it becomes a placeholder again.
        let gone = unsafe {
            UnmapViewOfFile2(
                GetCurrentProcess(),
                MEMORY_MAPPED_VIEW_ADDRESS {
                    Value: base as *mut std::ffi::c_void,
                },
                MEM_PRESERVE_PLACEHOLDER,
            )
        };
        gone != 0
    };
    let (mut unmapped, mut mapped) = (0, 0);
    let mut failed = false;
    for &piece in pieces {
        if !unmap(piece) {
            failed = true;
            break;
        }
        unmapped += 1;
    }
    if !failed {
        for &piece in pieces {
            if !map(new, piece) {
                failed = true;
                break;
            }
            mapped += 1;
        }
    }
    if !failed {
        return true;
    }
    tracing::warn!(error = %std::io::Error::last_os_error(), pieces = pieces.len(), "recycling a chunk of the pool: the host refused; it is left as it was");
    // Back as they were: what was mapped from the new section is unmapped,
    // every unmapped piece mapped from the old.
    for &piece in &pieces[..mapped] {
        let _ = unmap(piece);
    }
    for &piece in &pieces[..unmapped] {
        if !map(old, piece) {
            tracing::error!(
                at = format_args!("{:#x}", piece.0),
                bytes = piece.1,
                "recycling a chunk of the pool: a piece of the title's view could not be mapped again"
            );
        }
    }
    false
}

/// The process's time in the kernel and out of it, in seconds, and its page
/// faults, since it began: what a recycle costs is paid in the kernel (pages
/// zeroed again, views unmapped), where no counter of ours reaches.
fn process_figures() -> (f64, f64, u64) {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetProcessTimes;
    let blank = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut ended, mut kernel, mut user) = (blank, blank, blank, blank);
    let seconds = |t: FILETIME| {
        ((u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)) as f64 / 1e7
    };
    // SAFETY: our own process, and sized structures to fill.
    let (times, counters) = unsafe {
        let me = GetCurrentProcess();
        let times = GetProcessTimes(me, &mut created, &mut ended, &mut kernel, &mut user);
        let mut counters: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        counters.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        K32GetProcessMemoryInfo(me, &mut counters, counters.cb);
        (times, counters)
    };
    if times == 0 {
        return (0.0, 0.0, u64::from(counters.PageFaultCount));
    }
    (
        seconds(kernel),
        seconds(user),
        u64::from(counters.PageFaultCount),
    )
}

/// The memory line of what the recycling and the runtime's locks cost the
/// threads (`MIRANDA_MEMORY_POOLS=1`), since the start, with or without
/// recycling (a run that does not recycle shows what it waits for in any
/// case, to compare): see `miranda_gpu::blame`.
pub(super) fn blame_line() -> Option<String> {
    use blame::{text, threads_text};
    let ms = |cat: Cat| blame::figures(cat)[1] as f64 / 1e6;
    let mb = |cat: Cat| blame::figures(cat)[3] >> 20;
    let (kernel, user, faults) = process_figures();
    let [calls, sampled, sampled_ns, whole] = miranda_gpu::beside_figures();
    let commits = [
        Cat::CommitFirst,
        Cat::CommitFaultPiece,
        Cat::CommitFaultAlias,
        Cat::CommitRange,
        Cat::CommitProtect,
        Cat::CommitWrite,
        Cat::CommitPage,
        Cat::CommitOther,
    ];
    let behind = [Cat::PhysicalBehind, Cat::MapWriteBehind, Cat::MapReadBehind];
    let other = [Cat::PhysicalOther, Cat::MapWriteOther, Cat::MapReadOther];
    Some(format!(
        "memory pools, what recycling and the runtime's locks cost the threads, since the start (MIRANDA_MEMORY_POOLS=1; the same lines with and without MIRANDA_POOL_RECYCLE=1): \
         waits for the views' lock: the recycler's own {}, other threads while a pass was under way {}, otherwise {}; \
         waits for the mapping lock of a change: the recycler's own {}, behind a pass {}, otherwise {}; \
         reads of title memory in place that waited for the mapping lock: behind a pass {}, otherwise {}; \
         reads in place refused at once (made the other way): behind a pass {}, otherwise {}; \
         threads that waited most behind a pass: {}; and otherwise: {}; \
         pages committed for the first time, time in the system call: {}; and again after a recycle: {} by faults through the title's long view, {} through an alias view, {} ahead of kernel writes and reads of the GPU side, \
         {} by the title's VirtualProtect, {} by DirectStorage's writes, {} by its windows, {} by other views of ours; the threads that paid most: {}; \
         views of ours made again: {} windows of chunks, {} whole views beside the title's (the search for one: {} calls, {} timed, {:.2} us each, {} such views now); \
         writes beside the title's view refused because the range lay in more than one section: {} ({} MB); \
         DirectStorage written through a buffer: {} ({} MB, the buffer and the copy {:.1} ms), of which no window because the pages lie in more than one chunk: {} requests ({} MB), because they are not consecutive pages of one section: {} ({} MB); \
         waits for the views' lock by who waited and what held it: {}; \
         the title's VirtualQuery {} and VirtualProtect {} through our hooks; \
         what a swap spends: with the locks held, new section {:.1} ms, views of the title mapped again {:.1} ms, the GPU side told {:.1} ms; with none held, the GPU side let go of the old section {:.1} ms, our window {:.1} ms, old handle closed {:.1} ms (the commit goes back there); \
         the process: {kernel:.1} s in the kernel, {user:.1} s out of it, {faults} page faults",
        text(Cat::PhysicalRecycler),
        text(Cat::PhysicalBehind),
        text(Cat::PhysicalOther),
        text(Cat::MapWriteRecycler),
        text(Cat::MapWriteBehind),
        text(Cat::MapWriteOther),
        text(Cat::MapReadBehind),
        text(Cat::MapReadOther),
        blame::figures(Cat::MapRefusedBehind)[0],
        blame::figures(Cat::MapRefusedOther)[0],
        threads_text(&behind, 3),
        threads_text(&other, 3),
        text(Cat::CommitFirst),
        text(Cat::CommitFaultPiece),
        text(Cat::CommitFaultAlias),
        text(Cat::CommitRange),
        text(Cat::CommitProtect),
        text(Cat::CommitWrite),
        text(Cat::CommitPage),
        text(Cat::CommitOther),
        threads_text(&commits, 3),
        text(Cat::WindowMade),
        text(Cat::BesideMade),
        calls,
        sampled,
        if sampled == 0 {
            0.0
        } else {
            sampled_ns as f64 / sampled as f64 / 1000.0
        },
        whole,
        blame::figures(Cat::BesideScattered)[0],
        mb(Cat::BesideScattered),
        blame::figures(Cat::DsBuffer)[0],
        mb(Cat::DsBuffer),
        ms(Cat::DsBuffer),
        blame::figures(Cat::DsSpanning)[0],
        mb(Cat::DsSpanning),
        blame::figures(Cat::DsSplit)[0],
        mb(Cat::DsSplit),
        super::waits_text(),
        text(Cat::HookQuery),
        text(Cat::HookProtect),
        ms(Cat::SwapCreate),
        ms(Cat::SwapRemap),
        ms(Cat::SwapGpu),
        ms(Cat::SwapGone),
        ms(Cat::SwapWindow),
        ms(Cat::SwapClose),
    ))
}

/// The memory line about recycling (`MIRANDA_MEMORY_POOLS=1`).
pub(super) fn line() -> Option<String> {
    let mb = |pages: u64| (pages * PAGE as u64) >> 20;
    let nanos = |what: Stat| get(what) as f64 / 1e6;
    let again: u64 = [
        Stat::AgainFaultPiece,
        Stat::AgainFaultAlias,
        Stat::AgainRange,
        Stat::AgainProtect,
        Stat::AgainWrite,
        Stat::AgainPage,
        Stat::AgainOther,
    ]
    .into_iter()
    .map(get)
    .sum();
    Some(format!(
        "memory pools, the stream pool recycled by chunks (MIRANDA_POOL_RECYCLE=1, chunks of {} MB, wholly free for {} ms): {} chunks; \
         recycled {} chunks, giving back the commit of {} pages ({} MB); skipped at the swap: {} with a window of DirectStorage's live, {} changed meanwhile, {} refused by the host; \
         {:.1} ms in {} passes with the mapping locks held, the longest swap {:.2} ms; \
         pages committed again after a recycle: {} ({} MB): {} by faults through the title's long view, {} by faults through an alias view, \
         {} ahead of kernel writes and reads of the GPU side, {} by the title's VirtualProtect, {} by DirectStorage writes, {} by DirectStorage windows, {} by other views of ours; \
         DirectStorage windows refused for pages in more than one chunk (written through a buffer): {}; \
         passes left for the next because the mapping lock was not free in a few tries: {}, because the views' lock was not free: {}",
        chunk_mb(),
        after_ms(),
        get(Stat::Chunks),
        get(Stat::Swapped),
        get(Stat::Pages),
        mb(get(Stat::Pages)),
        get(Stat::Busy),
        get(Stat::Raced),
        get(Stat::Refused),
        nanos(Stat::Nanos),
        get(Stat::Passes),
        nanos(Stat::Longest),
        again,
        mb(again),
        get(Stat::AgainFaultPiece),
        get(Stat::AgainFaultAlias),
        get(Stat::AgainRange),
        get(Stat::AgainProtect),
        get(Stat::AgainWrite),
        get(Stat::AgainPage),
        get(Stat::AgainOther),
        get(Stat::SpanningWindows),
        get(Stat::MappingBusy),
        get(Stat::ViewsBusy),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_have_their_defaults() {
        assert_eq!(chunk_mb_from(None), 1);
        assert_eq!(chunk_mb_from(Some("4")), 4);
        assert_eq!(chunk_mb_from(Some(" 4 ")), 4);
        assert_eq!(chunk_mb_from(Some("16")), 1, "only 1 and 4");
        assert_eq!(chunk_mb_from(Some("lots")), 1);
        assert_eq!(after_from(None), 2000);
        assert_eq!(after_from(Some("500")), 500);
        assert_eq!(after_from(Some("soon")), 2000);
    }

    /// A chunk is ripe when an alias view showed it, none does, it has been
    /// idle for the time, no pin holds it and some page is committed.
    #[test]
    fn a_chunk_is_ripe_when_it_has_been_idle_long_enough() {
        // (used, short, idle stamp, now, after, users, committed)
        assert!(
            ripe(true, 0, 1001, 3001, 2000, 0, 5),
            "idle since 1000 ms: 2000 ms ago at 3001"
        );
        assert!(ripe(true, 0, 1001, 3000, 2000, 0, 5), "exactly after");
        assert!(
            !ripe(true, 0, 1001, 2999, 2000, 0, 5),
            "a millisecond short"
        );
        assert!(ripe(true, 0, 1, 0, 0, 0, 1), "after 0: at once");
        assert!(
            !ripe(false, 0, 1001, 9999, 2000, 0, 5),
            "no alias view ever showed it"
        );
        assert!(
            !ripe(true, 1, 1001, 9999, 2000, 0, 5),
            "an alias view shows a page"
        );
        assert!(!ripe(true, 0, 0, 9999, 2000, 0, 5), "never idle (no stamp)");
        assert!(!ripe(true, 0, 1001, 9999, 2000, 1, 5), "a window holds it");
        assert!(
            !ripe(true, 0, 1001, 9999, 2000, 0, 0),
            "nothing committed: nothing to give back"
        );
        // The stamp is later than now (a write just before): saturates, not ripe.
        assert!(!ripe(true, 0, 5001, 3000, 2000, 0, 5));
    }

    #[test]
    fn commits_after_a_recycle_are_counted_by_what_made_them() {
        use lazy_commit::By;
        let of = |by| again_by(by) as usize;
        assert_eq!(of(By::Write), Stat::AgainWrite as usize);
        assert_eq!(of(By::Page), Stat::AgainPage as usize);
        assert_eq!(of(By::Range), Stat::AgainRange as usize);
        assert_eq!(of(By::View), Stat::AgainOther as usize);
        assert_eq!(of(By::Map), Stat::AgainOther as usize);
    }
}
