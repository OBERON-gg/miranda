use super::{
    A, B, DOWN, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, PadState, RIGHT, RIGHT_SHOULDER,
    RIGHT_STICK, UP, VIEW, X, Y,
};
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering::Relaxed;
use victory_core::pad::PadControl;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::{HWND, POINT, RECT},
    UI::{Input::KeyboardAndMouse::GetAsyncKeyState, WindowsAndMessaging as wm},
};

const BUTTONS: &[(&str, u32)] = &[
    ("A", A),
    ("B", B),
    ("X", X),
    ("Y", Y),
    ("LB", LEFT_SHOULDER),
    ("RB", RIGHT_SHOULDER),
    ("LS", LEFT_STICK),
    ("RS", RIGHT_STICK),
    ("Menu", MENU),
    ("View", VIEW),
    ("DpadUp", UP),
    ("DpadDown", DOWN),
    ("DpadLeft", LEFT),
    ("DpadRight", RIGHT),
];
const AXES: [&str; 6] = ["LT", "RT", "MoveLeft", "MoveRight", "MoveDown", "MoveUp"];

struct Bindings {
    buttons: Vec<(u8, u32)>,
    axes: [Vec<u8>; 6],
    sensitivity: f32,
    /// Keys that press their buttons for one short moment per key press, however long
    /// they are held (`Tap = Shift`): a tap is one click of the button, tapping on is
    /// clicking on.
    taps: Vec<u8>,
}

/// How long a [`Bindings::taps`] key holds its buttons down per press: long enough for a
/// title running at 30 frames a second to see it.
const TAP_PRESS: Duration = Duration::from_millis(60);

/// One tap key's press: whether it was down at the last poll, and when it went down.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Tap {
    down: bool,
    since: Option<Instant>,
}

impl Tap {
    /// The next state from whether the key is down `now`; and whether its buttons are
    /// pressed: from a press until [`TAP_PRESS`] later, even if let go sooner.
    fn next(self, down: bool, now: Instant) -> (Self, bool) {
        let since = if down && !self.down { Some(now) } else { self.since };
        let pressing = since.is_some_and(|t| now.duration_since(t) < TAP_PRESS);
        (Self { down, since: if pressing { since } else { None } }, pressing)
    }
}

fn key(name: &str) -> Option<u8> {
    let name = name.trim().to_ascii_uppercase();
    if name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric() {
        return Some(name.as_bytes()[0]);
    }
    if let Some(hex) = name.strip_prefix("0X") {
        return u8::from_str_radix(hex, 16)
            .ok()
            .filter(|v| *v > 0 && *v < 255);
    }
    Some(match name.as_str() {
        "MOUSE1" => 1,
        "MOUSE2" => 2,
        "MOUSE3" => 4,
        "MOUSE4" => 5,
        "MOUSE5" => 6,
        "BACKSPACE" => 8,
        "TAB" => 9,
        "ENTER" => 13,
        "SHIFT" => 16,
        "CTRL" => 17,
        "ALT" => 18,
        "ESC" => 27,
        "SPACE" => 32,
        "LEFT" => 37,
        "UP" => 38,
        "RIGHT" => 39,
        "DOWN" => 40,
        _ => return None,
    })
}

fn parse(file: &str) -> Result<Bindings, String> {
    let mut b = Bindings {
        buttons: Vec::new(),
        axes: Default::default(),
        sensitivity: 0.045,
        taps: Vec::new(),
    };
    for (i, line) in file.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let err = || format!("Invalid binding on line {}: {}", i + 1, line);
        let (out, input) = line.split_once('=').ok_or_else(err)?;
        let out = out.trim();
        if out.eq_ignore_ascii_case("Sensitivity") {
            b.sensitivity = input
                .trim()
                .parse::<f32>()
                .ok()
                .filter(|s| s.is_finite() && *s > 0.0)
                .ok_or_else(err)?;
            continue;
        }
        let keys = input
            .split(',')
            .map(|k| key(k).ok_or_else(err))
            .collect::<Result<Vec<_>, _>>()?;
        if out.eq_ignore_ascii_case("Tap") {
            b.taps.extend(keys);
            continue;
        }
        if let Some((_, bit)) = BUTTONS
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(out))
        {
            b.buttons.extend(keys.into_iter().map(|k| (k, *bit)));
        } else {
            let index = AXES
                .iter()
                .position(|s| s.eq_ignore_ascii_case(out))
                .ok_or_else(err)?;
            b.axes[index].extend(keys);
        }
    }
    Ok(b)
}

