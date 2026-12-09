//! The start's notice and the advisor ("what limits FPS"): cards at the top
//! of the picture in the middle, drawn by the overlay (`overlay.rs`, `ui`)
//! after the frame is read back for saving (saved frames and the frame
//! recorder see the title's own). And the counters the F3 HUD (`hud.rs`)
//! reads, as the advisor does.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::ui::{Face, Ui, colour};

/// How often the numbers change.
const EVERY: Duration = Duration::from_millis(500);

/// The counters read for it. They grow, and go back to 0 with the frame-rate
/// line (right behind a look of ours).
#[derive(Clone, Copy, Default)]
pub(super) struct Counters([u64; COUNTERS]);

pub(super) const COUNTERS: usize = 11;

impl Counters {
    pub(super) fn now() -> Counters {
        use super::{CARD_CLOCK_US, COPY_BACK, PREPARING};
        #[cfg(feature = "diagnostics")]
        let recording = crate::copystat::peek(crate::copystat::C::RecordNs);
        #[cfg(not(feature = "diagnostics"))]
        let recording = 0;
        let get = |a: &std::sync::atomic::AtomicU64| a.load(Ordering::Relaxed);
        Counters([
            super::worked(),
            get(&CARD_CLOCK_US[0]),
            get(&CARD_CLOCK_US[1]),
            get(&CARD_CLOCK_US[2]),
            get(&PREPARING[3]),
            get(&COPY_BACK[0]),
            get(&COPY_BACK[1]),
            get(&crate::shadow::CARD_STATS[0]),
            crate::draw::dropped_now(),
            recording,
            crate::draw::drawn(),
        ])
    }

    /// What came since `before`, per frame.
    pub(super) fn since(self, before: Counters, frames: f64) -> [f64; COUNTERS] {
        let mut out = [0.0; COUNTERS];
        for (i, out) in out.iter_mut().enumerate() {
            let (was, is) = (before.0[i], self.0[i]);
            *out = if is >= was { is - was } else { is } as f64 / frames;
        }
        out
    }
}

/// The process's memory in bytes: in physical memory, and committed
/// (private bytes).
pub(super) fn process_memory() -> (u64, u64) {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS {
        cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    (c.WorkingSetSize as u64, c.PagefileUsage as u64)
}

// The cards' layout, in the mockup's pixels.
const TOP: f32 = 16.0;
const PAD: f32 = 14.0;

/// Moves what was added to `ui` from `first` on, a card `w` wide, to the top in the middle.
fn to_top_middle(ui: &mut Ui, first: usize, w: f32, (sw, _): (u32, u32)) {
    let x = ((sw as f32 / ui.scale - w) / 2.0).max(0.0).round();
    ui.shift(first, x, TOP);
}

/// How long the start's notice stays.
const NOTICE_FOR: Duration = Duration::from_secs(30);

/// What this card does for frame generation, said at the top of the picture
/// for the first [`NOTICE_FOR`] of a run (`crate::streamline::notice`); in
/// every build, nothing without a notice.
pub(super) struct Notice {
    lines: Vec<String>,
    since: Option<Instant>,
    done: bool,
}

impl Notice {
    pub(super) fn new() -> Notice {
        // The first start of a new miranda.exe says first that it restarts by itself (menu.rs).
        let warmup = super::menu::warmup_seconds().map(super::menu::warmup_notice).unwrap_or_default();
        let lines: Vec<String> = warmup.into_iter().chain(crate::streamline::notice()).collect();
        Notice { done: lines.is_empty(), lines, since: None }
    }

    /// Whether it is due; its time counts from the first frame that asks.
    pub(super) fn visible(&mut self) -> bool {
        if self.done {
            return false;
        }
        if self.since.get_or_insert_with(Instant::now).elapsed() > NOTICE_FOR {
            self.done = true;
        }
        !self.done
    }

    /// Adds the card to `ui` for a picture of `size`.
    pub(super) fn build(&self, ui: &mut Ui, size: (u32, u32)) {
        let first = ui.insts.len();
        let w = self.lines.iter().map(|l| ui.measure(Face::Mono, 11.0, l)).fold(0.0, f32::max) + 2.0 * PAD;
        let h = 2.0 * PAD + self.lines.len() as f32 * 17.0 - 3.0;
        ui.framed(0.0, 0.0, w, h, 10.0, colour::BG, colour::BORDER, 1.0);
        ui.rect(0.0, 10.0, 2.0, h - 20.0, 1.0, colour::CYAN);
        for (k, line) in self.lines.iter().enumerate() {
            ui.text(Face::Mono, 11.0, PAD, PAD - 1.0 + k as f32 * 17.0, colour::TEXT, line);
        }
        to_top_middle(ui, first, w, size);
    }
}

/// Whether the performance explainer is shown (`MIRANDA_ADVISOR=1`; the settings menu's
/// "What limits FPS" changes it).
pub(super) fn advisor_shown() -> &'static AtomicBool {
    static SHOWN: OnceLock<AtomicBool> = OnceLock::new();
    SHOWN.get_or_init(|| AtomicBool::new(crate::switch::on("MIRANDA_ADVISOR")))
}

