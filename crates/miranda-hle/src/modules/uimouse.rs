//! The mouse in the title's own menus: the pause menu, the map, shops and dialogs
//! (`MIRANDA_UI_MOUSE=1`; off by default; needs MOUSE AND KEYBOARD and a known build).
//!
//! The title has no mouse, only a pad, so the mouse is made into one in three parts:
//!
//! * Is a menu up? The pause flags (`pause`) say the title is paused or has no player yet;
//!   two more reads (a front-end flag and the modal dialogs' manager) say a menu is up
//!   that does not pause. The mouse is then let go as it is for a pause (`mnk`): the
//!   cursor shows, the camera is still.
//! * Clicks and the wheel press pad buttons, `Input`: the left button is A, the right B,
//!   the side buttons LB and RB, a wheel notch the D-pad up or down. Each is a short
//!   press, as a tap key's (`mnk::Tap`).
//! * Hover: when the cursor moved or clicked, the title is asked to put its focus on what
//!   is under it. A hook on the loop over the UI's screens (`screens_entry`) walks each
//!   screen's focus tree, takes the smallest focusable widget or list item that contains
//!   the cursor, and calls the title's own functions that set the focus there, as a
//!   pad's D-pad would. The cursor is kept in a cell the hook takes from, so a keyboard
//!   or a pad moving the focus is not undone while the mouse lies still.
//!
//! Every field of the title's objects the walk reads is named below, found by reading the
//! game and unverified. Each is read through the kernel (`ReadProcessMemory` on this
//! process), which fails on a missing page and not the process; each pointer is checked
//! before it is followed. What cannot be guarded is a call into the title with a pointer
//! that passed those checks, so the first bytes of every function are compared with the
//! image before anything is hooked, and the hover hooks are parked unless `MIRANDA_UI_MOUSE_HOVER=1`.

use std::cell::Cell;
use std::sync::atomic::{
    AtomicBool, AtomicI32, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed,
};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetCursorPos};

use super::gameinput::mnk::{TAP_PRESS, Tap};
use super::gameinput::{A, B, DOWN, LEFT_SHOULDER, RIGHT_SHOULDER, UP};

/// The first bytes of a function of the title, at an offset from the image's base.
#[derive(Debug, Clone, Copy)]
pub struct Code {
    pub rva: u32,
    pub expect: &'static [u8],
}

/// What the menu mouse reads and calls in one build (`miranda_game::mouse::UiMouseOffsets`,
/// which the runner hands over after the executable's hash matched).
#[derive(Debug, Clone, Copy)]
pub struct Offsets {
    /// A byte: non-zero while a front-end screen is up.
    pub frontend_active: u32,
    /// An 8-byte pointer to the modal dialogs' manager.
    pub modal_manager: u32,
    pub screens_loop: Code,
    pub get_bounds: Code,
    pub controller_focusable: Code,
    pub manager_focusable: Code,
    /// The widget test the title uses for a focus node that has no children.
    pub leaf_focusable: Code,
    pub dyn_list: Code,
    pub list_item_id: Code,
    pub controller_process_focus: Code,
    pub controller_set_target: Code,
    pub manager_process_focus: Code,
    pub manager_set_target: Code,
    pub screens_deactivate: Code,
    pub controller_process: Code,
    pub controller_event: Code,
    pub map_update: Code,
    /// The map input handler's vtable (an offset: the image holds its address there).
    pub map_vtable: u32,
    /// The focus controller's and manager's vtables (offsets), the manager's event handler
    /// (slot 8) and the bare `ret` both hold in slot 7.
    pub controller_vtable: u32,
    pub manager_vtable: u32,
    pub manager_event: u32,
    pub nop_stub: u32,
    /// An 8-byte pointer to the HUD manager.
    pub hud_manager: u32,
    /// The function HUD components of the usual state class have in their vtable's slot 5.
    pub hud_state_function: u32,
}

/// Whether the menu mouse is wanted (`MIRANDA_UI_MOUSE=1`).
pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("MIRANDA_UI_MOUSE").is_some_and(|v| v == "1"))
}

/// Whether the hover hooks are wanted: parked, off (in four runs they never put a focus);
/// `MIRANDA_UI_MOUSE_HOVER=1` puts them in. Clicks and the wheel press buttons either way.
fn hover_wanted() -> bool {
    std::env::var_os("MIRANDA_UI_MOUSE_HOVER").is_some_and(|v| v == "1")
}

// What the title's objects look like, each found by reading the game; unverified.
/// A widget: its parent, flags (`W_HIDDEN` set: hidden) and two bytes that are 1 while shown.
const W_PARENT: u64 = 0x70;
const W_FLAGS: u64 = 0x148;
const W_HIDDEN: u32 = 0x400;
const W_SHOWN: [u64; 2] = [0x153, 0x155];
/// A widget's child count (i32) and the array of child pointers.
const W_CHILD_COUNT: u64 = 0x16c;
const W_CHILDREN: u64 = 0x170;
/// A widget's focus map: a pointer to `{begin: *const *const Entry, count: u16 at +8}`, which
/// the title's focusable tests search. They take the focus node's widget, not the node.
const W_FOCUS_MAP: u64 = 0x78;
/// A focus node's holder (+0x10 of it: its widget) and its "input active" record (a byte at +0x20).
const N_HOLDER: u64 = 0x30;
const HOLDER_WIDGET: u64 = 0x10;
const N_ACTIVE: u64 = 0x48;
const ACTIVE_BYTE: u64 = 0x20;
/// A screen's wrapper: the focus node at +0, and at +8 a byte: 0 a controller, 1 a manager.
const WRAPPER_KIND: u64 = 8;
/// The modal dialogs' manager: a u32 that is not zero while a dialog is up.
const MODAL_COUNT: u64 = 0x14;

/// The two kinds of focus node differ in where their fields lie and which functions set
/// their focus.
struct Kind {
    children: u64,
    child_count: u64,
    /// A u32, not zero for a node that is a list.
    list_marker: u64,
    /// An i32: the id of the item that has the focus.
    list_current: u64,
    /// The two u32s the title reads the item to focus from: its id, then u32::MAX.
    list_write: [u64; 2],
    /// The `mode` argument of the title's calls.
    mode: u32,
}
const CONTROLLER: Kind = Kind {
    children: 0x60,
    child_count: 0x68,
    list_marker: 0x1a8,
    list_current: 0x19c,
    list_write: [0x180, 0x184],
    mode: 3,
};
const MANAGER: Kind = Kind {
    children: 0x58,
    child_count: 0x60,
    list_marker: 0x198,
    list_current: 0x190,
    list_write: [0x178, 0x17c],
    mode: 2,
};

/// A pointer the title could own: in the low half of the address space, 4-aligned.
fn ptr_ok(at: u64) -> bool {
    at >= 0x1_0000 && (at >> 47) == 0 && at & 3 == 0
}

/// Reads a `T` of the process's own memory through the kernel; `None` where it is not mapped.
fn read<T: Copy + Default>(at: u64) -> Option<T> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut out = T::default();
    let mut done = 0;
    // SAFETY: `out` is writable memory of `T`'s size; the kernel checks the source.
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            usize::try_from(at).ok()? as *const _,
            (&raw mut out).cast(),
            size_of::<T>(),
            &mut done,
        )
    };
    (ok != 0 && done == size_of::<T>()).then_some(out)
}

fn read_ptr(at: u64) -> Option<u64> {
    read::<u64>(at).filter(|&p| ptr_ok(p))
}

/// The title's functions the hover calls, from their addresses in the image.
#[derive(Clone, Copy)]
struct Calls {
    get_bounds: BoundsFn,
    focusable: [FocusableFn; 2],
    leaf_focusable: FocusableFn,
    dyn_list: DynListFn,
    list_item_id: ItemIdFn,
    process_focus: [ProcessFocusFn; 2],
    set_target: [SetTargetFn; 2],
}

type BoundsFn = unsafe extern "system" fn(u64, *mut [f32; 4]);
type FocusableFn = unsafe extern "system" fn(u64) -> u8;
type DynListFn = unsafe extern "system" fn(u64) -> u64;
type ItemIdFn = unsafe extern "system" fn(u64, i32) -> i32;
type ProcessFocusFn = unsafe extern "system" fn(u64, u32, u8);
type SetTargetFn = unsafe extern "system" fn(u64, *const Target, u32);

/// What the title is asked to put the focus on: a widget (the other fields -1).
#[repr(C)]
struct Target {
    widget: u64,
    slot: i32,
    sub: i32,
    item0: i32,
    item1: i32,
}