fn load() -> Option<Bindings> {
    let file = std::env::var_os("VICTORY_MNK_BINDINGS")?;
    match std::fs::read_to_string(file)
        .map_err(|e| e.to_string())
        .and_then(|s| parse(&s))
    {
        Ok(b) => Some(b),
        Err(e) => {
            eprintln!("Mouse and keyboard disabled: {e}");
            None
        }
    }
}

/// The bindings, read again each time F1's KEY BINDINGS wrote the file
/// (`victory_gpu::MNK_BINDINGS_CHANGED`); a file that no longer reads keeps the last ones.
fn config() -> Option<Arc<Bindings>> {
    static CONFIG: Mutex<(u32, Option<Option<Arc<Bindings>>>)> = Mutex::new((0, None));
    let changed = victory_gpu::MNK_BINDINGS_CHANGED.load(Relaxed);
    let mut c = CONFIG.lock().unwrap_or_else(|e| e.into_inner());
    match &c.1 {
        None => *c = (changed, Some(load().map(Arc::new))),
        Some(Some(_)) if c.0 != changed => {
            c.0 = changed;
            if let Some(b) = load() {
                c.1 = Some(Some(Arc::new(b)));
            }
        }
        _ => {}
    }
    c.1.clone().flatten()
}

pub(crate) fn enabled() -> bool {
    config().is_some()
}

/// The keys bound to each gamepad control, first choice first, for the key-cap prompts
/// (`victory_game::prompts::use_bound_keys`); `None` while mouse and keyboard is off. The
/// right stick is the mouse, so it has none.
pub(crate) fn prompt_keys() -> Option<Vec<(PadControl, Vec<u8>)>> {
    config().map(|b| bound_controls(&b))
}

/// [`prompt_keys`] for one set of bindings.
fn bound_controls(b: &Bindings) -> Vec<(PadControl, Vec<u8>)> {
    const BUTTON_CONTROLS: [(u32, PadControl); 14] = [
        (A, PadControl::A),
        (B, PadControl::B),
        (X, PadControl::X),
        (Y, PadControl::Y),
        (LEFT_SHOULDER, PadControl::LeftShoulder),
        (RIGHT_SHOULDER, PadControl::RightShoulder),
        (LEFT_STICK, PadControl::LeftStick),
        (RIGHT_STICK, PadControl::RightStick),
        (MENU, PadControl::Menu),
        (VIEW, PadControl::View),
        (UP, PadControl::Up),
        (DOWN, PadControl::Down),
        (LEFT, PadControl::Left),
        (RIGHT, PadControl::Right),
    ];
    // In `AXES`' order.
    const AXIS_CONTROLS: [PadControl; 6] = [
        PadControl::LeftTrigger,
        PadControl::RightTrigger,
        PadControl::LeftStickLeft,
        PadControl::LeftStickRight,
        PadControl::LeftStickDown,
        PadControl::LeftStickUp,
    ];
    let buttons = BUTTON_CONTROLS.iter().map(|&(bit, control)| {
        let keys = b.buttons.iter().filter(|&&(_, on)| on == bit).map(|&(key, _)| key);
        (control, keys.collect())
    });
    let axes = AXIS_CONTROLS.iter().zip(&b.axes).map(|(&control, keys)| (control, keys.clone()));
    buttons.chain(axes).collect()
}

#[derive(Default)]
struct Mouse {
    window: usize,
    velocity: [f32; 2],
    stick: [f32; 2],
    last: Option<Instant>,
    last_motion: Option<Instant>,
    centered: bool,
}
fn mouse() -> std::sync::MutexGuard<'static, Mouse> {
    static STATE: OnceLock<Mutex<Mouse>> = OnceLock::new();
    STATE.get_or_init(Default::default).lock().unwrap()
}

