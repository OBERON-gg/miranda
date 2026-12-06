//! `miranda play`, and `miranda` started with no command at all (a double
//! click): the title with the settings this fork plays with, so that the
//! program alone, put beside the title's `game_scarlett_master.exe`, is all
//! there is to start. What `scripts\play-nvidia.ps1` does, built in.
//!
//! Nothing is written beside the program or into the title's folder: the
//! settings the F1 menu saves (`miranda-settings.txt`), the logs and NVIDIA's
//! files are kept under `%LOCALAPPDATA%\miranda`, where the caches and the
//! saves already are.
//!
//! NVIDIA's DLSS and frame generation files are NVIDIA's and are not part of
//! this program. Where they are missing, the first start asks once whether to
//! fetch them from NVIDIA's own GitHub (`miranda get-dlss` does it later);
//! without them the title runs with its own upscaling.
//!
//! AMD's FSR 3 frame generation files are AMD's, likewise: on a card without
//! DLSS Frame Generation (or with FSR 3 chosen in F1) the first start asks
//! once whether to fetch them from AMD's own GitHub (`miranda get-fsr`).
//!
//! The one thing that goes beside the program: on a PC whose Direct3D 12 runs
//! no shader model 6.6 (Windows 10's own stops at 6.5), Microsoft's newer
//! runtime, `D3D12\D3D12Core.dll` from Microsoft's NuGet package, after asking
//! (`miranda get-d3d12`). Windows loads it only from there (main.rs).
//!
//! MFG Unlocker, someone else's mod that unlocks DLSS Frame Generation on RTX
//! 20 and 30 cards, is an option (F1, MFG UNLOCKER; off by default, asked once
//! on such a card): on, it is fetched from its author's GitHub release into
//! `%LOCALAPPDATA%\miranda\mfg-unlocker` and loaded by this program at the
//! start (`miranda get-mfg` fetches it by hand). It writes its own logs and
//! settings beside the program.

use std::collections::BTreeMap;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// The title's executable, looked for beside this program.
const GAME: &str = "game_scarlett_master.exe";

/// `scripts\get-nvidia-sdks.ps1`, run by Windows PowerShell.
const FETCH: &str = include_str!("../../../scripts/get-nvidia-sdks.ps1");

/// `scripts\get-amd-fsr.ps1`, run by Windows PowerShell.
const FETCH_FSR: &str = include_str!("../../../scripts/get-amd-fsr.ps1");

/// `scripts\get-d3d12.ps1`, run by Windows PowerShell.
const FETCH_D3D12: &str = include_str!("../../../scripts/get-d3d12.ps1");

/// The two AMD files FSR 3 frame generation loads.
const FSR_FILES: [&str; 2] = ["amd_fidelityfx_loader_dx12.dll", "amd_fidelityfx_framegeneration_dx12.dll"];

/// The settings the title is started with (`scripts\play-nvidia.ps1` has
/// the same, with what each is for).
const SETTINGS: &[(&str, &str)] = &[
    // Submission and copy machinery
    ("MIRANDA_THIN", "1"),
    ("MIRANDA_JOIN_PARTS", "8"),
    ("MIRANDA_RELAY", "2"),
    ("MIRANDA_RELAY_COPY", "1"),
    ("MIRANDA_WIDE_BACK", "1"),
    ("MIRANDA_CARD_REHASH_RUNS", "1"),
    ("MIRANDA_JOIN_COPIES", "1"),
    ("MIRANDA_CARD_STEPS", "2"),
    // Not MIRANDA_CARD_AWAKE (a compute job kept running between the submissions): measured in
    // the game it was slower, 17.4 frames a second against 19.0 on an RTX 4070 Ti SUPER, and it
    // held a menu back (#771). `--set MIRANDA_CARD_AWAKE=1` turns it on.
    ("MIRANDA_CARD_BUFFERS_MIN_KB", "64"),
    ("MIRANDA_INDIRECT_WINDOW", "1"),
    ("MIRANDA_INDIRECT_BATCH", "2"),
    ("MIRANDA_UPLOAD_AHEAD", "1"),
    ("MIRANDA_SHOW_AFTER", "1"),
    ("MIRANDA_MAP_THREADS", "1"),
    // A frame's texture passes within 8 ms together; helpers woken at each submission's start
    ("MIRANDA_TEXSPK_PASS_MS", "8"),
    ("MIRANDA_PASSES_HOT", "1"),
    // The layer's threads a frame waits for, above normal priority (cutscene worst second 74.8 -> 63.8 ms)
    ("MIRANDA_HELPER_PRIORITY", "1"),
    // Shader writes into big write-combined copies stay on the card
    ("MIRANDA_WC_NO_BACK", "1"),
    ("MIRANDA_WC_NO_BACK_MIN_KB", "1024"),
    // The title's page-mapping copies kept without Windows views
    ("MIRANDA_SOFT_VIEWS", "copies"),
    // Textures
    // Textures cut from shared blocks again, since with the pool off textures
    // loaded slowly (upload-ahead needs it). A slot is no longer shown with a
    // texture whose first upload has not run (`MIRANDA_SHOW_UPLOADED`), which
    // is thought to have shown the block's last texture's bytes (speckled
    // walls, a green-tinted opening title). Not proven: three runs with it
    // (FX1 to FX3) were clean, a later one (PL1) had a short green tint again
    // (2026-11-28).
    ("MIRANDA_TEXTURE_POOL", "1"),
    // Temporary render targets in memory of their own, not on shared pages
    // (upstream 6ba7fa8): with them shared, blue, purple and white square
    // tiles came and went on what is seen through window glass; none in the
    // one run without (2026-11-28, RTX 5090). It saved about 530 MB.
    ("MIRANDA_ALIAS_TARGETS", "0"),
    // A partly mapped texture is read again the frame after a write to it
    // (upstream #1793), not up to 30 frames later: white blocks on a hoodie
    // in the diner close-up (2026-11-28) were gone in the one run with it.
    ("MIRANDA_PARTIAL_WRITTEN", "1"),
    ("MIRANDA_RIPE_BLOCKS", "0"),
    ("MIRANDA_TEXTURE_NO_WAIT", "1"),
    ("MIRANDA_TEXTURE_CATCHUP", "1"),
    ("MIRANDA_TEXTURE_STAGE_MS", "24"),
    ("MIRANDA_LEVELS_ON_DEMAND", "0"),
    ("MIRANDA_PRELUDE_UPLOADS", "1"),
    ("MIRANDA_SHOW_NEW_LATER", "1"),
    ("MIRANDA_POOL_SMALL", "0"),
    ("MIRANDA_TABLED_REREAD", "1"),
    ("MIRANDA_QUEUE_HOST_TEXTURES", "0"),
    // Descriptor heaps' records
    ("MIRANDA_HEAP_SYNC_FIRST", "1"),
    ("MIRANDA_SYNC_IN_PLACE", "1"),
    ("MIRANDA_SPANS_QUICK", "1"),
    ("MIRANDA_SYNC_FINE", "1"),
    ("MIRANDA_HEAP_SYNC_AT_SUBMIT", "1"),
    // Light without the title's ray tracing
    ("MIRANDA_AMBIENT", "0.8"),
    ("MIRANDA_AMBIENT_AIR", "1.5"),
    ("MIRANDA_AMBIENT_SPECULAR", "1"),
    // Rays miss every node while the structure builder is off (no garbage
    // light from unbuilt structures: purple/magenta plants)
    ("MIRANDA_BVH_MISS", "1"),
    // NaN and infinity in written colours become 0 (no black blobs spread
    // by blur and the temporal upscaler)
    ("MIRANDA_NAN_SCRUB", "1"),
    // Pixel programs keep the console's early depth test
    ("MIRANDA_EARLY_DEPTH", "1"),
    // 默认跳过人脸重定位和热浪过程；启用人脸修复的启动器会只保留热浪跳过。
    // Left out: the face-relocation compute and the heat-haze pass
    ("MIRANDA_LEAVE_OUT", "02384a60fda6f2d0,731a39171b568298"),
    // Pipelines the title makes are written down, for `miranda warm`
    ("MIRANDA_PIPELINE_BOOK", "1"),
    // Memory stack (another fork): texture slots left unused are given back, old command allocators
    // are taken anew, small buffers share card memory (off since .8; on again 2026-11-28)
    ("MIRANDA_SLOT_EVICT", "1"),
    ("MIRANDA_ALLOCATOR_TRIM", "1"),
    ("MIRANDA_BUDGET_PACK", "1"),
    // The title's stream pool (6.2 GB) as 1 MB sections; one free of the title's pages for 2 s
    // is given back to Windows (xmem `recycle`). In three A/Bs of 3 v 3 (2026-12-06, RTX 5090,
    // 32 GB): about 2.1-2.3 GB more commit left at the tightest point and the pool ~1.8 GB
    // smaller, no crash; frame time equal in one set (+0.08 ms) and slower in the other
    // (+0.7 to +1.3 ms a pair, one bad run +3.4): not settled. F1 turns it off.
    ("MIRANDA_POOL_RECYCLE", "1"),
    // With it, DirectStorage's write notice leaves views kept in the books alone (no view made
    // real under the views' lock): about 12,500 lock waits a run gone, frame time the same
    // (3 v 3, 2026-12-06).
    ("MIRANDA_POOL_DS_NOTICE", "1"),
];

