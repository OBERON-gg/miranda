//! The F1 settings menu. F1 shows and hides it while our window has the
//! focus. It is drawn by the overlay ([`Menu::build`], `ui`) as the mockup
//! lays it out: a rail of sections on the left, the section's settings on
//! the right, a line on what the setting picked does, and the save buttons.
//!
//! Keyboard: Up/Down pick a row, Left/Right change it, Enter runs it,
//! Tab / Shift+Tab or Page Up / Page Down change the section, Esc closes (or
//! goes back from a list). Mouse: a click picks and changes what it is on.
//! Pad (the first one): the d-pad or the left stick, A, B, LB and RB as those
//! keys. While it is shown the title sees no keyboard, mouse buttons or pad
//! (`crate::SETTINGS_MENU_OPEN`, read by the input module), and the mouse is
//! let go.
//!
//! The settings are read once at start, so a change is saved at once to the
//! file `MIRANDA_MENU_FILE` names (`scripts\play-nvidia.ps1` sets it to
//! `miranda-settings.txt` in the repository's folder and applies it at every
//! start) and takes effect at the next start, unless it is one the build
//! reads at each use (INSTANT). "Apply & restart" starts the launcher again
//! (`MIRANDA_MENU_PLAY`, with `MIRANDA_MENU_ARGS`) and ends this run.
//! "Preload shaders" saves, ends this run and has the launcher make every
//! shader before the title starts again (`MIRANDA_PRELOAD=1`); it asks to be
//! pressed twice. The `MIRANDA_MENU_...` settings are the launcher's own
//! choices (DLSS mode, frame generation, frame rate, console, picture size),
//! which it turns into the layer's switches; the others are the switches
//! themselves.
//!
//! Costs nothing while closed but the key thread's look at the keys every
//! 10 ms. Open, it is built again only when something changed (a key, the
//! mouse over another part, a note) and twice a second for its numbers.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_BACK, VK_DELETE, VK_DOWN, VK_ESCAPE, VK_F1, VK_LBUTTON, VK_LEFT, VK_NEXT, VK_PRIOR,
    VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use super::ui::{Face, Picture, Rgba, Ui, colour, hex};

/// Shift+Tab (and LB), as a key of its own.
const BACK_TAB: u16 = 0x1FF;

/// The actions: the footer's buttons, the rail's preload, the Saves section's rows.
const SAVE_RESTART: usize = 0;
const SAVE: usize = 1;
const PRELOAD: usize = 2;
const RESET: usize = 3;
const EXPORT: usize = 4;
const IMPORT: usize = 5;
const ACTIONS: [&str; 7] =
    ["Apply & restart", "Save profile", "Preload shaders", "Restore defaults", "Export save", "Import save", "Close"];
/// What each action does, for the line at the bottom.
const ACTION_ABOUT: [&str; 7] = [
    "Saves, then starts the game again with these settings.",
    "Writes the settings file now (every change is saved at once anyway).",
    "Makes every shader ahead, then starts the game again. Takes a while, maybe a long time, depending on hardware. A later update of this build may need a new preload.",
    "Removes the settings file: the launcher's own settings at the next start.",
    "Makes a zip of your save in Saves, in the folder of game_scarlett_master.exe. Send that zip to share it. Your save stays as it is; game settings are left out.",
    "Put a save zip into Saves, in the folder of game_scarlett_master.exe, then pick it from the list. Your game settings are kept.",
    "Closes the menu.",
];
/// The footer's buttons, after a section's rows when stepping with the keys: then the rail's preload.
const FOOTER: [usize; 4] = [RESET, SAVE, SAVE_RESTART, PRELOAD];
/// The note after the first press of PRELOAD: the second one does it.
const CONFIRM_PRELOAD: &str = "Press again: save, close the game and preload shaders.";
/// The note after the first press on a save in the list: the second one imports it.
const CONFIRM_IMPORT: &str = "Press again: import it and restart the game.";
const ABOUT_PICK: &str = "The save zips in Saves, in the game folder, newest first. Press one twice: the game restarts with it. Your old save is zipped into Saves first, so it is kept.";
const PICK_NONE: &str = "None yet: put a save zip into Saves, in the game folder.";
/// The longest save name shown in the list.
const IMPORT_NAME: usize = 56;
/// When nothing else is said.
const DEFAULT_NOTE: &str = "Changes are saved at once. INSTANT ones apply now, the rest at the next start.";

/// A save's file name as the menu shows it.
fn shown_name(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii() && !c.is_ascii_control() { c } else { '-' }).take(IMPORT_NAME).collect()
}

/// The setting that turns MFG Unlocker on, and what is said of it while it is picked.
const MFG: &str = "MIRANDA_MFG_UNLOCKER";
const ABOUT_MFG: &str = "A mod, not ours: DLSS frame gen on RTX 20 and 30 cards. On: downloaded from its GitHub at the next start, then run. NVIDIA does not support it; if the game fails, turn it off.";
/// The DLSS setting, and what is said while it is picked on in a start without NVIDIA's files.
const DLSS: &str = "MIRANDA_MENU_DLSS";
const ABOUT_NO_DLSS: &str = "The NVIDIA DLSS files are not on this PC yet: they are downloaded from NVIDIA on GitHub at the next start (about 70 MB, once). Apply & restart does it now.";
/// Frame generation that this run did not start with: it is made ready only at a start with it
/// on (a start with it ready but off held some PCs at 14 fps, #515, #574), so turning it on takes
/// a restart; a run started with it on changes it, or turns it off, live.
const ABOUT_FRAMEGEN_RESTART: &str = "Restart required to enable frame generation: this run started without it. Apply & restart turns it on; after that it changes, or turns off, live.";
const FRAMEGEN: &str = "MIRANDA_MENU_FRAMEGEN";
/// The console, and the picture row of each: only the one of the console picked is shown.
const CONSOLE: &str = "MIRANDA_MENU_CONSOLE";
const X_RES: &str = "MIRANDA_MENU_RES";
const S_RES: &str = "MIRANDA_MENU_S_RES";
/// The Series S scene sizes and the DLSS mode of each (the picture is 1920x1080). Only DLSS
/// changes it: the title's own FidelityFX path from 540 stopped it at the start (0xc0000094,
/// a division by zero in the title, 2026-11-28), so with DLSS off the scene stays at 720.
const S_MODES: [(&str, &str); 5] =
    [("1080", "dlaa"), ("720", "quality"), ("626", "balanced"), ("540", "performance"), ("360", "ultraperformance")];
const ABOUT_S_RES: &str = "The size the game renders at; the picture is 1920\u{d7}1080. Other than 720 needs DLSS and sets its mode: 1080 DLAA, 720 Quality, 626 Balanced, 540 Performance, 360 Ultra performance.";
/// The row that opens the list of key bindings ([`binds`]): a setting of one value, never saved.
const BINDS: &str = "MIRANDA_MENU_KEY_BINDINGS";
const BINDS_OFF: &str = "Turn on mouse and keyboard and restart first.";
const ABOUT_BINDS: &str = "The key or mouse button pressed replaces the row's keys. Esc cancels. Left/Right change the sensitivity. Saved to bindings.ini and used at once.";

/// A setting: the variable, its name and what it is in the menu (`""`: the variable is shown),
/// the values it takes (`""`: not set, the build's own default), and whether a change applies at once.
struct Item {
    var: &'static str,
    label: &'static str,
    sub: &'static str,
    values: &'static [(&'static str, &'static str)],
    live: bool,
}

const ON_UNSET: &[(&str, &str)] = &[("1", "On"), ("", "Off")];
const UNSET_ON: &[(&str, &str)] = &[("", "Off"), ("1", "On")];
/// On unless "0".
const ON_ZERO: &[(&str, &str)] = &[("", "On"), ("0", "Off")];
const STAGES: &[(&str, &str)] = &[("2", "2"), ("1", "1"), ("0", "0 (off)")];

/// The first value of each is what the launcher starts with.
#[rustfmt::skip]
const ITEMS: &[Item] = &[
    // The launcher's own choices.
    Item { var: DLSS, label: "DLSS", sub: "NVIDIA's upscaler and its mode", values: &[("quality", "Quality"), ("balanced", "Balanced"), ("performance", "Performance"), ("ultraperformance", "Ultra performance"), ("dlaa", "DLAA (native)"), ("off", "Off")], live: false },
    Item { var: FRAMEGEN, label: "Frame generation", sub: "Frames shown for each frame rendered", values: &[("0", "Off"), ("2", "2\u{d7}"), ("3", "3\u{d7}"), ("4", "4\u{d7}"), ("5", "5\u{d7}"), ("6", "6\u{d7} (most)")], live: false },
    // DLSS Frame Generation where it runs (RTX 40 and later), else AMD's FSR 3 (2X only).
    Item { var: "MIRANDA_MENU_FG_TYPE", label: "Frame gen type", sub: "DLSS on RTX 40 and later, else AMD's FSR 3 (2\u{d7} only)", values: &[("auto", "Auto"), ("dlss", "DLSS"), ("fsr", "FSR 3")], live: false },
    // Someone else's mod (apps\miranda\src\play.rs): downloaded at the next start, then loaded.
    Item { var: MFG, label: "MFG Unlocker (mod)", sub: "Someone else's mod: DLSS frame gen on RTX 20 and 30", values: UNSET_ON, live: false },
    Item { var: "MIRANDA_MENU_FPS", label: "Frame rate cap", sub: "The highest frame rate the game runs at", values: &[("1000", "None"), ("120", "120"), ("60", "60"), ("30", "30 (game)")], live: false },
    Item { var: "MIRANDA_FPS_LINE", label: "FPS counter", sub: "The small frame rate pill in the top left corner", values: &[("1", "On"), ("0", "Off")], live: true },
    Item { var: "MIRANDA_PANEL", label: "Performance HUD", sub: "The F3 card: frame rate, lows, memory, pipelines", values: &[("0", "Off"), ("1", "On")], live: true },
    Item { var: "MIRANDA_ADVISOR", label: "What limits FPS", sub: "A card on what holds the frame rate back, and what helps", values: &[("0", "Off"), ("1", "On")], live: true },
    Item { var: "MIRANDA_FULLSCREEN", label: "Fullscreen", sub: "A borderless window over the whole screen", values: UNSET_ON, live: false },
    Item { var: "MIRANDA_MOUSE_CAPTURE", label: "Mouse capture", sub: "Keeps the pointer inside the window and hides it", values: UNSET_ON, live: false },
    // Keys and sensitivity in bindings.ini in %LOCALAPPDATA%\miranda (apps\miranda\src\play.rs).
    Item { var: "MIRANDA_MNK", label: "Mouse and keyboard", sub: "Play with mouse and keyboard (keys in bindings.ini)", values: UNSET_ON, live: false },
    Item { var: BINDS, label: "Key bindings", sub: "Keys, mouse buttons and the mouse's sensitivity", values: &[("", "Open")], live: false },
    Item { var: "MIRANDA_IME_ENGLISH", label: "English keyboard", sub: "Switches to the US English layout, if installed", values: UNSET_ON, live: false },
    Item { var: CONSOLE, label: "Console", sub: "The console the game runs as; Series S renders less", values: &[("series-x", "Series X"), ("series-s", "Series S")], live: false },
    Item { var: X_RES, label: "Series X picture", sub: "The picture size of the Series X profile", values: &[("1440", "2560\u{d7}1440"), ("1080to1440", "1080p \u{2192} 1440p"), ("4k", "3840\u{d7}2160")], live: false },
    // In place of SERIES X PICTURE when CONSOLE is Series S.
    Item { var: S_RES, label: "Series S picture", sub: "The size the game renders at", values: &[("1080", "1920\u{d7}1080 (DLAA)"), ("720", "1280\u{d7}720 (game)"), ("626", "1113\u{d7}626"), ("540", "960\u{d7}540"), ("360", "640\u{d7}360 (fastest)")], live: false },
    // The layer's switches.
    Item { var: "MIRANDA_DLSS_PRESET", label: "DLSS model", sub: "Which DLSS model runs", values: &[("", "Default"), ("k", "K"), ("j", "J"), ("m", "M"), ("l", "L")], live: false },
    Item { var: "MIRANDA_AMBIENT", label: "Light estimate", sub: "Estimated indirect light in place of ray tracing", values: &[("0.8", "0.8"), ("1", "1"), ("0.5", "0.5"), ("", "Off")], live: false },
    Item { var: "MIRANDA_PROBE_NEUTRAL", label: "Neutral probe light", sub: "Grey light from the estimate: no colour flashes", values: &[("0.3", "On"), ("", "Off")], live: false },
    Item { var: "MIRANDA_AMBIENT_SPECULAR", label: "Reflection estimate", sub: "Estimated reflections where rays find nothing", values: ON_UNSET, live: false },
    Item { var: "MIRANDA_AMBIENT_AIR", label: "Fog cap", sub: "Limits fog light to a multiple of nearby light", values: &[("1.5", "1.5"), ("1", "1"), ("2", "2"), ("", "None")], live: false },
    Item { var: "MIRANDA_BVH_BUILDER", label: "Ray tracing", sub: "The game's ray tracing: slow, picture not right yet", values: UNSET_ON, live: false },
    // On unless "0": a file saved by an earlier version holds an empty value (its OFF) or "1",
    // and both start it on, so nobody keeps it off from before by accident (2026-11-27).
    Item { var: "MIRANDA_WATER_LIGHT", label: "Water light", sub: "Light inside deep water; off: darker, bluer water", values: ON_ZERO, live: false },
    Item { var: "MIRANDA_LEAVE_OUT", label: "Face relocation and heat haze", sub: "Skipped saves about 12 ms a frame and some smearing", values: &[("02384a60fda6f2d0,731a39171b568298", "Left out"), ("", "Run (slower, smears)")], live: false },
    Item { var: "MIRANDA_EARLY_DEPTH", label: "Early depth test", sub: "Depth test before pixel shaders, as on console", values: ON_UNSET, live: false },
    Item { var: "MIRANDA_WC_NO_BACK", label: "Skip big copy-backs", sub: "Keeps big GPU writes on the card (about -5 ms)", values: ON_UNSET, live: false },
    Item { var: "MIRANDA_SOFT_VIEWS", label: "Soft views (no cut freezes)", sub: "Fewer Windows mapping calls; no freezes at cuts", values: &[("copies", "On"), ("", "Off")], live: false },
    // On by default (play.rs); about 2 GB of RAM back, frame time not settled.
    Item { var: "MIRANDA_POOL_RECYCLE", label: "Give back free stream memory", sub: "About 2 GB more commit left; speed effect unclear", values: ON_UNSET, live: false },
    Item { var: "MIRANDA_TEXTURE_NO_WAIT", label: "Texture no wait", sub: "A texture may show a frame late instead of stalling", values: ON_UNSET, live: false },
    Item { var: "MIRANDA_RELAY", label: "Relay (speed, triangles)", sub: "Copy-back on a thread of its own; 2 waits least", values: STAGES, live: false },
    Item { var: "MIRANDA_CARD_STEPS", label: "Card steps", sub: "Waiting copies done on the GPU; needs relay 2", values: STAGES, live: false },
    Item { var: "MIRANDA_PLACED_FILLS", label: "Constants after placed copies", sub: "Fewer GPU waits (one RTX 3060 test: about 2\u{d7} faster)", values: UNSET_ON, live: false },
    Item { var: "MIRANDA_INDIRECT_BATCH", label: "Indirect batch", sub: "Checks indirect draws in batches, not one by one", values: STAGES, live: false },
    Item { var: "MIRANDA_CARD_BUFFERS_MIN_KB", label: "Card compares from (KB)", sub: "Smallest game buffer kept in video memory", values: &[("64", "64"), ("1024", "1024")], live: false },
    Item { var: "MIRANDA_PORT_CONSTANTS", label: "Constants heap in place", sub: "Experimental: the 32-bit heap used in place", values: UNSET_ON, live: false },
    // THIN records the title's list calls on our threads: switches for it and for what goes with it.
    // Faces without skin come from the first start, before the pipelines are made, with THIN on or off
    // (PR 66: RTX 5070, 5070 Ti and 5080); on a Ryzen 5 9600X with an RTX 5080 THIN was the faster
    // (23.6 frames a second against 21.1, warm cache). Frame generation needs the line of submissions:
    // without THIN, ASYNC SUBMIT gives it.
    Item { var: "MIRANDA_THIN", label: "Thin lists", sub: "Records draw calls on worker threads; FG needs it", values: ON_UNSET, live: false },
    Item { var: "MIRANDA_JOIN_PARTS", label: "Join parts", sub: "Sends submission parts together; frames 0.6-3 ms shorter", values: &[("8", "8"), ("", "1 (off)")], live: false },
    Item { var: "MIRANDA_ASYNC_SUBMIT", label: "Async submit", sub: "Frame gen without thin lists; on with them anyway", values: UNSET_ON, live: false },
    // The F3 HUD's parts, corner and size (hud.rs), all live.
    Item { var: "MIRANDA_HUD_CORNER", label: "HUD corner", sub: "Where the F3 card sits", values: &[("tl", "Top left"), ("", "Top right"), ("bl", "Bottom left"), ("br", "Bottom right")], live: true },
    Item { var: "MIRANDA_UI_SCALE", label: "UI scale", sub: "The size of the HUD, this menu and the cards", values: &[("75", "75%"), ("", "100%"), ("125", "125%"), ("150", "150%")], live: true },
    Item { var: "MIRANDA_HUD_FRAMES", label: "Frame times and lows", sub: "Frame rate, 1% and 0.1% lows, the last frames' bars", values: ON_ZERO, live: true },
    Item { var: "MIRANDA_HUD_SYSTEM", label: "System", sub: "GPU busy, RAM, commit and shared memory", values: ON_ZERO, live: true },
    Item { var: "MIRANDA_HUD_VRAM", label: "Video memory", sub: "The card's memory in use, and its pools when counted", values: ON_ZERO, live: true },
    Item { var: "MIRANDA_HUD_PIPELINES", label: "Pipelines", sub: "Pipelines made and shaders still compiling", values: ON_ZERO, live: true },
    Item { var: "MIRANDA_HUD_RUN", label: "Run details", sub: "Console, picture, upscaler, frame gen, ray tracing, draws", values: ON_ZERO, live: true },
    // Read at start (memacct.rs).
    Item { var: "MIRANDA_MEMORY_POOLS", label: "Count memory pools", sub: "Video memory by pool in the HUD and the log", values: UNSET_ON, live: false },
];