// Sample cursor displacement on the input polling thread, independently of frame delivery.
fn recenter(hwnd: HWND) -> Option<[i32; 2]> {
    let mut rect = RECT::default();
    let mut cursor = POINT::default();
    unsafe {
        if wm::GetClientRect(hwnd, &mut rect) == 0 || rect.right <= 0 || rect.bottom <= 0 {
            return None;
        }
        let mut center = POINT {
            x: rect.right / 2,
            y: rect.bottom / 2,
        };
        if windows_sys::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut center) == 0
            || wm::GetCursorPos(&mut cursor) == 0
            || wm::GetForegroundWindow() != hwnd
        {
            return None;
        }
        let delta = [cursor.x - center.x, cursor.y - center.y];
        if delta != [0, 0] && wm::SetCursorPos(center.x, center.y) == 0 {
            return None;
        }
        Some(delta)
    }
}

impl Mouse {
    fn update_look(&mut self, delta: [i32; 2], now: Instant, elapsed: Duration, sensitivity: f32) {
        if delta != [0, 0] {
            self.last_motion = Some(now);
        }
        if self
            .last_motion
            .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(40))
        {
            self.velocity = [0.0; 2];
            self.stick = [0.0; 2];
            return;
        }
        let seconds = elapsed.as_secs_f32();
        let weight = 1.0 - (-seconds / 0.020).exp();
        // Filter velocity before limiting it. Clamping bursts first loses motion at low FPS.
        for (v, d) in self
            .velocity
            .iter_mut()
            .zip([delta[0] as f32, -(delta[1] as f32)])
        {
            let target = d * sensitivity * 0.008 / seconds;
            *v += weight * (target - *v);
        }
        let length = self.velocity[0].hypot(self.velocity[1]);
        if length <= 0.001 {
            self.stick = [0.0; 2];
        } else {
            // Map small movements beyond the controller dead zone, retaining direction.
            let gain = (0.24 + 0.76 * length.min(1.0)) / length;
            self.stick = self.velocity.map(|v| v * gain);
        }
    }
}
/// Mouse buttons' virtual keys, as `bindings.ini` names them (Mouse1 to Mouse5).
const MOUSE_BUTTONS: [u8; 5] = [0x01, 0x02, 0x04, 0x05, 0x06];
const VK_ESCAPE: u8 = 0x1B;

/// Whether the mouse is let go: the cursor shows and stays where it is, the mouse neither
/// looks nor presses anything. It follows the title's pause flags where the build's are
/// known ([`crate::modules::pause`]): let go while the title is paused or has no player yet
/// (start and loading screens), taken back when play goes on, however the pause ended.
/// For another build, Esc lets it go and Esc again, or a click in the window, takes it back.
static MOUSE_FREE: AtomicBool = AtomicBool::new(false);

/// Whether the mouse is let go ([`MOUSE_FREE`]), for the window's cursor.
pub(crate) fn mouse_free() -> bool {
    MOUSE_FREE.load(Relaxed)
}

/// What Esc and the left button were at the last poll, and whether a click that took the
/// mouse back is still held (it presses nothing until it is let go).
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
struct Release {
    free: bool,
    esc: bool,
    click: bool,
    swallow: bool,
}

impl Release {
    /// The next state, from Esc and the left button now. `ours`: our window is in front
    /// and F1 is closed (otherwise only the keys are noted, so nothing toggles on return).
    /// `in_client`: the cursor is over the window's client area, where a click takes the
    /// mouse back.
    fn next(self, esc: bool, click: bool, ours: bool, in_client: bool) -> Self {
        let mut next = Self { esc, click, ..self };
        if ours {
            if esc && !self.esc {
                next.free = !self.free;
            } else if self.free && click && !self.click && in_client {
                next.free = false;
                next.swallow = true;
            }
        }
        if !click {
            next.swallow = false;
        }
        next
    }

    /// The next state where the title's pause is known: let go exactly while `want_free`.
    /// A click held as the mouse is taken back presses nothing until it is let go.
    fn follow(self, want_free: bool, esc: bool, click: bool) -> Self {
        let mut next = Self { esc, click, free: want_free, ..self };
        if self.free && !want_free && click {
            next.swallow = true;
        }
        if !click {
            next.swallow = false;
        }
        next
    }
}