/// Path settings a start keeps from its surroundings; every other
/// `MIRANDA_...` variable is cleared before the settings are put in (a
/// restart from the menu inherits the last run's).
///
/// `MIRANDA_HOME` and `MIRANDA_ADAPTER` are read again after the clearing:
/// the cache and save folders (`Config::load` in `run`), the restart the F1
/// menu or the warm-up starts (which inherits this environment), and the
/// card the host device is made on. Cleared, the caches and saves went to
/// `%LOCALAPPDATA%` with `MIRANDA_HOME` set (#472), and a named card was
/// passed over for the one with the most memory.
const KEPT: &[&str] = &[
    "MIRANDA_HOME",
    "MIRANDA_ADAPTER",
    "MIRANDA_CONFIG",
    "MIRANDA_GAME_DIR",
    "MIRANDA_CACHE_DIR",
    "MIRANDA_DATA_DIR",
    "MIRANDA_STREAMLINE_DIR",
    "MIRANDA_FIDELITYFX_DIR",
    "MIRANDA_LOG",
];

const FG_TYPES: [&str; 3] = ["auto", "dlss", "fsr"];
/// The default mouse and keyboard bindings, written beside the settings on first use.
const MNK_BINDINGS: &str = include_str!("../../../bindings.ini");

const RESOLUTIONS: [&str; 3] = ["1440", "1080to1440", "4k"];
const DLSS_MODES: [&str; 6] = ["off", "dlaa", "quality", "balanced", "performance", "ultraperformance"];
/// The Series S scene heights the F1 menu offers and the DLSS mode of each: the picture
/// is 1920x1080, the scene that mode's share of it (720: the game's own size, and what
/// it stays at without DLSS: the title's own FidelityFX path from 540 stopped it at the
/// start, 0xc0000094, a division by zero in the title, 2026-11-28).
/// 360 (ultra performance) is also the one size DLSS takes where a driver-side DLSS override
/// at ultra performance answers 640x360 for every mode (an RTX 3060, 2026-11-28).
const S_SIZES: [(&str, &str); 5] =
    [("1080", "dlaa"), ("720", "quality"), ("626", "balanced"), ("540", "performance"), ("360", "ultraperformance")];

#[derive(clap::Args, Clone, Debug)]
pub(crate) struct Play {
    /// The title's executable. Without it: `game_scarlett_master.exe` beside
    /// this program, else in the current folder.
    exe: Option<PathBuf>,
    /// The Series S profile (1280x720 inside: faster, softer).
    #[arg(long)]
    series_s: bool,
    /// 1440: output and scene 2560x1440; 1080to1440: scene 1920x1080
    /// upscaled by the title; 4k: the stock 3840x2160 output.
    #[arg(long, default_value = "1440", value_parser = RESOLUTIONS)]
    res: String,
    /// DLSS in place of the title's upscaling (needs NVIDIA's files).
    #[arg(long, default_value = "quality", value_parser = DLSS_MODES)]
    dlss: String,
    /// DLSS frame generation on from the start: frames shown for each one
    /// rendered, 2 to 6. Without it, it is off (see `--framegen-ready`).
    #[arg(long, value_parser = clap::value_parser!(u32).range(2..=6))]
    framegen: Option<u32>,
    /// Frame generation made ready but off at the start, so that the F1 menu
    /// switches it while playing. Not by default: ready but off, frames go
    /// through Streamline's swap chain, which held an RTX 5070 Ti's first
    /// playable part at 14 a second (20 without).
    #[arg(long)]
    framegen_ready: bool,
    /// (The default now; still taken.)
    #[arg(long)]
    no_framegen_ready: bool,
    /// Which frame generation: auto (DLSS frame generation where the card has
    /// it, RTX 40 and later, else AMD FSR 3), dlss, or fsr (2X at most). FSR 3
    /// needs AMD's FidelityFX DLLs (`MIRANDA_FIDELITYFX_DIR`, else a
    /// `fidelityfx` folder beside this program) and, on Series X, DLSS.
    #[arg(long, default_value = "auto", value_parser = FG_TYPES)]
    fg_type: String,
    /// Frames a second at most (30: the title's own rate; 1000: no cap).
    #[arg(long, default_value_t = 1000, value_parser = clap::value_parser!(u32).range(1..=1000))]
    fps: u32,
    /// Add or override a switch, as often as needed: `--set MIRANDA_X=1`.
    #[arg(long = "set", value_name = "NAME=VALUE")]
    more: Vec<String>,
    /// Make every shader before the title starts (`miranda preload`, as the
    /// F1 menu's "PRELOAD SHADERS" does): a while, maybe long.
    #[arg(long)]
    pub(crate) preload: bool,
}

/// What a preload is, said before it begins.
pub(crate) fn explain_preload() {
    println!();
    println!("Preloading shaders: every shader of the title is translated, then the pipelines the game");
    println!("made in earlier runs are built, and those it needs while loading are stored where it loads");
    println!("them from at the start, so it does not stop to make them while you play.");
    println!("This takes a while, and possibly a long time, depending on your hardware (CPU above all).");
    println!("What is done is kept: stopped (close this window), the next preload goes on from there.");
    println!("A later update of this build, or a new graphics driver, may need a new preload.");
    println!();
}

/// Runs `miranda preload` over the title's folder with this start's settings
/// (the translations depend on them), then lets the start go on, whatever came of it.
pub(crate) fn preload(exe: &Path) {
    let folder = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let began = std::time::Instant::now();
    let done = std::env::current_exe().and_then(|program| {
        std::process::Command::new(program)
            .arg("preload")
            .arg(&folder)
            // Its own lines in this window; the start's log is the title's.
            .env_remove("MIRANDA_LOG_FILE")
            .status()
    });
    let minutes = began.elapsed().as_secs_f64() / 60.0;
    match done {
        Ok(s) if s.success() => println!("Shaders preloaded in {minutes:.1} min. Starting the game."),
        Ok(s) => println!("The preload stopped ({s}) after {minutes:.1} min; what it did is kept. Starting the game."),
        Err(e) => println!("The preload did not start ({e}). Starting the game."),
    }
}

/// `path` without the verbatim prefix `fs::canonicalize` gives it on Windows:
/// `\\?\C:\x` becomes `C:\x`, and a network share's `\\?\UNC\server\share\x`
/// (or a mapped drive's) becomes `\\server\share\x`.
fn without_verbatim_prefix(path: &Path) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path.to_path_buf();
    };
    match text.strip_prefix(r"\\?\UNC\") {
        Some(rest) => PathBuf::from(format!(r"\\{rest}")),
        None => PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(text)),
    }
}

/// `%LOCALAPPDATA%\miranda`, or the folder `MIRANDA_HOME` names. The first call moves the
/// old `%LOCALAPPDATA%\miranda` here (once per start, before anything opens a file in it).
fn home() -> Result<PathBuf> {
    static MOVED: std::sync::Once = std::sync::Once::new();
    MOVED.call_once(|| {
        let moved = miranda_core::legacy::migrate_home(&mut crate::moving::AskWithBoxes);
        if let Some(line) = moved.describe() {
            println!("{line}");
        }
        // Going on would make the new folder empty, and the move would never be offered again.
        if moved.must_stop() {
            std::process::exit(1);
        }
    });
    miranda_core::config::home()
}

/// Where `miranda get-dlss` puts NVIDIA's files.
fn nvidia_home() -> Result<PathBuf> {
    Ok(home()?.join("nvidia-sdk"))
}

fn has_streamline(dir: &Path) -> bool {
    dir.join("sl.interposer.dll").is_file()
}

/// The folder with NVIDIA's files: the one `MIRANDA_STREAMLINE_DIR` names,
/// where `get-dlss` puts them, or beside this program (a repository's
/// `nvidia-sdk`, or the files themselves).
fn streamline_dir(here: &Path) -> Option<PathBuf> {
    let named = std::env::var_os("MIRANDA_STREAMLINE_DIR").filter(|v| !v.is_empty()).map(PathBuf::from);
    let ours = nvidia_home().ok().map(|d| d.join("Streamline").join("bin").join("x64"));
    let beside = [here.join("nvidia-sdk").join("Streamline").join("bin").join("x64"), here.to_path_buf()];
    named.into_iter().chain(ours).chain(beside).find(|d| has_streamline(d))
}

/// Where `miranda get-fsr` puts AMD's files.
fn amd_home() -> Result<PathBuf> {
    Ok(home()?.join("amd-fidelityfx"))
}

fn has_fsr(dir: &Path) -> bool {
    FSR_FILES.iter().all(|f| dir.join(f).is_file())
}

/// The folder with AMD's FSR 3 files: the one `MIRANDA_FIDELITYFX_DIR` names,
/// where `get-fsr` puts them, or beside this program (a `fidelityfx` folder,
/// a repository's `amd-sdk`, or the files themselves).
fn fidelityfx_dir(here: &Path) -> Option<PathBuf> {
    let named = std::env::var_os("MIRANDA_FIDELITYFX_DIR").filter(|v| !v.is_empty()).map(PathBuf::from);
    let ours = amd_home().ok();
    let beside = [here.join("fidelityfx"), here.join("amd-sdk").join("FidelityFX").join("bin"), here.to_path_buf()];
    named.into_iter().chain(ours).chain(beside).find(|d| has_fsr(d))
}

/// The lines `NAME=value` of the menu's file, every name a `MIRANDA_` one (a line saved under
/// the old `VICTORY_` name is read as the new one, and loses to a new-named line of the same
/// switch), and the old names found.
fn parse_menu_old(text: &str) -> (Vec<(String, String)>, Vec<String>) {
    miranda_core::legacy::parse_settings(text)
}