/// A row of a section: a setting, or an action.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    Var(&'static str),
    Action(usize),
}

/// A section of the rail.
struct Section {
    title: &'static str,
    subtitle: &'static str,
    rows: &'static [Row],
}

#[rustfmt::skip]
const SECTIONS: [Section; 8] = [
    Section { title: "Telemetry & HUD", subtitle: "The F3 card, its parts and corner, the FPS counter and the advisor.", rows: &[
        Row::Var("MIRANDA_PANEL"), Row::Var("MIRANDA_HUD_CORNER"), Row::Var("MIRANDA_UI_SCALE"),
        Row::Var("MIRANDA_HUD_FRAMES"), Row::Var("MIRANDA_HUD_SYSTEM"), Row::Var("MIRANDA_HUD_VRAM"),
        Row::Var("MIRANDA_HUD_PIPELINES"), Row::Var("MIRANDA_HUD_RUN"), Row::Var("MIRANDA_FPS_LINE"),
        Row::Var("MIRANDA_ADVISOR"), Row::Var("MIRANDA_MEMORY_POOLS"),
    ] },
    Section { title: "Display & Output", subtitle: "The console profile, the picture's size, fullscreen and the frame rate cap.", rows: &[
        Row::Var(CONSOLE), Row::Var(X_RES), Row::Var(S_RES), Row::Var("MIRANDA_FULLSCREEN"), Row::Var("MIRANDA_MENU_FPS"),
    ] },
    Section { title: "Upscaling & Frame Gen", subtitle: "DLSS, its model, and frame generation.", rows: &[
        Row::Var(DLSS), Row::Var("MIRANDA_DLSS_PRESET"), Row::Var(FRAMEGEN), Row::Var("MIRANDA_MENU_FG_TYPE"), Row::Var(MFG),
    ] },
    Section { title: "Lighting & Ray Tracing", subtitle: "Ray tracing, the light estimates, fog and water.", rows: &[
        Row::Var("MIRANDA_BVH_BUILDER"), Row::Var("MIRANDA_AMBIENT"), Row::Var("MIRANDA_PROBE_NEUTRAL"),
        Row::Var("MIRANDA_AMBIENT_SPECULAR"), Row::Var("MIRANDA_AMBIENT_AIR"), Row::Var("MIRANDA_WATER_LIGHT"),
        Row::Var("MIRANDA_LEAVE_OUT"),
    ] },
    Section { title: "Input", subtitle: "Mouse and keyboard, the key bindings and the mouse's capture.", rows: &[
        Row::Var("MIRANDA_MNK"), Row::Var(BINDS), Row::Var("MIRANDA_MOUSE_CAPTURE"), Row::Var("MIRANDA_IME_ENGLISH"),
    ] },
    Section { title: "Advanced", subtitle: "The translation layer's own switches. They apply at the next start.", rows: &[
        Row::Var("MIRANDA_EARLY_DEPTH"), Row::Var("MIRANDA_WC_NO_BACK"), Row::Var("MIRANDA_SOFT_VIEWS"),
        Row::Var("MIRANDA_POOL_RECYCLE"), Row::Var("MIRANDA_TEXTURE_NO_WAIT"), Row::Var("MIRANDA_RELAY"),
        Row::Var("MIRANDA_CARD_STEPS"), Row::Var("MIRANDA_PLACED_FILLS"), Row::Var("MIRANDA_INDIRECT_BATCH"),
        Row::Var("MIRANDA_CARD_BUFFERS_MIN_KB"), Row::Var("MIRANDA_PORT_CONSTANTS"), Row::Var("MIRANDA_THIN"),
        Row::Var("MIRANDA_JOIN_PARTS"), Row::Var("MIRANDA_ASYNC_SUBMIT"),
    ] },
    Section { title: "Saves", subtitle: "Share your save as a zip, or play one someone sent.", rows: &[
        Row::Action(EXPORT), Row::Action(IMPORT),
    ] },
    // Its rows are the settings the settings file holds ([`Menu::rows`]).
    Section { title: "Changed", subtitle: "What your settings file sets over the launcher's own. RESET puts one back.", rows: &[] },
];
/// The sections whose rail button has a mark: the HUD's key, and the shaders still compiling.
const HUD_SECTION: usize = 0;
const ADVANCED_SECTION: usize = 5;
const CHANGED_SECTION: usize = 7;
/// The HUD's own settings: nobody but this menu sets them, so their default is the build's, and
/// a reset applies it at once.
const HUD_OWN: [&str; 7] = [
    "MIRANDA_HUD_CORNER",
    "MIRANDA_UI_SCALE",
    "MIRANDA_HUD_FRAMES",
    "MIRANDA_HUD_SYSTEM",
    "MIRANDA_HUD_VRAM",
    "MIRANDA_HUD_PIPELINES",
    "MIRANDA_HUD_RUN",
];
/// Held keys and pad directions repeat after this, then this often.
const REPEAT_AFTER: Duration = Duration::from_millis(400);
const REPEAT_EVERY: Duration = Duration::from_millis(70);

fn get(var: &str) -> String {
    std::env::var(var).unwrap_or_default()
}

/// Where the menu saves: the file `MIRANDA_MENU_FILE` names (`miranda play` sets it); else,
/// however the game was started (a script, another launcher), the one `miranda play` reads at
/// every start, `miranda-settings.txt` in `MIRANDA_HOME` or `%LOCALAPPDATA%\miranda`.
fn settings_file() -> Option<std::path::PathBuf> {
    miranda_core::env_var_os("MIRANDA_MENU_FILE")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| miranda_core::config::home().ok().map(|home| home.join(miranda_core::legacy::SETTINGS_FILE)))
}

/// The first start of a new miranda.exe: the seconds it plays before it starts
/// again by itself (`MIRANDA_WARMUP_RESTART`, set by the launcher while the exe
/// has no mark under `%LOCALAPPDATA%\miranda\warmed`). On the RTX 5070, every
/// new build's first run stayed at a flat 14 fps (Present ~40 ms) for as long as
/// it ran, and every later run was normal (27-29 fps), even after a first run of
/// 45 seconds; a copy of an exe already run was fast at once (2026-11-27). Likely
/// the driver's cache of the program; not ours to fix, so it is run through once.
/// Draws in a frame from which the warm-up's time counts: the game's scenes
/// (loading into the world: about 300, in the world: thousands), not its
/// title screen and menus (about 10).
const SCENE_DRAWS: u64 = 100;

pub(crate) fn warmup_seconds() -> Option<u64> {
    get("MIRANDA_WARMUP_RESTART").parse().ok().filter(|s| *s > 0)
}

/// Marks this miranda.exe as warmed up, whether it went down. Only a
/// written mark can end the warm-up: the launcher arms a new one whenever
/// none exists (`apps/miranda/src/play.rs`, `warmup_mark`), so the write's
/// result is what decides whether the restart is safe to do.
fn mark_written(mark: &std::path::Path) -> bool {
    if let Some(dir) = mark.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(mark, "this miranda.exe was warmed up (its first start, then a restart)\r\n").is_ok()
}

/// The start's notice lines for the warm-up start ([`warmup_seconds`]).
pub(crate) fn warmup_notice(seconds: u64) -> Vec<String> {
    vec![
        "First start of this version: a one-time warm-up".to_owned(),
        format!("The game restarts by itself {seconds} seconds after it"),
        "loads into the game (press A at the title screen).".to_owned(),
        "This happens once per new version, and is needed:".to_owned(),
        "without it the first run stays at about 14 fps.".to_owned(),
    ]
}

/// Starts `command_line` in a console window of its own, with that console's input and output.
/// (`std::process::Command` always hands its child this process's standard handles: the restarted
/// launcher then wrote into the old launcher's pipe and log, not its own window, and kept the old
/// launcher waiting on that pipe.)
fn new_console(command_line: &str) -> std::io::Result<()> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{CREATE_NEW_CONSOLE, CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW};
    let mut line: Vec<u16> = command_line.encode_utf16().chain(Some(0)).collect();
    // SAFETY: plain structs, zero is their empty value.
    let mut startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
    startup.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `line` is a writable, terminated UTF-16 string; no handles inherited; this
    // process's environment and folder.
    let made = unsafe {
        CreateProcessW(
            std::ptr::null(),
            line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            CREATE_NEW_CONSOLE,
            std::ptr::null(),
            std::ptr::null(),
            &startup,
            &mut process,
        )
    };
    if made == 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: the two handles CreateProcessW gave, closed once.
    unsafe {
        CloseHandle(process.hThread);
        CloseHandle(process.hProcess);
    }
    Ok(())
}

/// Writes the settings file with `kept`.
fn write_settings(path: &std::path::Path, kept: &[(String, String)]) -> bool {
    let mut text = String::from(
        "# Saved by the F1 menu; applied over the play settings at every start (an empty value: unset).\r\n",
    );
    for (k, v) in kept {
        text.push_str(&format!("{k}={v}\r\n"));
    }
    std::fs::write(path, text).inspect_err(|e| tracing::warn!(error = %e, "settings menu: not saved")).is_ok()
}

/// Whether a change of `item` shows at once. Frame generation does when this run started with
/// it ready (the launcher asks for that whenever Streamline is there).
fn live(item: &Item) -> bool {
    item.live || (item.var == FRAMEGEN && crate::streamline::framegen_live())
}

/// Whether the FPS counter is shown while the menu is closed
/// (`MIRANDA_FPS_LINE=0`: not; the menu changes it).
fn fps_line_on() -> &'static AtomicBool {
    static ON: OnceLock<AtomicBool> = OnceLock::new();
    ON.get_or_init(|| AtomicBool::new(std::env::var_os("MIRANDA_FPS_LINE").is_none_or(|v| v != "0")))
}

/// The FPS counter's numbers: the frames rendered a second in tenths, and the frames shown for
/// each (frame generation); none while it is off, the HUD or the menu is shown, or before a rate.
pub(super) fn fps_pill() -> Option<(u32, u32)> {
    if !fps_line_on().load(Ordering::Relaxed)
        || super::hud::shown().load(Ordering::Relaxed)
        || crate::SETTINGS_MENU_OPEN.load(Ordering::Relaxed)
    {
        return None;
    }
    let tenths = super::METER_FPS_TENTHS.load(Ordering::Relaxed);
    (tenths > 0).then(|| (tenths, crate::streamline::shown_per_frame()))
}

/// The index of `value` among the item's values.
fn index_of(item: &Item, value: &str) -> Option<usize> {
    item.values.iter().position(|(v, _)| *v == value)
}

/// What the menu shows for `value`: its label, an unknown value as itself,
/// and a value the launcher did not set (a start without play.ps1) as
/// "Not set" rather than a blank.
fn shown_value(item: &Item, value: &str) -> String {
    match index_of(item, value) {
        Some(i) => item.values[i].1.to_owned(),
        None if value.is_empty() => "Not set".to_owned(),
        None => value.to_owned(),
    }
}

/// An item shown as a switch: two values, On and Off.
fn is_switch(item: &Item) -> bool {
    item.values.len() == 2 && item.values.iter().any(|v| v.1 == "On") && item.values.iter().any(|v| v.1 == "Off")
}

fn item(var: &str) -> Option<usize> {
    ITEMS.iter().position(|i| i.var == var)
}

/// One of our windows is in front.
fn ours() -> bool {
    let mut process = 0;
    // SAFETY: plain queries; room for the answer.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut process) };
    process == std::process::id()
}

