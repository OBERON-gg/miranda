//! The F3 HUD: the run's numbers in a card in a corner of the picture, as
//! the mockup lays it out (`ui`). In every build; `MIRANDA_PANEL=1` shows it
//! from the start, F3 (or the F1 menu) shows and hides it while our window
//! has the focus. F7 and F8 ask for the flushes (`crate::resource::ask_flush`)
//! whether it is shown or not.
//!
//! Costs nothing while hidden but the key's state. Shown, a frame adds its
//! time to a ring (for the lows and the bars); twice a second the numbers
//! are read again from the counters the frame-rate line keeps, and the
//! overlay builds the card again from them ([`Hud::build`]). Drawn after the
//! frame is read back for saving: saved frames are the game's own.
//!
//! Its parts ([`settings`]): the frames (fps, the bars, the lows), the
//! system (GPU, RAM, commit, shared memory), the card's memory (with the
//! pools when `MIRANDA_MEMORY_POOLS=1` counts them), the pipelines and the
//! run (console, picture, upscaler, frame generation, ray tracing, draws).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_F3, VK_F7, VK_F8};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use super::panel::{Counters, process_memory};
use super::ui::{Face, Picture, Rgba, Ui, colour, hex};

/// How often the numbers change.
const EVERY: Duration = Duration::from_millis(500);
/// Frame times kept for the lows: about 17 s at 60 fps.
const RING: usize = 1024;
/// The bars: the last frames' times.
const BARS: usize = 32;
/// The history line's columns, over the whole ring (each the longest of its frames).
const COLUMNS: usize = 128;
/// A frame over this many times the median is a hitch; hitches are counted over a minute.
const HITCH: f64 = 2.0;
const HITCHES_OVER: Duration = Duration::from_secs(60);

/// Whether it is shown now (`MIRANDA_PANEL`, F3, the menu).
pub(super) fn shown() -> &'static AtomicBool {
    static SHOWN: OnceLock<AtomicBool> = OnceLock::new();
    SHOWN.get_or_init(|| AtomicBool::new(crate::switch::on("MIRANDA_PANEL")))
}

/// What of the HUD is shown and where; the F1 menu changes them live.
pub(super) struct Settings {
    pub frames: AtomicBool,
    pub system: AtomicBool,
    pub vram: AtomicBool,
    pub pipelines: AtomicBool,
    pub run: AtomicBool,
    /// 0 top left, 1 top right, 2 bottom left, 3 bottom right.
    pub corner: AtomicU32,
    /// UI SCALE in percent.
    pub scale: AtomicU32,
    /// Bumped by every change, so the overlay builds the card again.
    pub changes: AtomicU32,
}

/// The switches, and what each turns: on unless `"0"`.
pub(super) const PARTS: [&str; 5] =
    ["MIRANDA_HUD_FRAMES", "MIRANDA_HUD_SYSTEM", "MIRANDA_HUD_VRAM", "MIRANDA_HUD_PIPELINES", "MIRANDA_HUD_RUN"];

pub(super) fn settings() -> &'static Settings {
    static SETTINGS: OnceLock<Settings> = OnceLock::new();
    SETTINGS.get_or_init(|| {
        let on = |var: &str| AtomicBool::new(std::env::var_os(var).is_none_or(|v| v != "0"));
        let corner = match std::env::var("MIRANDA_HUD_CORNER").as_deref() {
            Ok("tl") => 0,
            Ok("bl") => 2,
            Ok("br") => 3,
            _ => 1,
        };
        let scale = std::env::var("MIRANDA_UI_SCALE").ok().and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(100);
        Settings {
            frames: on(PARTS[0]),
            system: on(PARTS[1]),
            vram: on(PARTS[2]),
            pipelines: on(PARTS[3]),
            run: on(PARTS[4]),
            corner: AtomicU32::new(corner),
            scale: AtomicU32::new(scale.clamp(50, 200)),
            changes: AtomicU32::new(0),
        }
    })
}

impl Settings {
    /// Sets the setting `var` names to `value` as the menu saves it; false for another variable.
    pub(super) fn set(&self, var: &str, value: &str) -> bool {
        let flag = match var {
            "MIRANDA_HUD_FRAMES" => &self.frames,
            "MIRANDA_HUD_SYSTEM" => &self.system,
            "MIRANDA_HUD_VRAM" => &self.vram,
            "MIRANDA_HUD_PIPELINES" => &self.pipelines,
            "MIRANDA_HUD_RUN" => &self.run,
            "MIRANDA_HUD_CORNER" => {
                let c = match value {
                    "tl" => 0,
                    "bl" => 2,
                    "br" => 3,
                    _ => 1,
                };
                self.corner.store(c, Ordering::Relaxed);
                self.changes.fetch_add(1, Ordering::Relaxed);
                return true;
            }
            "MIRANDA_UI_SCALE" => {
                let s = value.trim().parse::<u32>().unwrap_or(100).clamp(50, 200);
                self.scale.store(s, Ordering::Relaxed);
                self.changes.fetch_add(1, Ordering::Relaxed);
                return true;
            }
            _ => return false,
        };
        flag.store(value != "0", Ordering::Relaxed);
        self.changes.fetch_add(1, Ordering::Relaxed);
        true
    }

    /// UI SCALE as a factor.
    pub(super) fn nudge(&self) -> f32 {
        self.scale.load(Ordering::Relaxed) as f32 / 100.0
    }
}