impl Target {
    fn widget(widget: u64) -> Self {
        Self {
            widget,
            slot: -1,
            sub: -1,
            item0: -1,
            item1: -1,
        }
    }
}

/// A 16-byte aligned rectangle for the title to write into.
#[repr(C, align(16))]
#[derive(Default)]
struct Rect([f32; 4]);

static CALLS: OnceLock<Calls> = OnceLock::new();
/// The front-end flag's and the modal manager's addresses, once known.
static MENU_AT: OnceLock<[usize; 2]> = OnceLock::new();
/// The HUD manager pointer's address and the state class's function, once known.
static HUD_AT: OnceLock<[usize; 2]> = OnceLock::new();
/// The map input handler's vtable address (0: not known).
static MAP_VTABLE: AtomicUsize = AtomicUsize::new(0);
/// When the map's handler last updated while bound, in `now_ms` (0: never).
static LAST_MAP_MS: AtomicU64 = AtomicU64::new(0);
/// The map counts as open while its handler updated this recently.
const MAP_STALE_MS: u64 = 250;
/// The title's functions as they were, for the hooks to continue into.
static ACT_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static DEACT_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static PROC_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static EVENT_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static MAP_ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// The cursor to put the focus under, as `pack` makes it; `NONE` for none; and when it was
/// stored (`now_ms`). A cell not taken within `CELL_LIFE_MS` is dropped.
static HOVER: AtomicU64 = AtomicU64::new(NONE);
static HOVER_AT: AtomicU64 = AtomicU64::new(0);
const NONE: u64 = u64::MAX;
const CELL_LIFE_MS: u64 = 200;
/// Wheel turns (120 a notch) the window saw since the last poll.
static WHEEL: AtomicI32 = AtomicI32::new(0);
/// A menu is up and the mouse is let go (the last poll's word), for the counts.
static MENU_NOW: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// The hover is under way on this thread: the title's calls it makes may reach a hook again.
    static IN_HOVER: Cell<bool> = const { Cell::new(false) };
}

fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

fn pack(x: f32, y: f32) -> u64 {
    u64::from(x.to_bits()) << 32 | u64::from(y.to_bits())
}

fn unpack(v: u64) -> Option<[f32; 2]> {
    let [x, y] = [f32::from_bits((v >> 32) as u32), f32::from_bits(v as u32)];
    (v != NONE && x.is_finite() && y.is_finite()).then_some([x, y])
}

/// What was counted, to show which stage of the hover ran (logged once a second while a menu
/// is up, `report`; the counts are of that second).
macro_rules! stats {
    ($($name:ident = $text:literal),* $(,)?) => {
        #[derive(Clone, Copy)]
        #[repr(usize)]
        enum S { $($name),* }
        const NAMES: &[&str] = &[$($text),*];
    };
}
stats! {
    ActEntered = "screens_activate_calls", DeactEntered = "screens_deactivate_calls",
    ProcEntered = "controller_process_calls", EventEntered = "controller_event_calls",
    MapEntered = "map_update_calls", InMenu = "of_those_in_menu",
    Polls = "polls_in_menu", CellsSet = "cursor_cells_set", Took = "hooks_saw_a_cell",
    Expired = "cells_expired", Reentered = "hover_reentered", Skipped = "walks_skipped",
    Walks = "walks", BadArgs = "bad_screens_args", Screens = "screens", WrapperBad = "wrapper_bad",
    NodeInactive = "node_inactive", RootNone = "root_widget_none", RootHidden = "root_hidden",
    TopNoBounds = "top_without_bounds", Children = "children", ChildInactive = "child_inactive",
    ChildNoWidget = "child_no_widget", ChildHidden = "child_hidden", NotFocusable = "not_focusable",
    Lists = "lists_checked", Leaves = "leaves_checked", Contains = "under_the_cursor",
    Picks = "picks", SetTarget = "set_target_calls", ProcessFocus = "process_focus_calls",
    BudgetOut = "read_budget_out", Panics = "panics",
    TickController = "controller_tick_calls", TickManager = "manager_tick_calls",
    Busy = "walks_busy", ListWidgets = "list_widgets", ListHidden = "list_hidden",
    ListBadCount = "list_bad_count", ListChildren = "list_children_seen",
    ListNoBounds = "list_child_no_bounds", ListContains = "list_child_contains",
    LeftEdges = "left_edges", APresses = "a_presses", MenuExits = "menu_exits",
}
static STATS: [AtomicU32; NAMES.len()] = [const { AtomicU32::new(0) }; NAMES.len()];

fn bump(s: S) {
    STATS[s as usize].fetch_add(1, Relaxed);
}

/// The last values of the hover, as f32 bits: the cursor as a fraction, the point in the
/// screen's coordinates, the top widget's rectangle.
static LAST_F: [AtomicU32; 8] = [const { AtomicU32::new(0) }; 8];
/// The last focus put: the widget (or list) and the item id.
static LAST_PICK: AtomicU64 = AtomicU64::new(0);
static LAST_PICK_ID: AtomicI32 = AtomicI32::new(-1);
/// The thread each hook (activate, deactivate, process, event, map) and the input poll last ran on.
static TIDS: [AtomicU32; 6] = [const { AtomicU32::new(0) }; 6];

fn note_hook(which: usize, stat: S) {
    bump(stat);
    // SAFETY: a plain query.
    TIDS[which].store(
        unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() },
        Relaxed,
    );
    if MENU_NOW.load(Relaxed) {
        bump(S::InMenu);
    }
}

/// The window saw the wheel turn by `delta` (called on its thread).
pub(crate) fn note_wheel(delta: i32) {
    if on() {
        WHEEL.fetch_add(delta, Relaxed);
    }
}

/// Whether the map is open: its input handler updated while bound within `MAP_STALE_MS`.
pub(crate) fn map_open() -> bool {
    let at = LAST_MAP_MS.load(Relaxed);
    at != 0 && now_ms().saturating_sub(at) <= MAP_STALE_MS
}

/// In front of the map input handler's update (each frame while the map is open): notes it
/// when it is the map's handler and bound (a vtable that is the map's, a byte at +0x3c that is
/// not zero and a pointer at +0x48, as the other fork reads them; unverified).
fn note_map(handler: u64) {
    let vtable = MAP_VTABLE.load(Relaxed) as u64;
    if vtable == 0 || !ptr_ok(handler) || read::<u64>(handler) != Some(vtable) {
        return;
    }
    if read::<u8>(handler + 0x3c).is_some_and(|b| b != 0) && read_ptr(handler + 0x48).is_some() {
        LAST_MAP_MS.store(now_ms(), Relaxed);
    }
}

/// `joaat` of a lower-case name: the hash the title's HUD table is sorted by.
fn joaat(name: &str) -> u32 {
    let mut h = 0u32;
    for b in name.bytes() {
        h = h.wrapping_add(u32::from(b.to_ascii_lowercase()));
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// HUD components that are menus: the first two were read by the other fork (and their
/// hashes match these names); the phone's names are guesses, so each change of what is shown
/// is logged to find the real one.
const MENU_HUDS: &[&str] = &[
    "pause_menu",
    "shop_menu",
    "phone",
    "hud_phone",
    "cellphone",
    "cell_phone",
    "phone_menu",
    "mobile_phone",
    "hud_cellphone",
    "smartphone",
];
/// Hashes of menus whose names are not known: 0xbaab6434 was shown for the 18 s the user had
/// the phone up in one run (the user's word; the hash matches no name tried).
const MENU_HASHES: &[u32] = &[0xbaab_6434];
/// Named in the log when shown, but not a menu. `map` is the map's component: its hash is the
/// one shown while it is open.
const OTHER_HUDS: &[&str] = &["hud_quick_select", "map"];

fn hud_name(hash: u32) -> String {
    MENU_HUDS
        .iter()
        .chain(OTHER_HUDS)
        .find(|n| joaat(n) == hash)
        .map_or_else(|| format!("{hash:#010x}"), |n| (*n).to_owned())
}

/// Reads `len` bytes of the process's own memory; `None` where any is not mapped.
fn read_bytes(at: u64, len: usize) -> Option<Vec<u8>> {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut out = vec![0u8; len];
    let mut done = 0;
    // SAFETY: `out` is writable memory of `len` bytes; the kernel checks the source.
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            usize::try_from(at).ok()? as *const _,
            out.as_mut_ptr().cast(),
            len,
            &mut done,
        )
    };
    (ok != 0 && done == len).then_some(out)
}