/// Where the mouse is over the window in front, from 0 to 1 across its inside.
fn cursor() -> Option<(f32, f32)> {
    use windows::Win32::Foundation::{POINT, RECT};
    use windows::Win32::Graphics::Gdi::ScreenToClient;
    use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, GetCursorPos, GetForegroundWindow};
    // SAFETY: plain queries into our structures.
    unsafe {
        let window = GetForegroundWindow();
        let mut p = POINT::default();
        GetCursorPos(&mut p).ok()?;
        if !ScreenToClient(window, &mut p).as_bool() {
            return None;
        }
        let mut r = RECT::default();
        GetClientRect(window, &mut r).ok()?;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        (w > 0 && h > 0).then(|| (p.x as f32 / w as f32, p.y as f32 / h as f32))
    }
}

/// What the menu was asked: a key (or Shift+Tab, [`BACK_TAB`]), or a click where the mouse
/// was, as [`cursor`] gives it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Input {
    Key(u16),
    Click(f32, f32),
}

/// Keys pressed and clicks, gathered on a thread of their own every 10 ms: a frame
/// lasts 50 ms and more, and a short press would fall between two frames.
fn inputs() -> &'static Mutex<Vec<Input>> {
    static INPUTS: OnceLock<Mutex<Vec<Input>>> = OnceLock::new();
    INPUTS.get_or_init(|| {
        let _ = std::thread::Builder::new().name("settings menu keys".into()).spawn(|| {
            const WATCHED: [u16; 13] = [
                VK_F1, VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT, VK_RETURN, VK_ESCAPE, VK_TAB, VK_PRIOR, VK_NEXT, VK_LBUTTON,
                VK_BACK, VK_DELETE,
            ];
            let mut was = [false; WATCHED.len()];
            // When a held arrow repeats next.
            let mut next = [Instant::now(); WATCHED.len()];
            loop {
                std::thread::sleep(Duration::from_millis(10));
                let ours = ours();
                let open = crate::SETTINGS_MENU_OPEN.load(Ordering::Relaxed);
                let now = Instant::now();
                for (i, &vk) in WATCHED.iter().enumerate() {
                    // Only F1 matters while the menu is closed.
                    // SAFETY: a plain query.
                    let down = ours && (open || vk == VK_F1) && unsafe { GetAsyncKeyState(i32::from(vk)) } < 0;
                    let arrow = matches!(vk, VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT);
                    if down && was[i] && arrow && now >= next[i] {
                        next[i] = now + REPEAT_EVERY;
                        inputs().lock().unwrap_or_else(|e| e.into_inner()).push(Input::Key(vk));
                    }
                    if down && !was[i] {
                        next[i] = now + REPEAT_AFTER;
                        let input = match vk {
                            VK_LBUTTON => cursor().map(|(x, y)| Input::Click(x, y)),
                            // SAFETY: a plain query.
                            VK_TAB if unsafe { GetAsyncKeyState(i32::from(VK_SHIFT)) } < 0 => Some(Input::Key(BACK_TAB)),
                            _ => Some(Input::Key(vk)),
                        };
                        if let Some(input) = input {
                            inputs().lock().unwrap_or_else(|e| e.into_inner()).push(input);
                        }
                    }
                    was[i] = down;
                }
            }
        });
        Mutex::new(Vec::new())
    })
}

/// The first pad's buttons (GameInput's bits) and its left stick past about 0.6, as d-pad bits.
mod pad {
    pub(super) const MENU_KEYS: [(u32, u16); 8] = [
        (0x4, super::VK_RETURN),   // A
        (0x8, super::VK_ESCAPE),   // B
        (0x40, super::VK_UP),      // d-pad up
        (0x80, super::VK_DOWN),    // d-pad down
        (0x100, super::VK_LEFT),   // d-pad left
        (0x200, super::VK_RIGHT),  // d-pad right
        (0x400, super::BACK_TAB),  // LB
        (0x800, super::VK_TAB),    // RB
    ];

    /// The buttons held now, the stick folded into the d-pad's.
    pub(super) fn held() -> u32 {
        let v = crate::MENU_PAD.load(std::sync::atomic::Ordering::Relaxed);
        let (x, y) = ((v >> 32) as u8 as i8, (v >> 40) as u8 as i8);
        let mut held = v as u32;
        const PAST: i8 = 76;
        if y > PAST {
            held |= 0x40;
        }
        if y < -PAST {
            held |= 0x80;
        }
        if x < -PAST {
            held |= 0x100;
        }
        if x > PAST {
            held |= 0x200;
        }
        held
    }
}

/// A part of the menu that a click or the mouse can be on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    /// A section of the rail.
    Section(usize),
    /// A row of the section (an item, or `ITEMS.len()` + an action).
    Row(usize),
    /// One of a row's values.
    Value(usize, usize),
    /// A row's arrows.
    Step(usize, isize),
    /// A footer button, the rail's preload, or the restart banner (Apply & restart).
    Action(usize),
    /// A row's RESET: the setting out of the settings file.
    Reset(usize),
    Close,
    /// A row of the key bindings (`binds::ROWS.len()`: back), and the sensitivity's - and +.
    Bind(usize),
    Sense(isize),
    /// A save in the list (`imports.len()`: back).
    Pick(usize),
}

/// How a row's control looks.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Switch,
    Segments,
    Stepper,
    Button,
}

/// The menu of a presenter.
pub(super) struct Menu {
    /// The values chosen, by item (as at start until changed).
    values: Vec<String>,
    /// The values as last saved.
    started: Vec<String>,
    /// The values this run started with.
    launched: Vec<String>,
    /// Items taken out of the settings file since (RESET): the launcher's own value at the next start.
    defaulted: Vec<bool>,
    /// The variables the settings file sets.
    saved: Vec<String>,
    /// The row picked: an item, or `ITEMS.len()` + an action.
    at: usize,
    /// The section shown, and the first of its rows shown.
    section: usize,
    first: usize,
    note: String,
    changed: bool,
    /// Built last at (the rail's numbers change by themselves).
    built: Instant,
    /// The saves in `Saves` that can be imported (read when the menu opens), and the row
    /// picked in their list (`imports.len()`: the row back), shown while `picking`.
    imports: Vec<String>,
    import_at: usize,
    picking: bool,
    /// The key bindings list, while it is shown.
    binds: Option<binds::Binds>,
    /// What can be clicked, in the picture's pixels, as last built; the part the mouse is over.
    hits: Vec<([f32; 4], Hit)>,
    hover: Option<Hit>,
    /// The mouse in the picture's pixels, as last seen.
    mouse: Option<(f32, f32)>,
    /// The pad's buttons as last seen, and when its held directions repeat next.
    pad: u32,
    pad_next: [Instant; 4],
    /// Mouse wheel turns not yet a notch.
    wheel: i32,
    /// The picture's size, as the overlay last drew.
    pub(super) output: (u32, u32),
}

impl Menu {
    pub(super) fn new() -> Menu {
        // Start the key thread now: F1 must be seen while the menu is closed.
        let _ = inputs();
        // `MIRANDA_MENU_OPEN=1`: shown from the start (to look at it in a run nobody presses keys in).
        if std::env::var_os("MIRANDA_MENU_OPEN").is_some_and(|v| v == "1") {
            crate::SETTINGS_MENU_OPEN.store(true, Ordering::Relaxed);
        }
        let mut menu = Self::with(ITEMS.iter().map(|i| get(i.var)).collect());
        menu.read_saved();
        menu
    }

    /// Reads which variables the settings file sets.
    fn read_saved(&mut self) {
        self.saved = settings_file()
            .map(|p| miranda_core::legacy::parse_settings(&miranda_core::legacy::read_settings(&p)).0)
            .unwrap_or_default()
            .into_iter()
            .map(|(k, _)| k)
            .collect();
    }

    /// The settings that wait for a restart: changed (or reset) since this run started, and not live.
    fn pending(&self) -> Vec<usize> {
        (0..ITEMS.len())
            .filter(|&i| {
                let item = &ITEMS[i];
                item.var != BINDS && !live(item) && (self.defaulted[i] || self.values[i] != self.launched[i])
            })
            .collect()
    }

    /// Whether row `id` is a setting the settings file sets (it has a RESET).
    fn resettable(&self, id: usize) -> bool {
        ITEMS.get(id).is_some_and(|i| i.var != BINDS && !self.defaulted[id] && self.saved.iter().any(|v| v == i.var))
    }

    /// Takes item `i` out of the settings file: the launcher's own value at the next start (the
    /// HUD's own settings: the build's default, at once).
    fn reset_row(&mut self, i: usize) {
        let item = &ITEMS[i];
        if !self.resettable(i) {
            self.note = format!("{}: the settings file does not set it.", item.label);
            return;
        }
        let Some(path) = settings_file() else {
            self.note = "No folder for the settings file.".to_owned();
            return;
        };
        let mut kept = miranda_core::legacy::parse_settings(&miranda_core::legacy::read_settings(&path)).0;
        kept.retain(|(k, _)| k != item.var);
        if !write_settings(&path, &kept) {
            self.note = "Could not save the settings file.".to_owned();
            return;
        }
        tracing::info!(var = item.var, "settings menu: one setting reset");
        self.read_saved();
        if HUD_OWN.contains(&item.var) {
            self.values[i].clear();
            self.started[i].clear();
            self.apply_live(i);
            self.note = format!("{}: back to the default.", item.label);
        } else {
            self.defaulted[i] = true;
            // Any value chosen after this is saved, even the one shown now.
            self.started[i] = "\0".to_owned();
            self.note = format!("{}: the launcher's own value at the next start.", item.label);
        }
    }

    fn with(values: Vec<String>) -> Menu {
        let mut menu = Menu {
            started: values.clone(),
            launched: values.clone(),
            defaulted: vec![false; values.len()],
            saved: Vec::new(),
            values,
            at: 0,
            section: 0,
            first: 0,
            note: String::new(),
            changed: true,
            built: Instant::now(),
            imports: Vec::new(),
            import_at: 0,
            picking: false,
            binds: None,
            hits: Vec::new(),
            hover: None,
            mouse: None,
            pad: 0,
            pad_next: [Instant::now(); 4],
            wheel: 0,
            output: (0, 0),
        };
        menu.at = menu.rows()[0];
        menu
    }

    pub(super) fn open() -> bool {
        crate::SETTINGS_MENU_OPEN.load(Ordering::Relaxed)
    }

    /// Whether it should be built again: something changed, or its numbers are half a second old.
    pub(super) fn take_changed(&mut self) -> bool {
        let due = self.built.elapsed() >= Duration::from_millis(500);
        std::mem::take(&mut self.changed) || due
    }

    /// The value of the setting `var` as the menu holds it now.
    fn value(&self, var: &str) -> &str {
        item(var).map_or("", |i| self.values[i].as_str())
    }

    /// Row `row` is left out: the picture row of the console not picked.
    fn hidden(&self, row: usize) -> bool {
        let series_s = self.value(CONSOLE) == "series-s";
        ITEMS.get(row).is_some_and(|i| if series_s { i.var == X_RES } else { i.var == S_RES })
    }

    /// The rows of the section shown.
    fn rows(&self) -> Vec<usize> {
        if self.section == CHANGED_SECTION {
            return (0..ITEMS.len()).filter(|&i| self.resettable(i) || self.defaulted[i]).collect();
        }
        SECTIONS[self.section]
            .rows
            .iter()
            .filter_map(|r| match *r {
                Row::Var(v) => item(v),
                Row::Action(a) => Some(ITEMS.len() + a),
            })
            .filter(|r| !self.hidden(*r))
            .collect()
    }

    /// What Up and Down step through: the section's rows, then the footer's buttons and the preload.
    fn order(&self) -> Vec<usize> {
        let mut order = self.rows();
        order.extend(FOOTER.iter().map(|a| ITEMS.len() + a));
        order
    }

    /// The row `step` (+1 / -1) from the one picked, round the ends.
    fn step(&self, step: isize) -> usize {
        let order = self.order();
        let n = order.len() as isize;
        match order.iter().position(|r| *r == self.at) {
            Some(p) => order[(p as isize + step).rem_euclid(n) as usize],
            None => order[0],
        }
    }

    fn show_section(&mut self, section: usize) {
        self.section = section;
        self.first = 0;
        self.at = self.order()[0];
        self.picking = false;
        self.binds = None;
    }

