//! `MIRANDA_FG_CAMERA_LOG=1`: reads the title's own camera from its memory
//! and logs it, so a person can check in the game that it is a real view
//! and projection before anything is sent to Streamline. It changes nothing:
//! the constants sent are the ones `plan::Camera::constants` makes.
//!
//! The record is found as a guess (the offsets are unverified, see below):
//! the title keeps its viewport records in a table; two dwords in the
//! image's data say which records are the current ones, and the flags in the
//! thread's static TLS block say which of the two a thread works on. The
//! thread that builds the constants may not be that thread, so both records
//! are read and logged, with the pick the flags of this thread would make.
//! Every read goes through the kernel (`ReadProcessMemory`), which reports a
//! page that is not there instead of faulting, so a wrong offset costs a log
//! line and nothing else.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::*};
use std::time::{Duration, Instant};

use super::plan::Camera;

// All offsets: found by reading the game; unverified.
/// The table of viewport records, from the image base.
const TABLE_OFFSET: usize = 0xA94_BBB0;
/// One record's size.
const RECORD_SIZE: usize = 0x730;
/// The two dwords that index the table, from the image base.
const INDEX_OFFSETS: [usize; 2] = [0xA21_0D10, 0xA21_0D14];
/// The flags in the thread's TLS block of the main image.
const TLS_FLAGS_OFFSET: usize = 0x12D8;
/// Flags that (guess) pick the second index dword instead of the first.
const TLS_FLAGS_MASK: u32 = 0x26;
/// The camera matrix in a record: 16 floats.
const MATRIX_OFFSET: usize = 0xC0;
/// `[near, far, fov in degrees, aspect]` in a record.
const PERSPECTIVE_OFFSET: usize = 0x6D0;
/// An index at or past this is taken as not an index (a guess: the table's
/// length is not known).
const MAX_INDEX: u32 = 64;

/// How many samples are logged at the start, and how far apart afterwards.
const FIRST: u32 = 5;
const EVERY: Duration = Duration::from_secs(1);

const NO_INDEX: u32 = u32::MAX;
static BASE: AtomicUsize = AtomicUsize::new(0);
static SIZE: AtomicUsize = AtomicUsize::new(0);
static TLS_INDEX: AtomicU32 = AtomicU32::new(NO_INDEX);

/// Where the title's main image is: its base, its size and the TLS index it
/// was given (none if it has no TLS).
pub fn set_title(base: usize, size: usize, tls_index: Option<u32>) {
    BASE.store(base, Relaxed);
    SIZE.store(size, Relaxed);
    TLS_INDEX.store(tls_index.unwrap_or(NO_INDEX), Relaxed);
}

/// Which constants the sample was taken for.
#[derive(Clone, Copy)]
pub(super) enum Slot {
    Upscale,
    FrameGen,
}

impl Slot {
    fn name(self) -> &'static str {
        match self {
            Slot::Upscale => "upscale",
            Slot::FrameGen => "framegen",
        }
    }
}

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("MIRANDA_FG_CAMERA_LOG").is_ok_and(|v| v.trim() == "1"))
}

/// Logs the title's camera next to the one the upscaler dispatch names,
/// at the first few calls and then about once a second.
pub(super) fn probe(dispatch: &Camera, slot: Slot) {
    if !enabled() {
        return;
    }
    static STATE: Mutex<[(u32, Option<Instant>); 2]> = Mutex::new([(0, None); 2]);
    {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let (n, last) = &mut state[slot as usize];
        *n += 1;
        let now = Instant::now();
        if *n > FIRST && last.is_some_and(|t| now.duration_since(t) < EVERY) {
            return;
        }
        *last = Some(now);
    }
    let name = slot.name();
    let (base, size) = (BASE.load(Relaxed), SIZE.load(Relaxed));
    if base == 0 {
        tracing::info!("fg-camera {name}: the title's image is not known");
        return;
    }
    let flags = tls_flags();
    let pick = flags.map(|f| usize::from(f & TLS_FLAGS_MASK != 0));
    let indices = INDEX_OFFSETS.map(|o| read_u32(base, size, o));
    tracing::info!(
        "fg-camera {name}: image {base:#x}, tls flags {}, index dwords {:?} (guess: this thread picks {})",
        flags.map_or("unreadable".into(), |f| format!("{f:#x}")),
        indices,
        pick.map_or("?".into(), |p| format!("[{p}]")),
    );
    for (k, index) in indices.into_iter().enumerate() {
        let Some(index) = index else { continue };
        if index >= MAX_INDEX {
            tracing::info!("fg-camera {name}: rec[{k}] index {index} is out of range, not read");
            continue;
        }
        let offset = TABLE_OFFSET + index as usize * RECORD_SIZE;
        let matrix = read_floats::<16>(base, size, offset + MATRIX_OFFSET);
        let persp = read_floats::<4>(base, size, offset + PERSPECTIVE_OFFSET);
        let (Some(m), Some(p)) = (matrix, persp) else {
            tracing::info!("fg-camera {name}: rec[{k}] index {index} at {:#x}: not readable", base + offset);
            continue;
        };
        tracing::info!("fg-camera {name}: rec[{k}] index {index} at {:#x}: {}", base + offset, describe(&m, &p, dispatch));
    }
}

