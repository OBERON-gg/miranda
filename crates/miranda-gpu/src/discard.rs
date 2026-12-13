//! Textures the title discards: a texture barrier from the undefined layout
//! with the discard flag says "what this holds no longer matters". On the
//! console the next reads of texels no pass wrote see zero (guess: fresh or
//! cleared compressed memory); the host copy keeps whatever it held, and a
//! pass that writes only some texels leaves old ones in place (the 8x8
//! blocks on car glass: one pass writes part of a 1280x720 R11G11B10
//! texture, zeroing it first removed them; the title discards that texture
//! straight into the unordered-access layout every frame, and zeroing at
//! the discard removed them too, in two runs, at no frame rate cost seen).
//!
//! `MIRANDA_DISCARD_LOG=1` counts those barriers by texture description and
//! logs each new description once (and the counts now and then).
//! `MIRANDA_DISCARD_ZERO` (on by default; `0` turns it off) sets the whole
//! texture to zero bits there (a copy
//! from a zeroed texture of the same description), when the barrier covers
//! every subresource and the layout after is not one a pass fills whole
//! (render target, depth write, copy or resolve destination); `all` zeroes
//! for every layout; a list of DXGI format numbers (`26` or `26,10`) zeroes
//! only those formats. Textures discarded for some subresources only are left
//! (zeroing all of them would lose the others), as are depth and multisample
//! textures.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_DIMENSION_TEXTURE3D, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
    D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATES, D3D12_TEXTURE_LAYOUT_UNKNOWN, ID3D12Resource,
};

use crate::object::This;

/// `D3D12_BARRIER_LAYOUT_UNDEFINED`.
const UNDEFINED: u32 = 0xffff_ffff;
/// `D3D12_TEXTURE_BARRIER_FLAG_DISCARD`.
const DISCARD: u32 = 0x1;
/// Layouts a pass fills whole, or a copy or resolve does: render target,
/// depth write, copy destination (any queue), resolve destination.
const FILLED_WHOLE: [u32; 6] = [2, 4, 8, 10, 23, 29];
/// The host's copy-destination state.
const COPY_DEST: u32 = 0x400;

/// What is wanted: bit 0 log, bit 1 zero.
fn wanted() -> u8 {
    static ON: OnceLock<u8> = OnceLock::new();
    *ON.get_or_init(|| {
        let set = |k: &str| std::env::var(k).is_ok_and(|v| !v.trim().is_empty() && v.trim() != "0");
        let zero = std::env::var("MIRANDA_DISCARD_ZERO").map_or(true, |v| v.trim() != "0");
        let on = u8::from(set("MIRANDA_DISCARD_LOG")) | (u8::from(zero) << 1);
        if on != 0 {
            tracing::info!(log = on & 1 != 0, zero = on & 2 != 0, formats = ?zero_formats(), "discarded textures: watched");
        }
        on
    })
}

/// Whether anything is wanted: else the barriers are not read at all.
pub(crate) fn on() -> bool {
    wanted() != 0
}

/// What `MIRANDA_DISCARD_ZERO` names: `None` the default layouts, `Some(empty)` `all`
/// layouts, else only these formats (default layouts).
fn zero_formats() -> &'static Option<Vec<i32>> {
    static SET: OnceLock<Option<Vec<i32>>> = OnceLock::new();
    SET.get_or_init(|| {
        let v = std::env::var("MIRANDA_DISCARD_ZERO").unwrap_or_default();
        let v = v.trim();
        if v.eq_ignore_ascii_case("all") {
            return Some(Vec::new());
        }
        let list: Vec<i32> = v.split(',').filter_map(|f| f.trim().parse().ok()).filter(|f| *f > 1).collect();
        (!list.is_empty()).then_some(list)
    })
}

/// Whether a discarded texture of `format` going to `layout` is zeroed.
fn zeroes(format: i32, layout: u32) -> bool {
    match zero_formats() {
        Some(list) if list.is_empty() => true,
        Some(list) => list.contains(&format) && !FILLED_WHOLE.contains(&layout),
        None => !FILLED_WHOLE.contains(&layout),
    }
}