/// What a half second of play said, for [`advice`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Sample {
    fps: f64,
    /// A frame's time, the card's busy part of it and the submitting thread's wait for the card.
    ms: f64,
    gpu_ms: f64,
    wait_ms: f64,
    /// Pipelines being made, and draws a frame skipped for want of one.
    making: u64,
    dropped: f64,
    /// Video memory in use and the budget, in GB.
    vram: f64,
    budget: f64,
    /// The frame rate cap (0: none), ray tracing, the upscaler's mode, frame generation's factor.
    cap: f64,
    rays: bool,
    dlss: Option<&'static str>,
    framegen: u32,
}

/// How much a cause weighs: what limits the frame rate, something more, or a word.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Weight {
    Limit,
    Also,
    Note,
}

/// One thing that holds the frame rate back, and what helps.
#[derive(Clone, Debug, PartialEq)]
struct Cause {
    weight: Weight,
    what: String,
    help: &'static str,
}

/// The explainer's content: the frame rate, then each cause with what helps.
#[derive(Clone, Debug, PartialEq)]
struct Advice {
    fps: f64,
    ms: f64,
    causes: Vec<Cause>,
}

/// The most causes the card names.
const CAUSES: usize = 3;

fn advice(s: &Sample) -> Advice {
    let mut causes = Vec::new();
    let mut add = |weight, what: String, help| {
        if causes.len() < CAUSES {
            causes.push(Cause { weight, what, help });
        }
    };
    let capped = s.cap > 0.0 && s.fps >= s.cap * 0.95;
    let gpu = s.gpu_ms >= s.ms * 0.85 || s.wait_ms >= s.ms * 0.25;
    if capped {
        add(Weight::Limit, format!("The frame rate cap ({:.0} fps)", s.cap), "Raise the frame rate cap in F1.");
    } else if gpu {
        let help = if s.rays {
            "Turn off ray tracing in F1, or pick a lower DLSS mode."
        } else if matches!(s.dlss, Some("quality" | "dlaa") | None) {
            "Set DLSS to Balanced or Performance in F1."
        } else if s.framegen < 2 {
            "Turn on frame generation in F1."
        } else {
            "Pick a lower DLSS mode or a smaller picture."
        };
        add(Weight::Limit, format!("Your GPU is fully busy ({:.0} of every {:.0} ms)", s.gpu_ms, s.ms), help);
    } else {
        let help = if s.framegen < 2 {
            "Turn on frame generation in F1. Lower graphics will not help."
        } else {
            "Close background apps. Lower graphics will not help."
        };
        let idle = (s.ms - s.gpu_ms).max(0.0);
        add(Weight::Limit, format!("Your CPU (the GPU waits {idle:.0} of every {:.0} ms)", s.ms), help);
    }
    if s.budget > 0.0 && s.vram >= s.budget * 0.97 {
        add(
            Weight::Also,
            format!("Video memory is full ({:.1} of {:.1} GB)", s.vram, s.budget),
            "A lower DLSS mode, or close apps that use the GPU.",
        );
    }
    if s.making > 0 {
        add(
            Weight::Also,
            format!("{} shaders still compiling (stutter, missing objects)", s.making),
            "Wait, it clears by itself. Run the preload before playing.",
        );
    } else if s.dropped >= 1.0 {
        add(
            Weight::Note,
            format!("{:.0} draws skipped: their shaders cannot be converted yet", s.dropped),
            "Nothing on your side. A later build fixes these.",
        );
    }
    Advice { fps: s.fps, ms: s.ms, causes }
}

/// The advisor's card is this wide.
const ADVISOR_W: f32 = 520.0;

/// The explainer at the top in the middle (`MIRANDA_ADVISOR=1`, or F1): what limits the frame
/// rate now (shaders being made, video memory, the card, the processor or the cap) and what
/// helps, made again twice a second from the counters the HUD reads.
pub(super) struct Advisor {
    since: Instant,
    frames: u32,
    before: Counters,
    advice: Option<Advice>,
    changed: bool,
}

impl Advisor {
    pub(super) fn new() -> Advisor {
        Advisor { since: Instant::now(), frames: 0, before: Counters::default(), advice: None, changed: false }
    }

    /// Whether there is something to draw.
    pub(super) fn visible(&self) -> bool {
        advisor_shown().load(Ordering::Relaxed) && self.advice.is_some()
    }