/// [`parse_menu_old`] without the old names.
#[cfg(test)]
fn parse_menu(text: &str) -> Vec<(String, String)> {
    parse_menu_old(text).0
}

/// `--set NAME=VALUE` pairs with the old `VICTORY_` names made `MIRANDA_` ones, those first, so
/// that a new-named pair of the same switch is the one that stays; and the old names found.
fn set_pairs(more: &[String]) -> (Vec<(String, String)>, Vec<String>) {
    let (mut old, mut new, mut names) = (Vec::new(), Vec::new(), Vec::new());
    for (k, v) in more.iter().filter_map(|m| m.split_once('=')) {
        let (k, v) = (k.trim(), v.trim().to_owned());
        match miranda_core::legacy::to_new_name(k) {
            Some(name) => {
                names.push(k.to_owned());
                old.push((name, v));
            }
            None => new.push((k.to_owned(), v)),
        }
    }
    old.extend(new);
    (old, names)
}

/// The old `VICTORY_` variables of the inherited environment: each is set as its `MIRANDA_` name
/// (unless that is set too) and removed, so that the rest of the start sees one set of names.
/// The old names found. Called first thing, before any thread of ours is started.
fn adopt_old_environment() -> Vec<String> {
    let vars = std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v)));
    let (set, names) = miranda_core::legacy::old_environment(vars, |name| std::env::var_os(name).is_some());
    // SAFETY: the first thing this process does: no other thread of ours runs yet.
    unsafe {
        for (k, v) in set {
            std::env::set_var(k, v);
        }
        for k in &names {
            std::env::remove_var(k);
        }
    }
    names
}

/// The settings of a start and whether it is the Series S profile: the
/// options, what the menu saved over them (`menu`), `--set` over both.
/// `streamline`: the folder with NVIDIA's files, if there is one.
fn settings(o: &Play, menu: &[(String, String)], streamline: Option<&Path>) -> (BTreeMap<String, String>, bool) {
    let saved = |k: &str| menu.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    let series_s = saved("MIRANDA_MENU_CONSOLE").map_or(o.series_s, |c| c == "series-s");
    let res = saved("MIRANDA_MENU_RES").filter(|r| RESOLUTIONS.contains(r)).unwrap_or(&o.res);
    let mut dlss = saved("MIRANDA_MENU_DLSS").filter(|d| DLSS_MODES.contains(d)).unwrap_or(&o.dlss);
    // Series S picture: the scene's size, which with DLSS on is its mode (the menu keeps the
    // two matched); not saved yet, it is the DLSS mode's.
    let s_res = saved("MIRANDA_MENU_S_RES")
        .and_then(|r| S_SIZES.iter().find(|(h, _)| *h == r))
        .or_else(|| S_SIZES.iter().find(|(_, m)| *m == dlss))
        .map_or("720", |(h, _)| *h);
    if series_s
        && dlss != "off"
        && let Some((_, mode)) = S_SIZES.iter().find(|(h, _)| *h == s_res)
    {
        dlss = *mode;
    }
    // 0: off; 2 to 6: that many frames shown for each one rendered (1, from an older file: 2).
    let (mut framegen, mut times) = (o.framegen.is_some(), o.framegen.unwrap_or(2));
    if let Some(saved) = saved("MIRANDA_MENU_FRAMEGEN") {
        let n = saved.parse::<u32>().ok().filter(|n| (1..=6).contains(n));
        framegen = n.is_some();
        if let Some(n) = n.filter(|n| *n >= 2) {
            times = n;
        }
    }
    let fg_type = saved("MIRANDA_MENU_FG_TYPE").filter(|t| FG_TYPES.contains(t)).unwrap_or(&o.fg_type);
    let fps = saved("MIRANDA_MENU_FPS")
        .and_then(|f| f.parse::<u32>().ok())
        .filter(|f| (1..=1000).contains(f))
        .unwrap_or(o.fps);

    let mut s: BTreeMap<String, String> = SETTINGS.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
    let mut set = |k: &str, v: &str| drop(s.insert(k.to_owned(), v.to_owned()));
    if !series_s {
        match res {
            "1440" => set("MIRANDA_NATIVE_1440P", "1"),
            "1080to1440" => set("MIRANDA_RENDER_1080P", "1"),
            _ => {}
        }
    }
    let (mut dlss_on, mut framegen_x) = (false, None);
    if dlss != "off"
        && let Some(dir) = streamline
    {
        dlss_on = true;
        set("MIRANDA_DLSS", "1");
        set("MIRANDA_DLSS_MODE", dlss);
        set("MIRANDA_STREAMLINE_DIR", &dir.to_string_lossy());
        if framegen {
            framegen_x = Some(times);
        } else if o.framegen_ready && !o.no_framegen_ready {
            framegen_x = Some(0); // ready, off
        }
        if let Some(x) = framegen_x {
            set("MIRANDA_FRAMEGEN", "1");
            set("MIRANDA_FRAMEGEN_X", &x.to_string());
            // Frame generation takes 1.5 to 2 GB of the card's memory, which the layer
            // otherwise fills with textures: on from the start it is left a fifth of the
            // budget; ready but off, a little less is held back.
            set("MIRANDA_TEXTURE_ROOM_PERCENT", if framegen { "80" } else { "86" });
        }
    }
    // AMD FSR 3 frame generation, made ready as DLSS frame generation is: auto, the layer uses
    // it only where DLSS frame generation does not run; fsr, DLSS frame generation is not asked.
    // The layer checks the files and the card and says at the start what runs and why not.
    // Only with DLSS on: it never runs without DLSS's upscaling, and made ready without it (the
    // title's FidelityFX then left with AMD's files) the title stopped during the boot screens
    // (0x80000003 at +0x2219650, or exit code 3; #331, #459: --no-framegen-ready avoided it).
    if dlss_on && fg_type != "dlss" && (framegen || o.framegen_ready && !o.no_framegen_ready) {
        set("MIRANDA_FSR_FRAMEGEN", "1");
        if fg_type == "fsr" {
            s.remove("MIRANDA_FRAMEGEN");
        }
        let mut set = |k: &str, v: &str| drop(s.insert(k.to_owned(), v.to_owned()));
        let x = *framegen_x.get_or_insert(if framegen { times } else { 0 });
        set("MIRANDA_FRAMEGEN_X", &x.to_string());
        if !s.contains_key("MIRANDA_TEXTURE_ROOM_PERCENT") {
            s.insert("MIRANDA_TEXTURE_ROOM_PERCENT".to_owned(), if framegen { "80" } else { "86" }.to_owned());
        }
    }
    let mut set = |k: &str, v: &str| drop(s.insert(k.to_owned(), v.to_owned()));
    set("MIRANDA_FRAME_INTERVAL_US", &(1_000_000.0 / f64::from(fps)).round().to_string());
    for (k, v) in menu.iter().filter(|(k, _)| !k.starts_with("MIRANDA_MENU_")) {
        if v.is_empty() {
            s.remove(k);
        } else {
            s.insert(k.clone(), v.clone());
        }
    }
    for (k, v) in set_pairs(&o.more).0 {
        s.insert(k, v);
    }
    // For the menu: what it shows as the current choices.
    let mut set = |k: &str, v: &str| drop(s.insert(k.to_owned(), v.to_owned()));
    set("MIRANDA_MENU_CONSOLE", if series_s { "series-s" } else { "series-x" });
    set("MIRANDA_MENU_RES", res);
    set("MIRANDA_MENU_S_RES", if dlss_on { s_res } else { "720" });
    set("MIRANDA_MENU_DLSS", if dlss_on { dlss } else { "off" });
    set("MIRANDA_MENU_FRAMEGEN", &framegen_x.unwrap_or(0).to_string());
    set("MIRANDA_MENU_FG_TYPE", fg_type);
    set("MIRANDA_MENU_FPS", &fps.to_string());
    (s, series_s)
}

/// `year-month-day-hour-minute-second` (UTC) of `seconds` since 1970.
fn stamp(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // (Howard Hinnant's civil-from-days.)
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}{month:02}{day:02}-{:02}{:02}{:02}", rest / 3600, rest % 3600 / 60, rest % 60)
}