/// The hashes of the HUD components that are shown, sorted: the table of the HUD manager
/// (a count and an array of `{hash, component}` of 16 bytes), each component of the usual
/// state class (its vtable's slot 5 is `hud_state_function`, a byte at +0x3a is 2 and the
/// u16 at +0x38 is 0), shown when bit 1 of the u32 at +0x34 is set or bit 0 is not. All as the
/// other fork reads it; unverified.
fn hud_shown() -> Option<Vec<u32>> {
    let &[manager, state_function] = HUD_AT.get()?;
    let manager = read_ptr(manager as u64)?;
    let entries = read_ptr(manager + 0x20)?;
    let count = usize::from(read::<u16>(manager + 0x28)?);
    if !(1..=4096).contains(&count) {
        return None;
    }
    let table = read_bytes(entries, count * 16)?;
    let mut shown = Vec::new();
    for entry in table.chunks_exact(16) {
        let hash = u32::from_le_bytes(entry[..4].try_into().ok()?);
        let comp = u64::from_le_bytes(entry[8..].try_into().ok()?);
        if !ptr_ok(comp)
            || read_ptr(comp).and_then(|v| read::<u64>(v + 0x28)) != Some(state_function as u64)
        {
            continue;
        }
        if read::<u8>(comp + 0x3a) != Some(2) || read::<u16>(comp + 0x38) != Some(0) {
            continue;
        }
        if read::<u32>(comp + 0x34).is_some_and(|vis| vis & 2 != 0 || vis & 1 == 0) {
            shown.push(hash);
        }
    }
    shown.sort_unstable();
    Some(shown)
}

/// The shown HUD components now, read at most four times a second, and whether one is a menu.
/// A change of the set is logged (at most 80 lines in a run), with names where known.
fn hud_menu_open() -> bool {
    struct Hud {
        at: Option<Instant>,
        shown: Vec<u32>,
        menu: bool,
        lines: u32,
    }
    static HUD: Mutex<Hud> = Mutex::new(Hud {
        at: None,
        shown: Vec::new(),
        menu: false,
        lines: 0,
    });
    let mut hud = HUD.lock().unwrap_or_else(|e| e.into_inner());
    if hud
        .at
        .is_some_and(|t| t.elapsed() < Duration::from_millis(250))
    {
        return hud.menu;
    }
    hud.at = Some(Instant::now());
    let Some(shown) = hud_shown() else {
        return hud.menu;
    };
    if shown != hud.shown {
        let list = |a: &[u32], b: &[u32]| {
            a.iter()
                .filter(|h| !b.contains(h))
                .map(|&h| hud_name(h))
                .collect::<Vec<_>>()
                .join(" ")
        };
        if hud.lines < 80 {
            hud.lines += 1;
            tracing::info!(
                "menu mouse: HUD components shown: +[{}] -[{}] ({} in all)",
                list(&shown, &hud.shown),
                list(&hud.shown, &shown),
                shown.len()
            );
        }
        hud.shown = shown;
    }
    hud.menu = MENU_HUDS.iter().any(|n| hud.shown.contains(&joaat(n)))
        || MENU_HASHES.iter().any(|h| hud.shown.contains(h));
    hud.menu
}

/// Whether a menu that does not pause is up: the front-end flag, a modal dialog, or a HUD
/// component that is a menu (the shop, the phone; see `MENU_HUDS`). Logs each change.
pub(crate) fn menu_open() -> bool {
    static LAST: AtomicU8 = AtomicU8::new(0xFF);
    let Some(&[frontend, modal]) = MENU_AT.get() else {
        return false;
    };
    let frontend = read::<u8>(frontend as u64).is_some_and(|v| v != 0);
    let modal = read_ptr(modal as u64)
        .and_then(|m| read::<u32>(m + MODAL_COUNT))
        .is_some_and(|n| n != 0);
    let hud = hud_menu_open();
    let bits = u8::from(frontend) | u8::from(modal) << 1 | u8::from(hud) << 2;
    if LAST.swap(bits, Relaxed) != bits {
        tracing::info!(
            frontend,
            modal,
            hud,
            "menu mouse: the title's menu flags changed"
        );
    }
    bits != 0
}

/// What a click or turn of the wheel presses: a short press each, as `mnk`'s tap keys.
#[derive(Default)]
struct Input {
    left: Tap,
    right: Tap,
    back: Tap,
    forward: Tap,
    wheel: Wheel,
    cursor: Option<POINT>,
    /// The left button was down at the last poll.
    left_was: bool,
}

/// What the mouse presses on the pad.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(crate) struct Out {
    pub buttons: u32,
    pub left_trigger: f32,
    pub right_trigger: f32,
}

/// The wheel as a button: one notch is one press and a rest as long, so the title sees
/// each; a turn that outruns that is dropped past a few notches.
#[derive(Default)]
struct Wheel {
    /// Turns not yet made into notches (the wheel's units, 120 a notch, up positive).
    turns: i32,
    /// Notches to press, up positive.
    pending: i32,
    pressing: Option<(i32, Instant)>,
    rest: Option<Instant>,
}

const NOTCH: i32 = 120;
const MOST_PENDING: i32 = 4;
/// A notch on the map presses a trigger this long: it zooms for as long as it is held.
const ZOOM_PRESS: Duration = Duration::from_millis(120);

impl Wheel {
    /// The way the wheel is pressed at `now` (1 up, -1 down, 0 not), after `turned` more wheel
    /// units, each press `press` long.
    fn step(&mut self, turned: i32, now: Instant, press: Duration) -> i32 {
        self.turns += turned;
        self.pending = (self.pending + self.turns / NOTCH).clamp(-MOST_PENDING, MOST_PENDING);
        self.turns %= NOTCH;
        if let Some((way, until)) = self.pressing {
            if now < until {
                return way;
            }
            self.pressing = None;
            self.rest = Some(now + TAP_PRESS);
        }
        if self.rest.is_some_and(|t| now < t) || self.pending == 0 {
            return 0;
        }
        let way = self.pending.signum();
        self.pending -= way;
        self.pressing = Some((way, now + press));
        way
    }
}

impl Input {
    /// No press under way, the buttons as `held`.
    fn idle(held: [bool; 4]) -> Self {
        Self {
            left: Tap::held(held[0]),
            right: Tap::held(held[1]),
            back: Tap::held(held[2]),
            forward: Tap::held(held[3]),
            left_was: held[0],
            ..Self::default()
        }
    }

    /// What the mouse presses now: the four mouse buttons as they are held (`down`), and the
    /// wheel, which on the map (`map`) zooms with the triggers (up the right one, in) and
    /// elsewhere is the D-pad.
    fn step(&mut self, down: [bool; 4], turned: i32, map: bool, now: Instant) -> Out {
        let mut out = Out::default();
        for (tap, down, button) in [
            (&mut self.left, down[0], A),
            (&mut self.right, down[1], B),
            (&mut self.back, down[2], LEFT_SHOULDER),
            (&mut self.forward, down[3], RIGHT_SHOULDER),
        ] {
            let (next, pressing) = tap.next(down, now);
            *tap = next;
            if pressing {
                out.buttons |= button;
            }
        }
        let way = self
            .wheel
            .step(turned, now, if map { ZOOM_PRESS } else { TAP_PRESS });
        match (way, map) {
            (1, true) => out.right_trigger = 1.0,
            (-1, true) => out.left_trigger = 1.0,
            (1, false) => out.buttons |= UP,
            (-1, false) => out.buttons |= DOWN,
            _ => {}
        }
        out
    }
}

