//! `MIRANDA_FG_CAMERA=1` (off by default): the title's own camera for
//! Streamline, in place of the identity camera `plan::Camera::constants`
//! makes. Frame generation reprojects depth with the clip-to-previous-clip
//! matrices; with identities every moving camera made what stands still on
//! screen (a car's bumper, a weapon) shift against the world.
//!
//! The camera is read on the title's thread at its upscale dispatch (the
//! title is not writing it then), by the guarded reads of [`super::camprobe`],
//! and used only if it passes: finite, orthonormal rotation, a plausible
//! perspective that agrees with the dispatch's planes and field of view.
//! Anything else is the identity camera of before, counted by reason. A
//! camera cut (a jump of position or direction, the first frame with a
//! camera, a long gap) sends identities with the reset flag.
//!
//! Conventions, as Miranda sends them today (`plan::projection`): vectors are
//! rows and a matrix stands to their right (`v * M`), view space has x to the
//! right, y up and z forward, clip depth is reversed when the title's is.
//! The title's record is a camera-to-world matrix in the same row form: rows
//! right, up and *back*, then the position (guess: see [`FORWARD_SIGN`]).

use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use super::camprobe;
use super::plan::{self, Camera};

type M4 = [[f64; 4]; 4];

/// The camera looks along the record's third row times this. Guess: in every
/// sample of the first run the third row was the cross product of the first
/// two (right x up), which in a right-handed world is the way *back*, and
/// another project that ships this reads the camera that way; not verified
/// in game. `MIRANDA_FG_CAMERA_FLIP=1` turns it round for a comparison.
const FORWARD_SIGN: f64 = -1.0;

/// A position jump (world units; guess: metres) or a turn (degrees) in one
/// frame that is taken as a cut of the camera, and the longest gap after
/// which the last frame's camera is no longer "the previous frame".
const CUT_DISTANCE: f64 = 30.0;
const CUT_ANGLE: f64 = 45.0;
const LONGEST_GAP: Duration = Duration::from_millis(500);

/// One frame's camera: world axes and position, and the projection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub right: [f64; 3],
    pub up: [f64; 3],
    pub fwd: [f64; 3],
    pub pos: [f64; 3],
    pub view_to_clip: M4,
}

impl Pose {
    /// From the record's 16 floats (row-major camera-to-world) and the
    /// projection of the dispatch.
    fn new(m: &[f32; 16], view_to_clip: &super::abi::Float4x4, forward_sign: f64) -> Pose {
        let row = |r: usize| [0, 1, 2].map(|c| f64::from(m[r * 4 + c]));
        let fwd = row(2).map(|v| v * forward_sign);
        let mut projection = [[0.0; 4]; 4];
        for (r, line) in projection.iter_mut().enumerate() {
            *line = view_to_clip[r].map(f64::from);
        }
        Pose { right: row(0), up: row(1), fwd, pos: row(3), view_to_clip: projection }
    }

    /// View space to the world: rows right, up, forward, position.
    fn world_matrix(&self) -> M4 {
        let (r, u, f, p) = (self.right, self.up, self.fwd, self.pos);
        [[r[0], r[1], r[2], 0.0], [u[0], u[1], u[2], 0.0], [f[0], f[1], f[2], 0.0], [p[0], p[1], p[2], 1.0]]
    }

    /// The world to view space. The inverse of the matrix above, not the
    /// transpose: the rows are orthonormal only to float precision, and a
    /// camera that has not moved must give the identity exactly.
    fn view_matrix(&self) -> Option<M4> {
        inverse(&self.world_matrix())
    }
}

/// What the constants of a frame are made of: this frame's pose, the
/// previous frame's (none after a reset) and whether the camera was cut.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Real {
    pub pose: Pose,
    pub prev: Option<Pose>,
    pub reset: bool,
}

impl Real {
    /// `clip_to_prev_clip` and `prev_clip_to_clip` of a frame: the identity
    /// when there is no previous camera.
    pub fn clip_matrices(&self) -> (super::abi::Float4x4, super::abi::Float4x4) {
        let Some(prev) = &self.prev else { return (plan::IDENTITY, plan::IDENTITY) };
        match clip_to_prev(&self.pose, prev) {
            Some((a, b)) => (to_f32(&a), to_f32(&b)),
            None => (plan::IDENTITY, plan::IDENTITY),
        }
    }

    pub fn position(&self) -> [f32; 3] {
        self.pose.pos.map(|v| v as f32)
    }

    pub fn axes(&self) -> ([f32; 3], [f32; 3], [f32; 3]) {
        let f = |v: [f64; 3]| v.map(|x| x as f32);
        (f(self.pose.up), f(self.pose.right), f(self.pose.fwd))
    }
}

