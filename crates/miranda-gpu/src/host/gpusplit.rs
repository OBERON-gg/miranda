//! How the card's time splits between the kinds of lists of a submission, by
//! its own timestamps (`MIRANDA_GPU_SPLIT=1`; off by default): the list that
//! does steps of ours on the card ahead of the title's ([`super::card_steps`]),
//! the preludes that upload textures ahead of each title list, the title's
//! lists themselves (with what we record inside them: copies at their place,
//! refreshes of host copies), and the compare of copies in the card's memory
//! behind them. A list made once, of nothing but a timestamp, stands in front
//! of each of these; the stretch from one stamp to the next is the kind that
//! stamp names.
//!
//! The frame line's card clock (`card_clock_line`) says how long work of ours
//! was queued; a PIX timing capture of the opening's cell block said the card
//! works ~40 ms a frame there (2026-11-28). This says whose lists that is.

use std::collections::VecDeque;
use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::Host;

/// Stamps kept in the ring; a slot is used again only once the fence of the
/// submission that last used it has been reached.
const SLOTS: usize = 8192;

/// The kinds of lists a stretch between two stamps belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// Steps of ours done on the card in front of the title's lists.
    Steps = 0,
    /// A title list's prelude (texture uploads).
    Prelude = 1,
    /// A title list (and what we record inside it).
    Title = 2,
    /// The compare of copies in the card's memory, behind the lists.
    Compare = 3,
    /// The stamp behind the last list: no stretch follows it.
    End = 4,
}

const KINDS: usize = 4;

pub(super) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("MIRANDA_GPU_SPLIT"))
}

struct Ring {
    _allocator: ID3D12CommandAllocator,
    _heap: ID3D12QueryHeap,
    _back: ID3D12Resource,
    /// The mapped results, one tick count a slot.
    data: usize,
    lists: Vec<ID3D12CommandList>,
    ticks_per_ms: f64,
    next: usize,
    /// The fence of the submission that last used each slot; 0: unused.
    last_fence: Vec<u64>,
    /// Submissions sent with stamps, not read yet: their fence, and their
    /// stamps in order with the kind of the stretch each begins.
    pending: VecDeque<(u64, Vec<(usize, Kind)>)>,
    /// Since the last frame-rate line: ticks per kind, submissions read,
    /// submissions sent without stamps (the ring was full).
    ticks: [u64; KINDS],
    read: u64,
    skipped: u64,
}

// SAFETY: free-threaded objects, and a mapping only read under the lock.
unsafe impl Send for Ring {}

static RING: Mutex<Option<Option<Ring>>> = Mutex::new(None);

/// The stamps of one submission being built: slots taken, not yet sent.
pub(super) struct Stamper {
    stamps: Vec<(usize, Kind)>,
    full: bool,
}

impl Stamper {
    pub(super) fn new() -> Option<Self> {
        on().then(|| Stamper { stamps: Vec::new(), full: false })
    }

    /// The list to put next in the submission, in front of a stretch of
    /// `kind` (or behind the last list, [`Kind::End`]); `None` when the ring
    /// has no free slot: the submission then goes without stamps.
    pub(super) fn stamp(&mut self, host: &Host, kind: Kind) -> Option<ID3D12CommandList> {
        if self.full {
            return None;
        }
        let mut made = RING.lock().unwrap_or_else(|e| e.into_inner());
        let ring = made
            .get_or_insert_with(|| {
                host.make_split_ring()
                    .inspect_err(|e| tracing::warn!(error = %e, "MIRANDA_GPU_SPLIT: no stamps"))
                    .ok()
            })
            .as_mut()?;
        // SAFETY: a plain query of the fence that follows every submission.
        let completed = unsafe { host.fence.GetCompletedValue() };
        let i = (ring.next + self.stamps.len()) % SLOTS;
        if completed == u64::MAX || ring.last_fence[i] > completed {
            self.full = true;
            return None;
        }
        self.stamps.push((i, kind));
        Some(ring.lists[i].clone())
    }