/// What the mouse presses in a menu, polled on the input thread; nothing unless the menu
/// mouse is installed. `menu`: a menu is up and the mouse is let go. `hwnd`: the window, whose
/// client area the cursor must be over. `held`: whether a virtual key is down.
pub(crate) fn poll(menu: bool, hwnd: HWND, held: impl Fn(u8) -> bool) -> Out {
    static INPUT: Mutex<Option<Input>> = Mutex::new(None);
    if !on() || MENU_AT.get().is_none() {
        return Out::default();
    }
    let turned = WHEEL.swap(0, Relaxed);
    let mut state = INPUT.lock().unwrap_or_else(|e| e.into_inner());
    MENU_NOW.store(menu, Relaxed);
    // SAFETY: a plain query.
    TIDS[5].store(
        unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() },
        Relaxed,
    );
    report(menu);
    // The buttons as they are held now, whether or not a menu is up.
    let buttons = [0x01, 0x02, 0x05, 0x06].map(&held);
    static WAS_MENU: AtomicBool = AtomicBool::new(false);
    if WAS_MENU.swap(menu, Relaxed) && !menu {
        bump(S::MenuExits);
    }
    if !menu {
        // What is held when a menu comes up is not a click: the state keeps the buttons
        // as held, so a menu that flickers does not press again for a button held through.
        *state = Some(Input::idle(buttons));
        HOVER.store(NONE, Relaxed);
        return Out::default();
    }
    bump(S::Polls);
    let input = state.get_or_insert_with(|| Input::idle(buttons));
    let Some((at, size)) = client_cursor(hwnd) else {
        input.cursor = None;
        return Out::default();
    };
    let inside = (0..size[0] as i32).contains(&at.x) && (0..size[1] as i32).contains(&at.y);
    // The cursor is handed to the hover only when it moved or the button went down, so a
    // keyboard or a pad moving the focus is not undone while the mouse lies still.
    let left = held(0x01);
    // (The first poll in a menu is not a move: the focus the menu opened with stays.)
    let moved = input.cursor.is_some_and(|p| (p.x, p.y) != (at.x, at.y));
    let clicked = left && !input.left_was;
    if clicked {
        bump(S::LeftEdges);
    }
    input.cursor = Some(at);
    input.left_was = left;
    // On the map the focus stays where it is: a hover there moves nothing the map shows.
    if inside && (moved || clicked) && !map_open() {
        let x = (at.x as f32 / size[0]).clamp(0.0, 1.0);
        let y = (at.y as f32 / size[1]).clamp(0.0, 1.0);
        LAST_F[0].store(x.to_bits(), Relaxed);
        LAST_F[1].store(y.to_bits(), Relaxed);
        HOVER_AT.store(now_ms(), Relaxed);
        HOVER.store(pack(x, y), Relaxed);
        bump(S::CellsSet);
    }
    // A click outside the client area (the title bar, the frame) presses nothing.
    let down = [left, held(0x02), held(0x05), held(0x06)].map(|d| d && inside);
    let out = input.step(down, turned, map_open(), Instant::now());
    static A_WAS: AtomicBool = AtomicBool::new(false);
    let a = out.buttons & A != 0;
    if a && !A_WAS.swap(true, Relaxed) {
        bump(S::APresses);
    } else if !a {
        A_WAS.store(false, Relaxed);
    }
    out
}

/// Once a second, while a menu is up or something was counted: what each stage of the hover
/// did in that second (`stats!`), the last cursor and point, and the threads.
fn report(menu: bool) {
    struct Report {
        at: Instant,
        seen: Vec<u32>,
        menu: bool,
    }
    static REPORT: Mutex<Option<Report>> = Mutex::new(None);
    let mut report = REPORT.lock().unwrap_or_else(|e| e.into_inner());
    let r = report.get_or_insert_with(|| Report {
        at: Instant::now(),
        seen: vec![0; NAMES.len()],
        menu: false,
    });
    if r.at.elapsed() < Duration::from_secs(1) {
        return;
    }
    let now: Vec<u32> = STATS.iter().map(|s| s.load(Relaxed)).collect();
    let counts: Vec<String> = NAMES
        .iter()
        .zip(now.iter().zip(&r.seen))
        .filter(|(_, (n, was))| n != was)
        .map(|(name, (n, was))| format!("{name}={}", n.wrapping_sub(*was)))
        .collect();
    if !counts.is_empty() || menu != r.menu {
        let f = |i: usize| f32::from_bits(LAST_F[i].load(Relaxed));
        let tid = |i: usize| TIDS[i].load(Relaxed);
        tracing::info!(
            "menu mouse report: menu={menu} map_open={} {} | cursor ({:.3}, {:.3}) point ({:.1}, {:.1}) top [{:.1} {:.1} {:.1} {:.1}] last pick {:#x}/{} | threads activate={} deactivate={} process={} event={} map={} input={} tick_controller={} tick_manager={}",
            map_open(),
            counts.join(" "),
            f(0),
            f(1),
            f(2),
            f(3),
            f(4),
            f(5),
            f(6),
            f(7),
            LAST_PICK.load(Relaxed),
            LAST_PICK_ID.load(Relaxed),
            tid(0),
            tid(1),
            tid(2),
            tid(3),
            tid(4),
            tid(5),
            TICKS[0].load(Relaxed),
            TICKS[1].load(Relaxed),
        );
    }
    r.at = Instant::now();
    r.seen = now;
    r.menu = menu;
}

/// The cursor in `hwnd`'s client coordinates, and the client size (at least one pixel).
fn client_cursor(hwnd: HWND) -> Option<(POINT, [f32; 2])> {
    let mut at = POINT::default();
    let mut rect = RECT::default();
    // SAFETY: plain queries with locals.
    unsafe {
        if GetCursorPos(&mut at) == 0
            || ScreenToClient(hwnd, &mut at) == 0
            || GetClientRect(hwnd, &mut rect) == 0
        {
            return None;
        }
    }
    (rect.right > 0 && rect.bottom > 0).then_some((at, [rect.right as f32, rect.bottom as f32]))
}

/// Where the cursor `point` lies in `rect` (`[x, y, w, h]`): its area, or `None` outside
/// or for a rectangle that is not one.
fn rect_contains(rect: [f32; 4], point: [f32; 2]) -> Option<f32> {
    let [x, y, w, h] = rect;
    let [px, py] = point;
    if ![x, y, w, h, px, py].iter().all(|v| v.is_finite()) || w <= 0.0 || h <= 0.0 {
        return None;
    }
    const EPS: f32 = 0.001;
    (px >= x - EPS && px <= x + w + EPS && py >= y - EPS && py <= y + h + EPS).then_some(w * h)
}

/// What the walk found to put the focus on.
#[derive(Clone, Copy)]
enum Pick {
    Widget(u64),
    /// A list (its node and widget) and the id of its item.
    Item {
        list: u64,
        widget: u64,
        id: i32,
    },
}

struct Hit {
    area: f32,
    root: u64,
    kind: &'static Kind,
    pick: Pick,
}

/// One walk over a screen's focus nodes, for the smallest one under `point`.
struct Walk<'a> {
    calls: &'a Calls,
    point: [f32; 2],
    best: Option<Hit>,
    /// Reads left: a tree that does not end costs a few reads and not the frame.
    budget: u32,
}

