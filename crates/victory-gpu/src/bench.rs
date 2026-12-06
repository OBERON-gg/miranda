//! Repeatable runs for A/B measurements: the moment the world is drawn, and what is done
//! from it (every switch here is off unless set, and costs one read of a flag per frame
//! when off).
//!
//! The title's cutscenes and loading do not repeat, so whole runs differ by more than the
//! one or two milliseconds a change is tested for. A run that starts from a save, gets
//! through the menus by itself, stands still in the world for a fixed time and ends by
//! itself does repeat. The switches, one commit each:
//!
//! - `VICTORY_WORLD_MOMENT=1`: finds the moment the world is drawn and logs it once. The
//!   other switches below set this too.
//! - `VICTORY_EXIT_AFTER_WORLD_S=<seconds>`: the title ends cleanly that long after that
//!   moment (the way a closed window ends it: the suspend routines run, the pipeline cache
//!   is saved, logs are flushed), so that a run needs nobody to close it.
//! - `VICTORY_BENCH_WINDOW=<from>,<seconds>` (e.g. `30,120`): the frame times from `from`
//!   seconds after that moment to `seconds` after that are summed up in one log line at
//!   the end of the run ([`Summary`]), whatever ends it. Count from 1 or later: the frames
//!   before the moment is found are not kept.
//! - `VICTORY_WORLD_DRAWS=<n>`: draws a frame needs to count as the world (500 unless set).
//!   Measured by the warm-up start (`host/menu.rs`): the title screen and menus draw about
//!   10 a frame, loading into the world about 300, the world thousands.
//!
//! The world is "drawn" at the first of [`RUN`] frames in a row with that many draws or
//! more, so that one busy frame in a loading screen does not count.

use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Frames in a row with enough draws that count as the world.
pub(crate) const RUN: usize = 10;

/// Draws a frame needs to count as the world, unless `VICTORY_WORLD_DRAWS` says otherwise.
const WORLD_DRAWS: u64 = 500;

/// What the switches ask for.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Config {
    /// Find and log the moment the world is drawn.
    pub world: bool,
    /// Draws a frame needs to count as the world.
    pub draws: u64,
    /// End the title this long after the world is drawn.
    pub exit_after: Option<Duration>,
    /// The frame times to sum up: from this long after the world is drawn, for this long.
    pub window: Option<(Duration, Duration)>,
}

impl Config {
    /// Reads the switches through `get` (the environment, or a test's table). The second
    /// value is what to warn about: switches that were set but not understood.
    fn parse(get: impl Fn(&str) -> Option<String>) -> (Config, Vec<String>) {
        let mut notes = Vec::new();
        let set = |name: &str| get(name).filter(|v| !v.trim().is_empty());
        let mut world = set("VICTORY_WORLD_MOMENT").is_some_and(|v| v.trim() != "0");
        let draws = match set("VICTORY_WORLD_DRAWS") {
            None => WORLD_DRAWS,
            Some(v) => v.trim().parse::<u64>().ok().filter(|n| *n > 0).unwrap_or_else(|| {
                notes.push(format!("VICTORY_WORLD_DRAWS={v}: expected a number of draws above 0; {WORLD_DRAWS} used"));
                WORLD_DRAWS
            }),
        };
        let exit_after = set("VICTORY_EXIT_AFTER_WORLD_S").and_then(|v| {
            let seconds = v.trim().parse::<f64>().ok().filter(|s| s.is_finite() && *s > 0.0);
            seconds.and_then(|s| Duration::try_from_secs_f64(s).ok()).or_else(|| {
                notes.push(format!("VICTORY_EXIT_AFTER_WORLD_S={v}: expected seconds above 0; the run is not ended"));
                None
            })
        });
        let window = set("VICTORY_BENCH_WINDOW").and_then(|v| {
            let seconds = |s: &str| {
                s.trim().parse::<f64>().ok().filter(|s| s.is_finite() && *s >= 0.0).and_then(|s| Duration::try_from_secs_f64(s).ok())
            };
            let window = v.split_once(',').and_then(|(from, len)| Some((seconds(from)?, seconds(len)?)));
            window.filter(|(_, len)| !len.is_zero()).or_else(|| {
                notes.push(format!("VICTORY_BENCH_WINDOW={v}: expected <from seconds>,<seconds above 0>, e.g. 30,120; no summary"));
                None
            })
        });
        // What counts from the moment, or stops at it, needs it found.
        world |=
            exit_after.is_some() || window.is_some() || set("VICTORY_KEYS_UNTIL_WORLD").is_some();
        if let (Some(after), Some((from, len))) = (exit_after, window)
            && after < from + len
        {
            notes.push(format!(
                "VICTORY_EXIT_AFTER_WORLD_S={} ends the run before the window VICTORY_BENCH_WINDOW={},{} is over; its summary will say so",
                after.as_secs_f64(),
                from.as_secs_f64(),
                len.as_secs_f64()
            ));
        }
        (
            Config {
                world,
                draws,
                exit_after,
                window,
            },
            notes,
        )
    }