/// `cur`'s clip space to `prev`'s, and back: a clip position to view space,
/// to the world, to the other frame's view space and clip space. A fixed
/// world point is where this says it was.
fn clip_to_prev(cur: &Pose, prev: &Pose) -> Option<(M4, M4)> {
    let (cur_inverse, prev_inverse) = (inverse(&cur.view_to_clip)?, inverse(&prev.view_to_clip)?);
    let forward = mul(&mul(&mul(&cur_inverse, &cur.world_matrix()), &prev.view_matrix()?), &prev.view_to_clip);
    let back = mul(&mul(&mul(&prev_inverse, &prev.world_matrix()), &cur.view_matrix()?), &cur.view_to_clip);
    Some((forward, back))
}

fn identity() -> M4 {
    std::array::from_fn(|r| std::array::from_fn(|c| if r == c { 1.0 } else { 0.0 }))
}

fn mul(a: &M4, b: &M4) -> M4 {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..4).map(|k| a[r][k] * b[k][c]).sum()))
}

fn to_f32(m: &M4) -> super::abi::Float4x4 {
    std::array::from_fn(|r| std::array::from_fn(|c| m[r][c] as f32))
}

/// Gauss-Jordan with partial pivoting; `None` if singular.
fn inverse(m: &M4) -> Option<M4> {
    let (mut a, mut inv) = (*m, identity());
    for c in 0..4 {
        let pivot = (c..4).max_by(|&i, &j| a[i][c].abs().total_cmp(&a[j][c].abs()))?;
        let size = a[pivot][c].abs();
        if size.is_nan() || size <= 1e-300 {
            return None;
        }
        a.swap(c, pivot);
        inv.swap(c, pivot);
        let d = a[c][c];
        for k in 0..4 {
            a[c][k] /= d;
            inv[c][k] /= d;
        }
        for r in (0..4).filter(|&r| r != c) {
            let f = a[r][c];
            for k in 0..4 {
                a[r][k] -= f * a[c][k];
                inv[r][k] -= f * inv[c][k];
            }
        }
    }
    inv.iter().flatten().all(|v| v.is_finite()).then_some(inv)
}

/// Whether `cur` is a cut from `prev`: a jump of position or direction.
fn is_cut(prev: &Pose, cur: &Pose) -> bool {
    let d = [0, 1, 2].map(|i| cur.pos[i] - prev.pos[i]);
    let distance = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    let dot = (0..3).map(|i| prev.fwd[i] * cur.fwd[i]).sum::<f64>().clamp(-1.0, 1.0);
    distance > CUT_DISTANCE || dot.acos().to_degrees() > CUT_ANGLE
}

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("MIRANDA_FG_CAMERA").is_ok_and(|v| v.trim() == "1"))
}

fn forward_sign() -> f64 {
    static SIGN: OnceLock<f64> = OnceLock::new();
    *SIGN.get_or_init(|| {
        if std::env::var("MIRANDA_FG_CAMERA_FLIP").is_ok_and(|v| v.trim() == "1") { -FORWARD_SIGN } else { FORWARD_SIGN }
    })
}

/// Why a frame had no real camera, and what the others were.
#[derive(Clone, Copy)]
enum Why {
    Unreadable,
    NotOrthonormal,
    Perspective,
    Dispatch,
}

const WHY_NAMES: [&str; 4] = ["unreadable", "not orthonormal", "implausible perspective", "differs from the dispatch"];

#[derive(Default)]
struct State {
    last: Option<(Pose, Instant)>,
    /// Frames with matrices, with the identity and the reset flag (the first,
    /// a jump, a gap), and by reason the frames that fell back.
    real: u32,
    first: u32,
    cuts: u32,
    gaps: u32,
    fell: [u32; 4],
    logged: Option<Instant>,
}