/// One of our windows is in front.
fn ours() -> bool {
    let mut process = 0;
    // SAFETY: plain queries; room for the answer.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut process) };
    process == std::process::id()
}

/// Keys pressed since the last look (went down), of `keys`; `down` keeps their last state.
fn went_down<const N: usize>(down: &[AtomicBool; N], keys: [u16; N]) -> [bool; N] {
    std::array::from_fn(|i| {
        // SAFETY: a plain query.
        let now = unsafe { GetAsyncKeyState(i32::from(keys[i])) } < 0;
        !down[i].swap(now, Ordering::Relaxed) && now
    })
}

/// What half a second of play said.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Data {
    pub fps: f64,
    pub ms: f64,
    /// The 99th and 99.9th percentile of frame times, as frame rates, and their times.
    pub low1: (f64, f64),
    pub low01: (f64, f64),
    /// The longest frame of the half second, in ms.
    pub longest: f64,
    /// The last frames' times, oldest first, in ms.
    pub bars: Vec<f32>,
    /// The card's busy share of a frame, its busy time, and the submitting thread's wait for it.
    pub gpu: f64,
    pub busy: f64,
    /// Bytes: the process's working set and the PC's memory; commit; the shared memory in use and its budget.
    pub ram: (u64, u64),
    pub commit: u64,
    pub shared: (u64, u64),
    /// The card's memory in use and its budget.
    pub vram: (u64, u64),
    /// The memory account's pools in the card's memory, the largest first (empty: not counted).
    pub pools: Vec<(&'static str, u64)>,
    /// Pipelines made and loaded, those still to make, and how far the current batch is.
    pub pipelines: u64,
    pub compiling: u64,
    pub batch_done: f32,
    /// The run's lines: a name and what it says.
    pub run: Vec<(&'static str, String)>,
    /// The picture's height, for the header.
    pub height: u32,
    /// The whole ring as [`COLUMNS`] columns, oldest first, and the seconds it spans.
    pub history: Vec<f32>,
    pub history_s: f64,
    /// The median frame time (ms), and the hitches in the last minute.
    pub median: f64,
    pub hitches: usize,
}

pub(super) struct Hud {
    since: Instant,
    frames: u32,
    last: Instant,
    worst: f64,
    before: Counters,
    /// Frame times in ms, `at` the next to write, `filled` how many are good.
    ring: Box<[f32; RING]>,
    at: usize,
    filled: usize,
    /// The most pipelines waiting since none were.
    batch: u64,
    /// The median frame time as last read (0: none yet), and when the hitches since were.
    median: f64,
    hitches: std::collections::VecDeque<Instant>,
    data: Option<Data>,
    /// New numbers since the overlay last built the card.
    changed: bool,
    /// The picture's size, as the overlay last drew.
    pub(super) output: (u32, u32),
}

impl Hud {
    pub(super) fn new() -> Hud {
        let now = Instant::now();
        Hud {
            since: now,
            frames: 0,
            last: now,
            worst: 0.0,
            before: Counters::default(),
            ring: Box::new([0.0; RING]),
            at: 0,
            filled: 0,
            batch: 0,
            median: 0.0,
            hitches: std::collections::VecDeque::new(),
            data: None,
            changed: false,
            output: (0, 0),
        }
    }

    /// Whether there is something to draw.
    pub(super) fn visible(&self) -> bool {
        shown().load(Ordering::Relaxed) && self.data.is_some()
    }

    /// Whether the numbers changed since the last call.
    pub(super) fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// A frame was presented; `line`: the counters go back to 0 right behind
    /// this call. (Hidden, it asks for the keys' state and no more.)
    pub(super) fn frame(&mut self, line: bool) {
        static DOWN: [AtomicBool; 3] = [const { AtomicBool::new(false) }; 3];
        let [f3, f8, f7] = went_down(&DOWN, [VK_F3, VK_F8, VK_F7]);
        if (f3 || f8 || f7) && ours() {
            if f3 {
                let now = !shown().fetch_xor(true, Ordering::Relaxed);
                // In the log, so that frame-rate lines can be told apart by it (measuring its cost).
                tracing::info!(shown = now, "F3: the HUD is {}", if now { "shown" } else { "hidden" });
            }
            if f8 {
                crate::resource::ask_flush(crate::resource::FLUSH_SOFT);
            }
            if f7 {
                crate::resource::ask_flush(crate::resource::FLUSH_HARD);
            }
        }
        if !shown().load(Ordering::Relaxed) {
            // Shown again later: from nothing, not with old numbers.
            (self.frames, self.filled, self.data, self.median) = (0, 0, None, 0.0);
            self.hitches.clear();
            return;
        }
        let now = Instant::now();
        if self.frames == 0 {
            // The first present since it was shown: the times count from here.
            (self.since, self.last, self.worst, self.before, self.frames) = (now, now, 0.0, Counters::now(), 1);
            return;
        }
        let ms = (now - self.last).as_secs_f64() * 1e3;
        self.ring[self.at] = ms as f32;
        self.at = (self.at + 1) % RING;
        self.filled = (self.filled + 1).min(RING);
        self.worst = self.worst.max(ms);
        if self.median > 0.0 && ms > HITCH * self.median {
            self.hitches.push_back(now);
        }
        self.frames += 1;
        self.last = now;
        let elapsed = now - self.since;
        if elapsed < EVERY && !(line && elapsed * 2 >= EVERY) {
            return;
        }
        let Some(host) = super::host() else { return };
        // Frames since `since`: the presents after the one it began at.
        let frames = f64::from(self.frames - 1);
        let counters = Counters::now();
        let c = counters.since(self.before, frames);
        self.before = counters;
        let frame_ms = elapsed.as_secs_f64() * 1e3 / frames;
        self.data = Some(self.read(&c, frame_ms, host));
        self.changed = true;
        (self.since, self.frames, self.worst) = (now, 1, 0.0);
    }

    /// The last `n` frame times, oldest first.
    fn recent(&self, n: usize) -> Vec<f32> {
        let n = n.min(self.filled);
        (0..n).map(|i| self.ring[(self.at + RING - n + i) % RING]).collect()
    }

    fn read(&mut self, c: &[f64; super::panel::COUNTERS], ms: f64, host: &super::Host) -> Data {
        let (working, private) = process_memory();
        let groups = host.video_memory_groups().unwrap_or_default();
        let times = self.recent(self.filled);
        let (p99, p999) = lows(&times);
        self.median = median(&times);
        while self.hitches.front().is_some_and(|t| t.elapsed() > HITCHES_OVER) {
            self.hitches.pop_front();
        }
        let idle = (c[1] / 1e3).min(ms);
        let busy = ms - idle;
        let waiting = crate::pipeline::making();
        if waiting == 0 {
            self.batch = 0;
        }
        self.batch = self.batch.max(waiting);
        let made = crate::pipeline::host_pipelines();
        let pools = if crate::memacct::on() {
            let s = crate::memacct::snapshot();
            let mut pools: Vec<(&'static str, u64)> = crate::memacct::POOLS
                .iter()
                .map(|&p| (p.name(), s.cells[p as usize][crate::memacct::Place::Card as usize].live))
                .filter(|&(_, b)| b > 0)
                .collect();
            pools.sort_by_key(|&(_, b)| std::cmp::Reverse(b));
            pools
        } else {
            Vec::new()
        };
        Data {
            fps: 1e3 / ms.max(0.001),
            ms,
            low1: (1e3 / p99.max(0.001), p99),
            low01: (1e3 / p999.max(0.001), p999),
            longest: self.worst,
            bars: self.recent(BARS),
            gpu: (busy / ms.max(0.001) * 100.0).clamp(0.0, 100.0),
            busy,
            ram: (working, total_memory()),
            commit: private,
            shared: (groups[1][1], groups[1][0]),
            vram: (groups[0][1], groups[0][0]),
            pools,
            pipelines: made,
            compiling: waiting,
            batch_done: if self.batch == 0 { 1.0 } else { 1.0 - waiting as f32 / self.batch as f32 },
            run: run_lines(c, self.output),
            height: self.output.1,
            history: columns(&times),
            history_s: times.iter().map(|&t| f64::from(t)).sum::<f64>() / 1e3,
            median: self.median,
            hitches: self.hitches.len(),
        }
    }

    /// Adds the card to `ui` for a picture of `size`.
    pub(super) fn build(&self, ui: &mut Ui, size: (u32, u32)) {
        if let Some(d) = &self.data {
            card(ui, d, settings(), size);
        }
    }
}

/// The middle of `times` (0 when none).
fn median(times: &[f32]) -> f64 {
    if times.is_empty() {
        return 0.0;
    }
    let mut sorted = times.to_vec();
    sorted.sort_by(f32::total_cmp);
    f64::from(sorted[sorted.len() / 2])
}

/// `times` as at most [`COLUMNS`] columns, each the longest of its frames (a hitch stays seen).
fn columns(times: &[f32]) -> Vec<f32> {
    let per = times.len().div_ceil(COLUMNS).max(1);
    times.chunks(per).map(|c| c.iter().copied().fold(0.0, f32::max)).collect()
}

/// The 99th and 99.9th percentile of `times` (ms); the longest when few.
fn lows(times: &[f32]) -> (f64, f64) {
    if times.is_empty() {
        return (0.0, 0.0);
    }
    let mut t = times.to_vec();
    t.sort_by(f32::total_cmp);
    // The frame below which a share `q` of them lie: of 1000, the 991st and the 1000th.
    let at = |q: f64| f64::from(t[((t.len() as f64 * q) as usize).min(t.len() - 1)]);
    (at(0.99), at(0.999))
}

/// The PC's memory in bytes.
fn total_memory() -> u64 {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: plain data the call fills in.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: a sized structure.
    unsafe { GlobalMemoryStatusEx(&mut m) };
    m.ullTotalPhys
}

/// `n` with commas: 77,025.
pub(super) fn grouped(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Bytes as GB with one decimal, or MB below a GB.
fn size_text(bytes: u64) -> (String, &'static str) {
    if bytes >= 1 << 30 {
        (format!("{:.1}", bytes as f64 / f64::from(1u32 << 30)), "GB")
    } else {
        (format!("{}", bytes >> 20), "MB")
    }
}

fn gb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / f64::from(1u32 << 30))
}

/// The run's lines (what the old panel said besides the numbers).
fn run_lines(c: &[f64; super::panel::COUNTERS], output: (u32, u32)) -> Vec<(&'static str, String)> {
    let console = match crate::console::current() {
        crate::console::Console::SeriesS => "Series S",
        crate::console::Console::SeriesX => "Series X",
    };
    let dlss = crate::streamline::upscaled_lately();
    let size = |[w, h]: [u32; 2]| format!("{w}\u{d7}{h}");
    let picture = match dlss {
        Some((_, scene, out, _)) => format!("{} \u{2192} {}", size(scene), size(out)),
        None => size([output.0, output.1]),
    };
    let upscaler = match dlss {
        Some((mode, _, _, Some(preset))) => format!("DLSS {} \u{b7} preset {preset}", mode.to_lowercase()),
        Some((mode, _, _, None)) => format!("DLSS {}", mode.to_lowercase()),
        None => "off, the game upscales".to_owned(),
    };
    let per = crate::streamline::shown_per_frame();
    let fps = f64::from(super::METER_FPS_TENTHS.load(Ordering::Relaxed)) / 10.0;
    let framegen = match per {
        0 | 1 => "off".to_owned(),
        per => format!("{per}\u{d7} \u{b7} {:.0} fps shown", fps * f64::from(per)),
    };
    let rays = std::env::var_os("MIRANDA_BVH_BUILDER").is_some_and(|v| v == "1");
    vec![
        ("Console", format!("{console} \u{b7} build {}", env!("MIRANDA_BUILD"))),
        ("Picture", picture),
        ("Upscaler", upscaler),
        ("Frame gen", framegen),
        ("Ray tracing", if rays { "on" } else { "off" }.to_owned()),
        ("Draws", format!("{} \u{b7} {} dropped", grouped(c[10] as u64), grouped(c[8] as u64))),
    ]
}

// The layout, in the mockup's pixels.
const WIDTH: f32 = 380.0;
const MARGIN: f32 = 16.0;
const PAD: f32 = 14.0;
const GAP: f32 = 10.0;
const HEADER: f32 = 45.0;
const HISTORY_H: f32 = 36.0;
/// The pools' colours, the mockup's.
const POOL_COLOURS: [u32; 10] =
    [0xF97316, 0x94A3B8, 0x3B82F6, 0x22C55E, 0x9CA3AF, 0xA855F7, 0x2BC4DB, 0xEAB308, 0xF43F5E, 0x64748B];
/// Their names' colours, lighter (the greys: the muted text).
const POOL_NAMES: [u32; 10] =
    [0xFB923C, 0x8A97A8, 0x60A5FA, 0x4ADE80, 0x8A97A8, 0xC084FC, 0x2BC4DB, 0xFACC15, 0xFB7185, 0x8A97A8];

/// The baseline of `size`-pixel text centred in a row from `y`, `h` high (by its capitals).
fn base(y: f32, h: f32, size: f32) -> f32 {
    y + (h + 0.73 * size) / 2.0
}

/// Text at a baseline.
fn at_base(ui: &mut Ui, face: Face, size: f32, x: f32, baseline: f32, c: Rgba, s: &str) -> f32 {
    let top = ui.top_for(face, size, baseline);
    ui.text(face, size, x, top, c, s)
}

/// Pieces of text one after another, ending at `right`, on one baseline.
fn right_parts(ui: &mut Ui, right: f32, baseline: f32, parts: &[(Face, f32, Rgba, &str)]) {
    let w: f32 = parts.iter().map(|&(f, s, _, t)| ui.measure(f, s, t)).sum();
    let mut x = right - w;
    for &(f, s, c, t) in parts {
        x += at_base(ui, f, s, x, baseline, c, t);
    }
}

/// A card's box.
fn panel(ui: &mut Ui, x: f32, y: f32, w: f32, h: f32) {
    ui.framed(x, y, w, h, 8.0, colour::SURFACE, colour::BORDER, 1.0);
}

/// A label and its value's pieces on one row.
fn row(ui: &mut Ui, x: f32, right: f32, y: f32, h: f32, label: &str, parts: &[(Face, f32, Rgba, &str)]) {
    let b = base(y, h, 11.0);
    at_base(ui, Face::Sans, 11.0, x, b, colour::MUTED, label);
    right_parts(ui, right, b, parts);
}

/// The whole card, its top left corner placed by `s.corner`.
fn card(ui: &mut Ui, d: &Data, s: &Settings, (sw, sh): (u32, u32)) {
    let first = ui.insts.len();
    let (x, y0) = (0.0, 0.0);
    // Cards are built down from the top first; the whole is moved into its corner at the end.
    let inner = WIDTH - 2.0 * PAD;
    let (cx, cr) = (x + PAD + 12.0, x + PAD + inner - 12.0);
    let mut y = y0 + HEADER + PAD;
    // The outer box goes first: a placeholder, its height set when known.
    let outer = ui.insts.len();
    ui.framed(x, y0, WIDTH, 100.0, 12.0, colour::BG, colour::BORDER, 1.0);
    let header_fill = hex(0x121822, 0.6);
    ui.cornered(x + 1.0, y0 + 1.0, WIDTH - 2.0, HEADER - 1.0, [11.0, 11.0, 0.0, 0.0], header_fill, Rgba::CLEAR, 0.0);
    ui.rect(x, y0 + HEADER - 1.0, WIDTH, 1.0, 0.0, colour::BORDER);
    ui.picture(Picture::Wordmark, x + 16.0, y0 + 12.0, 21.0);
    let tag = format!("DX12 \u{b7} {}P", d.height);
    let tb = base(y0, HEADER, 10.0);
    let tw = ui.measure_spaced(Face::Mono, 10.0, &tag, 0.5);
    let top = ui.top_for(Face::Mono, 10.0, tb);
    ui.spaced(Face::Mono, 10.0, x + WIDTH - 16.0 - tw, top, colour::MUTED, &tag, 0.5);
    ui.rect(x + WIDTH - 16.0 - tw - 14.0, y0 + HEADER / 2.0 - 3.0, 6.0, 6.0, 3.0, colour::CYAN);

    let on = |f: &AtomicBool| f.load(Ordering::Relaxed);
    if on(&s.frames) {
        let h = 10.0 + 24.0 + 8.0 + 12.0 + 4.0 + 40.0 + 8.0 + 3.0 * 16.0 + 2.0 * 4.0 + 8.0 + 12.0 + 4.0 + HISTORY_H + 10.0;
        panel(ui, x + PAD, y, inner, h);
        let mut r = y + 10.0;
        let hb = r + 19.0;
        let w = at_base(ui, Face::MonoBold, 24.0, cx, hb, colour::TEXT, &format!("{:.0}", d.fps));
        at_base(ui, Face::Mono, 11.0, cx + w + 6.0, hb, colour::MUTED, "fps");
        right_parts(ui, cr, hb, &[(Face::MonoBold, 14.0, colour::CYAN, &format!("{:.1}", d.ms)), (Face::Mono, 10.0, colour::MUTED, " ms")]);
        r += 24.0 + 8.0;
        let top_ms = bars_top(&d.bars);
        let lb = base(r, 12.0, 9.0);
        let t = ui.top_for(Face::SansSemi, 9.0, lb);
        ui.spaced(Face::SansSemi, 9.0, cx, t, colour::DIM, "FRAMETIMES", 0.45);
        right_parts(ui, cr, lb, &[(Face::Mono, 9.0, colour::DIM, &format!("{top_ms:.1} ms top"))]);
        r += 12.0 + 4.0;
        bars(ui, cx, r, cr - cx, 40.0, &d.bars, top_ms);
        r += 40.0 + 8.0;
        let col_fps = cx + (cr - cx) * 8.0 / 12.0;
        for (label, (fps, ms), warn) in [("1% low", d.low1, false), ("0.1% low", d.low01, false), ("longest", (1e3 / d.longest.max(0.001), d.longest), true)] {
            let b = base(r, 16.0, 11.0);
            at_base(ui, Face::Sans, 11.0, cx, b, colour::MUTED, label);
            let c = if warn { colour::AMBER } else { colour::CYAN };
            right_parts(ui, col_fps, b, &[(Face::Mono, 11.0, c, &format!("{fps:.0}")), (Face::Mono, 10.0, colour::DIM, " fps")]);
            let mc = if warn { colour::AMBER } else { colour::TEXT };
            right_parts(ui, cr, b, &[(Face::Mono, 11.0, mc, &format!("{ms:.1}")), (Face::Mono, 10.0, colour::DIM, " ms")]);
            r += 16.0 + 4.0;
        }
        r += 4.0;
        let lb = base(r, 12.0, 9.0);
        let t = ui.top_for(Face::SansSemi, 9.0, lb);
        ui.spaced(Face::SansSemi, 9.0, cx, t, colour::DIM, &format!("LAST {:.0} S", d.history_s), 0.45);
        let hc = if d.hitches > 0 { colour::AMBER } else { colour::DIM };
        let hitches = format!("{} {} \u{b7} 1 min", d.hitches, if d.hitches == 1 { "hitch" } else { "hitches" });
        right_parts(ui, cr, lb, &[(Face::Mono, 9.0, hc, &hitches)]);
        r += 12.0 + 4.0;
        history(ui, cx, r, cr - cx, HISTORY_H, d);
        y += h + GAP;
    }
    if on(&s.system) {
        let h = 8.0 + 4.0 * 16.0 + 3.0 * 6.0 + 8.0;
        panel(ui, x + PAD, y, inner, h);
        let mut r = y + 8.0;
        let (gpu, busy) = (format!("{:.0}%", d.gpu), format!("  {:.1}", d.busy));
        row(ui, cx, cr, r, 16.0, "GPU", &[(Face::MonoBold, 11.0, colour::CYAN, &gpu), (Face::Mono, 11.0, colour::TEXT, &busy), (Face::Mono, 10.0, colour::DIM, " ms busy")]);
        r += 22.0;
        let (ram, total) = (gb(d.ram.0), format!(" / {} GB", gb(d.ram.1)));
        row(ui, cx, cr, r, 16.0, "RAM", &[(Face::Mono, 11.0, colour::TEXT, &ram), (Face::Mono, 11.0, colour::DIM, &total)]);
        r += 22.0;
        let commit = gb(d.commit);
        row(ui, cx, cr, r, 16.0, "Commit", &[(Face::Mono, 11.0, colour::CYAN, &commit), (Face::Mono, 10.0, colour::DIM, " GB")]);
        r += 22.0;
        let (shared, budget) = (gb(d.shared.0), format!(" / {} GB", gb(d.shared.1)));
        row(ui, cx, cr, r, 16.0, "Shared", &[(Face::Mono, 11.0, colour::CYAN, &shared), (Face::Mono, 11.0, colour::DIM, &budget)]);
        y += h + GAP;
    }
    if on(&s.vram) {
        let pools = &d.pools[..d.pools.len().min(POOL_COLOURS.len())];
        let list = if pools.is_empty() { 0.0 } else { 8.0 + pools.len() as f32 * 22.0 };
        let h = 10.0 + 16.0 + 6.0 + 6.0 + list + 10.0;
        panel(ui, x + PAD, y, inner, h);
        let mut r = y + 10.0;
        let (used, budget) = (gb(d.vram.0), format!(" {}", gb(d.vram.1)));
        row(ui, cx, cr, r, 16.0, "VRAM", &[(Face::Mono, 11.0, colour::CYAN, &used), (Face::Mono, 11.0, colour::DIM, " /"), (Face::Mono, 11.0, colour::CYAN, &budget), (Face::Mono, 10.0, colour::DIM, " GB")]);
        r += 16.0 + 6.0;
        let bw = cr - cx;
        ui.rect(cx, r, bw, 6.0, 3.0, Rgba([1.0, 1.0, 1.0, 0.05]));
        let budget = d.vram.1.max(1) as f32;
        if pools.is_empty() {
            let f = (d.vram.0 as f32 / budget).clamp(0.0, 1.0);
            ui.rect(cx, r, bw * f, 6.0, 3.0, colour::CYAN);
        } else {
            let mut px = cx;
            for (i, &(_, bytes)) in pools.iter().enumerate() {
                let w = bw * (bytes as f32 / budget).clamp(0.0, 1.0);
                ui.rect(px, r, (w - 1.0).max(0.0), 6.0, 0.0, hex(POOL_COLOURS[i], 1.0));
                px += w;
            }
        }
        r += 6.0 + 8.0;
        for (i, &(name, bytes)) in pools.iter().enumerate() {
            if i > 0 {
                ui.rect(cx, r, bw, 1.0, 0.0, Rgba([1.0, 1.0, 1.0, 0.05]));
            }
            let b = base(r, 22.0, 11.0);
            ui.rect(cx, b - 4.0, 8.0, 2.0, 1.0, hex(POOL_COLOURS[i], 1.0));
            at_base(ui, Face::Sans, 11.0, cx + 16.0, b, hex(POOL_NAMES[i], 1.0), name);
            let (n, unit) = size_text(bytes);
            right_parts(ui, cr, b, &[(Face::Mono, 11.0, colour::TEXT, &format!("{n} {unit}"))]);
            r += 22.0;
        }
        y += h + GAP;
    }
    if on(&s.pipelines) {
        let h = 8.0 + 16.0 + 6.0 + 16.0 + 4.0 + 4.0 + 8.0;
        panel(ui, x + PAD, y, inner, h);
        let mut r = y + 8.0;
        let n = grouped(d.pipelines);
        row(ui, cx, cr, r, 16.0, "pipelines", &[(Face::Mono, 11.0, colour::CYAN, &n)]);
        r += 16.0 + 6.0;
        let busy = d.compiling > 0;
        let dot = if busy { colour::AMBER } else { colour::DIM };
        ui.rect(cx, r + 5.0, 6.0, 6.0, 3.0, dot);
        let b = base(r, 16.0, 11.0);
        at_base(ui, Face::Sans, 11.0, cx + 12.0, b, colour::MUTED, "compiling");
        let what = if busy { format!("{} queued", grouped(d.compiling)) } else { "none".to_owned() };
        right_parts(ui, cr, b, &[(Face::Mono, 11.0, if busy { colour::AMBER } else { colour::MUTED }, &what)]);
        r += 16.0 + 4.0;
        ui.rect(cx, r, cr - cx, 4.0, 2.0, Rgba([1.0, 1.0, 1.0, 0.05]));
        if busy {
            ui.rect(cx, r, (cr - cx) * d.batch_done.clamp(0.02, 1.0), 4.0, 2.0, colour::AMBER);
        }
        y += h + GAP;
    }
    if on(&s.run) && !d.run.is_empty() {
        let n = d.run.len() as f32;
        let h = 8.0 + n * 16.0 + (n - 1.0) * 6.0 + 8.0;
        panel(ui, x + PAD, y, inner, h);
        let mut r = y + 8.0;
        for (label, value) in &d.run {
            row(ui, cx, cr, r, 16.0, label, &[(Face::Mono, 11.0, colour::TEXT, value)]);
            r += 22.0;
        }
        y += h + GAP;
    }
    let total = y - GAP + PAD;
    // The outer box's real height.
    let bottom = ui.insts[outer].rect[1] + (total * ui.scale).round();
    ui.insts[outer].rect[3] = bottom;
    // Into the corner.
    let (pw, ph) = (sw as f32 / ui.scale, sh as f32 / ui.scale);
    let corner = s.corner.load(Ordering::Relaxed);
    let dx = if corner % 2 == 1 { pw - MARGIN - WIDTH } else { MARGIN };
    let dy = if corner >= 2 { ph - MARGIN - total } else { MARGIN };
    ui.shift(first, dx.max(0.0), dy.max(0.0));
}

/// The history line: a column for each part of the ring (its longest frame), amber where it holds
/// a hitch, and a line at the 1% low.
fn history(ui: &mut Ui, x: f32, y: f32, w: f32, h: f32, d: &Data) {
    ui.rect(x, y, w, h, 4.0, Rgba([1.0, 1.0, 1.0, 0.03]));
    if d.history.is_empty() {
        return;
    }
    let top = d.history.iter().copied().fold(0.0, f32::max).max(d.median as f32 * 1.5).max(1.0);
    let cw = w / COLUMNS as f32;
    // The newest at the right end.
    let start = x + w - cw * d.history.len() as f32;
    for (k, &ms) in d.history.iter().enumerate() {
        let bh = (ms / top * (h - 2.0)).clamp(1.0, h - 2.0);
        let hitch = d.median > 0.0 && f64::from(ms) > HITCH * d.median;
        let c = if hitch { colour::AMBER } else { colour::CYAN.fade(0.55) };
        ui.rect(start + k as f32 * cw, y + h - 1.0 - bh, cw, bh, 0.0, c);
    }
    let low = (d.low1.1 as f32 / top * (h - 2.0)).clamp(0.0, h - 2.0);
    ui.rect(x, y + h - 1.0 - low, w, 1.0, 0.0, colour::CYAN.fade(0.35));
}

/// The bars' top: twice the middle frame time, at least a 60 fps frame.
fn bars_top(times: &[f32]) -> f32 {
    if times.is_empty() {
        return 16.7;
    }
    let mut t = times.to_vec();
    t.sort_by(f32::total_cmp);
    (t[t.len() / 2] * 2.0).max(16.7)
}

/// The frame time bars, a spike (half again the middle time) in amber.
fn bars(ui: &mut Ui, x: f32, y: f32, w: f32, h: f32, times: &[f32], top: f32) {
    let mid = {
        let mut t = times.to_vec();
        t.sort_by(f32::total_cmp);
        t.get(t.len() / 2).copied().unwrap_or(0.0)
    };
    let gap = 2.0;
    let bw = (w - gap * (BARS as f32 - 1.0)) / BARS as f32;
    // The newest at the right.
    let skip = BARS.saturating_sub(times.len());
    for (i, &t) in times.iter().enumerate() {
        let f = (t / top).clamp(0.02, 1.0);
        let bh = (h - 4.0) * f;
        let c = if t > mid * 1.5 { colour::AMBER } else { colour::CYAN.fade(0.75) };
        let bx = x + (skip + i) as f32 * (bw + gap);
        ui.cornered(bx, y + h - bh, bw, bh, [1.0, 1.0, 0.0, 0.0], c, Rgba::CLEAR, 0.0);
    }
    ui.rect(x, y + h - 1.0, w, 1.0, 0.0, Rgba([1.0, 1.0, 1.0, 0.05]));
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Settings of a test's own, every part on, the card in `corner` (the shared ones are the menu's).
    fn own_settings(corner: u32) -> Settings {
        Settings {
            frames: AtomicBool::new(true),
            system: AtomicBool::new(true),
            vram: AtomicBool::new(true),
            pipelines: AtomicBool::new(true),
            run: AtomicBool::new(true),
            corner: AtomicU32::new(corner),
            scale: AtomicU32::new(100),
            changes: AtomicU32::new(0),
        }
    }

    pub(in super::super) fn sample() -> Data {
        let mut bars: Vec<f32> = (0..BARS).map(|i| 6.6 + (i % 5) as f32 * 0.4).collect();
        (bars[3], bars[24]) = (14.8, 12.9);
        Data {
            fps: 142.0,
            ms: 7.0,
            low1: (118.0, 8.5),
            low01: (94.0, 10.6),
            longest: 14.8,
            bars,
            gpu: 91.0,
            busy: 6.4,
            ram: (14_200 << 20, 32 << 30),
            commit: 20_300 << 20,
            shared: (900 << 20, 14_800 << 20),
            vram: (7_500 << 20, 13_900 << 20),
            pools: vec![("textures", 1_600 << 20), ("title memory copies", 999 << 20), ("render targets", 852 << 20), ("upload", 219 << 20)],
            pipelines: 77_025,
            compiling: 3,
            batch_done: 0.68,
            run: vec![
                ("Console", "Series X \u{b7} build 1234".to_owned()),
                ("Picture", "1706\u{d7}960 \u{2192} 2560\u{d7}1440".to_owned()),
                ("Upscaler", "DLSS quality \u{b7} preset K".to_owned()),
                ("Frame gen", "off".to_owned()),
                ("Ray tracing", "off".to_owned()),
                ("Draws", "4,210 \u{b7} 0 dropped".to_owned()),
            ],
            height: 1440,
            history: (0..128).map(|i| if i == 90 { 31.0 } else { 6.8 + (i % 7) as f32 * 0.3 }).collect(),
            history_s: 7.4,
            median: 7.0,
            hitches: 1,
        }
    }

    /// `ui` drawn by the card over a dark grey picture `w` by `h`, read back as RGB; none
    /// without a device.
    pub(in super::super) fn render(ui: &Ui, (w, h): (u32, u32)) -> Option<Vec<u8>> {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::*;
        let host = super::super::host()?;
        let format = DXGI_FORMAT_R8G8B8A8_UNORM;
        let mut pass = super::super::ui::pass::Pass::new(&host.device, format).expect("pipeline");
        let mut target = None;
        // SAFETY: test-only calls on a live device and an open list.
        unsafe {
            host.device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                        Width: u64::from(w),
                        Height: h,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        Format: format,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                    None,
                    &mut target,
                )
                .unwrap();
            let target: ID3D12Resource = target.unwrap();
            let list = host.new_list().unwrap();
            let cmds = &list.list;
            cmds.ClearRenderTargetView(host.rtv(Some(&target), None), &[0.18, 0.22, 0.26, 1.0], None);
            let t = super::super::transition;
            cmds.ResourceBarrier(&[t(&target, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_DEST)]);
            pass.record(host, 0, &list, &target, (w, h), ui).unwrap();
            cmds.ResourceBarrier(&[t(&target, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            let (buffer, footprint) = crate::capture::read_back(&host.device, cmds, &target).unwrap();
            list.close();
            host.execute(&[&list]);
            host.device.GetDeviceRemovedReason().unwrap();
            let mut mapped = std::ptr::null_mut();
            buffer.Map(0, None, Some(&mut mapped)).unwrap();
            let base = mapped.cast::<u8>().add(footprint.Offset as usize);
            let pitch = footprint.Footprint.RowPitch as usize;
            let mut rgb = Vec::with_capacity((w * h * 3) as usize);
            for y in 0..h as usize {
                let row = std::slice::from_raw_parts(base.add(y * pitch), w as usize * 4);
                rgb.extend(row.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
            }
            buffer.Unmap(0, None);
            Some(rgb)
        }
    }

    /// Saves `rgb` as a PNG where the variable `var` names one (to look at beside the mockup).
    pub(in super::super) fn save_png(var: &str, (w, h): (u32, u32), rgb: &[u8]) {
        if let Some(path) = std::env::var_os(var) {
            std::fs::write(&path, crate::capture::png(w, h, rgb)).unwrap();
            eprintln!("saved {}", std::path::Path::new(&path).display());
        }
    }

    /// The card drawn by the card over a dark grey picture, read back; saved as a
    /// PNG where `MIRANDA_HUD_PNG` names one.
    #[test]
    fn the_card_is_drawn_on_the_card() {
        let (w, h) = (1920u32, 1080u32);
        let mut ui = Ui::new();
        ui.begin(h, 1.0);
        card(&mut ui, &sample(), &own_settings(0), (w, h));
        let Some(rgb) = render(&ui, (w, h)) else {
            eprintln!("skipping the HUD readback: no D3D12 device");
            return;
        };
        let px = |x: usize, y: usize| &rgb[(y * w as usize + x) * 3..][..3];
        // Inside the card (dark), outside it (the grey picture).
        assert!(px(20, 300).iter().all(|&c| c < 30), "the card's dark box: {:?}", px(20, 300));
        assert_eq!(px(1000, 500), [46, 56, 66], "the picture outside");
        save_png("MIRANDA_HUD_PNG", (w, h), &rgb);
    }

    #[test]
    fn numbers_read_well() {
        assert_eq!(grouped(77025), "77,025");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1_000_000), "1,000,000");
        assert_eq!(size_text(999 << 20), ("999".to_owned(), "MB"));
        assert_eq!(size_text(1_600 << 20), ("1.6".to_owned(), "GB"));
    }

    #[test]
    fn the_history_keeps_every_hitch() {
        let mut t = vec![8.0f32; 1024];
        t[517] = 40.0;
        let c = columns(&t);
        assert_eq!(c.len(), COLUMNS);
        assert_eq!(c.iter().filter(|&&v| v == 40.0).count(), 1, "the hitch's column holds it");
        assert_eq!(columns(&t[..10]).len(), 10, "few frames: a column each");
        assert_eq!(median(&t), 8.0);
        assert_eq!(median(&[]), 0.0);
    }

    #[test]
    fn lows_are_the_slow_end() {
        let mut t = vec![10.0f32; 1000];
        t[17] = 40.0;
        t[400..410].fill(20.0);
        let (p99, p999) = lows(&t);
        assert_eq!(p99, 20.0, "1%: the ten 20 ms frames");
        assert_eq!(p999, 40.0, "0.1%: the one 40 ms frame");
        assert_eq!(lows(&[]), (0.0, 0.0));
    }

    #[test]
    fn the_card_sits_in_its_corner_whole() {
        for corner in 0..4 {
            let mut ui = Ui::new();
            ui.begin(1440, 1.0);
            card(&mut ui, &sample(), &own_settings(corner), (2560, 1440));
            let (l, t, r, b) = ui.insts.iter().fold((f32::MAX, f32::MAX, 0f32, 0f32), |(l, t, r, b), i| {
                (l.min(i.rect[0]), t.min(i.rect[1]), r.max(i.rect[2]), b.max(i.rect[3]))
            });
            let m = (MARGIN * ui.scale).round();
            assert!(l >= m - 1.0 && t >= m - 1.0 && r <= 2560.0 - m + 1.0 && b <= 1440.0 - m + 1.0, "corner {corner}: {l} {t} {r} {b}");
            if corner % 2 == 1 {
                assert!((r - (2560.0 - m)).abs() <= 1.0, "right edge {r}");
            }
            if corner >= 2 {
                assert!((b - (1440.0 - m)).abs() <= 1.0, "bottom edge {b}");
            }
        }
    }
}
