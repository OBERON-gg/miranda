//! The card's time per pipeline inside the title's lists
//! (`VICTORY_GPU_SHADERS=1`; off by default): a timestamp in front of each
//! draw, dispatch and indirect execution, in front of each copy of ours
//! recorded in the list, and one at its end. The stretch from one stamp to the
//! next is the pipeline (or our copy) that stamp names; overlapping work smears
//! between neighbours, but the sums hold.
//!
//! The stamps of a list recording take chunks of one query heap; the list
//! resolves them into one read-back buffer when it is closed, and they are read
//! when it is next reset: the card has run every submission of it by then.
//!
//! Why: in the opening's cell block the title's lists take 40-45 ms of the
//! card a frame, our own lists ~1 ms (`VICTORY_GPU_SPLIT`, 2026-11-28). This
//! says which of the title's ~6,600 draws a frame that is.

use std::collections::HashMap;
use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D12::*;

use super::{HostList, host};

/// Stamps per chunk, and chunks in the heap.
const CHUNK: u32 = 256;
const CHUNKS: u32 = 4096;

/// The stamp behind a list's last one: no stretch follows it.
pub(crate) const END: usize = 0;
/// A copy of ours at its place in a title list ([`super::place`]).
pub(crate) const OURS_PLACED_COPY: usize = 1;
/// Constants copied at their place for a draw ([`super::place`]).
pub(crate) const OURS_CONSTANTS: usize = 2;

pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("VICTORY_GPU_SHADERS"))
}

struct Pool {
    heap: ID3D12QueryHeap,
    back: ID3D12Resource,
    /// The read-back buffer's mapping: a tick count per stamp.
    data: usize,
    free: Vec<u32>,
    ticks_per_ms: f64,
}

// SAFETY: free-threaded objects, a mapping read and written under the lock.
unsafe impl Send for Pool {}

static POOL: Mutex<Option<Option<Pool>>> = Mutex::new(None);

/// Since the last frame-rate line: ticks and stretches per pipeline, and the
/// stamps left out because the heap had no free chunk.
static SUMS: Mutex<Option<(HashMap<usize, (u64, u64)>, u64)>> = Mutex::new(None);

/// The names of the pipelines seen, by key.
static NAMES: Mutex<Option<HashMap<usize, String>>> = Mutex::new(None);

/// One list recording's stamps: its chunks, how many of the last one are used,
/// and each stamp's slot and key.
#[derive(Default)]
pub(crate) struct ListStamps {
    chunks: Vec<u32>,
    used: u32,
    marks: Vec<(u32, usize)>,
}

fn with_pool<R>(f: impl FnOnce(&mut Pool) -> R) -> Option<R> {
    let mut made = POOL.lock().unwrap_or_else(|e| e.into_inner());
    let pool = made
        .get_or_insert_with(|| {
            make_pool()
                .inspect_err(|e| tracing::warn!(error = %e, "VICTORY_GPU_SHADERS: no stamps"))
                .ok()
        })
        .as_mut()?;
    Some(f(pool))
}

fn make_pool() -> windows::core::Result<Pool> {
    let host = host().ok_or_else(windows::core::Error::empty)?;
    let count = CHUNK * CHUNKS;
    // SAFETY: plain object creation; the mapping spans the buffer.
    unsafe {
        let mut heap: Option<ID3D12QueryHeap> = None;
        host.device.CreateQueryHeap(
            &D3D12_QUERY_HEAP_DESC {
                Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                Count: count,
                NodeMask: 0,
            },
            &mut heap,
        )?;
        let heap = heap.ok_or_else(windows::core::Error::empty)?;
        let back = host.read_back_buffer(8 * u64::from(count)).ok_or_else(windows::core::Error::empty)?;
        let mut data = std::ptr::null_mut();
        back.Map(0, None, Some(&mut data))?;
        tracing::info!(stamps = count, "VICTORY_GPU_SHADERS: stamps made");
        Ok(Pool {
            heap,
            back,
            data: data as usize,
            free: (0..CHUNKS).rev().collect(),
            ticks_per_ms: host.queue.GetTimestampFrequency()? as f64 / 1000.0,
        })
    }
}

/// A stamp in `list` (open, about to record what `key` names); `name` says
/// what that is, asked the first time the key is seen.
pub(crate) fn mark(list: &HostList, key: usize, name: impl FnOnce() -> String) {
    if !on() {
        return;
    }
    let mut stamps = list.shader_stamps.lock().unwrap_or_else(|e| e.into_inner());
    if stamps.chunks.is_empty() || stamps.used == CHUNK {
        let Some(Some(chunk)) = with_pool(|pool| pool.free.pop()) else {
            if let Some((_, dropped)) = SUMS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                *dropped += 1;
            }
            return;
        };
        stamps.chunks.push(chunk);
        stamps.used = 0;
    }
    let slot = stamps.chunks[stamps.chunks.len() - 1] * CHUNK + stamps.used;
    stamps.used += 1;
    stamps.marks.push((slot, key));
    drop(stamps);
    if key != END {
        let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
        names.get_or_insert_with(Default::default).entry(key).or_insert_with(name);
    }
    let heap = with_pool(|pool| pool.heap.clone());
    if let Some(heap) = heap {
        // SAFETY: an open list, our heap, a slot of this recording.
        unsafe { list.list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, slot) };
    }
}