/// One texture barrier of the title's groups, laid out as the PC's
/// `D3D12_TEXTURE_BARRIER` (64 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct TextureBarrier {
    sync: [u32; 2],
    access: [u32; 2],
    layout_before: u32,
    layout_after: u32,
    resource: This,
    /// Index or first mip level, mip levels, first array slice, array slices, first plane, planes.
    range: [u32; 6],
    flags: u32,
    _pad: u32,
}

const _: () = assert!(size_of::<TextureBarrier>() == 64);

/// Whether `range` names every subresource of a texture described by `d`.
fn covers_all(range: [u32; 6], d: &D3D12_RESOURCE_DESC) -> bool {
    let [index, mips, first_slice, slices, first_plane, planes] = range;
    if mips == 0 {
        // One subresource by index, or all of them.
        return index == UNDEFINED || (index == 0 && d.MipLevels <= 1 && d.DepthOrArraySize <= 1);
    }
    let array = if d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D { 1 } else { u32::from(d.DepthOrArraySize) };
    index == 0
        && mips >= u32::from(d.MipLevels.max(1))
        && first_slice == 0
        && slices >= array
        && first_plane == 0
        && planes >= 1
}

/// Discarded textures by (format, width, height, depth or slices, mips, layout after,
/// covers all): times seen, times zeroed.
static SEEN: Mutex<Option<HashMap<(i32, u64, u32, u16, u16, u32, bool), (u64, u64)>>> = Mutex::new(None);
/// Discard barriers on resources without a host texture (not made, or not textures).
static NO_TEXTURE: AtomicU64 = AtomicU64::new(0);
/// All discard barriers from the undefined layout.
static ALL: AtomicU64 = AtomicU64::new(0);

/// Reads the texture barriers of the title's `count` groups at `groups` and acts on
/// those that discard ([`wanted`]); `this` is the title list.
///
/// # Safety
/// `groups` holds `count` groups of the title, live for the call, each as the PC's
/// `D3D12_BARRIER_GROUP` (kind, count, pointer).
pub(crate) unsafe fn scan(this: This, groups: *const u8, count: u32) {
    // SAFETY: the caller's.
    for b in unsafe { collect(groups, count) } {
        discarded(this, &b);
    }
}

/// The texture barriers of the title's groups that discard, from the undefined layout:
/// for the lists whose calls are only written down at the call (`MIRANDA_THIN`), which
/// keep their bytes for [`replay`].
///
/// # Safety
/// As [`scan`].
pub(crate) unsafe fn collect(groups: *const u8, count: u32) -> Vec<TextureBarrier> {
    #[repr(C)]
    struct Group {
        kind: u32,
        count: u32,
        barriers: *const TextureBarrier,
    }
    let mut out = Vec::new();
    if groups.is_null() || count == 0 {
        return out;
    }
    // SAFETY: the caller's.
    let groups = unsafe { std::slice::from_raw_parts(groups.cast::<Group>(), count as usize) };
    for g in groups {
        if g.kind != 1 || g.count == 0 || g.barriers.is_null() {
            continue;
        }
        for i in 0..g.count as usize {
            // SAFETY: `count` texture barriers.
            let b = unsafe { g.barriers.add(i).read_unaligned() };
            if wanted() & 1 != 0 {
                texture_barrier(&b);
            }
            if b.flags & DISCARD != 0 && b.layout_before == UNDEFINED {
                out.push(b);
            }
        }
    }
    out
}

/// [`scan`] of the barriers [`collect`] kept, as bytes, `count` of them.
///
/// # Safety
/// `bytes` holds `count` barriers [`collect`] gave, whose resources are still live.
pub(crate) unsafe fn replay(this: This, bytes: *const u8, count: usize) {
    for i in 0..count {
        // SAFETY: the caller's.
        let b = unsafe { bytes.cast::<TextureBarrier>().add(i).read_unaligned() };
        discarded(this, &b);
    }
}

/// The bytes of barriers [`collect`] gave.
pub(crate) fn bytes(barriers: &[TextureBarrier]) -> &[u8] {
    // SAFETY: plain data, 64 bytes each.
    unsafe { std::slice::from_raw_parts(barriers.as_ptr().cast(), std::mem::size_of_val(barriers)) }
}