    /// What is said of row `id` while it is picked, beyond its line.
    fn about(&self, id: usize) -> Option<&'static str> {
        if id >= ITEMS.len() {
            return ACTION_ABOUT.get(id - ITEMS.len()).copied();
        }
        let var = ITEMS[id].var;
        let value = self.values[id].as_str();
        if var == MFG {
            Some(ABOUT_MFG)
        } else if var == S_RES {
            Some(ABOUT_S_RES)
        } else if var == DLSS && !matches!(value, "" | "off") && std::env::var_os("MIRANDA_STREAMLINE_DIR").is_none() {
            Some(ABOUT_NO_DLSS)
        } else if var == FRAMEGEN && !live(&ITEMS[id]) && !matches!(value, "" | "0") {
            Some(ABOUT_FRAMEGEN_RESTART)
        } else if var == BINDS {
            Some(ABOUT_BINDS)
        } else {
            None
        }
    }

    /// The line at the bottom: the last note, else what the row the mouse is on (else the one
    /// picked) does.
    fn inspector(&self) -> String {
        if !self.note.is_empty() {
            return self.note.clone();
        }
        if self.picking {
            return ABOUT_PICK.to_owned();
        }
        if self.binds.is_some() {
            return ABOUT_BINDS.to_owned();
        }
        let id = match self.hover {
            Some(Hit::Row(r) | Hit::Value(r, _) | Hit::Step(r, _) | Hit::Reset(r)) => r,
            Some(Hit::Action(a)) => ITEMS.len() + a,
            _ => self.at,
        };
        let sub = ITEMS.get(id).map(|i| i.sub).filter(|s| !s.is_empty());
        self.about(id).or(sub).unwrap_or(DEFAULT_NOTE).to_owned()
    }

    /// While a binding waits for its key: the key or button pressed is written.
    fn hear_binding(&mut self) {
        let Some(b) = self.binds.as_mut() else { return };
        let Some(vk) = b.heard() else { return };
        let (name, label) = binds::ROWS[b.at];
        let key = binds::name(vk);
        self.note = if b.set(name, &key) { format!("{label}: {key}") } else { "Could not save bindings.ini.".to_owned() };
        self.changed = true;
    }

    /// Changes item `i` by `step` (+1 / -1) through its values.
    fn change(&mut self, i: usize, step: isize) {
        let item = &ITEMS[i];
        let n = item.values.len() as isize;
        let now = index_of(item, &self.values[i]).map_or(-1, |x| x as isize);
        let next = if now < 0 {
            if step > 0 { 0 } else { n - 1 }
        } else {
            (now + step).rem_euclid(n)
        };
        self.choose(i, next as usize);
    }

    /// Sets item `i` to its value `v`.
    fn choose(&mut self, i: usize, v: usize) {
        let item = &ITEMS[i];
        self.values[i] = item.values[v].0.to_owned();
        self.defaulted[i] = false;
        if live(item) {
            self.apply_live(i);
        }
        self.note.clear();
        if item.var == FRAMEGEN && !live(item) && !matches!(self.values[i].as_str(), "" | "0") {
            "Restart required to enable frame generation.".clone_into(&mut self.note);
        }
        self.match_series_s(item.var);
    }

    /// On Series S the scene's size and DLSS's mode are one choice: a change of either
    /// (`changed`) sets the other. DLSS off is the game's 720, and 720 picked leaves it off.
    fn match_series_s(&mut self, changed: &str) {
        let (Some(dlss), Some(res)) = (item(DLSS), item(S_RES)) else { return };
        if self.value(CONSOLE) != "series-s" {
            return;
        }
        let off = matches!(self.values[dlss].as_str(), "" | "off");
        if changed == DLSS {
            let size = S_MODES.iter().find(|(_, m)| *m == self.values[dlss]).map_or("720", |(s, _)| *s);
            size.clone_into(&mut self.values[res]);
        } else if changed == S_RES
            && !(off && self.values[res] == "720")
            && let Some((_, mode)) = S_MODES.iter().find(|(s, _)| *s == self.values[res])
        {
            (*mode).clone_into(&mut self.values[dlss]);
        }
    }

    /// A setting the build reads at each use: changed in this run's environment at once.
    fn apply_live(&self, i: usize) {
        let (var, value) = (ITEMS[i].var, &self.values[i]);
        // SAFETY: the variables changed here are read by this build with
        // std::env::var at each use; Windows' environment block is locked by
        // the process heap's routines, and std holds its own lock.
        unsafe {
            if value.is_empty() {
                std::env::remove_var(var);
            } else {
                std::env::set_var(var, value);
            }
        }
        match var {
            // Off (0) or the frames shown for each one rendered, from the next present on.
            FRAMEGEN => crate::streamline::set_framegen(value.parse().unwrap_or(0)),
            "MIRANDA_FPS_LINE" => fps_line_on().store(value != "0", Ordering::Relaxed),
            "MIRANDA_PANEL" => super::hud::shown().store(value == "1", Ordering::Relaxed),
            "MIRANDA_ADVISOR" => super::panel::advisor_shown().store(value == "1", Ordering::Relaxed),
            _ => {
                super::hud::settings().set(var, value);
            }
        }
    }

    /// Writes the changed values over those in the settings file.
    fn save(&mut self) -> bool {
        let Some(path) = settings_file() else {
            self.note = "No folder for the settings file.".to_owned();
            return false;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // What was saved, under the new names (a line of the old `VICTORY_` name is kept as the new one).
        let mut kept = miranda_core::legacy::parse_settings(&miranda_core::legacy::read_settings(&path)).0;
        for (i, item) in ITEMS.iter().enumerate() {
            if self.values[i] == self.started[i] || item.var == BINDS {
                continue;
            }
            kept.retain(|(k, _)| k != item.var);
            kept.push((item.var.to_owned(), self.values[i].clone()));
        }
        match write_settings(&path, &kept) {
            true => {
                tracing::info!(path = %path.display(), "settings menu: saved");
                self.started = self.values.clone();
                self.read_saved();
                self.note = if miranda_core::env_var_os("MIRANDA_MENU_FILE").is_some() {
                    "Saved. Applies at the next start."
                } else {
                    // Started some other way (a script, another launcher): the file `miranda play`
                    // reads at every start, which this start did not.
                    "Saved. Applies when miranda.exe starts the game."
                }
                .to_owned();
                true
            }
            false => {
                self.note = "Could not save the settings file.".to_owned();
                false
            }
        }
    }

    /// Starts the launcher again in a new console, a few seconds on, and ends this run.
    /// `preload`: the launcher makes every shader first (`MIRANDA_PRELOAD=1`, for that start alone).
    fn restart(&mut self, preload: bool) {
        self.restart_as(preload, false);
    }

    /// [`Menu::restart`]; `own_command`: without the launcher's line (a start of miranda.exe by
    /// hand), with the command this process was started with (a save import, which must not
    /// leave the game running; the settings' restarts keep asking for the launcher).
    fn restart_as(&mut self, preload: bool, own_command: bool) {
        let quoted = |s: &std::ffi::OsStr| format!("'{}'", s.to_string_lossy().replace('\'', "''"));
        let (play, args) = match std::env::var_os("MIRANDA_MENU_PLAY") {
            Some(play) => (play.to_string_lossy().replace('\'', "''"), get("MIRANDA_MENU_ARGS")),
            None => {
                let Some(exe) = std::env::current_exe().ok().filter(|_| own_command) else {
                    self.note = "Saved. Start the launcher again yourself.".to_owned();
                    return;
                };
                let args: Vec<String> = std::env::args_os().skip(1).map(|a| quoted(&a)).collect();
                (exe.to_string_lossy().replace('\'', "''"), args.join(" "))
            }
        };
        // The preload is asked by MIRANDA_PRELOAD=1, which both launchers read (miranda.exe's is
        // `--preload`, the script's `-Preload`: the script's flag given to miranda.exe was refused,
        // and the window closed before it could be read, 2026-11-27). A launcher that fails keeps
        // its window until Enter.
        let command = format!(
            "Start-Sleep 3; {}& '{play}' {args}; if ($LASTEXITCODE) {{ Read-Host 'The start failed (see above). Press Enter to close this window' }}",
            if preload { "$env:MIRANDA_PRELOAD='1'; " } else { "" }
        );
        match new_console(&format!(
            "powershell.exe -NoProfile -ExecutionPolicy Bypass -Command \"{}\"",
            command.replace('"', "\\\"")
        )) {
            Ok(()) => {
                tracing::info!(command, preload, "settings menu: restarting");
                crate::bury::finish();
                // Ended at once: std::process::exit runs the DLLs' unloading, which with
                // Streamline loaded did not come back (a windowless leftover process).
                // SAFETY: this process, with nothing of its own left to save.
                unsafe {
                    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
                    TerminateProcess(GetCurrentProcess(), 0);
                }
                std::process::exit(0);
            }
            Err(e) => {
                tracing::warn!(error = %e, "settings menu: restart failed");
                self.note = "Saved, but the restart failed.".to_owned();
            }
        }
    }

    /// The warm-up start ([`warmup_seconds`]): once the game has drawn whole
    /// scenes for that long, this exe is marked as warmed up
    /// (`MIRANDA_WARMUP_MARK`) and the game starts again. The time counts
    /// from the first frame of [`SCENE_DRAWS`] draws or more, not from the
    /// start: a player who waited on the title screen ("press A", about ten
    /// draws a frame) was restarted after 20 seconds and still had the 14 fps
    /// first run after it (2026-11-27).
    fn warmup(&mut self) {
        static BEGAN: OnceLock<Instant> = OnceLock::new();
        static DONE: AtomicBool = AtomicBool::new(false);
        static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let Some(seconds) = warmup_seconds() else { return };
        if DONE.load(Ordering::Relaxed) {
            return;
        }
        let ever = crate::list::draws_ever();
        let this_frame = ever.saturating_sub(LAST.swap(ever, Ordering::Relaxed));
        if BEGAN.get().is_none() && this_frame < SCENE_DRAWS {
            return;
        }
        if BEGAN.get_or_init(Instant::now).elapsed() < Duration::from_secs(seconds) {
            return;
        }
        DONE.store(true, Ordering::Relaxed);
        let mark = std::path::PathBuf::from(get("MIRANDA_WARMUP_MARK"));
        let marked = mark.as_os_str().is_empty() || mark_written(&mark);
        if marked {
            tracing::info!(seconds, mark = %mark.display(), "first start of this miranda.exe: warmed up; the game starts again");
            self.restart(false);
        } else {
            // The launcher arms a warm-up whenever no mark exists: one the
            // host could not write would have the game come back here for
            // ever, so this start goes on at its slow pace instead.
            tracing::warn!(mark = %mark.display(), "first start: the warmed mark could not be written; the game goes on, no restart");
            self.note = "Warmed up, but the mark would not write: this run goes on.".to_owned();
            self.changed = true;
        }
    }

    /// Reads which saves `Saves` holds, keeping the one picked if it is still there.
    fn read_imports(&mut self) {
        let picked = self.imports.get(self.import_at).cloned();
        self.imports = crate::save_share::share().map(|s| crate::save_share::exports(&s)).unwrap_or_default();
        self.import_at = picked.and_then(|p| self.imports.iter().position(|n| *n == p)).unwrap_or(0);
    }

    /// Writes the game's save into a new zip in `Saves`.
    fn export_save(&mut self) {
        let (Some(data), Some(share)) = (crate::save_share::data(), crate::save_share::share()) else {
            self.note = "Save folders not known in this start.".to_owned();
            return;
        };
        let name = format!("save {}", crate::save_share::stamp());
        match crate::save_share::export(&data, &share, &name) {
            Ok(to) => {
                tracing::info!(to = %to.display(), "settings menu: save exported");
                self.note = format!("Exported to Saves: {}.zip", shown_name(&name));
                self.read_imports();
            }
            Err(e) => {
                tracing::warn!(error = %e, share = %share.display(), "settings menu: save not exported");
                self.note = if e.kind() == std::io::ErrorKind::NotFound {
                    "Nothing to export: the game has not saved yet."
                } else {
                    "Export failed: the game folder cannot be written."
                }
                .to_owned();
            }
        }
    }

    /// Stages the save picked to be put in place at the next start, and starts the game again.
    fn import_save(&mut self) {
        let (Some(data), Some(share)) = (crate::save_share::data(), crate::save_share::share()) else {
            self.note = "Save folders not known in this start.".to_owned();
            return;
        };
        let Some(name) = self.imports.get(self.import_at).cloned() else {
            self.note = "No save to import: put one in Saves first.".to_owned();
            return;
        };
        if let Err(e) = crate::save_share::stage(&data, &share, &name) {
            tracing::warn!(error = %e, name, "settings menu: save import not staged");
            self.note = if e.kind() == std::io::ErrorKind::NotFound {
                "Import failed: no save in that zip."
            } else {
                "Import failed: that zip is damaged or not a save."
            }
            .to_owned();
            return;
        }
        tracing::info!(name, "settings menu: save import staged; put in place at the next start");
        // At once, before an autosave of this run (the staged save replaces the live one at
        // the start, so the import itself is safe either way). Back here only if it failed.
        self.note.clear();
        self.restart_as(false, true);
        if !self.note.is_empty() {
            self.note = "Imported, but the restart failed: close the game now.".to_owned();
        }
    }

    /// Removes the settings file: the launcher's own settings at the next start.
    fn reset(&mut self) {
        if let Some(path) = settings_file() {
            let _ = std::fs::remove_file(path);
        }
        for i in 0..ITEMS.len() {
            if self.resettable(i) {
                self.defaulted[i] = true;
                self.started[i] = "\0".to_owned();
            }
        }
        self.saved.clear();
        self.note = "Reset. Play defaults at the next start.".to_owned();
    }

    /// Saves after a change of item `i`: many players changed settings and closed the menu
    /// without the save lines, and lost them. The save buttons stay (and restart, preload).
    fn saved(&mut self, i: usize) {
        if self.save() && live(&ITEMS[i]) {
            self.note = "Saved. On now.".to_owned();
        }
    }

    fn change_and_save(&mut self, i: usize, step: isize) {
        self.change(i, step);
        self.saved(i);
    }

    fn choose_and_save(&mut self, i: usize, v: usize) {
        self.choose(i, v);
        self.saved(i);
    }

    /// Ends a wait for a second press: whether this press is that one.
    fn take_confirm(&mut self) -> bool {
        let confirmed = self.note == CONFIRM_PRELOAD || self.note == CONFIRM_IMPORT;
        if confirmed {
            self.note.clear();
        }
        confirmed
    }

    fn set_open(&mut self, open: bool) {
        crate::SETTINGS_MENU_OPEN.store(open, Ordering::Relaxed);
        self.wheel = 0;
        self.note.clear();
        self.picking = false;
        self.binds = None;
        (self.hover, self.mouse) = (None, None);
        if open {
            self.read_imports();
        }
    }

    /// Enter on the row picked.
    fn enter(&mut self, confirmed: bool) {
        if ITEMS.get(self.at).is_some_and(|i| i.var == BINDS) {
            match binds::Binds::open() {
                Some(b) => {
                    self.binds = Some(b);
                    self.note.clear();
                }
                None => BINDS_OFF.clone_into(&mut self.note),
            }
            return;
        }
        if self.at < ITEMS.len() {
            self.change_and_save(self.at, 1);
            return;
        }
        match self.at - ITEMS.len() {
            SAVE_RESTART => {
                if self.save() {
                    self.restart(false);
                }
            }
            SAVE => {
                self.save();
            }
            PRELOAD if !confirmed => self.note = CONFIRM_PRELOAD.to_owned(),
            PRELOAD => {
                if self.save() {
                    self.restart(true);
                }
            }
            RESET => self.reset(),
            EXPORT => self.export_save(),
            IMPORT => {
                self.read_imports();
                self.import_at = 0;
                self.picking = true;
            }
            _ => self.set_open(false),
        }
    }

    /// Enter on the save picked in the list.
    fn pick_enter(&mut self, confirmed: bool) {
        if self.import_at >= self.imports.len() {
            self.picking = false;
        } else if !confirmed {
            self.note = CONFIRM_IMPORT.to_owned();
        } else {
            self.import_save();
        }
    }

    /// Enter on the key binding picked.
    fn bind_enter(&mut self) {
        let Some(b) = self.binds.as_mut() else { return };
        match binds::ROWS.get(b.at) {
            None => self.binds = None,
            Some((name, _)) if *name == binds::SENSITIVITY => {}
            Some((_, label)) => {
                b.listen();
                self.note = format!("Press a key or mouse button: {label}");
            }
        }
    }

    fn sensitivity(&mut self, step: isize) {
        let Some(b) = self.binds.as_mut() else { return };
        self.note = match b.sensitivity(step) {
            Some(v) => format!("Mouse sensitivity: {v}"),
            None => "Could not save bindings.ini.".to_owned(),
        };
    }

    fn key(&mut self, vk: u16, open: bool) {
        // Esc in the key bindings: a wait for a key ends, else back to the settings.
        if open
            && vk == VK_ESCAPE
            && let Some(b) = self.binds.as_mut()
        {
            if b.waiting.take().is_none() {
                self.binds = None;
            }
            self.note.clear();
            return;
        }
        // Esc in the list of saves goes back to the settings.
        if open && self.picking && vk == VK_ESCAPE {
            self.picking = false;
            self.note.clear();
            return;
        }
        if vk == VK_F1 || (open && vk == VK_ESCAPE) {
            self.set_open(!open && vk == VK_F1);
            return;
        }
        if !open {
            return;
        }
        // Only a press right after the first one starts a preload or an import.
        let confirmed = self.take_confirm();
        if self.picking {
            let n = self.imports.len() + 1;
            match vk {
                VK_UP => self.import_at = (self.import_at + n - 1) % n,
                VK_DOWN => self.import_at = (self.import_at + 1) % n,
                VK_RETURN => self.pick_enter(confirmed),
                _ => {}
            }
            return;
        }
        if let Some(b) = self.binds.as_mut() {
            if b.waiting.is_some() {
                return;
            }
            let n = binds::ROWS.len() + 1;
            let sensitivity = binds::ROWS.get(b.at).is_some_and(|(name, _)| *name == binds::SENSITIVITY);
            match vk {
                VK_UP => b.at = (b.at + n - 1) % n,
                VK_DOWN => b.at = (b.at + 1) % n,
                VK_LEFT | VK_RIGHT if sensitivity => self.sensitivity(if vk == VK_LEFT { -1 } else { 1 }),
                VK_RETURN => self.bind_enter(),
                _ => {}
            }
            return;
        }
        let n = SECTIONS.len();
        match vk {
            VK_UP => self.at = self.step(-1),
            VK_DOWN => self.at = self.step(1),
            VK_TAB | VK_NEXT => self.show_section((self.section + 1) % n),
            BACK_TAB | VK_PRIOR => self.show_section((self.section + n - 1) % n),
            VK_LEFT if self.at < ITEMS.len() => self.change_and_save(self.at, -1),
            VK_RIGHT if self.at < ITEMS.len() => self.change_and_save(self.at, 1),
            VK_LEFT => self.at = self.step(-1),
            VK_RIGHT => self.at = self.step(1),
            VK_RETURN => self.enter(confirmed),
            VK_BACK | VK_DELETE if self.at < ITEMS.len() => self.reset_row(self.at),
            _ => {}
        }
    }

    fn click(&mut self, hit: Hit) {
        if self.binds.as_ref().is_some_and(|b| b.waiting.is_some()) {
            // The click is the binding (`hear_binding`).
            return;
        }
        let confirmed = self.take_confirm();
        match hit {
            Hit::Section(s) => self.show_section(s),
            Hit::Row(id) => {
                self.at = id;
                match ITEMS.get(id) {
                    Some(item) if is_switch(item) || item.var == BINDS => self.enter(confirmed),
                    Some(_) => {}
                    None => self.enter(confirmed),
                }
            }
            Hit::Value(id, v) => {
                self.at = id;
                self.choose_and_save(id, v);
            }
            Hit::Step(id, s) => {
                self.at = id;
                self.change_and_save(id, s);
            }
            Hit::Action(a) => {
                self.at = ITEMS.len() + a;
                self.enter(confirmed);
            }
            Hit::Close => self.set_open(false),
            Hit::Reset(id) => {
                self.at = id;
                self.reset_row(id);
            }
            Hit::Bind(i) => {
                if let Some(b) = self.binds.as_mut() {
                    b.at = i;
                }
                self.bind_enter();
            }
            Hit::Sense(s) => {
                if let Some(b) = self.binds.as_mut() {
                    b.at = binds::ROWS.iter().position(|(n, _)| *n == binds::SENSITIVITY).unwrap_or(b.at);
                }
                self.sensitivity(s);
            }
            Hit::Pick(i) => {
                let again = i == self.import_at && confirmed;
                self.import_at = i;
                self.pick_enter(again);
            }
        }
    }

    /// What is under `p` (the picture's pixels), on top first.
    fn hit_at(&self, (x, y): (f32, f32)) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| x >= r[0] && x < r[2] && y >= r[1] && y < r[3]).map(|&(_, h)| h)
    }

    /// From the window's inside (0 to 1) to the picture's pixels.
    fn to_picture(&self, (x, y): (f32, f32)) -> (f32, f32) {
        (x * self.output.0 as f32, y * self.output.1 as f32)
    }

    /// A frame was presented: the keys, clicks and pad buttons since the last one, and the mouse.
    pub(super) fn frame(&mut self) {
        self.warmup();
        let mut inputs = std::mem::take(&mut *inputs().lock().unwrap_or_else(|e| e.into_inner()));
        let open = Self::open();
        let held = pad::held();
        let was = std::mem::replace(&mut self.pad, held);
        let pressed = held & !was;
        // View and Menu together open and close it (the input module keeps them from the title).
        if held & 0x3 == 0x3 && was & 0x3 != 0x3 {
            inputs.push(Input::Key(VK_F1));
        }
        let wheel = crate::MENU_WHEEL.swap(0, Ordering::Relaxed);
        if open {
            let now = Instant::now();
            for (k, (bit, vk)) in pad::MENU_KEYS[2..6].iter().enumerate() {
                if pressed & bit != 0 {
                    self.pad_next[k] = now + REPEAT_AFTER;
                } else if held & bit != 0 && now >= self.pad_next[k] {
                    self.pad_next[k] = now + REPEAT_EVERY;
                    inputs.push(Input::Key(*vk));
                }
            }
            inputs.extend(pad::MENU_KEYS.iter().filter(|(bit, _)| pressed & bit != 0).map(|&(_, vk)| Input::Key(vk)));
            // A notch of the wheel: a row up or down.
            self.wheel += wheel;
            while self.wheel.abs() >= 120 {
                inputs.push(Input::Key(if self.wheel > 0 { VK_UP } else { VK_DOWN }));
                self.wheel -= 120 * self.wheel.signum();
            }
            if let Some(p) = cursor().filter(|_| ours()).map(|c| self.to_picture(c))
                && self.mouse.is_none_or(|m| (m.0 - p.0).abs() + (m.1 - p.1).abs() >= 1.0)
            {
                self.mouse = Some(p);
                let hover = self.hit_at(p);
                if hover != self.hover {
                    self.hover = hover;
                    self.changed = true;
                }
            }
        }
        for input in inputs {
            let open = Self::open();
            match input {
                Input::Key(vk) => self.key(vk, open),
                Input::Click(x, y) if open => {
                    if let Some(hit) = self.hit_at(self.to_picture((x, y))) {
                        self.click(hit);
                    }
                }
                Input::Click(..) => {}
            }
            self.changed = true;
        }
        self.hear_binding();
    }
}