    /// Whether any switch here is set: when not, a frame does nothing more than read this.
    fn active(&self) -> bool {
        self.world || self.exit_after.is_some() || self.window.is_some()
    }
}

fn config() -> &'static Config {
    static CONFIG: OnceLock<Config> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let (config, notes) = Config::parse(|name| std::env::var(name).ok());
        for note in notes {
            tracing::warn!("{note}");
        }
        if config.active() {
            tracing::info!(
                ?config,
                "repeatable run switches (VICTORY_WORLD_MOMENT and the others of bench.rs)"
            );
        }
        config
    })
}

/// Whether any of the switches is set. Read once a frame.
pub(crate) fn enabled() -> bool {
    config().active()
}

/// Finds the first [`RUN`] frames in a row that draw `threshold` or more.
struct Detector {
    threshold: u64,
    /// The frames of the run so far: when each was presented and the time it took, in ms.
    run: Vec<(Instant, f32)>,
}

impl Detector {
    fn new(threshold: u64) -> Self {
        Detector {
            threshold,
            run: Vec::with_capacity(RUN),
        }
    }

    /// One presented frame: `at`, `ms` since the one before, `draws` recorded for it. When
    /// this frame completes a run, the run's frames (the first is the world's first).
    fn feed(&mut self, at: Instant, ms: f32, draws: u64) -> Option<Vec<(Instant, f32)>> {
        if draws < self.threshold {
            self.run.clear();
            return None;
        }
        self.run.push((at, ms));
        (self.run.len() >= RUN).then(|| std::mem::take(&mut self.run))
    }
}

/// The frame times of a window, in ms, as they are presented.
struct Window {
    /// Seconds after the world's moment where the window begins, and how long it is.
    from: f64,
    len: f64,
    intervals: Vec<f32>,
    /// A frame was presented at or after the window's end: the whole window is in.
    complete: bool,
}

impl Window {
    fn new(from: Duration, len: Duration) -> Self {
        Window {
            from: from.as_secs_f64(),
            len: len.as_secs_f64(),
            intervals: Vec::new(),
            complete: false,
        }
    }

    /// A frame presented `at` seconds after the world's moment, `ms` after the one before.
    fn add(&mut self, at: f64, ms: f32) {
        if at >= self.from + self.len {
            self.complete = true;
        } else if at >= self.from {
            self.intervals.push(ms);
        }
    }

    /// The one line that sums the window up, whether it is whole or the run ended first.
    fn line(&self, world_found: bool) -> String {
        let name = format!("world+{}s..world+{}s", self.from, self.from + self.len);
        if !world_found {
            return format!(
                "bench window summary: {name}: the world was never drawn, nothing counted"
            );
        }
        let state = if self.complete {
            "complete"
        } else {
            "INCOMPLETE (the run ended inside the window)"
        };
        match Summary::of(&self.intervals) {
            Some(s) => format!("bench window summary: {name} {state}: {s}"),
            None => format!("bench window summary: {name} {state}: no frames"),
        }
    }
}