/// The title's camera for the frame whose upscale dispatch `dispatch` is, or
/// none (switch off, a failed or odd read). Called on the title's thread.
pub(super) fn capture(dispatch: &Camera) -> Option<Real> {
    if !enabled() {
        return None;
    }
    static STATE: Mutex<State> = Mutex::new(State {
        last: None,
        real: 0,
        first: 0,
        cuts: 0,
        gaps: 0,
        fell: [0; 4],
        logged: None,
    });
    let found = read(dispatch);
    let now = Instant::now();
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let real = match found {
        Err(why) => {
            state.fell[why as usize] += 1;
            // The next good frame has no previous one.
            state.last = None;
            None
        }
        Ok(pose) => {
            let previous = state.last.take();
            state.last = Some((pose, now));
            let usable = previous.filter(|(_, at)| now.duration_since(*at) <= LONGEST_GAP);
            match (previous, usable) {
                (None, _) => state.first += 1,
                (Some(_), None) => state.gaps += 1,
                (Some(_), Some((prev, _))) if is_cut(&prev, &pose) => state.cuts += 1,
                _ => state.real += 1,
            }
            Some(match usable {
                Some((prev, _)) if !is_cut(&prev, &pose) => Real { pose, prev: Some(prev), reset: false },
                _ => Real { pose, prev: None, reset: true },
            })
        }
    };
    if state.logged.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(1)) {
        if state.logged.is_some() {
            let s = &*state;
            let reasons = (0..4).filter(|&i| s.fell[i] != 0).map(|i| format!("{} {}", WHY_NAMES[i], s.fell[i])).collect::<Vec<_>>().join(", ");
            tracing::info!(
                "fg-camera: the title's camera sent in {} frames, reset in {} (first {}, cut {}, gap {}), identity in {} ({})",
                s.real,
                s.first + s.cuts + s.gaps,
                s.first,
                s.cuts,
                s.gaps,
                s.fell.iter().sum::<u32>(),
                if reasons.is_empty() { "no failures".to_owned() } else { reasons }
            );
        }
        state.logged = Some(now);
        (state.real, state.first, state.cuts, state.gaps, state.fell) = (0, 0, 0, 0, [0; 4]);
    }
    real
}