/// Which index dword names the record the title's frame is drawn from (the
/// two records are a double buffer: the dword at the second offset matched
/// the upscaler dispatch in every sample of the first run, the first
/// lagged during field-of-view changes).
const LIVE_INDEX: usize = 1;

/// The live record's matrix and perspective, or why they could not be read.
pub(super) fn live_record() -> Result<([f32; 16], [f32; 4]), &'static str> {
    let (base, size) = (BASE.load(Relaxed), SIZE.load(Relaxed));
    if base == 0 {
        return Err("the title's image is not known");
    }
    let index = read_u32(base, size, INDEX_OFFSETS[LIVE_INDEX]).ok_or("the index dword is not readable")?;
    if index >= MAX_INDEX {
        return Err("the index is out of range");
    }
    let offset = TABLE_OFFSET + index as usize * RECORD_SIZE;
    let matrix = read_floats::<16>(base, size, offset + MATRIX_OFFSET);
    let persp = read_floats::<4>(base, size, offset + PERSPECTIVE_OFFSET);
    matrix.zip(persp).ok_or("the record is not readable")
}

/// The current thread's flags in the main image's TLS block, if it has one.
fn tls_flags() -> Option<u32> {
    let index = TLS_INDEX.load(Relaxed);
    if index == NO_INDEX {
        return None;
    }
    let array: usize;
    // SAFETY: reads TEB.ThreadLocalStoragePointer, as the title's own code does.
    unsafe { std::arch::asm!("mov {}, gs:[0x58]", out(reg) array, options(nostack, preserves_flags, readonly)) };
    let block = read_into::<8>(array.checked_add(index as usize * 8)?).map(u64::from_le_bytes)? as usize;
    if block == 0 {
        return None;
    }
    read_into::<4>(block.checked_add(TLS_FLAGS_OFFSET)?).map(u32::from_le_bytes)
}

fn read_u32(base: usize, size: usize, offset: usize) -> Option<u32> {
    (offset.checked_add(4)? <= size).then_some(())?;
    read_into::<4>(base + offset).map(u32::from_le_bytes)
}

fn read_floats<const N: usize>(base: usize, size: usize, offset: usize) -> Option<[f32; N]> {
    (offset.checked_add(N * 4)? <= size).then_some(())?;
    let bytes = read_vec(base + offset, N * 4)?;
    Some(std::array::from_fn(|i| f32::from_le_bytes([bytes[i * 4], bytes[i * 4 + 1], bytes[i * 4 + 2], bytes[i * 4 + 3]])))
}

fn read_into<const N: usize>(at: usize) -> Option<[u8; N]> {
    let mut out = [0u8; N];
    read_bytes(at, &mut out).then_some(out)
}

fn read_vec(at: usize, len: usize) -> Option<Vec<u8>> {
    let mut out = vec![0u8; len];
    read_bytes(at, &mut out).then_some(out)
}

/// Whether all of `out` was read from our own address space at `at`. The
/// kernel checks the pages: one that is not there fails the call.
fn read_bytes(at: usize, out: &mut [u8]) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut done = 0;
    // SAFETY: the destination is our own buffer of `out.len()` bytes.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const c_void, out.as_mut_ptr().cast(), out.len(), &mut done) };
    ok != 0 && done == out.len()
}

/// Lengths of three vectors and the dot products of their pairs (0-1, 0-2, 1-2).
fn lengths_and_dots(v: [[f32; 3]; 3]) -> ([f32; 3], [f32; 3]) {
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    (v.map(|a| dot(a, a).sqrt()), [dot(v[0], v[1]), dot(v[0], v[2]), dot(v[1], v[2])])
}

/// Whether three vectors are orthonormal (loosely: this is a plausibility check).
pub(super) fn orthonormal(v: [[f32; 3]; 3]) -> bool {
    let (len, dots) = lengths_and_dots(v);
    len.iter().all(|l| (l - 1.0).abs() < 0.02) && dots.iter().all(|d| d.abs() < 0.02)
}

/// A matrix of 16 floats as three row vectors and as three column vectors
/// (the first three of each, their first three elements).
pub(super) fn rows(m: &[f32; 16]) -> [[f32; 3]; 3] {
    std::array::from_fn(|r| [m[r * 4], m[r * 4 + 1], m[r * 4 + 2]])
}

fn columns(m: &[f32; 16]) -> [[f32; 3]; 3] {
    std::array::from_fn(|c| [m[c], m[4 + c], m[8 + c]])
}

/// Near, far, field of view (degrees) and aspect that could be a real
/// perspective: finite, planes apart and positive, a field of view of a
/// camera, an aspect of a screen.
pub(super) fn perspective_plausible(p: &[f32; 4]) -> bool {
    let [near, far, fov, aspect] = *p;
    p.iter().all(|v| v.is_finite()) && near.min(far) > 0.0 && near != far && (1.0..179.0).contains(&fov) && (0.3..5.0).contains(&aspect)
}