/// What a set of frame times comes to, in ms, and how many of them were long.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Summary {
    pub frames: usize,
    pub median: f32,
    pub mean: f32,
    pub p95: f32,
    pub p99: f32,
    /// Percent of the frames over 50 ms and over 100 ms.
    pub over_50_pct: f32,
    pub over_100_pct: f32,
    pub longest: f32,
}

impl Summary {
    /// `None` for no frames. The percentiles take the frame at the rounded rank, as the
    /// per-second frame times line does (`frame_times_line` in host.rs); the median of an even
    /// count is the mean of the middle two.
    pub(crate) fn of(times: &[f32]) -> Option<Summary> {
        if times.is_empty() {
            return None;
        }
        let mut sorted = times.to_vec();
        sorted.sort_unstable_by(f32::total_cmp);
        let n = sorted.len();
        let at = |q: f32| sorted[((n - 1) as f32 * q).round() as usize];
        let pct = |ms: f32| sorted.iter().filter(|&&t| t > ms).count() as f32 * 100.0 / n as f32;
        Some(Summary {
            frames: n,
            median: if n % 2 == 1 {
                sorted[n / 2]
            } else {
                (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
            },
            mean: (sorted.iter().map(|&t| f64::from(t)).sum::<f64>() / n as f64) as f32,
            p95: at(0.95),
            p99: at(0.99),
            over_50_pct: pct(50.0),
            over_100_pct: pct(100.0),
            longest: sorted[n - 1],
        })
    }
}

impl std::fmt::Display for Summary {
    /// `key=value` words, so that a script can read them: `frames=3612 median_ms=33.2 ...`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "frames={} median_ms={:.2} mean_ms={:.2} p95_ms={:.2} p99_ms={:.2} over50_pct={:.2} over100_pct={:.2} longest_ms={:.1}",
            self.frames,
            self.median,
            self.mean,
            self.p95,
            self.p99,
            self.over_50_pct,
            self.over_100_pct,
            self.longest
        )
    }
}

struct State {
    detector: Detector,
    /// The first frame presented: where the run time in the log counts from.
    first: Instant,
    frames: u64,
    /// Draws recorded by the last frame counted, to take each frame's own.
    last_draws: u64,
    /// The first frame of the world, once found.
    world: Option<Instant>,
    /// The title was asked to end (`VICTORY_EXIT_AFTER_WORLD_S`).
    exit_sent: bool,
    /// The frame times of `VICTORY_BENCH_WINDOW`, once its line is written no more are kept.
    window: Option<Window>,
    summarised: bool,
}

impl State {
    /// Writes the window's line, once.
    fn summarise(&mut self) {
        if let Some(window) = &self.window
            && !std::mem::replace(&mut self.summarised, true)
        {
            tracing::info!(target: "victory_gpu::bench", "{}", window.line(self.world.is_some()));
        }
    }
}