impl Walk<'_> {
    fn read<T: Copy + Default>(&mut self, at: u64) -> Option<T> {
        self.budget = self.budget.checked_sub(1)?;
        read(at)
    }

    fn read_ptr(&mut self, at: u64) -> Option<u64> {
        self.read::<u64>(at).filter(|&p| ptr_ok(p))
    }

    fn consider(&mut self, area: f32, root: u64, kind: &'static Kind, pick: Pick) {
        bump(S::Contains);
        if area > 0.0 && self.best.as_ref().is_none_or(|b| area < b.area) {
            self.best = Some(Hit {
                area,
                root,
                kind,
                pick,
            });
        }
    }

    /// A node's input is on: a record whose byte at +0x20 is set.
    fn active(&mut self, node: u64) -> bool {
        ptr_ok(node)
            && self
                .read_ptr(node + N_ACTIVE)
                .and_then(|record| self.read::<u8>(record + ACTIVE_BYTE))
                .is_some_and(|b| b != 0)
    }

    fn node_widget(&mut self, node: u64) -> Option<u64> {
        let holder = self.read_ptr(node + N_HOLDER)?;
        self.read_ptr(holder + HOLDER_WIDGET)
    }

    fn visible(&mut self, w: u64) -> bool {
        ptr_ok(w)
            && self.read_ptr(w).is_some()
            && self
                .read::<u32>(w + W_FLAGS)
                .is_some_and(|f| f & W_HIDDEN == 0)
            && W_SHOWN.iter().all(|&at| self.read::<u8>(w + at) == Some(1))
    }

    /// The widget's rectangle, from the title; `None` for one with no size.
    fn bounds(&mut self, w: u64) -> Option<[f32; 4]> {
        if !ptr_ok(w) {
            return None;
        }
        let mut rect = Rect::default();
        // SAFETY: `w` passed the checks above and the function's first bytes matched.
        unsafe { (self.calls.get_bounds)(w, &mut rect.0) };
        (rect.0.iter().all(|v| v.is_finite()) && rect.0[2] > 1e-4 && rect.0[3] > 1e-4)
            .then_some(rect.0)
    }

    /// Whether the widget has the layout the title's focusable tests walk: a map pointer
    /// whose array holds nothing or entries that have a vtable (the tests call its slot 3).
    /// A widget of another class reads as garbage here and is left alone: calling the tests
    /// on one faulted in the title once.
    fn has_focus_map(&mut self, w: u64) -> bool {
        let Some(map) = self.read_ptr(w + W_FOCUS_MAP) else {
            return false;
        };
        let (Some(begin), Some(count)) = (self.read::<u64>(map), self.read::<u16>(map + 8)) else {
            return false;
        };
        if count == 0 {
            return true;
        }
        if count > 256 || !ptr_ok(begin) {
            return false;
        }
        let Some(entries) = read_bytes(begin, usize::from(count) * 8) else {
            return false;
        };
        self.budget = self.budget.saturating_sub(u32::from(count));
        entries.chunks_exact(8).all(|e| {
            let entry = u64::from_le_bytes(e.try_into().unwrap_or_default());
            entry == 0
                || (ptr_ok(entry)
                    && read_ptr(entry).is_some_and(|vtable| read_ptr(vtable + 0x18).is_some()))
        })
    }

    /// The title's test for the widget of a focus node that holds a list or other nodes.
    fn focusable(&mut self, kind: &Kind, widget: u64) -> bool {
        if !self.has_focus_map(widget) {
            return false;
        }
        let f = self.calls.focusable[usize::from(kind.mode == 2)];
        // SAFETY: a widget the walk found and checked; the function's first bytes matched.
        unsafe { f(widget) != 0 }
    }

    /// The title's test for the widget of a focus node with nothing below it.
    fn leaf_focusable(&mut self, widget: u64) -> bool {
        if !self.has_focus_map(widget) {
            return false;
        }
        // SAFETY: as above.
        unsafe { (self.calls.leaf_focusable)(widget) != 0 }
    }

    /// The smallest item of a list widget under the point: `(id, area)`.
    fn list_item(&mut self, w: u64, depth: u32) -> Option<(i32, f32)> {
        if depth > 5 {
            return None;
        }
        if !self.visible(w) {
            bump(S::ListHidden);
            return None;
        }
        bump(S::ListWidgets);
        let Some(count) = self
            .read::<i32>(w + W_CHILD_COUNT)
            .filter(|n| (1..=512).contains(n))
        else {
            bump(S::ListBadCount);
            return None;
        };
        let children = self.read_ptr(w + W_CHILDREN)?;
        // SAFETY: a visible widget; the functions' first bytes matched.
        let is_list = unsafe { (self.calls.dyn_list)(w) } != 0;
        let mut best: Option<(i32, f32)> = None;
        let mut sample: Vec<[f32; 4]> = Vec::new();
        for i in 0..count {
            let Some(child) = self.read_ptr(children + 8 * i as u64) else {
                continue;
            };
            if !self.visible(child) {
                continue;
            }
            if let Some((id, area)) = self.list_item(child, depth + 1)
                && best.is_none_or(|(_, a)| area < a)
            {
                best = Some((id, area));
            }
            if !is_list {
                continue;
            }
            bump(S::ListChildren);
            let Some(rect) = self.bounds(child) else {
                bump(S::ListNoBounds);
                continue;
            };
            if sample.len() < 4 {
                sample.push(rect);
            }
            if let Some(area) = rect_contains(rect, self.point) {
                bump(S::ListContains);
                if best.is_some_and(|(_, a)| area >= a) {
                    continue;
                }
                // SAFETY: as above.
                let id = unsafe { (self.calls.list_item_id)(w, i) };
                if id != -1 {
                    best = Some((id, area));
                }
            }
        }
        if best.is_none() && is_list {
            trace_list_miss(w, self.point, count, &sample);
        }
        best
    }

    fn walk(&mut self, root: u64, kind: &'static Kind, node: u64, depth: u32) {
        if depth > 6 || !self.active(node) {
            return;
        }
        let count = self
            .read::<u16>(node + kind.child_count)
            .map_or(0, usize::from);
        let children = self.read_ptr(node + kind.children);
        if let (1..=256, Some(children)) = (count, children) {
            for i in 0..count {
                let Some(child) = self.read_ptr(children + 8 * i as u64) else {
                    continue;
                };
                bump(S::Children);
                if !self.active(child) {
                    bump(S::ChildInactive);
                    continue;
                }
                let Some(widget) = self.node_widget(child) else {
                    bump(S::ChildNoWidget);
                    continue;
                };
                if !self.visible(widget) {
                    bump(S::ChildHidden);
                    continue;
                }
                let below = self.read::<u16>(child + kind.child_count).unwrap_or(0);
                if below > 0 {
                    self.walk(root, kind, child, depth + 1);
                }
                let is_list = self
                    .read::<u32>(child + kind.list_marker)
                    .is_some_and(|m| m != 0);
                // The title asks the list test of a node that holds a list or nodes and the
                // plain one of a node with nothing below it, of the node's widget.
                if below > 0 && !is_list {
                    // Only its children can be picked, and the recursion did that.
                    continue;
                }
                let focusable = if is_list {
                    self.focusable(kind, widget)
                } else {
                    self.leaf_focusable(widget)
                };
                if !focusable {
                    bump(S::NotFocusable);
                    continue;
                }
                if is_list {
                    bump(S::Lists);
                    if let Some((id, area)) = self.list_item(widget, 0) {
                        self.consider(
                            area,
                            root,
                            kind,
                            Pick::Item {
                                list: child,
                                widget,
                                id,
                            },
                        );
                    }
                } else if below == 0 {
                    bump(S::Leaves);
                    if let Some(area) = self
                        .bounds(widget)
                        .and_then(|r| rect_contains(r, self.point))
                    {
                        self.consider(area, root, kind, Pick::Widget(widget));
                    }
                }
            }
        } else if self
            .read::<u32>(node + kind.list_marker)
            .is_some_and(|m| m != 0)
            && let Some(widget) = self.node_widget(node)
            && self.focusable(kind, widget)
            && let Some((id, area)) = self.list_item(widget, 0)
        {
            self.consider(
                area,
                root,
                kind,
                Pick::Item {
                    list: node,
                    widget,
                    id,
                },
            );
        }
    }

    /// Puts the focus where the walk found; whether it found anything.
    fn apply(&mut self) -> bool {
        let Some(Hit {
            root, kind, pick, ..
        }) = self.best.take()
        else {
            return false;
        };
        bump(S::Picks);
        let which = usize::from(kind.mode == 2);
        let calls = self.calls;
        let set_target = |widget: u64| {
            let target = Target::widget(widget);
            bump(S::SetTarget);
            LAST_PICK.store(widget, Relaxed);
            // SAFETY: a widget the walk found; the function's first bytes matched.
            unsafe { (calls.set_target[which])(root, &target, kind.mode) }
        };
        match pick {
            Pick::Widget(widget) => {
                LAST_PICK_ID.store(-1, Relaxed);
                set_target(widget);
            }
            Pick::Item { list, widget, id } => {
                LAST_PICK_ID.store(id, Relaxed);
                if list != root {
                    set_target(widget);
                }
                if read::<i32>(list + kind.list_current).is_some_and(|now| now != id)
                    && read::<u32>(list + kind.list_write[0]).is_some()
                    && read::<u32>(list + kind.list_write[1]).is_some()
                {
                    bump(S::ProcessFocus);
                    LAST_PICK.store(list, Relaxed);
                    // SAFETY: both words were just read, so they are mapped, and they are
                    // the fields the title reads the item to focus from.
                    unsafe {
                        ((list + kind.list_write[0]) as *mut u32).write_unaligned(id as u32);
                        ((list + kind.list_write[1]) as *mut u32).write_unaligned(u32::MAX);
                        (calls.process_focus[which])(list, kind.mode, 1);
                    }
                }
            }
        }
        true
    }
}

/// Logs (at most once in two seconds, forty times) a list under the cursor's walk where no item
/// held the point: the point, the list's size and the rectangles of its first items, to see
/// whether they lie in the same space.
fn trace_list_miss(list: u64, point: [f32; 2], count: i32, rects: &[[f32; 4]]) {
    static LAST: Mutex<(Option<Instant>, u32)> = Mutex::new((None, 0));
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.1 >= 40 || last.0.is_some_and(|t| t.elapsed() < Duration::from_secs(2)) {
        return;
    }
    *last = (Some(Instant::now()), last.1 + 1);
    let rects: Vec<String> = rects
        .iter()
        .map(|r| format!("[{:.1} {:.1} {:.1} {:.1}]", r[0], r[1], r[2], r[3]))
        .collect();
    tracing::info!(
        "menu mouse: no item of the list {list:#x} ({count} items) holds the point ({:.1}, {:.1}); first items {}",
        point[0],
        point[1],
        rects.join(" ")
    );
}