/// A new log file's name under `logs`, the ten newest of ours kept. The
/// process id is part of it: two starts in one second (a test beside a
/// player's own start, 2026-11-26) had the same name, and one of them was
/// left without a log.
fn log_file(logs: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(logs).with_context(|| format!("creating {}", logs.display()))?;
    let mut old: Vec<PathBuf> = std::fs::read_dir(logs)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        // ("victory-nvidia-play-" and "play-": the names before the rename and before 2026-11-27.)
        .filter(|p| p.file_name().is_some_and(|n| log_stamp(&n.to_string_lossy()).is_some()))
        .collect();
    // Oldest first, whatever the name began with: by the date, time and process id after it.
    old.sort_by_key(|p| log_stamp(&p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).map(str::to_owned));
    for gone in old.iter().rev().skip(9) {
        let _ = std::fs::remove_file(gone);
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    Ok(logs.join(format!("{LOG_PREFIX}{}-{}.log", stamp(now), std::process::id())))
}

/// The start of the built-in launcher's log names (scripts\play-nvidia.ps1's
/// are `miranda-<date>-<time>.log`, kept apart from these).
const LOG_PREFIX: &str = "miranda-play-";
/// The starts of the names the launcher's logs had before: pruned with the new ones.
const OLD_LOG_PREFIXES: [&str; 2] = ["victory-nvidia-play-", "play-"];

/// What follows the prefix in a launcher log's name (`<date>-<time>-<id>.log`); `None` for any other file.
fn log_stamp(name: &str) -> Option<&str> {
    std::iter::once(LOG_PREFIX).chain(OLD_LOG_PREFIXES).find_map(|prefix| name.strip_prefix(prefix))
}

/// Runs the fetcher: NVIDIA's files from NVIDIA's GitHub into `to`.
fn fetch(to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).with_context(|| format!("creating {}", to.display()))?;
    let script = to.join("get-nvidia-sdks.ps1");
    std::fs::write(&script, FETCH).with_context(|| format!("writing {}", script.display()))?;
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .arg("-To")
        .arg(to)
        .status()
        .context("starting Windows PowerShell")?;
    let _ = std::fs::remove_file(&script);
    anyhow::ensure!(
        status.success() && has_streamline(&to.join("Streamline").join("bin").join("x64")),
        "NVIDIA's files did not arrive (see above); the title runs without DLSS and frame generation"
    );
    Ok(())
}

/// `miranda get-dlss`.
pub(crate) fn get_dlss() -> Result<()> {
    let to = nvidia_home()?;
    let _ = std::fs::remove_file(to.join("declined"));
    fetch(&to)
}

/// Asks once, at a start without NVIDIA's files, whether to fetch them.
/// `picked`: DLSS was turned on in the F1 menu, which says they are fetched at
/// the next start: they are, without asking, also after an earlier "no"
/// (players who said no and later picked DLSS in F1 saw it turn off again at
/// every start, #514).
fn offer_dlss(picked: bool) {
    let Ok(to) = nvidia_home() else { return };
    if picked {
        println!("DLSS was picked in the F1 menu: fetching NVIDIA's DLSS and frame generation files from");
        println!("github.com/NVIDIA-RTX/Streamline (NVIDIA's own, under NVIDIA's licences; about 70 MB, once).");
        let _ = std::fs::remove_file(to.join("declined"));
        if let Err(e) = fetch(&to) {
            println!("{e:#}");
        }
        return;
    }
    let declined = to.join("declined");
    if declined.exists() || !std::io::stdin().is_terminal() {
        println!("No NVIDIA files: running without DLSS and frame generation (`miranda get-dlss` fetches them).");
        return;
    }
    println!("NVIDIA's DLSS and frame generation files are not on this PC yet. They are NVIDIA's own,");
    println!("under NVIDIA's licences, and come from github.com/NVIDIA-RTX/Streamline (about 70 MB, once).");
    print!("Download them now? [Y/n] ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().read_line(&mut answer);
    if answer.trim().to_ascii_lowercase().starts_with('n') {
        let _ = std::fs::create_dir_all(&to);
        let _ = std::fs::write(&declined, "asked once; `miranda get-dlss` fetches them\r\n");
        println!("Not downloaded. `miranda get-dlss` does it later; the title runs with its own upscaling.");
    } else if let Err(e) = fetch(&to) {
        println!("{e:#}");
    }
}

/// Runs the AMD fetcher: AMD's FSR 3 files from AMD's GitHub into `to`.
fn fetch_fsr(to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).with_context(|| format!("creating {}", to.display()))?;
    let script = to.join("get-amd-fsr.ps1");
    std::fs::write(&script, FETCH_FSR).with_context(|| format!("writing {}", script.display()))?;
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .arg("-To")
        .arg(to)
        .status()
        .context("starting Windows PowerShell")?;
    let _ = std::fs::remove_file(&script);
    anyhow::ensure!(
        status.success() && has_fsr(to),
        "AMD's files did not arrive (see above); the title runs without FSR 3 frame generation"
    );
    Ok(())
}

/// `miranda get-fsr`.
pub(crate) fn get_fsr() -> Result<()> {
    let to = amd_home()?;
    let _ = std::fs::remove_file(to.join("declined"));
    fetch_fsr(&to)
}

/// Asks once, at a start that would use FSR 3 without AMD's files, whether to fetch them.
fn offer_fsr(card: &str) {
    let Ok(to) = amd_home() else { return };
    let declined = to.join("declined");
    if declined.exists() || !std::io::stdin().is_terminal() {
        println!("No AMD FSR 3 files: frame generation stays off on this card (`miranda get-fsr` fetches them).");
        return;
    }
    if card.is_empty() {
        println!("FSR 3 frame generation is chosen, and AMD's files for it are not on this PC yet.");
    } else {
        println!("This card ({card}) has no DLSS frame generation (it needs an RTX 40 or later), but AMD's");
        println!("FSR 3 frame generation runs on it (2x). AMD's files for it are not on this PC yet.");
    }
    println!("They are AMD's own, under AMD's licence, and come from github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK");
    println!("(about 30 MB, once).");
    print!("Download them now? [Y/n] ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().read_line(&mut answer);
    if answer.trim().to_ascii_lowercase().starts_with('n') {
        let _ = std::fs::create_dir_all(&to);
        let _ = std::fs::write(&declined, "asked once; `miranda get-fsr` fetches them\r\n");
        println!("Not downloaded. `miranda get-fsr` does it later; the title runs without frame generation.");
    } else if let Err(e) = fetch_fsr(&to) {
        println!("{e:#}");
    }
}

/// `scripts\get-mfg-unlocker.ps1`, run by Windows PowerShell.
const FETCH_MFG: &str = include_str!("../../../scripts/get-mfg-unlocker.ps1");

/// The mod's DLL, under its own name: loaded by this program (main.rs, [`load_mfg`]), not by
/// Windows in place of one of its own, so nothing is renamed or put beside the game.
const MFG_DLL: &str = "MFGUnlocker.dll";

/// Where `miranda get-mfg` puts MFG Unlocker.
fn mfg_home() -> Result<PathBuf> {
    Ok(home()?.join("mfg-unlocker"))
}

/// A GeForce RTX of the 20 or 30 series ("NVIDIA GeForce RTX 3080", "... RTX 2060 SUPER"): DLSS
/// runs, DLSS Frame Generation only with MFG Unlocker.
fn older_rtx(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    let Some(at) = name.find("RTX") else { return false };
    let model: String = name[at + 3..].trim_start().chars().take_while(char::is_ascii_digit).collect();
    model.len() == 4 && (model.starts_with("20") || model.starts_with("30"))
}

/// Runs the fetcher: MFG Unlocker from its author's GitHub release into `to`.
fn fetch_mfg(to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).with_context(|| format!("creating {}", to.display()))?;
    let script = to.join("get-mfg-unlocker.ps1");
    std::fs::write(&script, FETCH_MFG).with_context(|| format!("writing {}", script.display()))?;
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .arg("-To")
        .arg(to)
        .status()
        .context("starting Windows PowerShell")?;
    let _ = std::fs::remove_file(&script);
    anyhow::ensure!(
        status.success() && to.join(MFG_DLL).is_file(),
        "MFG Unlocker did not arrive (see above); the game runs without it"
    );
    Ok(())
}

/// `miranda get-mfg`: fetches it (F1's MFG UNLOCKER turns it on).
pub(crate) fn get_mfg() -> Result<()> {
    let to = mfg_home()?;
    let _ = std::fs::remove_file(to.join("declined"));
    fetch_mfg(&to)?;
    println!("Turn it on in the game: F1, MFG UNLOCKER, ON (or `miranda play --set MIRANDA_MFG_UNLOCKER=1`).");
    Ok(())
}