    /// The submission goes to the card with fence `target`: its stamps are
    /// read once that fence is reached. (Without the end stamp, the last
    /// stretch has no end: such a submission is dropped.)
    pub(super) fn sent(self, target: u64) {
        let mut made = RING.lock().unwrap_or_else(|e| e.into_inner());
        let Some(Some(ring)) = made.as_mut() else {
            return;
        };
        if self.full || self.stamps.last().map(|s| s.1) != Some(Kind::End) {
            ring.skipped += 1;
            // Slots already in the lists still run: kept from reuse.
            for &(i, _) in &self.stamps {
                ring.last_fence[i] = target;
            }
            ring.next = (ring.next + self.stamps.len()) % SLOTS;
            return;
        }
        for &(i, _) in &self.stamps {
            ring.last_fence[i] = target;
        }
        ring.next = (ring.next + self.stamps.len()) % SLOTS;
        ring.pending.push_back((target, self.stamps));
    }
}

/// Reads the stamps of submissions whose fence `completed` has reached.
pub(super) fn collect(completed: u64) {
    let mut made = RING.lock().unwrap_or_else(|e| e.into_inner());
    let Some(Some(ring)) = made.as_mut() else {
        return;
    };
    while ring.pending.front().is_some_and(|p| p.0 <= completed) {
        let Some((_, stamps)) = ring.pending.pop_front() else { break };
        // SAFETY: every slot read is inside the mapping, and the fence that
        // followed its resolve has been reached; the CPU never writes it.
        let at = |i: usize| unsafe { (ring.data as *const u64).add(i).read_volatile() };
        for pair in stamps.windows(2) {
            let ((a, kind), (b, _)) = (pair[0], pair[1]);
            let (start, end) = (at(a), at(b));
            if kind != Kind::End && end >= start && start != 0 {
                ring.ticks[kind as usize] += end - start;
            }
        }
        ring.read += 1;
    }
}

/// For the frame-rate line, per frame: the card's milliseconds per kind of list.
pub(super) fn line(frames: f64) {
    let mut made = RING.lock().unwrap_or_else(|e| e.into_inner());
    let Some(Some(ring)) = made.as_mut() else {
        return;
    };
    let ticks = std::mem::take(&mut ring.ticks);
    let (read, skipped) = (std::mem::take(&mut ring.read), std::mem::take(&mut ring.skipped));
    let ms = |t: u64| t as f64 / ring.ticks_per_ms / frames;
    tracing::info!(
        "the card's time per frame by kind of list (MIRANDA_GPU_SPLIT): steps of ours ahead {:.2} ms, preludes {:.2} ms, \
         title lists (with what we record in them) {:.2} ms, compares behind {:.2} ms; all {:.2} ms in {:.1} submissions read, \
         {:.1} without stamps",
        ms(ticks[0]),
        ms(ticks[1]),
        ms(ticks[2]),
        ms(ticks[3]),
        ms(ticks.iter().sum()),
        read as f64 / frames,
        skipped as f64 / frames,
    );
}

impl Host {
    fn make_split_ring(&self) -> windows::core::Result<Ring> {
        let device = &self.device;
        // SAFETY: plain object creation; lists of one allocator recorded one
        // after the other and closed, never reset.
        unsafe {
            let mut heap: Option<ID3D12QueryHeap> = None;
            device.CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC {
                    Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                    Count: SLOTS as u32,
                    NodeMask: 0,
                },
                &mut heap,
            )?;
            let heap = heap.ok_or_else(windows::core::Error::empty)?;
            let back = self.read_back_buffer(8 * SLOTS as u64).ok_or_else(windows::core::Error::empty)?;
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data))?;
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let mut lists = Vec::with_capacity(SLOTS);
            for i in 0..SLOTS as u32 {
                let list: ID3D12GraphicsCommandList =
                    device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
                list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, i);
                list.ResolveQueryData(&heap, D3D12_QUERY_TYPE_TIMESTAMP, i, 1, &back, u64::from(i) * 8);
                list.Close()?;
                lists.push(list.cast()?);
            }
            tracing::info!(slots = SLOTS, "MIRANDA_GPU_SPLIT: timestamp lists made");
            Ok(Ring {
                _allocator: allocator,
                _heap: heap,
                _back: back,
                data: data as usize,
                lists,
                ticks_per_ms: self.queue.GetTimestampFrequency()? as f64 / 1000.0,
                next: 0,
                last_fence: vec![0; SLOTS],
                pending: VecDeque::new(),
                ticks: [0; KINDS],
                read: 0,
                skipped: 0,
            })
        }
    }
}