/// Where a hover starts walking.
#[derive(Clone, Copy)]
enum Roots {
    /// The screens of the loop over them: `(count, array of wrappers)`.
    Screens { count: u32, screens: u64 },
    /// One focus node, a hook's own argument, and its kind (0 a controller, 1 a manager).
    Node(u64, u8),
}

/// Puts the focus under the cursor, if a cursor is waiting (the mouse moved or clicked in a
/// menu lately): called in front of each of the title's functions the hooks sit on. The cell
/// is cleared when a focus was put, so a keyboard moving it is not undone while the mouse
/// lies still; a call that finds nothing under the cursor leaves it for the next.
fn hover(roots: Roots) {
    let cell = HOVER.load(Relaxed);
    let Some(point) = unpack(cell) else {
        return;
    };
    bump(S::Took);
    if now_ms().saturating_sub(HOVER_AT.load(Relaxed)) > CELL_LIFE_MS {
        if HOVER.compare_exchange(cell, NONE, Relaxed, Relaxed).is_ok() {
            bump(S::Expired);
        }
        return;
    }
    let Some(calls) = CALLS.get() else {
        return;
    };
    // The same root is not walked twice in four milliseconds.
    static LAST_ROOT: Mutex<(u64, u64)> = Mutex::new((0, 0));
    let id = match roots {
        Roots::Screens { screens, .. } => screens,
        Roots::Node(node, _) => node,
    };
    {
        let mut last = LAST_ROOT.lock().unwrap_or_else(|e| e.into_inner());
        let now = now_ms();
        if last.0 == id && now.saturating_sub(last.1) < 4 {
            bump(S::Skipped);
            return;
        }
        *last = (id, now);
    }
    if IN_HOVER.with(|c| c.replace(true)) {
        bump(S::Reentered);
        return;
    }
    // One walk at a time: the title's threads call the hooks side by side, and the focus
    // calls of two at once would trample each other.
    static WALKING: Mutex<()> = Mutex::new(());
    let Ok(_walking) = WALKING.try_lock() else {
        bump(S::Busy);
        IN_HOVER.with(|c| c.set(false));
        return;
    };
    bump(S::Walks);
    // A panic must not unwind into the title.
    let done = std::panic::catch_unwind(|| walk_roots(calls, point, roots)).unwrap_or_else(|_| {
        bump(S::Panics);
        false
    });
    IN_HOVER.with(|c| c.set(false));
    if done {
        let _ = HOVER.compare_exchange(cell, NONE, Relaxed, Relaxed);
    }
}

/// Walks the roots for what lies under the cursor `point` (a fraction of the window) and
/// puts the focus there; whether it did.
fn walk_roots(calls: &Calls, point: [f32; 2], roots: Roots) -> bool {
    let mut walk = Walk {
        calls,
        point,
        best: None,
        budget: READS,
    };
    match roots {
        Roots::Screens { count, screens } => {
            if !(1..=64).contains(&count) || !ptr_ok(screens) {
                bump(S::BadArgs);
                return false;
            }
            for i in 0..u64::from(count) {
                bump(S::Screens);
                let Some(wrapper) = walk.read_ptr(screens + 8 * i) else {
                    bump(S::WrapperBad);
                    continue;
                };
                let (Some(node), Some(kind)) = (
                    walk.read_ptr(wrapper),
                    walk.read::<u8>(wrapper + WRAPPER_KIND),
                ) else {
                    bump(S::WrapperBad);
                    continue;
                };
                walk.screen(node, kind, point);
            }
        }
        Roots::Node(node, kind) => walk.screen(node, kind, point),
    }
    if walk.budget == 0 {
        bump(S::BudgetOut);
    }
    walk.apply()
}

/// Reads one walk may make: a tree that does not end costs this many and not the frame.
const READS: u32 = 20_000;

impl Walk<'_> {
    /// Walks one screen's focus tree from its node (`kind`: 0 a controller, 1 a manager).
    fn screen(&mut self, node: u64, kind: u8, point: [f32; 2]) {
        if !self.active(node) {
            bump(S::NodeInactive);
            return;
        }
        let Some(root_widget) = self.node_widget(node) else {
            bump(S::RootNone);
            return;
        };
        if !self.visible(root_widget) {
            bump(S::RootHidden);
            return;
        }
        // The cursor is a fraction of the screen: it lies in the top widget's rectangle.
        let top = top_widget(self, root_widget);
        let [px, py] = point;
        let [px, py] = match (self.bounds(top), portrait_area()) {
            // A tall top widget (the phone) is drawn in part of the window, not all of it:
            // the cursor is mapped from that part when the user told where it is.
            (Some([_, _, w, h]), Some([ax, ay, aw, ah])) if h > w * 1.2 => {
                [(px - ax) / aw, (py - ay) / ah]
            }
            _ => [px, py],
        };
        self.point = match self.bounds(top) {
            Some([x, y, w, h]) => {
                for (i, v) in [x, y, w, h].into_iter().enumerate() {
                    LAST_F[4 + i].store(v.to_bits(), Relaxed);
                }
                [x + px * w, y + py * h]
            }
            None => {
                bump(S::TopNoBounds);
                point
            }
        };
        LAST_F[2].store(self.point[0].to_bits(), Relaxed);
        LAST_F[3].store(self.point[1].to_bits(), Relaxed);
        match kind {
            0 => self.walk(node, &CONTROLLER, node, 0),
            1 => self.walk(node, &MANAGER, node, 0),
            _ => {}
        }
        self.point = point;
    }
}

/// `MIRANDA_UI_MOUSE_PORTRAIT_AREA=x,y,w,h`: where, as fractions of the window, a screen whose
/// top widget is taller than wide (the phone) is drawn. Unset: the whole window is assumed,
/// which the log of one run showed wrong for the phone (no item held the cursor).
fn portrait_area() -> Option<[f32; 4]> {
    static AREA: OnceLock<Option<[f32; 4]>> = OnceLock::new();
    *AREA.get_or_init(|| {
        let v = std::env::var("MIRANDA_UI_MOUSE_PORTRAIT_AREA").ok()?;
        let n: Vec<f32> = v
            .split(',')
            .filter_map(|p| p.trim().parse().ok())
            .collect();
        match n[..] {
            [x, y, w, h] if w > 0.01 && h > 0.01 => Some([x, y, w, h]),
            _ => None,
        }
    })
}

/// The widget at the top of the parent links.
fn top_widget(walk: &mut Walk, mut w: u64) -> u64 {
    for _ in 0..16 {
        match walk.read_ptr(w + W_PARENT) {
            Some(parent) if parent != w => w = parent,
            _ => break,
        }
    }
    w
}

/// In front of the loop over the screens that are made active (rare: when a screen opens,
/// as far as the code says; counted to see).
extern "system" fn before_activate(count: u64, screens: u64) {
    note_hook(0, S::ActEntered);
    hover(Roots::Screens {
        count: count as u32,
        screens,
    });
}

/// In front of the loop over the screens that are made inactive: counted only.
extern "system" fn before_deactivate(_: u64, _: u64) {
    note_hook(1, S::DeactEntered);
}

/// In front of the focus controller's "apply the focus" function.
extern "system" fn before_process(controller: u64, _: u64) {
    note_hook(2, S::ProcEntered);
    hover(Roots::Node(controller, 0));
}

/// In front of the focus controller's event handler.
extern "system" fn before_event(controller: u64, _: u64) {
    note_hook(3, S::EventEntered);
    hover(Roots::Node(controller, 0));
}

/// Slot 7 of the focus controller's vtable, which the title leaves a bare `ret` and calls on
/// each of them (the map's handler has a real one there, called about 88 times a second):
/// replaced by this, so the hover runs when the title calls it, on each controller, with no
/// event needed. The arguments past `this` are not used.
extern "system" fn controller_tick(this: u64) {
    bump(S::TickController);
    TICKS[0].store(thread_id(), Relaxed);
    hover(Roots::Node(this, 0));
}

/// The same for a focus manager.
extern "system" fn manager_tick(this: u64) {
    bump(S::TickManager);
    TICKS[1].store(thread_id(), Relaxed);
    hover(Roots::Node(this, 1));
}

/// The thread each tick last ran on.
static TICKS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];

fn thread_id() -> u32 {
    // SAFETY: a plain query.
    unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
}