/// The pose of the live record if it is a camera that agrees with the
/// dispatch.
fn read(dispatch: &Camera) -> Result<Pose, Why> {
    let (matrix, persp) = camprobe::live_record().map_err(|_| Why::Unreadable)?;
    if !matrix.iter().all(|v| v.is_finite()) || !camprobe::orthonormal(camprobe::rows(&matrix)) {
        return Err(Why::NotOrthonormal);
    }
    if !camprobe::perspective_plausible(&persp) {
        return Err(Why::Perspective);
    }
    if !camprobe::matches_dispatch(&persp, dispatch) {
        return Err(Why::Dispatch);
    }
    // The projection is what the constants hold already: the dispatch's
    // planes (nearer first), field of view and aspect.
    let ordered = dispatch.planes_in_order();
    let aspect = ordered.render[0].max(1) as f32 / ordered.render[1].max(1) as f32;
    let projection = plan::projection(ordered.near, ordered.far, ordered.fov_y, aspect, ordered.depth_inverted());
    if projection == plan::IDENTITY {
        return Err(Why::Perspective);
    }
    Ok(Pose::new(&matrix, &projection, forward_sign()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near_identity(m: &M4, tolerance: f64) -> bool {
        (0..4).all(|r| (0..4).all(|c| (m[r][c] - if r == c { 1.0 } else { 0.0 }).abs() < tolerance))
    }

    /// A camera looking along `yaw` (radians, in the horizontal plane) from `pos`,
    /// upright, in a z-up world; the record's third row is the way back.
    fn record(yaw: f64, pos: [f64; 3]) -> [f32; 16] {
        let forward = [yaw.cos(), yaw.sin(), 0.0];
        let right = [yaw.sin(), -yaw.cos(), 0.0];
        let up = [0.0, 0.0, 1.0];
        let back = forward.map(|v| -v);
        let mut m = [0.0f32; 16];
        for (r, v) in [right, up, back, pos].iter().enumerate() {
            for c in 0..3 {
                m[r * 4 + c] = v[c] as f32;
            }
        }
        m[15] = 1.0;
        m
    }

    fn pose(yaw: f64, pos: [f64; 3], inverted: bool) -> Pose {
        let projection = plan::projection(0.15, 10_000.0, 1.0, 16.0 / 9.0, inverted);
        Pose::new(&record(yaw, pos), &projection, FORWARD_SIGN)
    }

    /// Clip position of a view-space point (x right, y up, z forward).
    fn clip(pose: &Pose, p: [f64; 3]) -> [f64; 4] {
        let v = [p[0], p[1], p[2], 1.0];
        std::array::from_fn(|c| (0..4).map(|k| v[k] * pose.view_to_clip[k][c]).sum())
    }

    fn apply(v: [f64; 4], m: &M4) -> [f64; 4] {
        std::array::from_fn(|c| (0..4).map(|k| v[k] * m[k][c]).sum())
    }

    #[test]
    fn inverse_times_matrix_is_identity() {
        for inverted in [false, true] {
            let p = pose(0.7, [-3036.0, -6345.3, 2.04], inverted);
            for m in [p.view_to_clip, p.world_matrix(), p.view_matrix().unwrap()] {
                let inv = inverse(&m).unwrap();
                assert!(near_identity(&mul(&inv, &m), 1e-9), "{m:?}");
                assert!(near_identity(&mul(&m, &inv), 1e-9));
            }
            assert!(near_identity(&mul(&p.world_matrix(), &p.view_matrix().unwrap()), 1e-9));
        }
        assert!(inverse(&[[0.0; 4]; 4]).is_none());
    }

    #[test]
    fn a_still_camera_gives_identity() {
        for inverted in [false, true] {
            let p = pose(1.2, [-3036.0, -6345.3, 2.04], inverted);
            let (a, b) = clip_to_prev(&p, &p).unwrap();
            assert!(near_identity(&a, 1e-6) && near_identity(&b, 1e-6), "{a:?}");
            let real = Real { pose: p, prev: Some(p), reset: false };
            let (a, b) = real.clip_matrices();
            for m in [a, b] {
                for r in 0..4 {
                    for c in 0..4 {
                        assert!((m[r][c] - plan::IDENTITY[r][c]).abs() < 1e-5);
                    }
                }
            }
        }
    }

    #[test]
    fn a_moved_camera_reprojects_a_fixed_point() {
        for inverted in [false, true] {
            // The camera has moved 2 forward and 0.5 right since the previous frame.
            let prev = pose(0.3, [100.0, 200.0, 2.0], inverted);
            let (forward, right) = ([0.3f64.cos(), 0.3f64.sin(), 0.0], [0.3f64.sin(), -0.3f64.cos(), 0.0]);
            let pos: [f64; 3] = std::array::from_fn(|i| prev.pos[i] + 2.0 * forward[i] + 0.5 * right[i]);
            let cur = pose(0.3, pos, inverted);
            let (to_prev, to_cur) = clip_to_prev(&cur, &prev).unwrap();
            // A world point 10 ahead of the previous frame's camera and 1 right and 0.3 up: 8 ahead,
            // 0.5 right of the current one.
            let (in_prev, in_cur) = ([1.0, 0.3, 10.0], [0.5, 0.3, 8.0]);
            let seen_now = clip(&cur, in_cur);
            let there = apply(seen_now, &to_prev);
            let expected = clip(&prev, in_prev);
            for c in 0..4 {
                assert!((there[c] / there[3] - expected[c] / expected[3]).abs() < 1e-5, "{c}: {there:?} {expected:?}");
            }
            let back = apply(expected, &to_cur);
            for c in 0..4 {
                assert!((back[c] / back[3] - seen_now[c] / seen_now[3]).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn a_turned_camera_reprojects_a_fixed_point() {
        let prev = pose(0.0, [0.0, 0.0, 0.0], true);
        let cur = pose(0.1, [0.0, 0.0, 0.0], true);
        let (to_prev, _) = clip_to_prev(&cur, &prev).unwrap();
        // Straight ahead of the current camera is 0.1 radians off to the left (yaw grows
        // counter-clockwise from above, the camera's right is clockwise) of the previous.
        let there = apply(clip(&cur, [0.0, 0.0, 5.0]), &to_prev);
        let expected = clip(&prev, [-5.0 * 0.1f64.sin(), 0.0, 5.0 * 0.1f64.cos()]);
        for c in 0..4 {
            assert!((there[c] / there[3] - expected[c] / expected[3]).abs() < 1e-5, "{c}: {there:?} {expected:?}");
        }
    }

    #[test]
    fn cuts_are_jumps() {
        let a = pose(0.0, [0.0, 0.0, 0.0], true);
        assert!(!is_cut(&a, &pose(0.05, [1.0, 0.0, 0.0], true)));
        assert!(is_cut(&a, &pose(0.0, [100.0, 0.0, 0.0], true)));
        assert!(is_cut(&a, &pose(2.0, [0.0, 0.0, 0.0], true)));
    }

    #[test]
    fn real_constants_hold_the_camera() {
        let camera = Camera {
            jitter: [0.0; 2],
            motion_scale: [1.0; 2],
            render: [1920, 1080],
            output: [1920, 1080],
            near: 10_000.0,
            far: 0.15,
            fov_y: 1.0,
            reset: false,
            flags: plan::FFX_DEPTH_INVERTED,
        };
        let plain = camera.constants([1.0; 2], [1.0; 2]);
        let without = camera.constants_with([1.0; 2], [1.0; 2], None);
        assert_eq!((without.camera_pos, without.camera_view_to_clip, without.clip_to_prev_clip), (plain.camera_pos, plain.camera_view_to_clip, plain.clip_to_prev_clip));
        let p = pose(0.5, [-3036.0, -6345.3, 2.04], true);
        let c = camera.constants_with([1.0; 2], [1.0; 2], Some(&Real { pose: p, prev: Some(p), reset: false }));
        assert_eq!(c.camera_pos, [-3036.0, -6345.3, 2.04].map(|v| v as f32));
        assert_eq!(c.reset, 0);
        let c = camera.constants_with([1.0; 2], [1.0; 2], Some(&Real { pose: p, prev: None, reset: true }));
        assert_eq!(c.reset, 1);
        assert_eq!(c.clip_to_prev_clip, plan::IDENTITY);
    }
}