/// Asks once, on an RTX 20 or 30 card, whether to turn MFG Unlocker on. No is the default: it is
/// someone else's mod, NVIDIA does not support what it does, and it was not tested here.
/// `true`: turned on (saved in `menu_file`, as the F1 menu would).
fn offer_mfg(card: &str, menu_file: &Path) -> bool {
    let Ok(to) = mfg_home() else { return false };
    let declined = to.join("declined");
    if declined.exists() || !std::io::stdin().is_terminal() {
        return false;
    }
    println!("This card ({card}) runs DLSS, but NVIDIA's DLSS frame generation only on RTX 40 and later.");
    println!("MFG Unlocker, someone else's mod (github.com/dashdogy/MFG-Unlocker, MIT licence, about 5 MB),");
    println!("unlocks it on RTX 20 and 30 cards. NVIDIA does not support that, and it was not tested with");
    println!("this game. On, it is downloaded now and at every start loaded by miranda.exe; F1, MFG UNLOCKER");
    println!("turns it off again. Off, the game uses AMD's FSR 3 frame generation (2x) on this card.");
    print!("Turn MFG Unlocker on? [y/N] ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().read_line(&mut answer);
    let _ = std::fs::create_dir_all(&to);
    if !answer.trim().to_ascii_lowercase().starts_with('y') {
        let _ = std::fs::write(&declined, "asked once; F1, MFG UNLOCKER turns it on\r\n");
        println!("Left off. F1, MFG UNLOCKER turns it on later.");
        return false;
    }
    let mut text = miranda_core::legacy::read_settings(menu_file);
    if !text.is_empty() && !text.ends_with('\n') {
        text.push_str("\r\n");
    }
    text.push_str("MIRANDA_MFG_UNLOCKER=1\r\n");
    if let Err(e) = std::fs::write(menu_file, text) {
        println!("Could not save the choice ({e}); on for this start only.");
    }
    true
}

/// With MFG Unlocker on: the DLL, fetched first where it is missing (no question: turning it on
/// was the choice). `None`: not there (the reason said).
fn mfg_dll() -> Option<PathBuf> {
    let to = mfg_home().ok()?;
    let dll = to.join(MFG_DLL);
    if !dll.is_file() {
        println!("MFG UNLOCKER is on and not on this PC yet: downloading it.");
        if let Err(e) = fetch_mfg(&to) {
            println!("{e:#}");
            return None;
        }
    }
    Some(dll)
}

/// Loads MFG Unlocker (`MIRANDA_MFG_UNLOCKER_DLL`, set by [`prepare`] with the option on) into
/// this process, before the layer makes its device or loads Streamline: it wraps NVIDIA's frame
/// generation from there, as it would loaded by Windows in place of `winmm.dll`. It writes its
/// own logs and settings (`RTXMFG-...`) beside the program; Backspace opens its menu.
pub(crate) fn load_mfg() {
    let Some(dll) = std::env::var_os("MIRANDA_MFG_UNLOCKER_DLL").filter(|v| !v.is_empty()).map(PathBuf::from) else {
        return;
    };
    match miranda_hle::streamline::load_mod("MFG Unlocker (F1, MFG UNLOCKER)", &dll) {
        Ok(()) => println!("MFG Unlocker loaded ({}). Backspace opens its menu.", dll.display()),
        Err(code) => println!("MFG Unlocker did not load (Windows error {code}): running without it."),
    }
}

/// `D3D12` beside this program: where Windows looks for Microsoft's newer
/// Direct3D 12 runtime (main.rs's `D3D12SDKPath`).
fn d3d12_dir() -> Result<PathBuf> {
    let program = std::env::current_exe().context("this program's own path")?;
    Ok(program.parent().map(Path::to_path_buf).unwrap_or_default().join("D3D12"))
}

/// The highest shader model the default GPU runs, asked by a process of our
/// own (`miranda shader-model`: a process keeps the first Direct3D 12 runtime
/// it loads, and this one is yet to choose). `None`: no answer.
fn shader_model() -> Option<(u32, u32)> {
    let program = std::env::current_exe().ok()?;
    let out = std::process::Command::new(program)
        .arg("shader-model")
        .env_remove("MIRANDA_LOG_FILE")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (major, minor) = text.lines().rev().find_map(|l| l.trim().split_once('.'))?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

/// Runs the fetcher: Microsoft's D3D12Core.dll from nuget.org into `to`.
fn fetch_d3d12(to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).with_context(|| format!("creating {} (beside miranda.exe)", to.display()))?;
    let script = std::env::temp_dir().join(format!("miranda-get-d3d12-{}.ps1", std::process::id()));
    std::fs::write(&script, FETCH_D3D12).with_context(|| format!("writing {}", script.display()))?;
    let status = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&script)
        .arg("-To")
        .arg(to)
        .status()
        .context("starting Windows PowerShell")?;
    let _ = std::fs::remove_file(&script);
    anyhow::ensure!(
        status.success() && to.join("D3D12Core.dll").is_file(),
        "Microsoft's Direct3D 12 runtime did not arrive (see above)"
    );
    Ok(())
}

/// `miranda get-d3d12`.
pub(crate) fn get_d3d12() -> Result<()> {
    fetch_d3d12(&d3d12_dir()?)
}

/// Makes sure the GPU runs the translated shaders' model (6.6) before the
/// title starts: where Windows' own Direct3D 12 does not (Windows 10),
/// Microsoft's newer runtime is fetched beside this program, after asking.
/// Below 6.6 every pipeline is refused and the title closes within seconds,
/// so a start that still cannot run it stops here, saying why.
///
/// On Windows 10 the runtime is fetched even where its own reports 6.6 or
/// more (an up-to-date driver says 6.8): Windows 10's own Direct3D 12
/// refuses the root signatures the translated shaders need (descriptor
/// heaps indexed directly), and the title closed a second after its first
/// frame (2026-11-27, Windows 10 21H2 LTSC with an RTX 4060, issue #290;
/// #123 and discussion #186 found the same refusal).
///
/// Under Wine and Proton nothing is checked or fetched: Wine says Windows 10,
/// but its Direct3D 12 is vkd3d-proton, which never loads Microsoft's
/// D3D12Core.dll and takes those root signatures (and the fetcher needs a
/// PowerShell that Proton does not have, so it asked at every start).
fn check_shader_model() -> Result<()> {
    if crate::on_wine() {
        return Ok(());
    }
    let needed = miranda_hle::streamline::SHADER_MODEL_NEEDED;
    let Some(found) = shader_model() else { return Ok(()) };
    let to = d3d12_dir()?;
    let had = to.join("D3D12Core.dll").is_file();
    let windows_10 = !had && crate::windows_build().is_some_and(|build| build < 22000);
    if found >= needed && !windows_10 {
        return Ok(());
    }
    if !had {
        if found < needed {
            println!("This PC's Direct3D 12 runs shader model {}.{}, and the game's translated shaders need 6.6.", found.0, found.1);
            println!("Windows 10's own Direct3D 12 stops at 6.5; Microsoft's newer runtime (the D3D12 Agility SDK)");
            println!("runs 6.6.");
        } else {
            println!("This is Windows 10: its own Direct3D 12 refuses root signatures the game's translated shaders");
            println!("need, and the game would close at the start. Microsoft's newer runtime (the D3D12 Agility SDK)");
            println!("takes them.");
        }
        println!("It is Microsoft's own, under Microsoft's licence, from nuget.org (about 22 MB, once),");
        println!("and goes into {}.", to.display());
        let yes = if std::io::stdin().is_terminal() {
            print!("Download it now? [Y/n] ");
            let _ = std::io::stdout().flush();
            let mut answer = String::new();
            let _ = std::io::stdin().read_line(&mut answer);
            !answer.trim().to_ascii_lowercase().starts_with('n')
        } else {
            true
        };
        if yes {
            match fetch_d3d12(&to) {
                Ok(()) => {
                    // This process is yet to load Direct3D 12: it asks for the file now there.
                    crate::match_d3d12_core();
                    match shader_model() {
                        Some(now) if now >= needed => {
                            println!("Shader model {}.{} with Microsoft's runtime. Starting the game.", now.0, now.1);
                            return Ok(());
                        }
                        now => {
                            let now = now.unwrap_or(found);
                            println!("With Microsoft's runtime the GPU still runs shader model {}.{}.", now.0, now.1);
                        }
                    }
                }
                Err(e) => println!("{e:#}"),
            }
        }
    }
    if found >= needed {
        println!("Starting with Windows 10's own Direct3D 12: the game may close at the start.");
        println!("`miranda get-d3d12` fetches Microsoft's newer runtime later.");
        return Ok(());
    }
    let now = shader_model().unwrap_or(found);
    anyhow::bail!(
        "this PC's Direct3D 12 runs shader model {}.{}, and the game needs 6.6: every shader would be \
         refused and the game would close at once. {}",
        now.0,
        now.1,
        if to.join("D3D12Core.dll").is_file() {
            "Microsoft's newer runtime is in place (D3D12 beside miranda.exe), so it is the graphics \
             driver: update it, or use Windows 11"
        } else {
            "`miranda get-d3d12` fetches Microsoft's newer runtime into D3D12 beside miranda.exe; \
             or use Windows 11"
        }
    )
}

/// DLLs beside this program under the names of Windows' own that it loads (a
/// mod's proxy: MFG Unlocker as `winmm.dll` unlocks DLSS Frame Generation on
/// RTX 20 and 30 cards), for the log: a report then says what else ran.
fn mod_dlls(here: &Path) -> Vec<String> {
    const NAMES: [&str; 7] = ["winmm.dll", "version.dll", "dxgi.dll", "d3d12.dll", "xinput1_4.dll", "dinput8.dll", "winhttp.dll"];
    NAMES.iter().filter(|n| here.join(n).is_file()).map(|n| (*n).to_owned()).collect()
}

/// How long the first start of a new miranda.exe plays before it restarts,
/// counted from the first frame of the game's world (100 draws or more).
const WARMUP_SECONDS: u32 = 10;

/// The file that says this miranda.exe (its bytes) had its warm-up start:
/// `%LOCALAPPDATA%\miranda\warmed\<hash>`. `None`: the exe could not be read.
fn warmup_mark(home: &Path, program: &Path) -> Option<PathBuf> {
    let bytes = std::fs::read(program).ok()?;
    let hash = blake3::hash(&bytes).to_hex();
    Some(home.join("warmed").join(&hash.as_str()[..16]))
}

/// What a start needs once its settings are in the environment.
pub(crate) struct Ready {
    pub(crate) exe: PathBuf,
    pub(crate) series_s: bool,
}