    /// Whether the numbers changed since the last call.
    pub(super) fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// A frame was presented.
    pub(super) fn frame(&mut self) {
        if !advisor_shown().load(Ordering::Relaxed) {
            (self.frames, self.advice) = (0, None);
            return;
        }
        let now = Instant::now();
        if self.frames == 0 {
            (self.since, self.before) = (now, Counters::now());
        }
        self.frames += 1;
        let elapsed = now - self.since;
        if elapsed < EVERY || self.frames < 2 {
            return;
        }
        let Some(host) = super::host() else { return };
        let frames = f64::from(self.frames - 1);
        let counters = Counters::now();
        let c = counters.since(self.before, frames);
        self.before = counters;
        let ms = elapsed.as_secs_f64() * 1e3 / frames;
        let [budget, used, _, _] = host.video_memory().unwrap_or_default();
        let gb = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
        let dlss = crate::streamline::upscaled_lately().map(|(mode, ..)| mode);
        let dlss = dlss.and_then(|m| {
            ["quality", "balanced", "performance", "ultraperformance", "dlaa"].into_iter().find(|k| m.eq_ignore_ascii_case(k))
        });
        let cap = std::env::var("MIRANDA_MENU_FPS").ok().and_then(|v| v.parse::<f64>().ok()).filter(|&c| c < 1000.0);
        let sample = Sample {
            fps: 1e3 / ms.max(0.001),
            ms,
            gpu_ms: ms - (c[1] / 1e3).min(ms),
            wait_ms: c[3] / 1e3,
            making: crate::pipeline::making(),
            dropped: c[8],
            vram: gb(used),
            budget: gb(budget),
            cap: cap.unwrap_or(0.0),
            rays: std::env::var_os("MIRANDA_BVH_BUILDER").is_some_and(|v| v == "1"),
            dlss,
            framegen: crate::streamline::shown_per_frame(),
        };
        self.advice = Some(advice(&sample));
        self.changed = true;
        (self.since, self.frames) = (now, 1);
    }

    /// Adds the card to `ui` for a picture of `size`.
    pub(super) fn build(&self, ui: &mut Ui, size: (u32, u32)) {
        if let Some(a) = &self.advice {
            advisor_card(ui, a, size);
        }
    }
}