/// Texture barriers by (layout before, layout after, flags), counted (`MIRANDA_DISCARD_LOG`).
static TEXTURE_BARRIERS: Mutex<Option<HashMap<(u32, u32, u32), u64>>> = Mutex::new(None);
static TEXTURE_BARRIER_COUNT: AtomicU64 = AtomicU64::new(0);

fn texture_barrier(b: &TextureBarrier) {
    let n = TEXTURE_BARRIER_COUNT.fetch_add(1, Relaxed) + 1;
    let mut seen = TEXTURE_BARRIERS.lock().unwrap_or_else(|e| e.into_inner());
    *seen.get_or_insert_with(HashMap::new).entry((b.layout_before, b.layout_after, b.flags)).or_default() += 1;
    if n.is_power_of_two() && n >= 256 {
        let mut rows: Vec<_> = seen.iter().flat_map(|m| m.iter()).map(|(k, v)| (*k, *v)).collect();
        drop(seen);
        rows.sort_by_key(|r| std::cmp::Reverse(r.1));
        let rows: Vec<String> = rows.iter().take(16).map(|((a, b, f), c)| format!("{a:#x}->{b:#x} f{f:#x} n{c}")).collect();
        tracing::info!(barriers = n, frame = crate::queue::presented(), top = ?rows, "texture barriers so far (layout before -> after, flags)");
    }
}

fn discarded(this: This, b: &TextureBarrier) {
    let n = ALL.fetch_add(1, Relaxed) + 1;
    let zero_wanted = wanted() & 2 != 0;
    let copy = if zero_wanted { crate::resource::host_copy(b.resource) } else { crate::resource::made_copy(b.resource) };
    let Some(copy) = copy else {
        NO_TEXTURE.fetch_add(1, Relaxed);
        return;
    };
    // SAFETY: a live texture.
    let d = unsafe { copy.texture.GetDesc() };
    let all = covers_all(b.range, &d);
    let zeroed = zero_wanted && all && zeroes(d.Format.0, b.layout_after) && zero(this, b.resource, &d);
    if wanted() & 1 == 0 {
        return;
    }
    let key = (d.Format.0, d.Width, d.Height, d.DepthOrArraySize, d.MipLevels, b.layout_after, all);
    let first = {
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        let e = seen.get_or_insert_with(HashMap::new).entry(key).or_insert((0, 0));
        e.0 += 1;
        e.1 += u64::from(zeroed);
        e.0 == 1
    };
    if first {
        tracing::info!(
            format = d.Format.0,
            width = d.Width,
            height = d.Height,
            depth_or_slices = d.DepthOrArraySize,
            mips = d.MipLevels,
            dimension = d.Dimension.0,
            flags = d.Flags.0,
            layout_after = b.layout_after,
            access_after = b.access[1],
            covers_all = all,
            range = ?b.range,
            zeroed,
            frame = crate::queue::presented(),
            "discarded texture: new description"
        );
    }
    if n.is_power_of_two() && n >= 64 {
        let seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        let mut rows: Vec<_> = seen.iter().flat_map(|m| m.iter()).map(|(k, v)| (*k, *v)).collect();
        drop(seen);
        rows.sort_by_key(|r| std::cmp::Reverse(r.1.0));
        let rows: Vec<String> = rows
            .iter()
            .take(24)
            .map(|((f, w, h, s, m, l, a), (c, z))| format!("f{f} {w}x{h}x{s} m{m} L{l}{} n{c} z{z}", if *a { "" } else { " part" }))
            .collect();
        tracing::info!(
            barriers = n,
            no_texture = NO_TEXTURE.load(Relaxed),
            frame = crate::queue::presented(),
            top = ?rows,
            "discarded textures so far"
        );
    }
}