/// Whether the cursor is over `hwnd`'s client area: a click there takes the mouse back.
/// A click on the title bar, its buttons (the X) or the frame does not, so the window
/// can still be moved and closed while the mouse is let go.
fn in_client(hwnd: HWND) -> bool {
    let mut cursor = POINT::default();
    let mut rect = RECT::default();
    // SAFETY: plain queries with locals.
    unsafe {
        if wm::GetCursorPos(&mut cursor) == 0 || wm::WindowFromPoint(cursor) != hwnd {
            return false;
        }
        if windows_sys::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut cursor) == 0
            || wm::GetClientRect(hwnd, &mut rect) == 0
        {
            return false;
        }
    }
    (rect.left..rect.right).contains(&cursor.x) && (rect.top..rect.bottom).contains(&cursor.y)
}

/// The accessibility shortcuts as they were before [`shortcuts_off`]: restored by
/// [`restore_shortcuts`].
static SHORTCUTS: Mutex<Option<Shortcuts>> = Mutex::new(None);

/// Set once the game ends: the input thread polls on until the process is gone, and
/// without this its next poll turned the shortcuts off again after they were put back
/// (seen 2026-12-05: closed by the X, Sticky Keys' shortcut stayed off).
static SHORTCUTS_BACK: AtomicBool = AtomicBool::new(false);

type Shortcuts = (
    windows_sys::Win32::UI::Accessibility::STICKYKEYS,
    windows_sys::Win32::UI::Accessibility::TOGGLEKEYS,
    windows_sys::Win32::UI::Accessibility::FILTERKEYS,
);

/// Turns off the shortcuts that open Windows' Sticky Keys (Shift five times), Toggle Keys
/// (Num Lock held) and Filter Keys (right Shift held) prompts while the game runs, for
/// this session only (not saved), as Microsoft's guidance for games describes. A feature
/// the player has switched on is left as it is.
fn shortcuts_off() {
    use windows_sys::Win32::UI::Accessibility::{
        FILTERKEYS, SKF_HOTKEYACTIVE, SKF_STICKYKEYSON, STICKYKEYS, TOGGLEKEYS,
    };
    use wm::{FKF_FILTERKEYSON, FKF_HOTKEYACTIVE, TKF_HOTKEYACTIVE, TKF_TOGGLEKEYSON};
    let mut kept = SHORTCUTS.lock().unwrap_or_else(|e| e.into_inner());
    if kept.is_some() || SHORTCUTS_BACK.load(Relaxed) {
        return;
    }
    let mut sticky = STICKYKEYS { cbSize: size_of::<STICKYKEYS>() as u32, dwFlags: 0 };
    let mut toggle = TOGGLEKEYS { cbSize: size_of::<TOGGLEKEYS>() as u32, dwFlags: 0 };
    let mut filter = FILTERKEYS { cbSize: size_of::<FILTERKEYS>() as u32, ..unsafe { std::mem::zeroed() } };
    // SAFETY: each structure has the size it says.
    unsafe {
        if wm::SystemParametersInfoW(wm::SPI_GETSTICKYKEYS, sticky.cbSize, (&raw mut sticky).cast(), 0) == 0
            || wm::SystemParametersInfoW(wm::SPI_GETTOGGLEKEYS, toggle.cbSize, (&raw mut toggle).cast(), 0) == 0
            || wm::SystemParametersInfoW(wm::SPI_GETFILTERKEYS, filter.cbSize, (&raw mut filter).cast(), 0) == 0
        {
            return;
        }
        *kept = Some((sticky, toggle, filter));
        if sticky.dwFlags & SKF_STICKYKEYSON == 0 {
            let mut off = sticky;
            off.dwFlags &= !SKF_HOTKEYACTIVE;
            wm::SystemParametersInfoW(wm::SPI_SETSTICKYKEYS, off.cbSize, (&raw mut off).cast(), 0);
        }
        if toggle.dwFlags & TKF_TOGGLEKEYSON == 0 {
            let mut off = toggle;
            off.dwFlags &= !TKF_HOTKEYACTIVE;
            wm::SystemParametersInfoW(wm::SPI_SETTOGGLEKEYS, off.cbSize, (&raw mut off).cast(), 0);
        }
        if filter.dwFlags & FKF_FILTERKEYSON == 0 {
            let mut off = filter;
            off.dwFlags &= !FKF_HOTKEYACTIVE;
            wm::SystemParametersInfoW(wm::SPI_SETFILTERKEYS, off.cbSize, (&raw mut off).cast(), 0);
        }
    }
    tracing::info!("mouse and keyboard: the Sticky, Toggle and Filter Keys shortcuts are off while the game runs");
}