/// In front of the map input handler's update.
extern "system" fn before_map(handler: u64, _: u64) {
    note_hook(4, S::MapEntered);
    note_map(handler);
}

/// Defines a function to put in front of one of the title's: it saves the argument registers,
/// calls `$before` with them, restores them and goes on into the function as it was
/// (`$original`, where the detour left it), with the stack as the caller left it, so
/// arguments past the fourth still reach it.
macro_rules! entry {
    ($name:ident, $before:ident, $original:ident) => {
        #[unsafe(naked)]
        unsafe extern "system" fn $name() {
            core::arch::naked_asm!(
                "push rcx",
                "push rdx",
                "push r8",
                "push r9",
                // Sixteen-byte aligned for the call: eight (the return address), thirty-two
                // (the pushes) and this make a multiple of sixteen; the first thirty-two
                // bytes are the callee's shadow space, the rest keeps xmm0 to xmm3.
                "sub rsp, 104",
                "movups [rsp + 32], xmm0",
                "movups [rsp + 48], xmm1",
                "movups [rsp + 64], xmm2",
                "movups [rsp + 80], xmm3",
                "call {before}",
                "movups xmm0, [rsp + 32]",
                "movups xmm1, [rsp + 48]",
                "movups xmm2, [rsp + 64]",
                "movups xmm3, [rsp + 80]",
                "add rsp, 104",
                "pop r9",
                "pop r8",
                "pop rdx",
                "pop rcx",
                "jmp qword ptr [rip + {original}]",
                before = sym $before,
                original = sym $original,
            )
        }
    };
}
entry!(activate_entry, before_activate, ACT_ORIGINAL);
entry!(deactivate_entry, before_deactivate, DEACT_ORIGINAL);
entry!(process_entry, before_process, PROC_ORIGINAL);
entry!(event_entry, before_event, EVENT_ORIGINAL);
entry!(map_entry, before_map, MAP_ORIGINAL);

/// Takes the menu flags, the HUD table and the map's handler, and, unless
/// `MIRANDA_UI_MOUSE_HOVER=0`, puts the hooks for the hover in front of the title's functions.
/// Returns what was done, for the log, or why it was not.
///
/// # Safety
///
/// `base` is the mapped image the offsets belong to, the data the offsets name lie in its data
/// sections (the caller checked), and no title thread runs yet.
pub unsafe fn install(base: usize, o: &Offsets) -> Result<String, String> {
    use miranda_loader::detour::{detour, is_code};
    let _ = MENU_AT.set([
        base + o.frontend_active as usize,
        base + o.modal_manager as usize,
    ]);
    let _ = HUD_AT.set([
        base + o.hud_manager as usize,
        base + o.hud_state_function as usize,
    ]);
    MAP_VTABLE.store(base + o.map_vtable as usize, Relaxed);
    let at = |f: Code| base + f.rva as usize;
    let mut done = vec!["menu flags and the HUD table read".to_owned()];
    let place =
        |name: &str, f: Code, entry: unsafe extern "system" fn(), original: &AtomicUsize| {
            // SAFETY: the detour compares the first bytes with the image before it writes; the
            // entry keeps every register and the stack and continues into the function as it was;
            // no title thread runs.
            match unsafe { detour(at(f), f.expect, entry as *const () as usize, original) } {
                Ok(()) => format!("{name} hooked"),
                Err(e) => format!("{name} NOT hooked: {e}"),
            }
        };
    done.push(place("map update", o.map_update, map_entry, &MAP_ORIGINAL));
    if !hover_wanted() {
        done.push("no hover (parked; MIRANDA_UI_MOUSE_HOVER=1 puts it in)".to_owned());
        return Ok(done.join("; "));
    }
    let functions = [
        ("the bounds call", o.get_bounds),
        ("the controllers' focusable test", o.controller_focusable),
        ("the managers' focusable test", o.manager_focusable),
        ("the leaf focusable test", o.leaf_focusable),
        ("the list test", o.dyn_list),
        ("the list item id", o.list_item_id),
        ("the controllers' focus call", o.controller_process_focus),
        ("the controllers' target call", o.controller_set_target),
        ("the managers' focus call", o.manager_process_focus),
        ("the managers' target call", o.manager_set_target),
    ];
    for (name, f) in functions {
        // SAFETY: the image is mapped and these are its code.
        if !unsafe { is_code(at(f), f.expect) } {
            return Err(format!(
                "{}; no hover: {name} at title+{:#x} is other code",
                done.join("; "),
                f.rva
            ));
        }
    }
    // SAFETY: each address is a function of the signature its field says, by the table;
    // their first bytes were compared above.
    let calls = unsafe {
        Calls {
            get_bounds: std::mem::transmute::<usize, BoundsFn>(at(o.get_bounds)),
            focusable: [
                std::mem::transmute::<usize, FocusableFn>(at(o.controller_focusable)),
                std::mem::transmute::<usize, FocusableFn>(at(o.manager_focusable)),
            ],
            leaf_focusable: std::mem::transmute::<usize, FocusableFn>(at(o.leaf_focusable)),
            dyn_list: std::mem::transmute::<usize, DynListFn>(at(o.dyn_list)),
            list_item_id: std::mem::transmute::<usize, ItemIdFn>(at(o.list_item_id)),
            process_focus: [
                std::mem::transmute::<usize, ProcessFocusFn>(at(o.controller_process_focus)),
                std::mem::transmute::<usize, ProcessFocusFn>(at(o.manager_process_focus)),
            ],
            set_target: [
                std::mem::transmute::<usize, SetTargetFn>(at(o.controller_set_target)),
                std::mem::transmute::<usize, SetTargetFn>(at(o.manager_set_target)),
            ],
        }
    };
    let _ = CALLS.set(calls);
    done.push(place(
        "screens activate",
        o.screens_loop,
        activate_entry,
        &ACT_ORIGINAL,
    ));
    done.push(place(
        "screens deactivate",
        o.screens_deactivate,
        deactivate_entry,
        &DEACT_ORIGINAL,
    ));
    done.push(place(
        "controller process",
        o.controller_process,
        process_entry,
        &PROC_ORIGINAL,
    ));
    done.push(place(
        "controller event",
        o.controller_event,
        event_entry,
        &EVENT_ORIGINAL,
    ));
    if std::env::var_os("MIRANDA_UI_MOUSE_TICK").is_some_and(|v| v == "0") {
        done.push("no per-frame hover (MIRANDA_UI_MOUSE_TICK=0)".to_owned());
        return Ok(done.join("; "));
    }
    let ticks = [
        (
            "controller tick",
            o.controller_vtable,
            o.controller_event.rva,
            controller_tick as extern "system" fn(u64) as usize,
        ),
        (
            "manager tick",
            o.manager_vtable,
            o.manager_event,
            manager_tick as extern "system" fn(u64) as usize,
        ),
    ];
    for (name, vtable, event, hook) in ticks {
        // SAFETY: the image is mapped; the slots are read, and written only after both
        // match what the title's table holds.
        done.push(match unsafe { patch_slot(base, vtable, o.nop_stub, event, hook) } {
            Ok(()) => format!("{name} hooked"),
            Err(e) => format!("{name} NOT hooked: {e}"),
        });
    }
    Ok(done.join("; "))
}