/// Finds the title, puts the settings into the environment and names the
/// log file (`MIRANDA_LOG_FILE`). Called first thing, before any thread of
/// ours is started and before logging is set up.
pub(crate) fn prepare(o: &Play) -> Result<Ready> {
    let mut old_names = adopt_old_environment();
    let program = std::env::current_exe().context("this program's own path")?;
    let here = program.parent().map(Path::to_path_buf).unwrap_or_default();
    let exe = match &o.exe {
        Some(exe) => exe.clone(),
        None => [here.join(GAME), PathBuf::from(GAME)].into_iter().find(|p| p.is_file()).with_context(|| {
            format!(
                "no {GAME} beside this program ({}): put the program into your own dump's folder, \
                 or name the title's executable (`miranda play <path to {GAME}>`)",
                here.display()
            )
        })?,
    };
    anyhow::ensure!(exe.is_file(), "no {}", exe.display());
    let exe =
        std::fs::canonicalize(&exe).map_or(exe, |canonical| without_verbatim_prefix(&canonical));

    check_shader_model()?;

    let home = home()?;
    std::fs::create_dir_all(&home).with_context(|| format!("creating {}", home.display()))?;
    let menu_file = home.join(miranda_core::legacy::SETTINGS_FILE);
    let (menu, old_in_file) = parse_menu_old(&miranda_core::legacy::read_settings(&menu_file));
    old_names.extend(old_in_file);
    old_names.extend(set_pairs(&o.more).1);
    old_names.sort();
    old_names.dedup();
    let old_line = if old_names.is_empty() {
        String::new()
    } else {
        let line = format!(
            "Old switch names (VICTORY_...) still work for now, but are going: use the MIRANDA_ names \
             instead. Found: {}.",
            old_names.join(", ")
        );
        println!("{line}");
        format!("# {line}\n")
    };
    let picked = menu.iter().rev().find(|(k, _)| k == "MIRANDA_MENU_DLSS").map(|(_, v)| v.as_str());
    if picked.unwrap_or(o.dlss.as_str()) != "off" && streamline_dir(&here).is_none() {
        offer_dlss(picked.is_some_and(|d| DLSS_MODES.contains(&d)));
    }
    let streamline = streamline_dir(&here);
    let (mut s, series_s) = settings(o, &menu, streamline.as_deref());
    // Mouse and keyboard (F1, MOUSE AND KEYBOARD; another fork, GPL-3.0): the
    // bindings in `bindings.ini` here, written with the defaults the first time; a
    // MIRANDA_MNK_BINDINGS already set (--set) names another file.
    if s.get("MIRANDA_MNK").is_some_and(|v| v == "1") && !s.contains_key("MIRANDA_MNK_BINDINGS") {
        let file = home.join("bindings.ini");
        if !file.is_file() {
            let _ = std::fs::write(&file, MNK_BINDINGS);
        }
        if file.is_file() {
            println!("mouse/keyboard on: keys and sensitivity in {}", file.display());
            s.insert("MIRANDA_MNK_BINDINGS".to_owned(), file.to_string_lossy().into_owned());
        }
    }
    // FSR 3 made ready: AMD's files, asked for only where they would be used (FSR 3 chosen,
    // or a card without DLSS Frame Generation).
    if s.contains_key("MIRANDA_FSR_FRAMEGEN") {
        if fidelityfx_dir(&here).is_none() {
            let chosen = s.get("MIRANDA_MENU_FG_TYPE").is_some_and(|t| t == "fsr");
            let card = miranda_hle::streamline::adapter_name().unwrap_or_default();
            if chosen || !miranda_hle::streamline::dlss_framegen_card(&card) {
                offer_fsr(if chosen { "" } else { &card });
            }
        }
        if let Some(dir) = fidelityfx_dir(&here) {
            s.insert("MIRANDA_FIDELITYFX_DIR".to_owned(), dir.to_string_lossy().into_owned());
        }
    }
    // MFG Unlocker (F1, MFG UNLOCKER): DLSS frame generation on RTX 20 and 30 cards. Asked once
    // on such a card with DLSS on, where the choice was never made and no mod DLL is beside us.
    let mods = mod_dlls(&here);
    if s.contains_key("MIRANDA_DLSS")
        && !menu.iter().any(|(k, _)| k == "MIRANDA_MFG_UNLOCKER")
        && !s.contains_key("MIRANDA_MFG_UNLOCKER")
        && mods.is_empty()
        && let Some(card) = miranda_hle::streamline::adapter_name().filter(|c| older_rtx(c))
        && offer_mfg(&card, &menu_file)
    {
        s.insert("MIRANDA_MFG_UNLOCKER".to_owned(), "1".to_owned());
    }
    if s.get("MIRANDA_MFG_UNLOCKER").is_some_and(|v| v == "1")
        && let Some(dll) = mfg_dll()
    {
        s.insert("MIRANDA_MFG_UNLOCKER_DLL".to_owned(), dll.to_string_lossy().into_owned());
    }
    // The first start of this miranda.exe (no mark for its bytes yet): the game plays a little
    // and starts again by itself (crates\miranda-gpu\src\host\menu.rs, `warmup`), since a new
    // exe's first run stays at about 14 fps. `--set MIRANDA_WARMUP_RESTART=0`: not done.
    // Only with DLSS Frame Generation ready or on: its swap chain (Streamline's) is what held
    // a first run at 14 fps (#515, #574); without it a first run plays at full speed.
    if !s.contains_key("MIRANDA_WARMUP_RESTART")
        && s.get("MIRANDA_FRAMEGEN").is_some_and(|v| v == "1")
        && let Some(mark) = warmup_mark(&home, &program)
        && !mark.exists()
    {
        println!("First start of this version of miranda.exe: the game restarts by itself {WARMUP_SECONDS} seconds after it");
        println!("loads into the game (press A at the title screen), once (a new version's first run otherwise stays at about 14 fps).");
        s.insert("MIRANDA_WARMUP_RESTART".to_owned(), WARMUP_SECONDS.to_string());
        s.insert("MIRANDA_WARMUP_MARK".to_owned(), mark.to_string_lossy().into_owned());
    }
    // Where the menu saves, and how it starts the title again: with this start's options.
    s.insert("MIRANDA_MENU_FILE".to_owned(), menu_file.to_string_lossy().into_owned());
    s.insert("MIRANDA_MENU_PLAY".to_owned(), program.to_string_lossy().into_owned());
    s.insert("MIRANDA_MENU_ARGS".to_owned(), restart_args(o, &exe));
    let log = log_file(&home.join("logs"))?;
    let console = if series_s { "series-s" } else { "series-x" };
    let line: Vec<String> = s.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let mods_line = if mods.is_empty() {
        String::new()
    } else {
        println!("Beside this program, loaded in its place by Windows: {} (a mod, e.g. MFG Unlocker).", mods.join(", "));
        format!("# beside miranda.exe (mods, loaded instead of Windows' own): {}\n", mods.join(" "))
    };
    std::fs::write(&log, format!("# console={console} build=release switches: {}\n{old_line}{mods_line}", line.join(" ")))
        .with_context(|| format!("writing {}", log.display()))?;
    println!("Log: {}", log.display());
    s.insert("MIRANDA_LOG_FILE".to_owned(), log.to_string_lossy().into_owned());

    let leftover: Vec<String> = std::env::vars_os()
        .filter_map(|(k, _)| k.into_string().ok())
        .filter(|k| k.starts_with("MIRANDA_") && !KEPT.contains(&k.as_str()))
        .collect();
    // SAFETY: the first thing this process does: no other thread of ours runs yet.
    unsafe {
        for k in leftover {
            std::env::remove_var(k);
        }
        for (k, v) in &s {
            std::env::set_var(k, v);
        }
    }
    Ok(Ready { exe, series_s })
}

/// A PowerShell word holding `text` as it is.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// The arguments the warm-up and the F1 menu's restarts start the title
/// again with (`MIRANDA_MENU_ARGS`, after `& '<miranda.exe>'` in PowerShell):
/// this start's own options, so those given on the command line (`--series-s`,
/// `--dlss`, `--framegen`, `--set` ...) are kept. Values saved in the F1 menu
/// still win over them, as at every start. A preload is not asked again.
fn restart_args(o: &Play, exe: &Path) -> String {
    let mut args = vec!["play".to_owned(), quoted(&exe.to_string_lossy())];
    if o.series_s {
        args.push("--series-s".to_owned());
    }
    args.extend(["--res".to_owned(), quoted(&o.res), "--dlss".to_owned(), quoted(&o.dlss)]);
    if let Some(x) = o.framegen {
        args.extend(["--framegen".to_owned(), x.to_string()]);
    }
    if o.framegen_ready && !o.no_framegen_ready {
        args.push("--framegen-ready".to_owned());
    }
    args.extend(["--fg-type".to_owned(), quoted(&o.fg_type), "--fps".to_owned(), o.fps.to_string()]);
    for more in &o.more {
        args.extend(["--set".to_owned(), quoted(more)]);
    }
    args.join(" ")
}