/// Puts back the shortcuts [`shortcuts_off`] turned off, as the game ends.
pub(crate) fn restore_shortcuts() {
    let mut kept = SHORTCUTS.lock().unwrap_or_else(|e| e.into_inner());
    SHORTCUTS_BACK.store(true, Relaxed);
    let Some((mut sticky, mut toggle, mut filter)) = kept.take() else {
        return;
    };
    // SAFETY: the structures read by `shortcuts_off`, with their sizes.
    unsafe {
        wm::SystemParametersInfoW(wm::SPI_SETSTICKYKEYS, sticky.cbSize, (&raw mut sticky).cast(), 0);
        wm::SystemParametersInfoW(wm::SPI_SETTOGGLEKEYS, toggle.cbSize, (&raw mut toggle).cast(), 0);
        wm::SystemParametersInfoW(wm::SPI_SETFILTERKEYS, filter.cbSize, (&raw mut filter).cast(), 0);
    }
    tracing::info!("mouse and keyboard: the Sticky, Toggle and Filter Keys shortcuts are as they were");
}

pub(super) fn sample() -> Option<PadState> {
    let b = config()?;
    shortcuts_off();
    static RELEASE: Mutex<Release> = Mutex::new(Release { free: false, esc: false, click: false, swallow: false });
    // The scripted keys (`VICTORY_KEYS`, `VICTORY_KEYS_UNTIL_WORLD`) are held as the
    // player's own are: while MOUSE AND KEYBOARD is on, this pad is the keyboard's only way
    // into the game, and a scripted Enter would otherwise press nothing.
    let scripted = super::host::scripted();
    let held = |vk: u8| scripted.contains(&vk) || (unsafe { GetAsyncKeyState(vk.into()) }) < 0;
    let menu_open = victory_gpu::SETTINGS_MENU_OPEN.load(Relaxed);
    let game = crate::modules::pause::log_changes();
    let release = {
        let foreground = unsafe { wm::GetForegroundWindow() };
        let mut pid = 0;
        unsafe { wm::GetWindowThreadProcessId(foreground, &mut pid) };
        let ours = !menu_open && !foreground.is_null() && pid == std::process::id();
        let mut r = RELEASE.lock().unwrap_or_else(|e| e.into_inner());
        let next = match game {
            // F1 open: as it was (the menu lets the mouse go by itself).
            Some(flags) if !menu_open => r.follow(!flags.player || flags.paused(), held(VK_ESCAPE), held(0x01)),
            Some(_) => Release { esc: held(VK_ESCAPE), click: held(0x01), ..*r },
            None => r.next(held(VK_ESCAPE), held(0x01), ours, ours && in_client(foreground)),
        };
        if next.free != r.free {
            MOUSE_FREE.store(next.free, Relaxed);
            // F1's MOUSE CAPTURE lets the cursor out of the window, or holds it again, on
            // the window's own thread (its cursor count is that thread's).
            if ours {
                unsafe { wm::PostMessageW(foreground, crate::modules::lifecycle::WM_MOUSE_FREE, 0, 0) };
            }
            let why = if game.is_some() { "the title's pause" } else { "Esc or a click" };
            tracing::info!(free = next.free, "mouse and keyboard: {why} {} the mouse", if next.free { "let go of" } else { "took back" });
        }
        *r = next;
        next
    };
    let mut m = mouse();
    // F1 open: the mouse is left free and no key reaches the game.
    if victory_gpu::SETTINGS_MENU_OPEN.load(Relaxed) {
        *m = Mouse::default();
        return Some(PadState::default());
    }
    let hwnd = unsafe { wm::GetForegroundWindow() };
    let mut pid = 0;
    unsafe { wm::GetWindowThreadProcessId(hwnd, &mut pid) };
    if hwnd.is_null() || pid != std::process::id() {
        *m = Mouse::default();
        // Out of focus the player's keys press nothing, but the scripted ones still do, as
        // they did with or without focus before MOUSE AND KEYBOARD (the bench run's Enter).
        let buttons = b.buttons.iter().filter(|(vk, _)| scripted.contains(vk)).fold(0, |v, (_, bit)| v | bit);
        return Some(PadState { buttons, ..PadState::default() });
    }
    if m.window != hwnd as usize {
        *m = Mouse {
            window: hwnd as usize,
            ..Default::default()
        };
    }
    let now = Instant::now();
    let elapsed = m
        .last
        .map_or(Duration::from_millis(8), |last| now.duration_since(last));
    if release.free {
        // Let go: the cursor stays where the player puts it, and nothing looks.
        *m = Mouse { window: hwnd as usize, ..Default::default() };
    } else if elapsed >= Duration::from_millis(8) {
        let displacement = recenter(hwnd);
        let delta = if m.centered {
            displacement.unwrap_or_default()
        } else {
            [0, 0]
        };
        m.centered = displacement.is_some();
        m.update_look(delta, now, elapsed, b.sensitivity);
        m.last = Some(now);
    }
    // The mouse's buttons press nothing while it is let go, nor the click that took it back.
    let mouse_off = release.free || release.swallow;
    // Tap keys: their short press, not the key's own state.
    let tapping: Vec<(u8, bool)> = {
        static TAPS: Mutex<Vec<(u8, Tap)>> = Mutex::new(Vec::new());
        let mut taps = TAPS.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        b.taps
            .iter()
            .map(|&vk| {
                let at = taps.iter().position(|(k, _)| *k == vk).unwrap_or_else(|| {
                    taps.push((vk, Tap::default()));
                    taps.len() - 1
                });
                let (next, pressing) = taps[at].1.next(held(vk), now);
                taps[at].1 = next;
                (vk, pressing)
            })
            .collect()
    };
    let held = |vk: u8| {
        if mouse_off && MOUSE_BUTTONS.contains(&vk) {
            return false;
        }
        tapping.iter().find(|(k, _)| *k == vk).map_or_else(|| held(vk), |&(_, pressing)| pressing)
    };
    let axes = b
        .axes
        .each_ref()
        .map(|keys| u8::from(keys.iter().copied().any(held)) as f32);
    Some(PadState {
        buttons: b
            .buttons
            .iter()
            .filter(|(vk, _)| held(*vk))
            .fold(0, |v, (_, bit)| v | bit),
        left_trigger: axes[0],
        right_trigger: axes[1],
        left_x: axes[3] - axes[2],
        left_y: axes[5] - axes[4],
        right_x: m.stick[0],
        right_y: m.stick[1],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_tap_key_clicks_once_per_press() {
        let start = Instant::now();
        let ms = |n| start + Duration::from_millis(n);
        // Held for a second: pressed for the first 60 ms only.
        let (t, p) = Tap::default().next(true, ms(0));
        assert!(p);
        let (t, p) = t.next(true, ms(50));
        assert!(p);
        let (t, p) = t.next(true, ms(70));
        assert!(!p);
        let (t, p) = t.next(true, ms(1000));
        assert!(!p);
        // Let go and pressed again: a new click.
        let (t, _) = t.next(false, ms(1008));
        let (t, p) = t.next(true, ms(1016));
        assert!(p);
        // A tap shorter than the press still presses for the whole 60 ms.
        let (t, p) = t.next(false, ms(1024));
        assert!(p);
        let (_, p) = t.next(false, ms(1080));
        assert!(!p);
        // Parsed from the file.
        let b = parse("Tap = Shift\nLS = Shift").unwrap();
        assert_eq!(b.taps, [16]);
    }
    #[test]
    fn the_mouse_follows_the_titles_pause() {
        let r = Release::default();
        // Paused: let go; a click while paused changes nothing.
        let r = r.follow(true, true, false);
        assert!(r.free);
        let r = r.follow(true, false, true).follow(true, false, false);
        assert!(r.free && !r.swallow);
        // Play goes on (Esc, Backspace, anything): taken back.
        let r = r.follow(false, false, false);
        assert!(!r.free);
        // Taken back with the button held (a click ended the pause): swallowed until let go.
        let r = r.follow(true, false, false).follow(false, false, true);
        assert!(!r.free && r.swallow);
        assert!(r.follow(false, false, true).swallow);
        assert!(!r.follow(false, false, false).swallow);
    }
    #[test]
    fn esc_lets_the_mouse_go_and_esc_or_a_click_takes_it_back() {
        let r = Release::default();
        // Esc pressed: free; held on: stays free.
        let r = r.next(true, false, true, true);
        assert!(r.free);
        let r = r.next(true, false, true, true).next(false, false, true, true);
        assert!(r.free);
        // Esc again: taken back.
        let r = r.next(true, false, true, true).next(false, false, true, true);
        assert!(!r.free);
        // Free, then a click takes it back, and the click is swallowed until let go.
        let r = r.next(true, false, true, true).next(false, false, true, true).next(false, true, true, true);
        assert!(!r.free && r.swallow);
        let r = r.next(false, true, true, true);
        assert!(r.swallow);
        let r = r.next(false, false, true, true);
        assert!(!r.swallow);
        // A click while held does nothing to it.
        assert!(!r.next(false, true, true, true).free);
        // Away from the window (or F1 open), Esc toggles nothing, and on return the
        // still-held Esc is no new press.
        let away = r.next(true, false, false, true);
        assert!(!away.free);
        assert!(!away.next(true, false, true, true).free);
        // Free, then a click on the title bar (the X) leaves it free, so the window closes.
        let free = Release::default().next(true, false, true, true).next(false, false, true, true);
        assert!(free.next(false, true, true, false).free);
    }
    #[test]
    fn prompts_name_the_bound_keys() {
        let b = parse("A = Shift, Enter
RT = Mouse1
MoveUp = W").unwrap();
        let keys = bound_controls(&b);
        let of = |control| keys.iter().find(|(c, _)| *c == control).map(|(_, k)| k.clone());
        assert_eq!(of(PadControl::A), Some(vec![16, 13]));
        assert_eq!(of(PadControl::RightTrigger), Some(vec![1]));
        assert_eq!(of(PadControl::LeftStickUp), Some(vec![b'W']));
        assert_eq!(of(PadControl::B), Some(vec![]));
        assert_eq!(of(PadControl::RightStickUp), None, "the mouse");
    }
    #[test]
    fn the_shipped_bindings_give_every_prompt_a_key() {
        let b = parse(include_str!("../../../../bindings.ini")).unwrap();
        let keys = bound_controls(&b);
        assert_eq!(keys.len(), 20);
        assert!(keys.iter().all(|(_, k)| !k.is_empty()), "{keys:?}");
        let first = |control| keys.iter().find(|(c, _)| *c == control).map(|(_, k)| k[0]);
        assert_eq!(first(PadControl::RightStick), Some(b'C'));
        assert_eq!(first(PadControl::Menu), Some(27));
    }
    #[test]
    fn continuous_motion_and_release() {
        let mut m = Mouse::default();
        let start = Instant::now();
        let dt = Duration::from_millis(8);
        m.update_look([1, 0], start, dt, 0.135);
        assert!(m.stick[0] > 0.24);
        for i in 1..12 {
            m.update_look([20, -20], start + dt * i, dt, 0.135);
        }
        assert!((m.stick[0] - m.stick[1]).abs() < 0.001);
        assert!((m.stick[0].hypot(m.stick[1]) - 1.0).abs() < 0.001);
        m.update_look([0, 0], start + dt * 12, dt, 0.135);
        assert!(m.stick[0] > 0.0);
        m.update_look([0, 0], start + dt * 17, dt, 0.135);
        assert_eq!(m.stick, [0.0; 2]);
    }

    #[test]
    fn shipped_profile_maps_triggers_and_vehicle() {
        let b = parse(include_str!("../../../../bindings.ini")).unwrap();
        assert_eq!(b.axes[1], [1]);
        assert_eq!(b.axes[0], [2]);
        assert!(b.buttons.contains(&(b'F', Y)));
        assert!(parse("RT=NotAKey").is_err());
    }
}