/// Whether the record's planes and field of view are those of the dispatch
/// (relative 1e-3, planes in either order).
pub(super) fn matches_dispatch(p: &[f32; 4], dispatch: &Camera) -> bool {
    let close = |a: f32, b: f32| (a - b).abs() <= 1e-3 * a.abs().max(b.abs()).max(1e-6);
    let (near, far) = (p[0].min(p[1]), p[0].max(p[1]));
    let d = dispatch.planes_in_order();
    close(near, d.near) && close(far, d.far) && close(p[2], d.fov_y.to_degrees())
}

fn describe(m: &[f32; 16], p: &[f32; 4], dispatch: &Camera) -> String {
    let join = |v: &[f32]| v.iter().map(|x| format!("{x:.3}")).collect::<Vec<_>>().join(" ");
    let axes = |v: [[f32; 3]; 3]| {
        let (len, dots) = lengths_and_dots(v);
        format!("len [{}] dot [{}] {}", join(&len), join(&dots), if orthonormal(v) { "ORTHONORMAL" } else { "not orthonormal" })
    };
    let finite = m.iter().all(|v| v.is_finite());
    let d = dispatch.planes_in_order();
    format!(
        "matrix [{}] {} | rows: {} | cols: {} | position if row 3 [{}], if column 3 [{}] | perspective near {:.4} far {:.4} fov {:.3} aspect {:.4} {} | dispatch near {:.4} far {:.4} fov {:.3} deg {}",
        join(m),
        if finite { "finite" } else { "NOT FINITE" },
        axes(rows(m)),
        axes(columns(m)),
        join(&m[12..15]),
        join(&[m[3], m[7], m[11]]),
        p[0],
        p[1],
        p[2],
        p[3],
        if perspective_plausible(p) { "PLAUSIBLE" } else { "implausible" },
        d.near,
        d.far,
        d.fov_y.to_degrees(),
        if matches_dispatch(p, dispatch) { "MATCHES" } else { "differs" },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDENTITY: [f32; 16] = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 5., 6., 7., 1.];

    fn camera(near: f32, far: f32, fov_y: f32) -> Camera {
        Camera {
            jitter: [0.0; 2],
            motion_scale: [1.0; 2],
            render: [1920, 1080],
            output: [1920, 1080],
            near,
            far,
            fov_y,
            reset: false,
            flags: 0,
        }
    }

    #[test]
    fn rotation_rows_are_checked() {
        assert!(orthonormal(rows(&IDENTITY)));
        let mut skewed = IDENTITY;
        skewed[1] = 0.5;
        assert!(!orthonormal(rows(&skewed)));
        // A transposed rotation is orthonormal as columns and as rows.
        let (c, s) = (0.6f32, 0.8f32);
        let turned = [c, s, 0., 0., -s, c, 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        assert!(orthonormal(rows(&turned)) && orthonormal(columns(&turned)));
        // Scaled rows are not.
        let scaled = [2., 0., 0., 0., 0., 2., 0., 0., 0., 0., 2., 0., 0., 0., 0., 1.];
        assert!(!orthonormal(rows(&scaled)));
    }

    #[test]
    fn perspective_is_checked() {
        assert!(perspective_plausible(&[0.15, 10000.0, 60.0, 1.78]));
        // The title names the far plane first: still plausible.
        assert!(perspective_plausible(&[10000.0, 0.15, 60.0, 1.78]));
        assert!(!perspective_plausible(&[f32::NAN, 10000.0, 60.0, 1.78]));
        assert!(!perspective_plausible(&[0.0, 10000.0, 60.0, 1.78]));
        assert!(!perspective_plausible(&[0.15, 10000.0, 0.0, 1.78]));
        assert!(!perspective_plausible(&[0.15, 10000.0, 60.0, 0.0]));
    }

    #[test]
    fn record_is_matched_to_the_dispatch() {
        let d = camera(10000.0, 0.15, 60f32.to_radians());
        assert!(matches_dispatch(&[0.15, 10000.0, 60.0, 1.78], &d));
        assert!(matches_dispatch(&[10000.0, 0.15, 60.0, 1.78], &d));
        assert!(!matches_dispatch(&[0.15, 10000.0, 70.0, 1.78], &d));
        let line = describe(&IDENTITY, &[0.15, 10000.0, 60.0, 1.78], &d);
        assert!(line.contains("ORTHONORMAL") && line.contains("PLAUSIBLE") && line.contains("MATCHES"));
    }

    #[test]
    fn unreadable_memory_is_reported_not_faulted() {
        let mut out = [0u8; 8];
        assert!(!read_bytes(8, &mut out));
        let here = 0x1234_5678u32;
        assert_eq!(read_into::<4>(std::ptr::from_ref(&here) as usize), Some(here.to_le_bytes()));
        // Past the image's size nothing is read.
        assert_eq!(read_u32(0x1000, 16, 14), None);
    }
}