// The layout, in the mockup's pixels.
pub(super) const W: f32 = 820.0;
pub(super) const H: f32 = 640.0;
const RAIL: f32 = 232.0;
const HEAD: f32 = 64.0;
const FOOT: f32 = 113.0;
const PAD: f32 = 20.0;
const GAP: f32 = 8.0;
const LIST_TOP: f32 = HEAD + PAD;
const LIST_BOTTOM: f32 = H - FOOT - PAD;
const CX: f32 = RAIL + PAD;
const CW: f32 = W - RAIL - 2.0 * PAD;
/// A key binding's or a save's row, and the space between two.
const LINE: f32 = 30.0;
const LINE_GAP: f32 = 4.0;
/// The restart banner's height.
const BANNER: f32 = 34.0;
const CYAN_DIM: Rgba = hex(0x2BC4DB, 0.14);
const FIELD: Rgba = hex(0x0B0F15, 0.7);

/// `text` in `face`, cut with an ellipsis to `width`.
fn fit(ui: &Ui, face: Face, size: f32, text: &str, width: f32) -> String {
    if ui.measure(face, size, text) <= width {
        return text.to_owned();
    }
    let mut s: String = text.to_owned();
    while !s.is_empty() && ui.measure(face, size, &format!("{s}\u{2026}")) > width {
        s.pop();
    }
    format!("{}\u{2026}", s.trim_end())
}

/// `text` broken into lines of `width`, at most `most` of them.
fn wrap(ui: &Ui, face: Face, size: f32, width: f32, text: &str, most: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        let longer = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
        if line.is_empty() || ui.measure(face, size, &longer) <= width {
            line = longer;
        } else {
            lines.push(std::mem::replace(&mut line, word.to_owned()));
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    if lines.len() > most {
        let rest = lines[most - 1..].join(" ");
        lines.truncate(most - 1);
        lines.push(fit(ui, face, size, &rest, width));
    }
    lines
}

/// `text` in the middle of a box.
#[allow(clippy::too_many_arguments)]
fn centred(ui: &mut Ui, face: Face, size: f32, x: f32, y: f32, w: f32, h: f32, c: Rgba, text: &str, spacing: f32) {
    let tw = ui.measure_spaced(face, size, text, spacing) - spacing;
    let top = ui.top_in(face, size, y, h);
    ui.spaced(face, size, x + (w - tw) / 2.0, top, c, text, spacing);
}

/// A small rounded tag; returns its width.
fn badge(ui: &mut Ui, x: f32, y: f32, text: &str, c: Rgba) -> f32 {
    let w = ui.measure_spaced(Face::MonoBold, 9.0, text, 0.8) - 0.8 + 14.0;
    ui.framed(x, y, w, 16.0, 8.0, c.fade(0.16), c.fade(0.3), 1.0);
    centred(ui, Face::MonoBold, 9.0, x, y, w, 16.0, c, text, 0.8);
    w
}

/// A button's width for `text`.
fn button_width(ui: &Ui, text: &str) -> f32 {
    ui.measure_spaced(Face::MonoBold, 10.0, text, 1.0) - 1.0 + 28.0
}

/// The card and its memory, as DXGI names them (read once).
fn adapter() -> &'static (String, u64) {
    static ADAPTER: OnceLock<(String, u64)> = OnceLock::new();
    ADAPTER.get_or_init(|| super::host().and_then(|h| h.adapter_name()).unwrap_or_default())
}

/// A card's name without its maker's words.
fn short_adapter(name: &str) -> &str {
    ["NVIDIA GeForce ", "NVIDIA ", "AMD ", "Intel(R) "].iter().find_map(|p| name.strip_prefix(p)).unwrap_or(name).trim()
}

impl Menu {
    /// How a row's control looks.
    fn kind(ui: &Ui, id: usize) -> Kind {
        let Some(item) = ITEMS.get(id) else { return Kind::Button };
        if item.var == BINDS {
            return Kind::Button;
        }
        if is_switch(item) {
            return Kind::Switch;
        }
        let n = item.values.len();
        if n <= 5 {
            let w = (CW - 28.0 - 6.0 * (n as f32 - 1.0)) / n as f32;
            if item.values.iter().all(|v| ui.measure(Face::MonoBold, 11.0, v.1) + 16.0 <= w) {
                return Kind::Segments;
            }
        }
        Kind::Stepper
    }

    fn height(ui: &Ui, id: usize) -> f32 {
        if Self::kind(ui, id) == Kind::Segments { 80.0 } else { 52.0 }
    }

    fn hovered(&self, hit: Hit) -> bool {
        self.hover == Some(hit)
    }

    /// Adds the menu to `ui`, in the middle of a picture of `size`, and keeps where its parts are
    /// for the mouse.
    pub(super) fn build(&mut self, ui: &mut Ui, (sw, sh): (u32, u32)) {
        self.built = Instant::now();
        let first = ui.insts.len();
        let mut hits = Vec::new();
        ui.framed(0.0, 0.0, W, H, 12.0, colour::BG, colour::BORDER, 1.0);
        self.rail(ui, &mut hits);
        self.header(ui, &mut hits);
        if self.picking {
            self.pick_list(ui, &mut hits);
        } else if self.binds.is_some() {
            self.bind_list(ui, &mut hits);
        } else {
            self.list(ui, &mut hits);
        }
        self.footer(ui, &mut hits);
        let s = ui.scale;
        let ox = ((sw as f32 / s - W) / 2.0).max(0.0).round();
        let oy = ((sh as f32 / s - H) / 2.0).max(0.0).round();
        ui.shift(first, ox, oy);
        self.hits = hits
            .into_iter()
            .map(|([x, y, w, h], hit)| ([(x + ox) * s, (y + oy) * s, (x + w + ox) * s, (y + h + oy) * s], hit))
            .collect();
    }

    fn rail(&self, ui: &mut Ui, hits: &mut Vec<([f32; 4], Hit)>) {
        ui.cornered(1.0, 1.0, RAIL - 1.0, H - 2.0, [11.0, 0.0, 0.0, 11.0], colour::RAIL, Rgba::CLEAR, 0.0);
        ui.rect(RAIL - 1.0, 1.0, 1.0, H - 2.0, 0.0, colour::BORDER);
        let (x, w) = (16.0, RAIL - 32.0);
        ui.picture(Picture::Wordmark, x, 16.0, 21.0);
        let tw = ui.measure_spaced(Face::MonoBold, 9.0, "F1", 0.8) - 0.8 + 14.0;
        badge(ui, x + w - tw, 18.5, "F1", colour::CYAN);
        let cw = ui.spaced(Face::Mono, 10.0, x, 46.0, colour::DIM, "SETTINGS", 1.5);
        let build = fit(ui, Face::Mono, 10.0, env!("MIRANDA_BUILD"), w - cw - 8.0);
        ui.text_right(Face::Mono, 10.0, x + w, 46.0, colour::DIM, &build);
        ui.rect(x, 70.0, w, 1.0, 0.0, colour::BORDER);
        let compiling = crate::pipeline::making();
        let changed = (0..ITEMS.len()).filter(|&i| self.resettable(i) || self.defaulted[i]).count();
        let mut y = 84.0;
        for (i, section) in SECTIONS.iter().enumerate() {
            let on = i == self.section;
            let hover = self.hovered(Hit::Section(i));
            let (fill, border) = if on {
                (CYAN_DIM, colour::CYAN.fade(0.35))
            } else if hover {
                (colour::SURFACE.fade(0.7), Rgba::CLEAR)
            } else {
                (Rgba::CLEAR, Rgba::CLEAR)
            };
            ui.framed(x, y, w, 34.0, 8.0, fill, border, 1.0);
            let mark = match i {
                HUD_SECTION => Some(("F3".to_owned(), colour::CYAN)),
                ADVANCED_SECTION if compiling > 0 => Some((super::hud::grouped(compiling), colour::AMBER)),
                CHANGED_SECTION if changed > 0 => Some((changed.to_string(), colour::MUTED)),
                _ => None,
            };
            let dot = match &mark {
                Some((_, c)) if i == ADVANCED_SECTION => *c,
                _ if on => colour::CYAN,
                _ => colour::DIM,
            };
            ui.rect(x + 12.0, y + 14.0, 6.0, 6.0, 3.0, dot);
            let face = if on { Face::SansSemi } else { Face::Sans };
            let top = ui.top_in(face, 12.0, y, 34.0);
            ui.text(face, 12.0, x + 28.0, top, if on || hover { colour::TEXT } else { colour::MUTED }, section.title);
            if let Some((t, c)) = mark {
                let top = ui.top_in(Face::Mono, 9.0, y, 34.0);
                ui.text_right(Face::Mono, 9.0, x + w - 12.0, top, c, &t);
            }
            hits.push(([x, y, w, 34.0], Hit::Section(i)));
            y += 38.0;
        }
        // The preload, and above it what this PC is.
        let by = H - 16.0 - 30.0;
        let focus = self.at == ITEMS.len() + PRELOAD;
        let hover = self.hovered(Hit::Action(PRELOAD));
        let confirm = self.note == CONFIRM_PRELOAD;
        ui.framed(
            x,
            by,
            w,
            30.0,
            8.0,
            if confirm { colour::AMBER.fade(0.14) } else { colour::SURFACE },
            if confirm {
                colour::AMBER.fade(0.6)
            } else if focus || hover {
                colour::CYAN.fade(0.45)
            } else {
                colour::BORDER
            },
            1.0,
        );
        let c = if confirm {
            colour::AMBER
        } else if focus || hover {
            colour::CYAN
        } else {
            colour::TEXT
        };
        centred(ui, Face::MonoBold, 10.0, x, by, w, 30.0, c, if confirm { "PRESS AGAIN" } else { "PRELOAD SHADERS" }, 1.0);
        hits.push(([x, by, w, 30.0], Hit::Action(PRELOAD)));
        let cy = by - 10.0 - 81.0;
        ui.framed(x, cy, w, 81.0, 8.0, colour::SURFACE, colour::BORDER, 1.0);
        let (name, memory) = adapter();
        let gb = (*memory as f64 / (1u64 << 30) as f64).round();
        let lines = [
            ("ADAPTER", short_adapter(name).to_owned(), colour::TEXT),
            ("BACKEND", if gb > 0.0 { format!("DX12 \u{b7} {gb:.0} GB") } else { "DX12".to_owned() }, colour::CYAN),
            ("CACHE", format!("{} PSOs", super::hud::grouped(crate::pipeline::host_pipelines())), colour::TEXT),
        ];
        for (k, (label, value, c)) in lines.iter().enumerate() {
            let ly = cy + 12.0 + k as f32 * 21.0;
            let lw = ui.spaced(Face::Mono, 10.0, x + 12.0, ly, colour::DIM, label, 0.8);
            let value = fit(ui, Face::Mono, 10.0, value, w - 24.0 - lw - 8.0);
            ui.text_right(Face::Mono, 10.0, x + w - 12.0, ly, *c, &value);
        }
    }