/// After a start that went wrong in a window of its own (a double click):
/// the text stays until a key is pressed.
pub(crate) fn hold_window() {
    if std::io::stdin().is_terminal() {
        print!("Press Enter to close this window.");
        let _ = std::io::stdout().flush();
        let _ = std::io::stdin().read_line(&mut String::new());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> Play {
        Play {
            exe: None,
            series_s: false,
            res: "1440".to_owned(),
            dlss: "quality".to_owned(),
            framegen: None,
            framegen_ready: false,
            no_framegen_ready: false,
            fg_type: "auto".to_owned(),
            fps: 1000,
            more: Vec::new(),
            preload: false,
        }
    }

    #[test]
    fn a_restart_keeps_the_options_of_the_command_line() {
        use clap::Parser;
        #[derive(clap::Parser)]
        struct Line {
            #[command(flatten)]
            play: Play,
        }
        let exe = Path::new(r"C:\Games\Title's\game_scarlett_master.exe");
        let first = [
            "x", "--series-s", "--dlss", "performance", "--framegen", "2", "--fg-type", "dlss", "--set", "MIRANDA_MFG_UNLOCKER=1", "--set",
            "MIRANDA_X=a b", "--preload",
        ];
        let o = Line::try_parse_from(first).unwrap().play;
        let args = restart_args(&o, exe);
        assert_eq!(
            args,
            r"play 'C:\Games\Title''s\game_scarlett_master.exe' --series-s --res '1440' --dlss 'performance' --framegen 2 --fg-type 'dlss' --fps 1000 --set 'MIRANDA_MFG_UNLOCKER=1' --set 'MIRANDA_X=a b'"
        );
        // Read back as PowerShell reads it: the same options again, and no preload.
        let mut words: Vec<String> = Vec::new();
        let (mut word, mut open, mut chars) = (String::new(), false, args.chars().peekable());
        while let Some(c) = chars.next() {
            match c {
                '\'' if open && chars.peek() == Some(&'\'') => {
                    word.push('\'');
                    chars.next();
                }
                '\'' => open = !open,
                ' ' if !open => words.push(std::mem::take(&mut word)),
                _ => word.push(c),
            }
        }
        words.push(word);
        assert_eq!(words[1], exe.to_string_lossy());
        let again = Line::try_parse_from(std::iter::once("x".to_owned()).chain(words.into_iter().skip(2))).unwrap().play;
        assert_eq!(restart_args(&again, exe), args);
        assert!(o.preload && !again.preload);
        let plain = Line::try_parse_from(["x"]).unwrap().play;
        assert_eq!(
            restart_args(&plain, exe),
            r"play 'C:\Games\Title''s\game_scarlett_master.exe' --res '1440' --dlss 'quality' --fg-type 'auto' --fps 1000"
        );
    }

    #[test]
    fn the_verbatim_prefix_goes_and_a_share_keeps_its_server() {
        let plain = |p: &str| without_verbatim_prefix(Path::new(p));
        assert_eq!(
            plain(r"\\?\C:\Games\Title\game_scarlett_master.exe"),
            Path::new(r"C:\Games\Title\game_scarlett_master.exe")
        );
        // What `canonicalize` gives a title on a network share or mapped drive: still a share.
        assert_eq!(
            plain(r"\\?\UNC\nas\games\Title\game_scarlett_master.exe"),
            Path::new(r"\\nas\games\Title\game_scarlett_master.exe")
        );
        assert_eq!(
            plain(r"D:\dump\game_scarlett_master.exe"),
            Path::new(r"D:\dump\game_scarlett_master.exe")
        );
    }

    #[test]
    fn a_plain_start_is_the_launchers() {
        let dir = Path::new(r"C:\nvidia");
        let (s, series_s) = settings(&options(), &[], Some(dir));
        assert!(!series_s);
        for (k, v) in SETTINGS {
            assert_eq!(s.get(*k).map(String::as_str), Some(*v), "{k}");
        }
        let get = |k: &str| s.get(k).map(String::as_str);
        assert_eq!(get("MIRANDA_NATIVE_1440P"), Some("1"));
        assert_eq!((get("MIRANDA_DLSS"), get("MIRANDA_DLSS_MODE")), (Some("1"), Some("quality")));
        assert_eq!(get("MIRANDA_STREAMLINE_DIR"), Some(r"C:\nvidia"));
        // frame generation off and not made ready: no swap chain of Streamline's, no memory held back
        assert!(!s.contains_key("MIRANDA_FRAMEGEN") && !s.contains_key("MIRANDA_FRAMEGEN_X"));
        assert!(!s.contains_key("MIRANDA_FSR_FRAMEGEN") && !s.contains_key("MIRANDA_TEXTURE_ROOM_PERCENT"));
        // ready, off, with a little memory held back for it, when asked
        let mut o = options();
        o.framegen_ready = true;
        let (s, _) = settings(&o, &[], Some(dir));
        let get = |k: &str| s.get(k).map(String::as_str);
        assert_eq!((get("MIRANDA_FRAMEGEN"), get("MIRANDA_FRAMEGEN_X")), (Some("1"), Some("0")));
        assert_eq!(get("MIRANDA_TEXTURE_ROOM_PERCENT"), Some("86"));
        assert_eq!(get("MIRANDA_FRAME_INTERVAL_US"), Some("1000"));
        assert_eq!((get("MIRANDA_MENU_DLSS"), get("MIRANDA_MENU_FRAMEGEN")), (Some("quality"), Some("0")));
        assert_eq!((get("MIRANDA_MENU_CONSOLE"), get("MIRANDA_MENU_FPS")), (Some("series-x"), Some("1000")));
    }

    #[test]
    fn without_nvidias_files_there_is_no_dlss() {
        let (s, _) = settings(&options(), &[], None);
        let get = |k: &str| s.get(k).map(String::as_str);
        assert!(!s.contains_key("MIRANDA_DLSS") && !s.contains_key("MIRANDA_FRAMEGEN"));
        assert_eq!(get("MIRANDA_MENU_DLSS"), Some("off"));
        // nor FSR 3 frame generation, off and not made ready
        assert!(!s.contains_key("MIRANDA_FSR_FRAMEGEN") && !s.contains_key("MIRANDA_FRAMEGEN_X"));
        assert!(!s.contains_key("MIRANDA_TEXTURE_ROOM_PERCENT"));
        assert_eq!(get("MIRANDA_MENU_FG_TYPE"), Some("auto"));
        // nor when asked: made ready without DLSS, the title's own FidelityFX check stopped the
        // game (#331, #459)
        let mut o = options();
        o.framegen_ready = true;
        let (s, _) = settings(&o, &[], None);
        assert!(!s.contains_key("MIRANDA_FSR_FRAMEGEN") && !s.contains_key("MIRANDA_FRAMEGEN_X"));
    }

    #[test]
    fn fsr_chosen_leaves_dlss_frame_generation_unasked() {
        let mut o = options();
        o.framegen = Some(3);
        let menu = parse_menu("MIRANDA_MENU_FG_TYPE=fsr\r\n");
        let (s, _) = settings(&o, &menu, Some(Path::new("x")));
        let get = |k: &str| s.get(k).map(String::as_str);
        assert_eq!((get("MIRANDA_DLSS"), get("MIRANDA_FRAMEGEN")), (Some("1"), None));
        assert_eq!((get("MIRANDA_FSR_FRAMEGEN"), get("MIRANDA_FRAMEGEN_X")), (Some("1"), Some("3")));
        assert_eq!((get("MIRANDA_MENU_FG_TYPE"), get("MIRANDA_MENU_FRAMEGEN")), (Some("fsr"), Some("3")));
        // dlss: no FSR 3
        o.fg_type = "dlss".to_owned();
        let (s, _) = settings(&o, &[], Some(Path::new("x")));
        assert_eq!((s.get("MIRANDA_FRAMEGEN").map(String::as_str), s.get("MIRANDA_FSR_FRAMEGEN")), (Some("1"), None));
    }

    #[test]
    fn old_and_new_log_names_are_pruned_together_by_their_dates() {
        let dir = std::env::temp_dir().join(format!("miranda-logs-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Five logs of each of the two older names, 8 of the new one, one of a script's: the 9 newest
        // of ours stay, the script's is never touched.
        let mut names = Vec::new();
        for day in 1..=5 {
            names.push(format!("victory-nvidia-play-2026110{day}-100000-1.log"));
            names.push(format!("play-2026101{day}-100000-1.log"));
        }
        for day in 1..=8 {
            names.push(format!("miranda-play-2026120{day}-100000-1.log"));
        }
        names.push("miranda-20260101-100000.log".to_owned());
        for n in &names {
            std::fs::write(dir.join(n), "x").unwrap();
        }
        let made = log_file(&dir).unwrap();
        assert!(made.file_name().unwrap().to_string_lossy().starts_with("miranda-play-"));
        let mut left: Vec<String> =
            std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        // The nine newest by date: the eight of the new name and the newest of the old ones.
        let mut want: Vec<String> = (1..=8).map(|d| format!("miranda-play-2026120{d}-100000-1.log")).collect();
        want.push("victory-nvidia-play-20261105-100000-1.log".to_owned());
        want.push("miranda-20260101-100000.log".to_owned());
        want.sort();
        assert_eq!(left, want);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_switch_names_are_honoured_and_the_new_ones_win() {
        // In the menu's file.
        let (menu, old) = parse_menu_old(
            "VICTORY_MENU_FG_TYPE=fsr\r\nVICTORY_AMBIENT=0.5\r\nMIRANDA_AMBIENT=0.7\r\nVICTORY_BVH_BUILDER=1\r\n",
        );
        assert_eq!(old, ["VICTORY_MENU_FG_TYPE", "VICTORY_AMBIENT", "VICTORY_BVH_BUILDER"]);
        let (s, _) = settings(&options(), &menu, Some(Path::new("x")));
        let get = |k: &str| s.get(k).map(String::as_str);
        assert_eq!(get("MIRANDA_MENU_FG_TYPE"), Some("fsr"));
        assert_eq!((get("MIRANDA_AMBIENT"), get("MIRANDA_BVH_BUILDER")), (Some("0.7"), Some("1")));
        assert!(!s.keys().any(|k| k.starts_with("VICTORY_")));
        // In `--set`, over the menu's file.
        let mut o = options();
        o.more = ["VICTORY_AMBIENT=0.1", "MIRANDA_AMBIENT=0.2", "VICTORY_ONLY=3", "MIRANDA_NEW=4"].map(String::from).to_vec();
        let (pairs, old) = set_pairs(&o.more);
        assert_eq!(old, ["VICTORY_AMBIENT", "VICTORY_ONLY"]);
        assert_eq!(pairs.len(), 4);
        let (s, _) = settings(&o, &menu, Some(Path::new("x")));
        let get = |k: &str| s.get(k).map(String::as_str);
        assert_eq!((get("MIRANDA_AMBIENT"), get("MIRANDA_ONLY"), get("MIRANDA_NEW")), (Some("0.2"), Some("3"), Some("4")));
        assert!(!s.keys().any(|k| k.starts_with("VICTORY_")));
    }

    #[test]
    fn what_the_menu_saved_goes_over_the_options() {
        let menu = parse_menu(
            "# Saved by the F1 menu\r\nMIRANDA_MENU_FRAMEGEN=6\r\nMIRANDA_MENU_CONSOLE=series-s\r\n\
             MIRANDA_MENU_DLSS=performance\r\nMIRANDA_MENU_FPS=60\r\nMIRANDA_BVH_BUILDER=\r\n\
             MIRANDA_AMBIENT=0.5\r\nMIRANDA_EARLY_DEPTH=\r\nnot a setting=1\r\n",
        );
        let (s, series_s) = settings(&options(), &menu, Some(Path::new("x")));
        let get = |k: &str| s.get(k).map(String::as_str);
        assert!(series_s);
        // the Series S profile has no picture size of its own
        assert_eq!(get("MIRANDA_NATIVE_1440P"), None);
        assert_eq!((get("MIRANDA_DLSS_MODE"), get("MIRANDA_FRAMEGEN_X")), (Some("performance"), Some("6")));
        assert_eq!(get("MIRANDA_TEXTURE_ROOM_PERCENT"), Some("80"));
        assert_eq!(get("MIRANDA_FRAME_INTERVAL_US"), Some("16667"));
        // a switch with a value is set, an empty one unset; the menu's own choices are not switches
        assert_eq!((get("MIRANDA_AMBIENT"), get("MIRANDA_EARLY_DEPTH")), (Some("0.5"), None));
        assert_eq!(get("MIRANDA_BVH_BUILDER"), None);
        assert_eq!(get("MIRANDA_MENU_FRAMEGEN"), Some("6"));
    }

    #[test]
    fn the_series_s_picture_sets_the_scene() {
        let get = |s: &BTreeMap<String, String>, k: &str| s.get(k).cloned();
        let s_menu = |more: &str| parse_menu(&format!("MIRANDA_MENU_CONSOLE=series-s\r\n{more}"));
        // not saved yet: the DLSS mode's size, and the mode as it was
        let (s, _) = settings(&options(), &s_menu("MIRANDA_MENU_DLSS=balanced\r\n"), Some(Path::new("x")));
        assert_eq!(get(&s, "MIRANDA_MENU_S_RES").as_deref(), Some("626"));
        assert_eq!(get(&s, "MIRANDA_DLSS_MODE").as_deref(), Some("balanced"));
        // 540 with DLSS: its performance mode, whatever the DLSS line held
        let (s, _) = settings(&options(), &s_menu("MIRANDA_MENU_DLSS=quality\r\nMIRANDA_MENU_S_RES=540\r\n"), Some(Path::new("x")));
        assert_eq!(get(&s, "MIRANDA_DLSS_MODE").as_deref(), Some("performance"));
        assert_eq!(get(&s, "MIRANDA_MENU_DLSS").as_deref(), Some("performance"));
        assert_eq!(get(&s, "MIRANDA_FSR_PATH"), None);
        // 360 with DLSS: ultra performance
        let (s, _) = settings(&options(), &s_menu("MIRANDA_MENU_DLSS=quality
MIRANDA_MENU_S_RES=360
"), Some(Path::new("x")));
        assert_eq!(get(&s, "MIRANDA_DLSS_MODE").as_deref(), Some("ultraperformance"));
        assert_eq!(get(&s, "MIRANDA_MENU_S_RES").as_deref(), Some("360"));
        // DLAA is 1080
        let (s, _) = settings(&options(), &s_menu("MIRANDA_MENU_DLSS=dlaa\r\n"), Some(Path::new("x")));
        assert_eq!((get(&s, "MIRANDA_DLSS_MODE").as_deref(), get(&s, "MIRANDA_MENU_S_RES").as_deref()), (Some("dlaa"), Some("1080")));
        // without DLSS (off, or no NVIDIA files): the game's 720, never the title's FidelityFX path
        for (more, dir) in [("MIRANDA_MENU_DLSS=off\r\nMIRANDA_MENU_S_RES=540\r\n", Some(Path::new("x"))), ("MIRANDA_MENU_S_RES=540\r\n", None)] {
            let (s, _) = settings(&options(), &s_menu(more), dir);
            assert_eq!((get(&s, "MIRANDA_DLSS"), get(&s, "MIRANDA_FSR_PATH"), get(&s, "MIRANDA_DLSS_MODE")), (None, None, None));
            assert_eq!(get(&s, "MIRANDA_MENU_S_RES").as_deref(), Some("720"));
        }
        // 720 without DLSS: the game as it is
        let (s, _) = settings(&options(), &s_menu("MIRANDA_MENU_DLSS=off\r\nMIRANDA_MENU_S_RES=720\r\n"), None);
        assert_eq!((get(&s, "MIRANDA_FSR_PATH"), get(&s, "MIRANDA_DLSS_MODE")), (None, None));
        // Series X: the Series S size changes nothing
        let (s, series_s) = settings(&options(), &parse_menu("MIRANDA_MENU_S_RES=540\r\n"), Some(Path::new("x")));
        assert!(!series_s);
        assert_eq!((get(&s, "MIRANDA_DLSS_MODE").as_deref(), get(&s, "MIRANDA_FSR_PATH")), (Some("quality"), None));
    }

    #[test]
    fn options_and_set_are_applied() {
        let mut o = options();
        (o.res, o.dlss, o.framegen, o.fps) = ("1080to1440".to_owned(), "off".to_owned(), Some(4), 30);
        o.more = vec!["MIRANDA_AMBIENT=0".to_owned(), "MIRANDA_NEW = 2".to_owned()];
        let (s, _) = settings(&o, &[], Some(Path::new("x")));
        let get = |k: &str| s.get(k).map(String::as_str);
        assert_eq!((get("MIRANDA_RENDER_1080P"), get("MIRANDA_NATIVE_1440P")), (Some("1"), None));
        // no DLSS, so no frame generation either
        assert_eq!((get("MIRANDA_DLSS"), get("MIRANDA_FRAMEGEN")), (None, None));
        assert_eq!(get("MIRANDA_FRAME_INTERVAL_US"), Some("33333"));
        assert_eq!((get("MIRANDA_AMBIENT"), get("MIRANDA_NEW")), (Some("0"), Some("2")));
    }

    /// AMD's files are offered only to cards without DLSS Frame Generation (or FSR 3 chosen).
    #[test]
    fn cards_with_dlss_frame_generation() {
        use miranda_hle::streamline::dlss_framegen_card as fg;
        assert!(fg("NVIDIA GeForce RTX 5070") && fg("NVIDIA GeForce RTX 4070 SUPER") && fg("NVIDIA GeForce RTX 5090 Laptop GPU"));
        assert!(!fg("NVIDIA GeForce RTX 3080 Ti") && !fg("NVIDIA GeForce RTX 2060") && !fg("NVIDIA GeForce GTX 1080"));
        assert!(!fg("AMD Radeon RX 7900 XTX") && !fg("Intel(R) Arc(TM) A770 Graphics") && !fg(""));
        // Workstation cards (#312): Ada and Blackwell have it, Turing and Ampere not.
        assert!(fg("NVIDIA RTX PRO 4000 Blackwell SFF Edition") && fg("NVIDIA RTX 2000 Ada Generation") && fg("NVIDIA RTX 6000 Ada Generation"));
        assert!(!fg("Quadro RTX 5000") && !fg("NVIDIA Quadro RTX 4000") && !fg("NVIDIA RTX A4500") && !fg("NVIDIA RTX A2000 12GB"));
    }

    /// MFG Unlocker is offered only to RTX 20 and 30 cards.
    #[test]
    fn cards_offered_mfg_unlocker() {
        assert!(older_rtx("NVIDIA GeForce RTX 3080 Ti") && older_rtx("NVIDIA GeForce RTX 2060 SUPER") && older_rtx("NVIDIA GeForce RTX 3050 Laptop GPU"));
        assert!(!older_rtx("NVIDIA GeForce RTX 5070") && !older_rtx("NVIDIA GeForce RTX 4090") && !older_rtx("NVIDIA GeForce GTX 1080"));
        assert!(!older_rtx("NVIDIA RTX A2000") && !older_rtx("AMD Radeon RX 7900 XTX") && !older_rtx(""));
    }

    /// Settings read again after `prepare` clears the others survive it.
    #[test]
    fn paths_and_the_named_card_are_kept() {
        for k in ["MIRANDA_HOME", "MIRANDA_ADAPTER", "MIRANDA_CACHE_DIR", "MIRANDA_DATA_DIR"] {
            assert!(KEPT.contains(&k), "{k}");
        }
    }

    #[test]
    fn stamps_are_dates() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(1_795_753_200), "20261127-042000");
        assert_eq!(stamp(951_782_400), "20000229-000000");
    }
}