/// The run ends (whatever ends it: the timed exit, a closed window, the title): writes the
/// summary of `VICTORY_BENCH_WINDOW`, if one was asked for and not yet written.
pub(crate) fn finish() {
    if !enabled() {
        return;
    }
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_mut() {
        Some(state) => state.summarise(),
        None => {
            if let Some((from, len)) = config().window {
                tracing::info!(target: "victory_gpu::bench", "{}", Window::new(from, len).line(false));
            }
        }
    }
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// A presented frame: `now`, the `interval_ms` since the one before, and the draws recorded
/// since the start. Called by the frame meter when [`enabled`].
#[inline(never)]
pub(crate) fn frame(now: Instant, interval_ms: f32, draws_ever: u64) {
    let config = config();
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let state = guard.get_or_insert_with(|| State {
        detector: Detector::new(config.draws),
        first: now,
        frames: 0,
        last_draws: 0,
        world: None,
        exit_sent: false,
        window: config.window.map(|(from, len)| Window::new(from, len)),
        summarised: false,
    });
    state.frames += 1;
    let draws = draws_ever.saturating_sub(std::mem::replace(&mut state.last_draws, draws_ever));
    if state.world.is_none()
        && let Some(run) = state.detector.feed(now, interval_ms, draws)
    {
        let at = run[0].0;
        state.world = Some(at);
        // The frames of the run belong to the window (from 0 s) too.
        if let Some(window) = &mut state.window {
            for &(when, ms) in &run {
                window.add(when.duration_since(at).as_secs_f64(), ms);
            }
        }
        crate::WORLD_DRAWN.store(true, Ordering::Release);
        tracing::info!(
            target: "victory_gpu::bench",
            "world drawn: frame {} of the run, {:.1} s after the first frame was presented; {RUN} frames in a row of {} draws or more begin here (the moment the other bench switches count from)",
            state.frames - run.len() as u64 + 1,
            at.duration_since(state.first).as_secs_f64(),
            config.draws
        );
    } else if let (Some(world), Some(window)) = (state.world, &mut state.window)
        && !state.summarised
    {
        window.add(
            now.saturating_duration_since(world).as_secs_f64(),
            interval_ms,
        );
    }
    let due = match (state.world, config.exit_after) {
        (Some(world), Some(after)) => {
            !state.exit_sent && now.saturating_duration_since(world) >= after
        }
        _ => false,
    };
    state.exit_sent |= due;
    if due {
        state.summarise();
    }
    drop(guard);
    if due {
        end_the_run(config.exit_after.unwrap_or_default());
    }
}

/// Ends the title the clean way: the hook the input and lifecycle module set, which is what a
/// closed window runs.
fn end_the_run(after: Duration) {
    tracing::info!(
        target: "victory_gpu::bench",
        "ending the run {:.1} s after the world was drawn (VICTORY_EXIT_AFTER_WORLD_S)",
        after.as_secs_f64()
    );
    match crate::EXIT_HOOK.get() {
        Some(end) => end("VICTORY_EXIT_AFTER_WORLD_S"),
        None => {
            tracing::warn!(target: "victory_gpu::bench", "nothing to end the title with (no exit hook set); the run goes on")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn table(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
        }
    }

    #[test]
    fn nothing_set_means_nothing_on() {
        let (config, notes) = Config::parse(table(&[]));
        assert_eq!(
            config,
            Config {
                world: false,
                draws: 500,
                exit_after: None,
                window: None
            }
        );
        assert!(!config.active());
        assert!(notes.is_empty());
        // Off spelled out, and empty values, are off too.
        let (config, _) = Config::parse(table(&[("VICTORY_WORLD_MOMENT", "0")]));
        assert!(!config.active());
        let (config, _) = Config::parse(table(&[("VICTORY_WORLD_MOMENT", " ")]));
        assert!(!config.active());
    }

    #[test]
    fn world_moment_and_its_draws() {
        let (config, notes) = Config::parse(table(&[
            ("VICTORY_WORLD_MOMENT", "1"),
            ("VICTORY_WORLD_DRAWS", "800"),
        ]));
        assert_eq!(
            config,
            Config {
                world: true,
                draws: 800,
                exit_after: None,
                window: None
            }
        );
        assert!(notes.is_empty());
        let (config, notes) = Config::parse(table(&[
            ("VICTORY_WORLD_MOMENT", "1"),
            ("VICTORY_WORLD_DRAWS", "lots"),
        ]));
        assert_eq!(config.draws, 500);
        assert_eq!(notes.len(), 1);
        let (config, notes) = Config::parse(table(&[("VICTORY_WORLD_DRAWS", "0")]));
        assert_eq!((config.draws, notes.len()), (500, 1));
    }

    #[test]
    fn keys_until_the_world_turn_the_moment_on() {
        let (config, _) = Config::parse(table(&[("VICTORY_KEYS_UNTIL_WORLD", "enter:3000")]));
        assert!(config.world && config.active());
    }

    #[test]
    fn exit_after_turns_the_moment_on() {
        let (config, notes) = Config::parse(table(&[("VICTORY_EXIT_AFTER_WORLD_S", "150")]));
        assert_eq!(config.exit_after, Some(Duration::from_secs(150)));
        assert!(config.world && config.active() && notes.is_empty());
        let (config, _) = Config::parse(table(&[("VICTORY_EXIT_AFTER_WORLD_S", "0.5")]));
        assert_eq!(config.exit_after, Some(Duration::from_millis(500)));
        // Nonsense is said and ignored; it does not turn anything on.
        for bad in ["0", "-3", "soon", "inf", "NaN"] {
            let (config, notes) = Config::parse(table(&[("VICTORY_EXIT_AFTER_WORLD_S", bad)]));
            assert_eq!(
                (config.exit_after, config.active(), notes.len()),
                (None, false, 1),
                "{bad}"
            );
        }
    }

    #[test]
    fn the_window_is_read_and_checked_against_the_exit() {
        let (config, notes) = Config::parse(table(&[("VICTORY_BENCH_WINDOW", "30,120")]));
        assert_eq!(
            config.window,
            Some((Duration::from_secs(30), Duration::from_secs(120)))
        );
        assert!(config.world && config.active() && notes.is_empty());
        let (config, _) = Config::parse(table(&[("VICTORY_BENCH_WINDOW", " 0 , 0.5 ")]));
        assert_eq!(
            config.window,
            Some((Duration::ZERO, Duration::from_millis(500)))
        );
        for bad in [
            "30", "30,", ",120", "30,0", "a,b", "-1,10", "30,inf", "30;120",
        ] {
            let (config, notes) = Config::parse(table(&[("VICTORY_BENCH_WINDOW", bad)]));
            assert_eq!(
                (config.window, config.active(), notes.len()),
                (None, false, 1),
                "{bad}"
            );
        }
        // An exit before the window is over is said at the start; at or after it, not.
        let early = [
            ("VICTORY_BENCH_WINDOW", "30,120"),
            ("VICTORY_EXIT_AFTER_WORLD_S", "100"),
        ];
        assert_eq!(Config::parse(table(&early)).1.len(), 1);
        let right = [
            ("VICTORY_BENCH_WINDOW", "30,120"),
            ("VICTORY_EXIT_AFTER_WORLD_S", "150"),
        ];
        assert!(Config::parse(table(&right)).1.is_empty());
    }

    #[test]
    fn a_summary_of_known_frame_times() {
        assert_eq!(Summary::of(&[]), None);
        // One frame is all of it.
        let one = Summary::of(&[120.0]).unwrap();
        assert_eq!(
            (
                one.frames,
                one.median,
                one.mean,
                one.p95,
                one.p99,
                one.longest
            ),
            (1, 120.0, 120.0, 120.0, 120.0, 120.0)
        );
        assert_eq!((one.over_50_pct, one.over_100_pct), (100.0, 100.0));
        // 1 to 100 ms, once each, in a scrambled order: median 50.5, mean 50.5; the rounded
        // rank of 0.95 of 99 is 94 (95 ms), of 0.99 is 98 (99 ms); 50 are over 50 ms, none
        // over 100 (a time must be over, not equal).
        let times: Vec<f32> = (0..100).map(|i| ((i * 37) % 100 + 1) as f32).collect();
        let s = Summary::of(&times).unwrap();
        assert_eq!(s.frames, 100);
        assert_eq!(
            (s.median, s.mean, s.p95, s.p99, s.longest),
            (50.5, 50.5, 95.0, 99.0, 100.0)
        );
        assert_eq!((s.over_50_pct, s.over_100_pct), (50.0, 0.0));
        // An odd count: the middle one. A stall shows in the tail and the longest, not the median.
        let s = Summary::of(&[33.0, 33.0, 400.0, 33.0, 34.0]).unwrap();
        assert_eq!(
            (s.median, s.longest, s.over_50_pct, s.over_100_pct),
            (33.0, 400.0, 20.0, 20.0)
        );
        assert!((s.mean - 106.6).abs() < 1e-3);
    }

    #[test]
    fn the_summary_line_has_every_number_in_words_a_script_can_read() {
        let s = Summary::of(&[30.0, 40.0, 60.0, 110.0]).unwrap();
        assert_eq!(
            s.to_string(),
            "frames=4 median_ms=50.00 mean_ms=60.00 p95_ms=110.00 p99_ms=110.00 over50_pct=50.00 over100_pct=25.00 longest_ms=110.0"
        );
    }

    #[test]
    fn only_the_frames_inside_the_window_count() {
        let mut window = Window::new(Duration::from_secs(30), Duration::from_secs(120));
        window.add(0.0, 500.0); // loading
        window.add(29.99, 500.0); // before
        assert!(window.intervals.is_empty() && !window.complete);
        window.add(30.0, 33.0); // the first instant counts
        window.add(100.0, 34.0);
        window.add(149.99, 35.0);
        assert_eq!(
            (window.intervals.clone(), window.complete),
            (vec![33.0, 34.0, 35.0], false)
        );
        window.add(150.0, 900.0); // the end does not, and it closes the window
        window.add(160.0, 900.0);
        assert_eq!((window.intervals.len(), window.complete), (3, true));
        let line = window.line(true);
        assert!(
            line.starts_with(
                "bench window summary: world+30s..world+150s complete: frames=3 median_ms=34.00"
            ),
            "{line}"
        );
    }

    #[test]
    fn a_window_cut_short_or_never_reached_says_so() {
        let mut window = Window::new(Duration::from_secs(30), Duration::from_secs(120));
        assert!(window.line(false).contains("the world was never drawn"));
        assert!(window.line(true).ends_with("no frames"));
        window.add(31.0, 33.0);
        let line = window.line(true);
        assert!(
            line.contains("INCOMPLETE") && line.contains("frames=1 "),
            "{line}"
        );
    }

    /// Frames 33 ms apart from `base`, with the draws given: the draws that follow the world
    /// found, and which frame the run began at.
    fn world_at(threshold: u64, draws: &[u64]) -> Option<(usize, usize)> {
        let base = Instant::now();
        let mut detector = Detector::new(threshold);
        for (i, &d) in draws.iter().enumerate() {
            let at = base + Duration::from_millis(33 * i as u64);
            if let Some(run) = detector.feed(at, 33.0, d) {
                let first = ((run[0].0 - base).as_millis() / 33) as usize;
                return Some((first, run.len()));
            }
        }
        None
    }

    #[test]
    fn the_world_is_a_run_of_busy_frames() {
        // Title screen (10), loading (300), then the world (4700): the run begins at frame 6.
        let mut draws = vec![10; 3];
        draws.extend([300; 3]);
        draws.extend([4700; 12]);
        assert_eq!(world_at(500, &draws), Some((6, RUN)));
        // Never busy enough: not found.
        assert_eq!(world_at(500, &[300; 100]), None);
        // The threshold itself counts.
        assert_eq!(world_at(500, &[500; RUN]), Some((0, RUN)));
        assert_eq!(world_at(501, &[500; 100]), None);
    }

    #[test]
    fn a_short_busy_spell_in_loading_is_not_the_world() {
        // Nine busy frames, a quiet one, then nine more: no run of ten in a row.
        let mut draws = vec![900; RUN - 1];
        draws.push(10);
        draws.extend(vec![900; RUN - 1]);
        assert_eq!(world_at(500, &draws), None);
        // The next run that is long enough counts, from its own first frame.
        draws.extend([900; 2]);
        assert_eq!(world_at(500, &draws), Some((RUN, RUN)));
    }
}