    fn header(&self, ui: &mut Ui, hits: &mut Vec<([f32; 4], Hit)>) {
        ui.cornered(RAIL, 1.0, W - RAIL - 1.0, HEAD - 1.0, [0.0, 11.0, 0.0, 0.0], colour::SURFACE.fade(0.4), Rgba::CLEAR, 0.0);
        ui.rect(RAIL, HEAD, W - RAIL - 1.0, 1.0, 0.0, colour::BORDER);
        let (title, subtitle) = if self.picking {
            ("Import save", "Saves in the game folder's Saves, newest first.")
        } else if self.binds.is_some() {
            ("Key bindings", "Enter or a click, then a key or mouse button.")
        } else {
            (SECTIONS[self.section].title, SECTIONS[self.section].subtitle)
        };
        let x = RAIL + PAD;
        ui.text(Face::SansSemi, 14.0, x, 14.0, colour::TEXT, title);
        let subtitle = fit(ui, Face::Sans, 11.0, subtitle, CW - 110.0);
        ui.text(Face::Sans, 11.0, x, 35.0, colour::MUTED, &subtitle);
        let right = W - PAD;
        let hover = self.hovered(Hit::Close);
        let cw = ui.measure_spaced(Face::Mono, 10.0, "CLOSE", 1.0) - 1.0;
        let kw = ui.measure(Face::Mono, 10.0, "Esc") + 12.0;
        let kx = right - cw - 8.0 - kw;
        ui.framed(kx, 22.0, kw, 20.0, 4.0, colour::SURFACE, if hover { colour::CYAN.fade(0.45) } else { colour::BORDER }, 1.0);
        centred(ui, Face::Mono, 10.0, kx, 22.0, kw, 20.0, colour::TEXT, "Esc", 0.0);
        let top = ui.top_in(Face::Mono, 10.0, 22.0, 20.0);
        ui.spaced(Face::Mono, 10.0, right - cw, top, if hover { colour::TEXT } else { colour::MUTED }, "CLOSE", 1.0);
        hits.push(([kx - 4.0, 16.0, right - kx + 8.0, 32.0], Hit::Close));
    }

    /// The section's rows, as many as fit from `first`, which follows the row picked.
    fn list(&mut self, ui: &mut Ui, hits: &mut Vec<([f32; 4], Hit)>) {
        let rows = self.rows();
        let bottom = if self.banner(ui, hits) { LIST_BOTTOM - BANNER - GAP } else { LIST_BOTTOM };
        if rows.is_empty() {
            ui.text(Face::Sans, 12.0, CX, LIST_TOP + 6.0, colour::MUTED, "Nothing yet: the settings file sets none of these.");
            return;
        }
        let heights: Vec<f32> = rows.iter().map(|&r| Self::height(ui, r)).collect();
        let span = |a: usize, b: usize| heights[a..b].iter().sum::<f32>() + GAP * b.saturating_sub(a + 1) as f32;
        let room = bottom - LIST_TOP;
        if let Some(at) = rows.iter().position(|&r| r == self.at) {
            self.first = self.first.min(at);
            while self.first < at && span(self.first, at + 1) > room {
                self.first += 1;
            }
        }
        self.first = self.first.min(rows.len().saturating_sub(1));
        while self.first > 0 && span(self.first - 1, rows.len()) <= room {
            self.first -= 1;
        }
        let mut y = LIST_TOP;
        let mut last = self.first;
        for (k, &id) in rows.iter().enumerate().skip(self.first) {
            if y + heights[k] > bottom + 0.5 {
                break;
            }
            self.row(ui, hits, id, y, heights[k]);
            y += heights[k] + GAP;
            last = k + 1;
        }
        if self.first > 0 || last < rows.len() {
            let (x, n) = (W - 11.0, rows.len() as f32);
            ui.rect(x, LIST_TOP, 3.0, room, 1.5, colour::BORDER);
            let (t0, t1) = (LIST_TOP + room * self.first as f32 / n, LIST_TOP + room * last as f32 / n);
            ui.rect(x, t0, 3.0, t1 - t0, 1.5, colour::MUTED.fade(0.6));
        }
    }

    /// The line over the footer while settings wait for a restart; whether it is shown.
    fn banner(&self, ui: &mut Ui, hits: &mut Vec<([f32; 4], Hit)>) -> bool {
        let pending = self.pending();
        if pending.is_empty() {
            return false;
        }
        let y = LIST_BOTTOM - BANNER;
        let hover = self.hovered(Hit::Action(SAVE_RESTART));
        ui.framed(CX, y, CW, BANNER, 8.0, colour::AMBER.fade(if hover { 0.2 } else { 0.12 }), colour::AMBER.fade(0.45), 1.0);
        ui.rect(CX + 12.0, y + BANNER / 2.0 - 3.0, 6.0, 6.0, 3.0, colour::AMBER);
        let action = "APPLY & RESTART \u{2192}";
        let aw = ui.measure_spaced(Face::MonoBold, 10.0, action, 1.0);
        let n = pending.len();
        let names: Vec<&str> = pending.iter().map(|&i| ITEMS[i].label).collect();
        let text = format!("{n} {} for a restart: {}", if n == 1 { "change waits" } else { "changes wait" }, names.join(", "));
        let text = fit(ui, Face::Sans, 12.0, &text, CW - 28.0 - aw - 16.0);
        let top = ui.top_in(Face::Sans, 12.0, y, BANNER);
        ui.text(Face::Sans, 12.0, CX + 26.0, top, colour::TEXT, &text);
        let top = ui.top_in(Face::MonoBold, 10.0, y, BANNER);
        ui.spaced(Face::MonoBold, 10.0, CX + CW - 12.0 - aw, top, colour::AMBER, action, 1.0);
        hits.push(([CX, y, CW, BANNER], Hit::Action(SAVE_RESTART)));
        true
    }

    /// One row: a card with its name, what it is, and its control.
    fn row(&self, ui: &mut Ui, hits: &mut Vec<([f32; 4], Hit)>, id: usize, y: f32, h: f32) {
        let focus = self.at == id;
        let hover = matches!(self.hover, Some(Hit::Row(r) | Hit::Value(r, _) | Hit::Step(r, _) | Hit::Reset(r)) if r == id);
        let kind = Self::kind(ui, id);
        ui.framed(
            CX,
            y,
            CW,
            h,
            8.0,
            if hover { colour::SURFACE_HOVER } else { colour::SURFACE },
            if focus { colour::CYAN.fade(0.5) } else { colour::BORDER },
            1.0,
        );
        hits.push(([CX, y, CW, h], Hit::Row(id)));
        let item = ITEMS.get(id);
        let label = item.map_or_else(|| ACTIONS[id - ITEMS.len()], |i| i.label);
        let lx = CX + 14.0;
        let face = if kind == Kind::Segments { Face::SansSemi } else { Face::Sans };
        let ly = if kind == Kind::Segments { y + 11.0 } else { y + 9.0 };
        let lw = ui.text(face, 12.0, lx, ly, colour::TEXT, label);
        let by = ly + (ui.line_height(face, 12.0) - 16.0) / 2.0;
        if let Some(item) = item {
            if live(item) {
                badge(ui, lx + lw + 8.0, by, "INSTANT", colour::EMERALD);
            } else if self.defaulted[id] {
                badge(ui, lx + lw + 8.0, by, "DEFAULT AT NEXT START", colour::AMBER);
            } else if self.values[id] != self.launched[id] && item.var != BINDS {
                badge(ui, lx + lw + 8.0, by, "NEXT START", colour::AMBER);
            }
        }
        // The control's width, for the line under the name.
        let control = match kind {
            Kind::Switch => 36.0,
            Kind::Stepper => 200.0,
            Kind::Segments => 0.0,
            Kind::Button => button_width(ui, self.button_text(id)),
        };
        if kind != Kind::Segments {
            let reset = if self.resettable(id) { 60.0 } else { 0.0 };
            let room = CW - 28.0 - control - 16.0 - reset;
            match item {
                Some(i) if i.sub.is_empty() => {
                    let var = fit(ui, Face::Mono, 10.0, i.var, room);
                    ui.text(Face::Mono, 10.0, lx, y + 28.0, colour::DIM, &var);
                }
                Some(i) => {
                    let sub = fit(ui, Face::Sans, 11.0, i.sub, room);
                    ui.text(Face::Sans, 11.0, lx, y + 27.0, colour::MUTED, &sub);
                }
                None => {
                    let about = ACTION_ABOUT[id - ITEMS.len()].split(". ").next().unwrap_or("");
                    let about = fit(ui, Face::Sans, 11.0, about.trim_end_matches('.'), room);
                    ui.text(Face::Sans, 11.0, lx, y + 27.0, colour::MUTED, &about);
                }
            }
        }
        let right = CX + CW - 14.0;
        if self.resettable(id) {
            // RESET: left of the control, or on the name's line over a row of values.
            let rw = ui.measure_spaced(Face::MonoBold, 9.0, "RESET", 0.8) - 0.8 + 12.0;
            let (rx, ry) = match kind {
                Kind::Segments => (right - rw, ly - 1.0),
                _ => (right - control - 10.0 - rw, y + (h - 18.0) / 2.0),
            };
            let hover = self.hovered(Hit::Reset(id));
            ui.framed(rx, ry, rw, 18.0, 5.0, colour::SURFACE, if hover { colour::CYAN.fade(0.45) } else { colour::BORDER }, 1.0);
            centred(ui, Face::MonoBold, 9.0, rx, ry, rw, 18.0, if hover { colour::CYAN } else { colour::DIM }, "RESET", 0.8);
            hits.push(([rx, ry, rw, 18.0], Hit::Reset(id)));
        }
        match kind {
            Kind::Switch => {
                let item = &ITEMS[id];
                let on = index_of(item, &self.values[id]).is_some_and(|v| item.values[v].1 == "On");
                let (tx, ty) = (right - 36.0, y + (h - 20.0) / 2.0);
                ui.rect(tx, ty, 36.0, 20.0, 10.0, if on { colour::CYAN.fade(0.85) } else { Rgba([1.0, 1.0, 1.0, 0.1]) });
                ui.rect(tx + if on { 18.0 } else { 2.0 }, ty + 2.0, 16.0, 16.0, 8.0, colour::TEXT);
            }
            Kind::Stepper => {
                let item = &ITEMS[id];
                let (bw, bx, by) = (200.0, right - 200.0, y + (h - 28.0) / 2.0);
                ui.framed(bx, by, bw, 28.0, 6.0, FIELD, if focus { colour::CYAN.fade(0.5) } else { colour::BORDER }, 1.0);
                for (step, ax, arrow) in [(-1, bx, "<"), (1, bx + bw - 32.0, ">")] {
                    let c = if self.hovered(Hit::Step(id, step)) { colour::CYAN } else { colour::MUTED };
                    centred(ui, Face::MonoBold, 11.0, ax, by, 32.0, 28.0, c, arrow, 0.0);
                    hits.push(([ax, by, 32.0, 28.0], Hit::Step(id, step)));
                }
                let value = fit(ui, Face::MonoBold, 11.0, &shown_value(item, &self.values[id]), bw - 64.0);
                centred(ui, Face::MonoBold, 11.0, bx, by, bw, 28.0, if focus { colour::CYAN } else { colour::TEXT }, &value, 0.0);
            }
            Kind::Segments => {
                let item = &ITEMS[id];
                let n = item.values.len();
                let pw = (CW - 28.0 - 6.0 * (n as f32 - 1.0)) / n as f32;
                let now = index_of(item, &self.values[id]);
                for (v, (_, label)) in item.values.iter().enumerate() {
                    let (px, py) = (lx + v as f32 * (pw + 6.0), y + 37.0);
                    let active = now == Some(v);
                    let hover = self.hovered(Hit::Value(id, v));
                    ui.framed(
                        px,
                        py,
                        pw,
                        30.0,
                        6.0,
                        if active { CYAN_DIM } else { FIELD },
                        if active { colour::CYAN.fade(0.5) } else { colour::BORDER },
                        1.0,
                    );
                    let (face, c) = if active {
                        (Face::MonoBold, colour::CYAN)
                    } else {
                        (Face::Mono, if hover { colour::TEXT } else { colour::MUTED })
                    };
                    centred(ui, face, 11.0, px, py, pw, 30.0, c, label, 0.0);
                    hits.push(([px, py, pw, 30.0], Hit::Value(id, v)));
                }
            }
            Kind::Button => {
                let text = self.button_text(id);
                let bw = button_width(ui, text);
                let (bx, by) = (right - bw, y + (h - 28.0) / 2.0);
                let lit = focus || hover;
                ui.framed(bx, by, bw, 28.0, 8.0, colour::SURFACE, if lit { colour::CYAN.fade(0.45) } else { colour::BORDER }, 1.0);
                centred(ui, Face::MonoBold, 10.0, bx, by, bw, 28.0, if lit { colour::CYAN } else { colour::TEXT }, text, 1.0);
            }
        }
    }