/// The list is closed: the end stamp, and every stamp resolved into the
/// read-back buffer (zeroed first, so that a recording never run reads as none).
pub(crate) fn close(list: &HostList) {
    if !on() {
        return;
    }
    if list.shader_stamps.lock().unwrap_or_else(|e| e.into_inner()).marks.is_empty() {
        return;
    }
    mark(list, END, String::new);
    let stamps = list.shader_stamps.lock().unwrap_or_else(|e| e.into_inner());
    let last = stamps.chunks.len().saturating_sub(1);
    let _ = with_pool(|pool| {
        for (k, &chunk) in stamps.chunks.iter().enumerate() {
            let n = if k == last { stamps.used } else { CHUNK };
            let first = chunk * CHUNK;
            // SAFETY: the mapping spans every slot; the card writes these
            // only by the resolve recorded below, after this.
            unsafe { std::ptr::write_bytes((pool.data as *mut u64).add(first as usize), 0, n as usize) };
            // SAFETY: an open list, our heap and read-back buffer, slots of
            // this recording.
            unsafe {
                list.list.ResolveQueryData(&pool.heap, D3D12_QUERY_TYPE_TIMESTAMP, first, n, &pool.back, 8 * u64::from(first));
            }
        }
    });
}

/// The list is reset (every submission of its recording has run): its
/// stretches are added up per pipeline, and its chunks freed.
pub(crate) fn harvest(list: &HostList) {
    if !on() {
        return;
    }
    let stamps = std::mem::take(&mut *list.shader_stamps.lock().unwrap_or_else(|e| e.into_inner()));
    if stamps.chunks.is_empty() {
        return;
    }
    let _ = with_pool(|pool| {
        // SAFETY: every slot read is inside the mapping; the card has run the
        // resolve (the list is being reset).
        let at = |slot: u32| unsafe { (pool.data as *const u64).add(slot as usize).read_volatile() };
        let ticks_per_s = (pool.ticks_per_ms * 1000.0) as u64;
        let mut sums = SUMS.lock().unwrap_or_else(|e| e.into_inner());
        let (by_key, _) = sums.get_or_insert_with(Default::default);
        for pair in stamps.marks.windows(2) {
            let ((a, key), (b, _)) = (pair[0], pair[1]);
            let (start, end) = (at(a), at(b));
            // Never run (zeros), or not in order: left out.
            if key == END || start == 0 || end < start || end - start > ticks_per_s {
                continue;
            }
            let e = by_key.entry(key).or_insert((0, 0));
            *e = (e.0 + (end - start), e.1 + 1);
        }
        pool.free.extend(stamps.chunks.iter().copied());
    });
}

/// For the frame-rate line, per frame: the pipelines that took the card longest
/// in the title's lists, with how many stretches each.
pub(crate) fn line(frames: f64) {
    if !on() {
        return;
    }
    let Some(ticks_per_ms) = with_pool(|pool| pool.ticks_per_ms) else {
        return;
    };
    let (by_key, dropped) = SUMS.lock().unwrap_or_else(|e| e.into_inner()).take().unwrap_or_default();
    if by_key.is_empty() {
        return;
    }
    let all: u64 = by_key.values().map(|v| v.0).sum();
    let pipelines = by_key.len();
    let names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    let name = |key: usize| -> String {
        match key {
            OURS_PLACED_COPY => "OURS: copies at their place".into(),
            OURS_CONSTANTS => "OURS: constants copied at their place".into(),
            k => names.as_ref().and_then(|n| n.get(&k)).cloned().unwrap_or_else(|| format!("{k:#x}")),
        }
    };
    // By shaders, not by pipeline object: one program set in several
    // pipelines (other states) is one entry.
    let mut by_name: HashMap<String, (u64, u64)> = HashMap::new();
    for (k, (t, n)) in by_key {
        let e = by_name.entry(name(k)).or_insert((0, 0));
        *e = (e.0 + t, e.1 + n);
    }
    drop(names);
    let ours: Vec<(String, (u64, u64))> =
        by_name.iter().filter(|(k, _)| k.starts_with("OURS")).map(|(k, v)| (k.clone(), *v)).collect();
    let mut top: Vec<(String, (u64, u64))> = by_name.into_iter().collect();
    top.sort_unstable_by_key(|(_, (t, _))| std::cmp::Reverse(*t));
    let ms = |t: u64| t as f64 / ticks_per_ms / frames;
    let shown: Vec<String> = top
        .iter()
        .take(15)
        .map(|(k, (t, n))| format!("{:.2} ms {} x{:.0}", ms(*t), k, *n as f64 / frames))
        .collect();
    let ours: Vec<String> = ours.iter().map(|(k, (t, n))| format!("{:.2} ms {} x{:.0}", ms(*t), k, *n as f64 / frames)).collect();
    tracing::info!(
        "the card's time per frame in the title's lists by pipeline (VICTORY_GPU_SHADERS): all {:.2} ms in {} pipelines ({} \
         shader sets), {:.1} stamps a frame left out; ours: {}; the longest: {}",
        ms(all),
        pipelines,
        top.len(),
        dropped as f64 / frames,
        if ours.is_empty() { "none".into() } else { ours.join(", ") },
        shown.join("; ")
    );
}