/// Puts `hook` in slot 7 of the vtable at `vtable` (an offset from `base`), where the title
/// has the bare `ret` at `stub`; refused unless slot 7 holds that and slot 8 holds the
/// event handler at `event`, so another table is not touched. The table is in read-only data:
/// its page is made writable for the write.
///
/// # Safety
/// `base` is the mapped title image and no title thread calls the slot while it is written
/// (one pointer write; the threads see the old or the new one).
unsafe fn patch_slot(
    base: usize,
    vtable: u32,
    stub: u32,
    event: u32,
    hook: usize,
) -> Result<(), String> {
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    let table = base + vtable as usize;
    let slot = |n: usize| read::<u64>((table + 8 * n) as u64);
    if slot(7) != Some((base + stub as usize) as u64) {
        return Err(format!("slot 7 of the table at title+{vtable:#x} is not the bare ret"));
    }
    if slot(8) != Some((base + event as usize) as u64) {
        return Err(format!("slot 8 of the table at title+{vtable:#x} is not the event handler"));
    }
    let at = table + 56;
    let mut old = 0;
    // SAFETY: the slot lies in the mapped image (it was just read).
    if unsafe { VirtualProtect(at as *const _, 8, PAGE_READWRITE, &mut old) } == 0 {
        return Err("the table cannot be made writable".to_owned());
    }
    // SAFETY: the slot is writable now and 8-aligned (a table of pointers).
    unsafe { (at as *mut usize).write(hook) };
    let mut ignored = 0;
    // SAFETY: restores what the call above changed.
    unsafe { VirtualProtect(at as *const _, 8, old, &mut ignored) };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn ms(start: Instant, n: u64) -> Instant {
        start + Duration::from_millis(n)
    }

    #[test]
    fn the_cursor_packs_and_unpacks() {
        assert_eq!(unpack(pack(0.25, 0.75)), Some([0.25, 0.75]));
        assert_eq!(unpack(pack(0.0, 0.0)), Some([0.0, 0.0]));
        assert_eq!(unpack(NONE), None);
    }

    #[test]
    fn a_rectangle_holds_what_lies_in_it() {
        let r = [10.0, 20.0, 100.0, 50.0];
        assert_eq!(rect_contains(r, [10.0, 20.0]), Some(5000.0), "its corner");
        assert_eq!(
            rect_contains(r, [110.0, 70.0]),
            Some(5000.0),
            "the far corner"
        );
        assert_eq!(rect_contains(r, [9.0, 30.0]), None);
        assert_eq!(rect_contains(r, [50.0, 71.0]), None);
        assert_eq!(
            rect_contains([0.0, 0.0, 0.0, 5.0], [0.0, 0.0]),
            None,
            "no width"
        );
        assert_eq!(rect_contains([f32::NAN, 0.0, 5.0, 5.0], [0.0, 0.0]), None);
        assert_eq!(rect_contains(r, [f32::INFINITY, 30.0]), None);
    }

    #[test]
    fn a_button_held_when_the_menu_comes_up_is_not_a_click_and_one_click_is_one_press() {
        let start = Instant::now();
        let mut input = Input::idle([true, false, false, false]);
        let mut presses = 0;
        let mut was = false;
        // Held through 500 ms of polls at 120 Hz, let go, then one click held 300 ms.
        for i in 0..240u64 {
            let t = ms(start, i * 8);
            let down = i < 60 || (120..160).contains(&i);
            let out = input.step([down, false, false, false], 0, false, t);
            let a = out.buttons & A != 0;
            if a && !was {
                presses += 1;
            }
            was = a;
        }
        assert_eq!(presses, 1);
    }

    #[test]
    fn a_click_presses_its_button_for_a_moment() {
        let t = Instant::now();
        let mut input = Input::default();
        let buttons = |input: &mut Input, down: [bool; 4], n: u64| {
            input.step(down, 0, false, ms(t, n)).buttons
        };
        assert_eq!(buttons(&mut input, [false; 4], 0), 0);
        assert_eq!(buttons(&mut input, [true, false, false, false], 8), A);
        assert_eq!(
            buttons(&mut input, [false; 4], 16),
            A,
            "let go sooner, still pressed"
        );
        assert_eq!(buttons(&mut input, [false; 4], 80), 0);
        assert_eq!(
            buttons(&mut input, [false, true, true, true], 88),
            B | LEFT_SHOULDER | RIGHT_SHOULDER
        );
    }

    const PRESS: Duration = TAP_PRESS;

    #[test]
    fn the_wheel_presses_up_and_down_one_notch_at_a_time() {
        let t = Instant::now();
        let mut w = Wheel::default();
        assert_eq!(w.step(0, ms(t, 0), PRESS), 0);
        // Two notches up in one go: pressed, rested, pressed.
        assert_eq!(w.step(240, ms(t, 8), PRESS), 1);
        assert_eq!(w.step(0, ms(t, 40), PRESS), 1);
        assert_eq!(w.step(0, ms(t, 70), PRESS), 0, "the rest");
        assert_eq!(w.step(0, ms(t, 100), PRESS), 0, "the rest goes on");
        assert_eq!(w.step(0, ms(t, 140), PRESS), 1, "the second");
        assert_eq!(w.step(0, ms(t, 240), PRESS), 0);
        assert_eq!(w.step(0, ms(t, 400), PRESS), 0, "nothing left");
        // Down; a small turn waits for the rest of its notch.
        assert_eq!(w.step(-60, ms(t, 410), PRESS), 0);
        assert_eq!(w.step(-60, ms(t, 420), PRESS), -1);
    }

    #[test]
    fn a_long_spin_is_cut_to_a_few_notches() {
        let t = Instant::now();
        let mut w = Wheel::default();
        w.step(120 * 50, ms(t, 0), PRESS);
        let mut presses = 1;
        let mut was = true;
        for n in 1..400 {
            let now = w.step(0, ms(t, n * 10), PRESS) != 0;
            presses += i32::from(now && !was);
            was = now;
        }
        assert_eq!(
            presses, MOST_PENDING,
            "the first of the four was pressed at once"
        );
    }

    #[test]
    fn the_wheel_is_the_dpad_in_a_menu_and_the_triggers_on_the_map() {
        let t = Instant::now();
        let up = |map: bool| Input::default().step([false; 4], 120, map, ms(t, 0));
        assert_eq!(up(false).buttons, UP);
        assert_eq!(up(false).right_trigger, 0.0);
        let on_map = up(true);
        assert_eq!(
            (on_map.buttons, on_map.right_trigger, on_map.left_trigger),
            (0, 1.0, 0.0)
        );
        let down = Input::default().step([false; 4], -120, true, ms(t, 0));
        assert_eq!(
            (down.buttons, down.right_trigger, down.left_trigger),
            (0, 0.0, 1.0)
        );
        // A map press lasts longer than a D-pad one.
        let mut input = Input::default();
        input.step([false; 4], 120, true, ms(t, 0));
        assert_eq!(
            input.step([false; 4], 0, true, ms(t, 100)).right_trigger,
            1.0
        );
        assert_eq!(
            input.step([false; 4], 0, true, ms(t, 130)).right_trigger,
            0.0
        );
    }

    unsafe extern "system" fn no_bounds(_: u64, _: *mut [f32; 4]) {}
    unsafe extern "system" fn no_test(_: u64) -> u8 {
        0
    }
    unsafe extern "system" fn no_list(_: u64) -> u64 {
        0
    }
    unsafe extern "system" fn no_id(_: u64, _: i32) -> i32 {
        -1
    }
    unsafe extern "system" fn no_focus(_: u64, _: u32, _: u8) {}
    unsafe extern "system" fn no_target(_: u64, _: *const Target, _: u32) {}

    fn calls() -> Calls {
        Calls {
            get_bounds: no_bounds,
            focusable: [no_test; 2],
            leaf_focusable: no_test,
            dyn_list: no_list,
            list_item_id: no_id,
            process_focus: [no_focus; 2],
            set_target: [no_target; 2],
        }
    }

    #[test]
    fn a_widget_is_tested_only_if_its_focus_map_looks_like_one() {
        let calls = calls();
        let mut walk = Walk {
            calls: &calls,
            point: [0.0, 0.0],
            best: None,
            budget: 1000,
        };
        // A widget has a map pointer at +0x78; a map is {begin, count: u16 at +8}; an entry
        // is an object whose vtable's slot 3 (+0x18) is a pointer.
        let mut vtable = [0u64; 8];
        vtable[3] = vtable.as_ptr() as u64;
        let entry_object = [vtable.as_ptr() as u64, 0];
        let begin = [entry_object.as_ptr() as u64, 0];
        let good = [begin.as_ptr() as u64, 1];
        let empty = [0u64, 0];
        // The crash's map: what the title read as the array's start was not a pointer.
        let garbage = [0xcc0a_e2b2_8646_b488u64, 3];
        let mut check = |map: u64| {
            let mut w = vec![0u64; 32];
            w[(W_FOCUS_MAP / 8) as usize] = map;
            walk.has_focus_map(w.as_ptr() as u64)
        };
        assert!(check(good.as_ptr() as u64));
        assert!(check(empty.as_ptr() as u64));
        assert!(!check(garbage.as_ptr() as u64));
        assert!(!check(0));
    }

    #[test]
    fn the_title_s_hashes_are_those_of_the_names() {
        // Read by the other fork next to their names.
        assert_eq!(joaat("pause_menu"), 0x01c4_6ad2);
        assert_eq!(joaat("shop_menu"), 0x4ce0_2008);
        assert_eq!(joaat("hud_quick_select"), 0x2c79_0e9c);
        assert_eq!(hud_name(0x01c4_6ad2), "pause_menu");
        assert_eq!(hud_name(1), "0x00000001");
    }
}