    fn button_text(&self, id: usize) -> &'static str {
        match id.checked_sub(ITEMS.len()) {
            Some(EXPORT) => "EXPORT",
            Some(IMPORT) => "CHOOSE",
            _ => "OPEN",
        }
    }

    /// A row of one of the lists (bindings, saves): its card; whether it is picked.
    fn line(&self, ui: &mut Ui, hits: &mut Vec<([f32; 4], Hit)>, y: f32, focus: bool, hit: Hit) {
        let hover = self.hovered(hit);
        ui.framed(
            CX,
            y,
            CW,
            LINE,
            6.0,
            if hover { colour::SURFACE_HOVER } else { colour::SURFACE },
            if focus { colour::CYAN.fade(0.5) } else { colour::BORDER },
            1.0,
        );
        hits.push(([CX, y, CW, LINE], hit));
    }

    /// The first of `total` rows shown, `fit` at a time, with row `at` among them.
    fn window(at: usize, total: usize, fit: usize) -> usize {
        at.saturating_sub(fit / 2).min(total.saturating_sub(fit))
    }

    fn bind_list(&self, ui: &mut Ui, hits: &mut Vec<([f32; 4], Hit)>) {
        let Some(b) = &self.binds else { return };
        let total = binds::ROWS.len() + 1;
        let shown = ((LIST_BOTTOM - LIST_TOP + LINE_GAP) / (LINE + LINE_GAP)) as usize;
        let first = Self::window(b.at, total, shown);
        for (k, row) in (first..(first + shown).min(total)).enumerate() {
            let y = LIST_TOP + k as f32 * (LINE + LINE_GAP);
            let focus = row == b.at;
            self.line(ui, hits, y, focus, Hit::Bind(row));
            let top = ui.top_in(Face::Sans, 12.0, y, LINE);
            let Some((name, label)) = binds::ROWS.get(row) else {
                ui.text(Face::Sans, 12.0, CX + 12.0, top, if focus { colour::CYAN } else { colour::MUTED }, "\u{2190} Back to settings");
                continue;
            };
            ui.text(Face::Sans, 12.0, CX + 12.0, top, colour::TEXT, label);
            let waiting = focus && b.waiting.is_some();
            let value = if waiting {
                "Press a key\u{2026}".to_owned()
            } else {
                let v = b.value(name);
                if v.is_empty() { "None".to_owned() } else { v }
            };
            let kw = ui.measure(Face::MonoBold, 11.0, &value) + 16.0;
            let mut kx = CX + CW - 8.0 - kw;
            if *name == binds::SENSITIVITY {
                kx -= 28.0;
                for (step, ax, sign) in [(-1, kx - 28.0, "-"), (1, CX + CW - 8.0 - 22.0, "+")] {
                    let hover = self.hovered(Hit::Sense(step));
                    ui.framed(ax, y + 5.0, 22.0, LINE - 10.0, 4.0, FIELD, if hover { colour::CYAN.fade(0.45) } else { colour::BORDER }, 1.0);
                    centred(ui, Face::MonoBold, 11.0, ax, y + 5.0, 22.0, LINE - 10.0, if hover { colour::CYAN } else { colour::MUTED }, sign, 0.0);
                    hits.push(([ax, y + 3.0, 22.0, LINE - 6.0], Hit::Sense(step)));
                }
            }
            let rim = if waiting { colour::AMBER.fade(0.5) } else { colour::BORDER };
            ui.framed(kx, y + 5.0, kw, LINE - 10.0, 4.0, FIELD, rim, 1.0);
            let c = if waiting {
                colour::AMBER
            } else if focus {
                colour::CYAN
            } else {
                colour::TEXT
            };
            centred(ui, Face::MonoBold, 11.0, kx, y + 5.0, kw, LINE - 10.0, c, &value, 0.0);
        }
    }

    fn pick_list(&self, ui: &mut Ui, hits: &mut Vec<([f32; 4], Hit)>) {
        let mut top = LIST_TOP;
        if self.imports.is_empty() {
            ui.text(Face::Sans, 12.0, CX, top + 6.0, colour::MUTED, PICK_NONE);
            top += LINE + LINE_GAP;
        }
        let total = self.imports.len() + 1;
        let shown = ((LIST_BOTTOM - top + LINE_GAP) / (LINE + LINE_GAP)) as usize;
        let first = Self::window(self.import_at, total, shown);
        let confirm = self.note == CONFIRM_IMPORT;
        for (k, row) in (first..(first + shown).min(total)).enumerate() {
            let y = top + k as f32 * (LINE + LINE_GAP);
            let focus = row == self.import_at;
            self.line(ui, hits, y, focus, Hit::Pick(row));
            let ty = ui.top_in(Face::Mono, 11.0, y, LINE);
            match self.imports.get(row) {
                Some(name) => {
                    let name = fit(ui, Face::Mono, 11.0, &shown_name(name), CW - 140.0);
                    ui.text(Face::Mono, 11.0, CX + 12.0, ty, if focus { colour::CYAN } else { colour::TEXT }, &name);
                    if focus && confirm {
                        ui.text_right(Face::MonoBold, 10.0, CX + CW - 12.0, ty, colour::AMBER, "PRESS AGAIN");
                    }
                }
                None => {
                    let ty = ui.top_in(Face::Sans, 12.0, y, LINE);
                    ui.text(Face::Sans, 12.0, CX + 12.0, ty, if focus { colour::CYAN } else { colour::MUTED }, "\u{2190} Back to settings");
                }
            }
        }
    }

    fn footer(&self, ui: &mut Ui, hits: &mut Vec<([f32; 4], Hit)>) {
        let fy = H - FOOT;
        ui.cornered(RAIL, fy, W - RAIL - 1.0, FOOT - 1.0, [0.0, 0.0, 11.0, 0.0], colour::SURFACE.fade(0.4), Rgba::CLEAR, 0.0);
        ui.rect(RAIL, fy, W - RAIL - 1.0, 1.0, 0.0, colour::BORDER);
        let said = !self.note.is_empty();
        ui.rect(CX, fy + 19.0, 6.0, 6.0, 3.0, if said { colour::AMBER } else { colour::CYAN });
        let lines = wrap(ui, Face::Sans, 11.0, CW - 16.0, &self.inspector(), 3);
        for (k, l) in lines.iter().enumerate() {
            ui.text(Face::Sans, 11.0, CX + 16.0, fy + 14.0 + k as f32 * 15.0, if said { colour::TEXT } else { colour::MUTED }, l);
        }
        let by = H - 14.0 - 28.0;
        let mut button = |ui: &mut Ui, x: f32, action: usize, text: &str, primary: bool| {
            let w = button_width(ui, text);
            let lit = self.at == ITEMS.len() + action || self.hovered(Hit::Action(action));
            let (fill, rim, c) = if primary {
                (if lit { colour::CYAN.fade(0.25) } else { CYAN_DIM }, colour::CYAN, colour::CYAN)
            } else if lit {
                (colour::SURFACE, colour::CYAN.fade(0.45), colour::CYAN)
            } else {
                (colour::SURFACE, colour::BORDER, if action == RESET { colour::MUTED } else { colour::TEXT })
            };
            ui.framed(x, by, w, 28.0, 8.0, fill, rim, 1.0);
            centred(ui, Face::MonoBold, 10.0, x, by, w, 28.0, c, text, 1.0);
            hits.push(([x, by, w, 28.0], Hit::Action(action)));
            w
        };
        button(ui, CX, RESET, "RESTORE DEFAULTS", false);
        let apply = button_width(ui, "APPLY & RESTART");
        let save = button_width(ui, "SAVE PROFILE");
        button(ui, CX + CW - apply, SAVE_RESTART, "APPLY & RESTART", true);
        button(ui, CX + CW - apply - 8.0 - save, SAVE, "SAVE PROFILE", false);
    }
}

/// The mouse and keyboard bindings (`bindings.ini`, F1's Mouse and keyboard) as Key bindings
/// edits them: a line's keys replaced by the one pressed, written at once.
mod binds {
    use std::path::PathBuf;
    use std::sync::atomic::Ordering::Relaxed;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

    pub(super) const SENSITIVITY: &str = "Sensitivity";
    /// The keys of the driving lines when the file has none (as in the input module).
    const DRIVE_DEFAULTS: [(&str, &str); 5] =
        [("DriveAccelerate", "W"), ("DriveBrake", "S"), ("Horn", "E"), ("Handbrake", "SPACE"), ("DriveToggle", "F5")];
    /// The name in the file, and on the row.
    pub(super) const ROWS: [(&str, &str); 26] = [
        ("MoveUp", "Move forward"),
        ("MoveDown", "Move back"),
        ("MoveLeft", "Move left"),
        ("MoveRight", "Move right"),
        ("RT", "RT (shoot, accelerate)"),
        ("LT", "LT (aim, brake)"),
        ("A", "A (confirm)"),
        ("B", "B (back)"),
        ("X", "X"),
        ("Y", "Y (car in or out)"),
        ("LB", "LB"),
        ("RB", "RB"),
        ("LS", "Left stick click"),
        ("RS", "Right stick click"),
        ("Menu", "Menu"),
        ("View", "View"),
        ("DpadUp", "D-pad up"),
        ("DpadDown", "D-pad down"),
        ("DpadLeft", "D-pad left"),
        ("DpadRight", "D-pad right"),
        ("DriveAccelerate", "Driving: accelerate"),
        ("DriveBrake", "Driving: brake"),
        ("Horn", "Driving: horn"),
        ("Handbrake", "Driving: handbrake"),
        ("DriveToggle", "Driving layout on/off"),
        (SENSITIVITY, "Mouse sensitivity"),
    ];

    pub(super) struct Binds {
        file: PathBuf,
        text: String,
        pub(super) at: usize,
        /// Waiting for a key: what was held when the wait began (it must be let go first).
        pub(super) waiting: Option<[bool; 256]>,
    }

    impl Binds {
        /// The file the game was started with (MIRANDA_MNK_BINDINGS), if any.
        pub(super) fn open() -> Option<Binds> {
            let file = PathBuf::from(std::env::var_os("MIRANDA_MNK_BINDINGS")?);
            let text = std::fs::read_to_string(&file).ok()?;
            Some(Binds { file, text, at: 0, waiting: None })
        }

        #[cfg(test)]
        pub(super) fn of(text: &str) -> Binds {
            Binds { file: PathBuf::new(), text: text.to_owned(), at: 0, waiting: None }
        }

        /// What the file sets `name` to, upper case; a driving line the file leaves out has its
        /// default (the input module's), anything else "" if nothing.
        pub(super) fn value(&self, name: &str) -> String {
            let set = self.text.lines().find_map(|l| setting(l, name)).map(|v| v.trim().to_ascii_uppercase());
            set.unwrap_or_else(|| {
                DRIVE_DEFAULTS
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(name))
                    .map_or_else(String::new, |(_, k)| (*k).to_owned())
            })
        }

        /// `name` set to `value` (its first line replaced, others of it dropped), written.
        pub(super) fn set(&mut self, name: &str, value: &str) -> bool {
            self.text = with(&self.text, name, value);
            let written = std::fs::write(&self.file, &self.text).is_ok();
            if written {
                crate::MNK_BINDINGS_CHANGED.fetch_add(1, Relaxed);
            }
            written
        }

        /// The sensitivity a step up or down (0.015 each), written; the new value.
        pub(super) fn sensitivity(&mut self, step: isize) -> Option<String> {
            let now = self
                .value(SENSITIVITY)
                .parse::<f32>()
                .ok()
                .filter(|v| v.is_finite() && *v > 0.0)
                .unwrap_or(0.135);
            let next = format!("{:.3}", (now + 0.015 * step as f32).clamp(0.015, 1.5));
            self.set(SENSITIVITY, &next).then_some(next)
        }

        pub(super) fn listen(&mut self) {
            self.waiting = Some(held());
        }