/// Sets the host copy of `resource` (described by `d`) to zero bits in the title list
/// `this`'s host list, by a copy from a zeroed texture of that description. Left in the
/// copy-destination state: the list's next use moves it on.
fn zero(this: This, resource: This, d: &D3D12_RESOURCE_DESC) -> bool {
    // The zeroed textures, by description; never written, so read by any list in the common state.
    type Key = (u64, u32, u16, u16, i32, i32, i32);
    static ZEROS: Mutex<Option<HashMap<Key, ID3D12Resource>>> = Mutex::new(None);
    if d.SampleDesc.Count > 1
        || d.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL.0 != 0
        || !matches!(d.Dimension, D3D12_RESOURCE_DIMENSION_TEXTURE2D | D3D12_RESOURCE_DIMENSION_TEXTURE3D)
    {
        return false;
    }
    let (Some(list), Some(host)) = (crate::list::host_list(this), crate::host::host()) else { return false };
    let key = (d.Width, d.Height, d.DepthOrArraySize, d.MipLevels, d.Format.0, d.Flags.0, d.Dimension.0);
    let source = {
        let mut zeros = ZEROS.lock().unwrap_or_else(|e| e.into_inner());
        let zeros = zeros.get_or_insert_with(HashMap::new);
        match zeros.get(&key) {
            Some(z) => z.clone(),
            None => {
                let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
                let mut desc = *d;
                desc.Layout = D3D12_TEXTURE_LAYOUT_UNKNOWN;
                let mut out: Option<ID3D12Resource> = None;
                // SAFETY: plain creation. A committed texture's memory starts zeroed
                // (no D3D12_HEAP_FLAG_CREATE_NOT_ZEROED).
                let made = unsafe {
                    host.device.CreateCommittedResource(
                        &heap,
                        D3D12_HEAP_FLAG_NONE,
                        &desc,
                        D3D12_RESOURCE_STATE_COMMON,
                        None,
                        &mut out,
                    )
                };
                let Some(out) = made.ok().and(out) else { return false };
                zeros.insert(key, out.clone());
                out
            }
        }
    };
    // `None`: the texture is in the copy-destination state already, or the list's
    // first use of it, which its prelude brings there at submission.
    let texture = match list.transition(resource, COPY_DEST) {
        Some((texture, before)) => {
            let dest = crate::host::legal_state(texture, COPY_DEST);
            // SAFETY: an open list and a live texture.
            unsafe {
                list.list.ResourceBarrier(&[crate::host::transition(
                    texture,
                    D3D12_RESOURCE_STATES(before as i32),
                    D3D12_RESOURCE_STATES(dest as i32),
                )]);
            }
            texture.clone()
        }
        None => match crate::resource::host_copy(resource) {
            Some(copy) => copy.texture.clone(),
            None => return false,
        },
    };
    // SAFETY: an open list and live textures of one description.
    unsafe { list.list.CopyResource(&texture, &source) };
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc(dimension: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DIMENSION, depth: u16, mips: u16) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC { Dimension: dimension, DepthOrArraySize: depth, MipLevels: mips, ..Default::default() }
    }

    #[test]
    fn all_subresources_by_index_or_range() {
        let d = desc(D3D12_RESOURCE_DIMENSION_TEXTURE2D, 1, 1);
        assert!(covers_all([UNDEFINED, 0, 0, 0, 0, 0], &d));
        assert!(covers_all([0, 0, 0, 0, 0, 0], &d));
        assert!(covers_all([0, 1, 0, 1, 0, 1], &d));
        let d = desc(D3D12_RESOURCE_DIMENSION_TEXTURE2D, 6, 4);
        assert!(covers_all([0, 4, 0, 6, 0, 1], &d));
        assert!(!covers_all([0, 3, 0, 6, 0, 1], &d));
        assert!(!covers_all([0, 4, 1, 5, 0, 1], &d));
        assert!(!covers_all([2, 0, 0, 0, 0, 0], &d));
        // A 3D texture's depth is not slices.
        let d = desc(D3D12_RESOURCE_DIMENSION_TEXTURE3D, 32, 1);
        assert!(covers_all([0, 1, 0, 1, 0, 1], &d));
    }

    #[test]
    fn layouts_filled_whole_are_left() {
        // Default set (no formats named): render target and copy destination left.
        assert!(!FILLED_WHOLE.contains(&3) && FILLED_WHOLE.contains(&2) && FILLED_WHOLE.contains(&8));
    }
}