fn advisor_card(ui: &mut Ui, a: &Advice, size: (u32, u32)) {
    let first = ui.insts.len();
    let w = ADVISOR_W;
    let h = 2.0 * PAD + 16.0 + a.causes.len() as f32 * 44.0;
    ui.framed(0.0, 0.0, w, h, 10.0, colour::BG, colour::BORDER, 1.0);
    let top = ui.top_in(Face::Mono, 10.0, PAD, 16.0);
    ui.spaced(Face::Mono, 10.0, PAD, top, colour::DIM, "WHAT LIMITS FPS", 1.2);
    let rate = format!("{:.0} fps \u{b7} {:.1} ms", a.fps, a.ms);
    let top = ui.top_in(Face::MonoBold, 11.0, PAD, 16.0);
    ui.text_right(Face::MonoBold, 11.0, w - PAD, top, colour::TEXT, &rate);
    let mut y = PAD + 16.0;
    for cause in &a.causes {
        y += 10.0;
        let (tag, c) = match cause.weight {
            Weight::Limit => ("LIMIT", colour::AMBER),
            Weight::Also => ("ALSO", colour::CYAN),
            Weight::Note => ("NOTE", colour::MUTED),
        };
        let tw = 46.0;
        ui.framed(PAD, y + 1.0, tw, 16.0, 8.0, c.fade(0.16), c.fade(0.3), 1.0);
        let ttop = ui.top_in(Face::MonoBold, 9.0, y + 1.0, 16.0);
        let tlen = ui.measure_spaced(Face::MonoBold, 9.0, tag, 0.8) - 0.8;
        ui.spaced(Face::MonoBold, 9.0, PAD + (tw - tlen) / 2.0, ttop, c, tag, 0.8);
        let x = PAD + tw + 10.0;
        ui.text(Face::Sans, 12.0, x, y, colour::TEXT, &cause.what);
        ui.text(Face::Sans, 11.0, x, y + 17.0, colour::MUTED, &format!("Try: {}", cause.help));
        y += 34.0;
    }
    to_top_middle(ui, first, w, size);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_that_went_back_to_nothing_count_from_there() {
        let (mut a, mut b) = (Counters::default(), Counters::default());
        (a.0[0], b.0[0]) = (10, 30);
        (a.0[1], b.0[1]) = (50, 20);
        let c = b.since(a, 10.0);
        assert_eq!((c[0], c[1]), (2.0, 2.0));
    }

    #[test]
    fn the_advisor_names_what_limits_the_frame_rate() {
        let base = Sample {
            fps: 20.0,
            ms: 50.0,
            gpu_ms: 46.0,
            wait_ms: 1.0,
            budget: 10.0,
            vram: 6.0,
            rays: true,
            dlss: Some("quality"),
            ..Sample::default()
        };
        let gpu = advice(&base);
        assert!(gpu.causes[0].what.starts_with("Your GPU") && gpu.causes[0].weight == Weight::Limit, "{gpu:?}");
        assert!(gpu.causes[0].help.contains("Turn off ray tracing"), "{gpu:?}");
        let cpu = advice(&Sample { gpu_ms: 20.0, ..base });
        assert!(cpu.causes[0].what.starts_with("Your CPU") && cpu.causes[0].what.contains("waits 30"), "{cpu:?}");
        let busy = advice(&Sample { making: 40, dropped: 12.0, vram: 10.0, ..base });
        assert!(busy.causes[1].what.starts_with("Video memory") && busy.causes[2].what.starts_with("40 shaders"), "{busy:?}");
        assert_eq!(busy.causes.len(), CAUSES);
        let skipped = advice(&Sample { dropped: 47.0, ..base });
        assert!(skipped.causes[1].what.starts_with("47 draws skipped") && skipped.causes[1].weight == Weight::Note, "{skipped:?}");
        let capped = advice(&Sample { fps: 60.0, ms: 16.7, cap: 60.0, ..base });
        assert!(capped.causes[0].what.contains("cap"), "{capped:?}");
        // Every line fits the card.
        let mut ui = Ui::new();
        ui.begin(1080, 1.0);
        for a in [&gpu, &cpu, &busy, &skipped, &capped] {
            for c in &a.causes {
                let x = PAD + 56.0;
                assert!(ui.measure(Face::Sans, 12.0, &c.what) + x <= ADVISOR_W - PAD, "{}", c.what);
                assert!(ui.measure(Face::Sans, 11.0, &format!("Try: {}", c.help)) + x <= ADVISOR_W - PAD, "{}", c.help);
            }
        }
    }

    /// The FPS counter, the advisor and (lower) the notice drawn by the card, read back; saved as a
    /// PNG where `MIRANDA_CARDS_PNG` names one.
    #[test]
    fn the_cards_are_drawn_on_the_card() {
        use super::super::hud::tests::{render, save_png};
        let (w, h) = (1920u32, 1080u32);
        let a = advice(&Sample { fps: 20.0, ms: 50.0, gpu_ms: 46.0, rays: true, making: 3, budget: 10.0, vram: 9.9, ..Sample::default() });
        let notice = Notice { lines: super::super::menu::warmup_notice(20), since: None, done: false };
        let mut ui = Ui::new();
        ui.begin(h, 1.0);
        super::super::overlay::fps_pill(&mut ui, 1423, 4);
        advisor_card(&mut ui, &a, (w, h));
        let first = ui.insts.len();
        notice.build(&mut ui, (w, h));
        ui.shift(first, 0.0, 240.0);
        let Some(rgb) = render(&ui, (w, h)) else {
            eprintln!("skipping the cards' readback: no D3D12 device");
            return;
        };
        let px = |x: usize, y: usize| &rgb[(y * w as usize + x) * 3..][..3];
        assert!(px(960, 24).iter().all(|&c| c < 30), "the advisor's dark box: {:?}", px(960, 24));
        assert_eq!(px(960, 700), [46, 56, 66], "the picture under them");
        save_png("MIRANDA_CARDS_PNG", (w, h), &rgb);
    }

    /// Both cards in the middle at the top, whole.
    #[test]
    fn the_cards_sit_at_the_top_in_the_middle() {
        let a = advice(&Sample { fps: 20.0, ms: 50.0, gpu_ms: 46.0, making: 3, dropped: 2.0, ..Sample::default() });
        let notice = Notice { lines: vec!["GPU: RTX 5090".to_owned(), "DLSS FRAME GEN: ON".to_owned()], since: None, done: false };
        for build in [0, 1] {
            let mut ui = Ui::new();
            ui.begin(1440, 1.0);
            if build == 0 {
                advisor_card(&mut ui, &a, (2560, 1440));
            } else {
                notice.build(&mut ui, (2560, 1440));
            }
            let (l, t, r) = ui.insts.iter().fold((f32::MAX, f32::MAX, 0f32), |(l, t, r), i| (l.min(i.rect[0]), t.min(i.rect[1]), r.max(i.rect[2])));
            assert!((l - (2560.0 - r)).abs() <= 2.0, "centred: {l} {r}");
            assert!((t - (TOP * ui.scale).round()).abs() <= 1.0, "top: {t}");
        }
    }
}