        /// While waiting: a key or mouse button pressed since (not Esc, which cancels, nor F1).
        pub(super) fn heard(&mut self) -> Option<u8> {
            let was = self.waiting.as_mut()?;
            let now = held();
            let key = (1..255).find(|&vk| now[vk] && !was[vk] && !matches!(vk, 0x1B | 0x70)).map(|vk| vk as u8);
            *was = now;
            if key.is_some() {
                self.waiting = None;
            }
            key
        }
    }

    fn held() -> [bool; 256] {
        let mut down = [false; 256];
        for (vk, d) in down.iter_mut().enumerate().skip(1).take(254) {
            // SAFETY: a plain query.
            *d = unsafe { GetAsyncKeyState(vk as i32) } < 0;
        }
        down
    }

    /// The value of a `name = value` line (case aside), comments cut.
    fn setting<'a>(line: &'a str, name: &str) -> Option<&'a str> {
        let (k, v) = line.split('#').next()?.split_once('=')?;
        k.trim().eq_ignore_ascii_case(name).then_some(v)
    }

    fn with(text: &str, name: &str, value: &str) -> String {
        let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let mut out: Vec<String> = Vec::new();
        let mut done = false;
        for line in text.lines() {
            if setting(line, name).is_some() {
                if !done {
                    out.push(format!("{name} = {value}"));
                    done = true;
                }
                continue;
            }
            out.push(line.to_owned());
        }
        if !done {
            out.push(format!("{name} = {value}"));
        }
        out.join(end) + end
    }

    /// A key as the bindings file names it (what the input module reads).
    pub(super) fn name(vk: u8) -> String {
        match vk {
            b'A'..=b'Z' | b'0'..=b'9' => (vk as char).to_string(),
            1 => "Mouse1".into(),
            2 => "Mouse2".into(),
            4 => "Mouse3".into(),
            5 => "Mouse4".into(),
            6 => "Mouse5".into(),
            8 => "Backspace".into(),
            9 => "Tab".into(),
            13 => "Enter".into(),
            16 => "Shift".into(),
            17 => "Ctrl".into(),
            18 => "Alt".into(),
            32 => "Space".into(),
            37 => "Left".into(),
            38 => "Up".into(),
            39 => "Right".into(),
            40 => "Down".into(),
            0x70..=0x87 => format!("F{}", vk - 0x6F),
            _ => format!("0x{vk:02X}"),
        }
    }

    #[cfg(test)]
    pub(super) fn edited(text: &str, name: &str, value: &str) -> String {
        with(text, name, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu() -> Menu {
        Menu::with(ITEMS.iter().map(|_| String::new()).collect())
    }

    /// A mark that lands ends the warm-up; one that cannot (here, beside a
    /// file of the same name) does not: the launcher arms a new warm-up
    /// whenever no mark exists, and a restart without one would come back
    /// here for ever.
    #[test]
    fn a_mark_that_cannot_be_written_does_not_end_the_warm_up() {
        let dir = tempfile::tempdir().unwrap();
        let blocked = dir.path().join("a file");
        std::fs::write(&blocked, b"not a folder").unwrap();
        assert!(mark_written(&dir.path().join("warmed").join("mark")));
        assert!(!mark_written(&blocked.join("mark")));
    }

    #[test]
    fn a_change_is_saved_at_once_however_the_game_was_started() {
        let home = std::env::temp_dir().join(format!("miranda-menu-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        // SAFETY: no other test in this crate reads these two.
        unsafe {
            std::env::remove_var("MIRANDA_MENU_FILE");
            std::env::set_var("MIRANDA_HOME", &home);
        }
        let mut menu = menu();
        let dlss = item(DLSS).expect("in the menu");
        menu.change_and_save(dlss, 1);
        let text = std::fs::read_to_string(home.join("miranda-settings.txt")).expect("saved without a save button");
        assert!(text.contains("MIRANDA_MENU_DLSS=quality"), "{text}");
        assert!(!text.contains(BINDS), "the bindings row is never saved: {text}");
        assert_eq!(menu.note, "Saved. Applies when miranda.exe starts the game.");
        // It waits for a restart, and has a RESET; the Changed section lists it.
        assert_eq!(menu.pending(), vec![dlss]);
        assert!(menu.resettable(dlss));
        menu.show_section(CHANGED_SECTION);
        assert_eq!(menu.rows(), vec![dlss]);
        // A live setting saved does not wait.
        let fps = item("MIRANDA_FPS_LINE").unwrap();
        menu.change_and_save(fps, 1);
        assert_eq!(menu.pending(), vec![dlss]);
        // RESET takes it out of the file: the launcher's own at the next start, still waiting.
        menu.reset_row(dlss);
        let text = std::fs::read_to_string(home.join("miranda-settings.txt")).unwrap();
        assert!(!text.contains("MIRANDA_MENU_DLSS") && text.contains("MIRANDA_FPS_LINE"), "{text}");
        assert!(menu.defaulted[dlss] && !menu.resettable(dlss));
        assert_eq!(menu.pending(), vec![dlss]);
        assert_eq!(menu.rows(), vec![dlss, fps], "still listed, as reset");
        // Chosen again, it is saved again, even as the value shown.
        menu.choose_and_save(dlss, index_of(&ITEMS[dlss], &menu.values[dlss]).unwrap());
        let text = std::fs::read_to_string(home.join("miranda-settings.txt")).unwrap();
        assert!(text.contains("MIRANDA_MENU_DLSS=quality"), "{text}");
        assert!(!menu.defaulted[dlss]);
        // A HUD setting resets to the build's default at once.
        // (Not the corner or the scale: the HUD's tests place the card by them, at the same time.)
        let run = item("MIRANDA_HUD_RUN").unwrap();
        menu.choose_and_save(run, 1);
        assert!(!super::super::hud::settings().run.load(Ordering::Relaxed));
        menu.reset_row(run);
        assert_eq!(menu.values[run], "");
        assert!(!menu.defaulted[run] && !menu.pending().contains(&run));
        assert!(super::super::hud::settings().run.load(Ordering::Relaxed));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Every setting is in one section, once; every section's row is a setting or an action.
    #[test]
    fn every_setting_has_one_place() {
        for item in ITEMS {
            let n = SECTIONS.iter().flat_map(|s| s.rows).filter(|r| **r == Row::Var(item.var)).count();
            assert_eq!(n, 1, "{}", item.var);
        }
        for row in SECTIONS.iter().flat_map(|s| s.rows) {
            match *row {
                Row::Var(v) => assert!(item(v).is_some(), "{v}"),
                Row::Action(a) => assert!(a < ACTIONS.len()),
            }
        }
        // The live HUD settings are the HUD's.
        for var in super::super::hud::PARTS.iter().chain(&["MIRANDA_HUD_CORNER", "MIRANDA_UI_SCALE"]) {
            let i = item(var).expect("in the menu");
            assert!(ITEMS[i].live, "{var}");
        }
    }

    #[test]
    fn the_line_at_the_bottom_says_what_the_row_does() {
        let mut menu = menu();
        menu.at = ITEMS.len() + PRELOAD;
        assert!(menu.inspector().starts_with("Makes every shader ahead"));
        menu.at = ITEMS.len() + EXPORT;
        assert!(menu.inspector().starts_with("Makes a zip of your save"));
        menu.at = item(MFG).unwrap();
        assert_eq!(menu.inspector(), ABOUT_MFG);
        menu.at = item(S_RES).unwrap();
        assert_eq!(menu.inspector(), ABOUT_S_RES);
        // A row with neither: what it is.
        menu.at = item("MIRANDA_PANEL").unwrap();
        assert_eq!(menu.inspector(), ITEMS[menu.at].sub);
        // The mouse over a row says that row's.
        menu.hover = Some(Hit::Row(item(MFG).unwrap()));
        assert_eq!(menu.inspector(), ABOUT_MFG);
        menu.hover = None;
        // A note says itself.
        menu.note = "Saved.".to_owned();
        assert_eq!(menu.inspector(), "Saved.");
        menu.note.clear();
        // DLSS picked on where NVIDIA's files are missing (no MIRANDA_STREAMLINE_DIR in tests): said so.
        let dlss = item(DLSS).unwrap();
        menu.at = dlss;
        menu.values[dlss] = "quality".to_owned();
        assert_eq!(menu.inspector(), ABOUT_NO_DLSS);
        menu.values[dlss] = "off".to_owned();
        assert_eq!(menu.inspector(), ITEMS[dlss].sub);
        // Frame generation turned on in a run started without it (no Streamline in tests): a
        // restart is required, and the menu says so; Off needs no word.
        let fg = item(FRAMEGEN).unwrap();
        menu.at = fg;
        menu.values[fg] = "0".to_owned();
        menu.change(fg, 1);
        assert_eq!(menu.values[fg], "2");
        assert_eq!(menu.note, "Restart required to enable frame generation.");
        menu.note.clear();
        assert_eq!(menu.inspector(), ABOUT_FRAMEGEN_RESTART);
        menu.change(fg, -1);
        assert!(menu.note.is_empty());
        assert_eq!(menu.inspector(), ITEMS[fg].sub);
    }

    #[test]
    fn the_picture_row_is_the_consoles() {
        let mut menu = menu();
        let (console, x, s, dlss) = (item(CONSOLE).unwrap(), item(X_RES).unwrap(), item(S_RES).unwrap(), item(DLSS).unwrap());
        menu.show_section(1);
        "series-x".clone_into(&mut menu.values[console]);
        assert!(menu.rows().contains(&x) && !menu.rows().contains(&s));
        // down from the console: the Series X row, never the hidden one
        menu.at = console;
        assert_eq!(menu.step(1), x);
        "series-s".clone_into(&mut menu.values[console]);
        assert!(menu.rows().contains(&s) && !menu.rows().contains(&x));
        assert_eq!(menu.step(1), s);
        // up from the first row: round to the footer's last button, the preload
        assert_eq!(menu.step(-1), ITEMS.len() + PRELOAD);
        // the size and DLSS's mode follow each other on Series S
        "quality".clone_into(&mut menu.values[dlss]);
        "720".clone_into(&mut menu.values[s]);
        menu.change(s, 1);
        assert_eq!((menu.values[s].as_str(), menu.values[dlss].as_str()), ("626", "balanced"));
        menu.change(s, 1);
        assert_eq!((menu.values[s].as_str(), menu.values[dlss].as_str()), ("540", "performance"));
        menu.change(dlss, -2);
        assert_eq!((menu.values[s].as_str(), menu.values[dlss].as_str()), ("720", "quality"));
        // DLSS off is 720, and 720 leaves it off; another size turns DLSS on at its mode
        menu.change(dlss, -1);
        assert_eq!((menu.values[s].as_str(), menu.values[dlss].as_str()), ("720", "off"));
        menu.change(s, -1);
        assert_eq!((menu.values[s].as_str(), menu.values[dlss].as_str()), ("1080", "dlaa"));
        "off".clone_into(&mut menu.values[dlss]);
        "626".clone_into(&mut menu.values[s]);
        menu.change(s, -1);
        assert_eq!((menu.values[s].as_str(), menu.values[dlss].as_str()), ("720", "off"));
        menu.change(s, 2);
        assert_eq!((menu.values[s].as_str(), menu.values[dlss].as_str()), ("540", "performance"));
    }

    #[test]
    fn key_bindings_are_read_and_written() {
        let text = "# keys\r\nSensitivity = 0.135\r\nRT = Mouse1\r\nY = F # car\r\nY = G\r\n";
        let edited = binds::edited(text, "Y", "E");
        assert_eq!(edited, "# keys\r\nSensitivity = 0.135\r\nRT = Mouse1\r\nY = E\r\n");
        assert!(binds::edited("A = Shift\n", "LB", "Tab").ends_with("LB = Tab\n"));
        let b = binds::Binds::of(&edited);
        assert_eq!((b.value("rt").as_str(), b.value("Y").as_str(), b.value("LB").as_str()), ("MOUSE1", "E", ""));
        assert_eq!(
            (binds::name(b'W'), binds::name(1), binds::name(0xA2)),
            ("W".to_owned(), "Mouse1".to_owned(), "0xA2".to_owned())
        );
        assert_eq!(
            (binds::name(0x74), binds::name(0x87), binds::name(0x88)),
            ("F5".to_owned(), "F24".to_owned(), "0x88".to_owned())
        );
        // The driving lines show their defaults until the file sets them.
        assert_eq!(
            (b.value("Horn").as_str(), b.value("DriveToggle").as_str(), b.value("DriveBrake").as_str()),
            ("E", "F5", "S")
        );
        assert_eq!(binds::Binds::of("Horn = H\n").value("horn"), "H");
    }

    #[test]
    fn values_cycle_both_ways() {
        let mut menu = Menu::with(ITEMS.iter().map(|i| i.values[0].0.to_owned()).collect());
        let n = ITEMS[0].values.len();
        for _ in 0..n {
            menu.change(0, 1);
        }
        assert_eq!(menu.values[0], ITEMS[0].values[0].0);
        menu.change(0, -1);
        assert_eq!(menu.values[0], ITEMS[0].values[n - 1].0);
    }

    #[test]
    fn a_shared_save_name_is_shown_plainly() {
        assert_eq!(shown_name("save 2026-11-27 23-45-10.zip"), "save 2026-11-27 23-45-10.zip");
        let long = shown_name("Jason's boat ~ 100% [\u{e9}] and a very long name that goes on and on.zip");
        assert!(long.starts_with("Jason's boat ~ 100% [-]"), "{long}");
        assert_eq!(long.chars().count(), IMPORT_NAME);
    }

    /// Every section built: everything inside the menu's box, the box in the middle, and a
    /// click on what was drawn finds it.
    #[test]
    fn every_section_is_built_inside_its_box() {
        let (w, h) = (2560u32, 1440u32);
        let mut menu = menu();
        menu.output = (w, h);
        for section in 0..SECTIONS.len() {
            menu.show_section(section);
            // The last row picked: the list scrolls to it.
            let rows = menu.rows();
            if let Some(&last) = rows.last() {
                menu.at = last;
            }
            let mut ui = Ui::new();
            ui.begin(h, 1.0);
            menu.build(&mut ui, (w, h));
            let s = ui.scale;
            let (left, top) = (((w as f32 / s - W) / 2.0).round() * s, ((h as f32 / s - H) / 2.0).round() * s);
            for i in &ui.insts {
                assert!(
                    i.rect[0] >= left - 1.0 && i.rect[1] >= top - 1.0 && i.rect[2] <= left + W * s + 1.0 && i.rect[3] <= top + H * s + 1.0,
                    "section {section}: {:?} outside",
                    i.rect
                );
            }
            // The row picked is drawn, and a click on its middle is on it.
            if !rows.is_empty() {
                let (r, _) = menu.hits.iter().find(|(_, hit)| *hit == Hit::Row(menu.at)).expect("the row picked is drawn");
                let hit = menu.hit_at(((r[0] + r[2]) / 2.0, r[1] + 4.0));
                assert!(matches!(hit, Some(Hit::Row(id)) if id == menu.at), "{hit:?}");
            }
            // Each section's button is on the rail.
            for k in 0..SECTIONS.len() {
                assert!(menu.hits.iter().any(|(_, hit)| *hit == Hit::Section(k)));
            }
        }
        // A click on a section's button shows it.
        let (r, _) = *menu.hits.iter().find(|(_, hit)| *hit == Hit::Section(2)).unwrap();
        menu.click(menu.hit_at((r[0] + 5.0, r[1] + 5.0)).unwrap());
        assert_eq!(menu.section, 2);
        assert_eq!(menu.at, menu.rows()[0]);
    }

    /// The menu drawn by the card, each section in turn, read back; saved as PNGs where
    /// `MIRANDA_MENU_PNG` names one (`{section}` replaced by the section's number).
    #[test]
    fn the_menu_is_drawn_on_the_card() {
        use super::super::hud::tests::{render, save_png};
        let (w, h) = (1920u32, 1080u32);
        let mut menu = menu();
        menu.output = (w, h);
        let pages: Vec<usize> = (0..SECTIONS.len()).chain([99, 98]).collect();
        for page in pages {
            match page {
                99 => menu.binds = Some(binds::Binds::of("MoveUp = W\nRT = Mouse1\n")),
                98 => {
                    menu.binds = None;
                    menu.picking = true;
                    menu.imports = vec!["save 2026-12-07 21-04-10.zip".to_owned(), "a friend's 100% save.zip".to_owned()];
                }
                s => menu.show_section(s),
            }
            if page == 0 {
                // The mouse on a row; a change this run started without, and saved (a RESET).
                menu.hover = Some(Hit::Row(item("MIRANDA_HUD_FRAMES").unwrap()));
                menu.saved = vec!["MIRANDA_UI_SCALE".to_owned(), "MIRANDA_PANEL".to_owned()];
                let dlss = item(DLSS).unwrap();
                menu.values[dlss] = "balanced".to_owned();
            } else {
                menu.hover = None;
            }
            let mut ui = Ui::new();
            ui.begin(h, 1.0);
            menu.build(&mut ui, (w, h));
            let Some(rgb) = render(&ui, (w, h)) else {
                eprintln!("skipping the menu readback: no D3D12 device");
                return;
            };
            let px = |x: usize, y: usize| &rgb[(y * w as usize + x) * 3..][..3];
            // The rail's dark inside, the picture outside the box.
            assert!(px(560, 700).iter().all(|&c| c < 30), "the rail: {:?}", px(560, 700));
            assert_eq!(px(100, 100), [46, 56, 66], "the picture outside");
            if let Ok(path) = std::env::var("MIRANDA_MENU_PNG") {
                let name = path.replace("{section}", &page.to_string());
                // SAFETY: tests only read this variable here.
                unsafe { std::env::set_var("MIRANDA_MENU_PNG_ONE", &name) };
                save_png("MIRANDA_MENU_PNG_ONE", (w, h), &rgb);
            }
        }
    }

    #[test]
    fn long_lines_are_wrapped_and_cut() {
        let mut ui = Ui::new();
        ui.begin(1080, 1.0);
        let lines = wrap(&ui, Face::Sans, 11.0, 300.0, ABOUT_S_RES, 3);
        assert!(lines.len() <= 3 && lines.len() >= 2, "{lines:?}");
        assert!(lines.iter().all(|l| ui.measure(Face::Sans, 11.0, l) <= 300.5), "{lines:?}");
        let cut = wrap(&ui, Face::Sans, 11.0, 100.0, ABOUT_S_RES, 2);
        assert_eq!(cut.len(), 2);
        assert!(cut[1].ends_with('\u{2026}'), "{cut:?}");
        assert_eq!(fit(&ui, Face::Sans, 11.0, "short", 100.0), "short");
    }
}
