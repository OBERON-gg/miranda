use std::path::Path;

use anyhow::{Context, Result};

use crate::{Console, Unimplemented};

#[path = "native_1440p.rs"]
mod native_1440p;

#[cfg(any(windows, test))]
const SKIP_CPU_CHECK_ENV: &str = "MIRANDA_SKIP_CPU_CHECK";

#[cfg(any(windows, test))]
fn skip_cpu_check(value: Option<&str>) -> bool {
    value == Some("1")
}

#[cfg(any(windows, test))]
fn check_cpu_features_with(has_avx2: bool, skip_env: Option<&str>) -> Result<()> {
    if has_avx2 || skip_cpu_check(skip_env) {
        return Ok(());
    }
    anyhow::bail!(
        "this CPU does not support AVX2, which Xbox Series titles require; \
         set {SKIP_CPU_CHECK_ENV}=1 to bypass this check (for example under CPU emulation such as Intel SDE)"
    );
}

/// Pre-flight check before executing title code: Xbox Series binaries are
/// compiled for Zen 2 and require AVX2.
#[cfg(windows)]
fn check_cpu_features() -> Result<()> {
    #[cfg(target_arch = "x86_64")]
    let has_avx2 = std::arch::is_x86_feature_detected!("avx2");
    #[cfg(not(target_arch = "x86_64"))]
    let has_avx2 = true;
    let skip = std::env::var(SKIP_CPU_CHECK_ENV).ok();
    check_cpu_features_with(has_avx2, skip.as_deref())
}

/// The executable a run was pointed at: the file itself, or, given a folder, the one
/// executable in it (of several, the one whose name begins with `game`).
/// What to tell when the executable is not the retail build that the 1440p
/// and DLSS patches know: often it is that build, changed in place by
/// another tool (an FPS unlock changed 6 bytes and kept the stock file as
/// `.exe.bak`: issue #6 of the public repository). A file beside it whose
/// name begins as the executable's, of the same size, that hashes to the
/// retail build is named.
fn changed_copy(exe: &Path) -> String {
    let len = std::fs::metadata(exe).map_or(0, |m| m.len());
    let stem = exe.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
    let stock = exe
        .parent()
        .and_then(|dir| std::fs::read_dir(dir).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|p| {
            p.as_path() != exe
                && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.to_ascii_lowercase().starts_with(&stem))
                && std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() == len)
        })
        .find(|p| std::fs::read(p).is_ok_and(|bytes| blake3::hash(&bytes).to_hex().as_str() == native_1440p::RETAIL_BUILD));
    match stock {
        Some(stock) => format!(
            "{} is not the unchanged retail executable: it was changed in place (for example by an FPS patch). The unchanged one is {}: copy it back over the changed one, or choose the 1080p class or DLSS off. (For more than 30 fps use the launcher's frame-rate setting.)",
            exe.display(),
            stock.display()
        ),
        None => format!(
            "{} is not the unchanged retail executable of version 1.0.2.1 (another build, or changed in place, for example by an FPS patch). 1440p output and DLSS need the unchanged file: restore it, or choose the 1080p class or DLSS off.",
            exe.display()
        ),
    }
}

fn title_executable(given: &Path) -> Result<std::path::PathBuf> {
    if !given.is_dir() {
        anyhow::ensure!(given.exists(), "{} does not exist: give the title's executable, or the folder it is in", given.display());
        return Ok(given.to_path_buf());
    }
    let mut exes: Vec<std::path::PathBuf> = std::fs::read_dir(given)
        .with_context(|| format!("listing {}", given.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")))
        .collect();
    exes.sort();
    let game = |p: &std::path::PathBuf| {
        p.file_name().is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().starts_with("game"))
    };
    if exes.len() > 1 && exes.iter().filter(|p| game(p)).count() == 1 {
        exes.retain(game);
    }
    match exes.as_slice() {
        [one] => Ok(one.clone()),
        [] => anyhow::bail!(
            "{} is a folder with no executable in it: give the title's executable, or the folder it is in",
            given.display()
        ),
        _ => anyhow::bail!("{} is a folder with {} executables in it: give the title's own", given.display(), exes.len()),
    }
}

#[cfg(windows)]
pub fn run(
    exe: &Path,
    unimplemented: Unimplemented,
    strict: bool,
    execute: bool,
    console: Console,
) -> Result<()> {
    use std::sync::Arc;
    use miranda_hle::{HleResolver, HostPolicy};
    use miranda_loader::{BindReport, UnimplementedPolicy, WithTitleDlls};

    if execute {
        check_cpu_features()?;
    }
    // A title that relaunched itself: the old process must be gone first.
    miranda_hle::modules::lifecycle::wait_for_previous();
    let cfg = miranda_core::Config::load()?;
    // DLSS and frame generation (`MIRANDA_DLSS`, `MIRANDA_FRAMEGEN`): Streamline
    // is loaded before anything of the title or the host GPU, and fails soft;
    // only if it offers one of them does the title render through its
    // FidelityFX path, which DLSS takes over (`native_1440p::prepare_upscaler`).
    let mut asked = miranda_hle::streamline::Asked::from_env().map_err(anyhow::Error::msg)?;
    asked.series_s = matches!(console, Console::SeriesS);
    let available = miranda_hle::streamline::init(&asked);
    // `MIRANDA_FSR_PATH=1`: the title's FidelityFX path at MIRANDA_DLSS_MODE's
    // scale with its own FidelityFX upscaling (no Streamline): DLSS's
    // comparison, and on Series X what that path alone looks like.
    let fsr_path = std::env::var_os("MIRANDA_FSR_PATH").is_some_and(|v| v == "1");
    // (FSR 3 frame generation reads the upscaling's inputs as DLSS Frame
    // Generation does: the title renders through its FidelityFX path too.)
    let upscaler = (available.dlss || available.framegen || available.fsr_framegen || fsr_path).then_some(asked.mode);
    // What this card does for frame generation (also on the picture for the first seconds).
    for (i, line) in miranda_hle::streamline::notice_at_start().iter().enumerate() {
        println!("{}{line}", if i == 0 { "frame gen      " } else { "               " });
    }
    if fsr_path && !asked.any() {
        println!("upscaling      the title's own FidelityFX at the {} scale (MIRANDA_FSR_PATH=1)", asked.mode.name());
    }
    if asked.any() {
        println!(
            "upscaling      DLSS {}, frame generation {}{}",
            if available.dlss { "on" } else if asked.dlss { "asked, not available" } else { "off" },
            if available.framegen { "on" } else if asked.framegen { "asked, not available" } else { "off" },
            upscaler.map(|m| format!(", scene at the {} scale ({})", m.name(), m.scale())).unwrap_or_default()
        );
    }
    // A folder in place of the executable: the title's executable in it (reading a folder
    // as a file fails with "Access is denied", which says nothing of the mistake).
    let found = title_executable(exe)?;
    let exe = found.as_path();
    let original = std::fs::read(exe).with_context(|| format!("reading {}", exe.display()))?;
    let mut prepared = miranda_loader::prepare(&original)?;
    let hash = prepared.original_hash.to_hex();
    let build = miranda_game::identify(&hash);
    match build {
        Some(build) => println!("build          {} ({hash})", build.label),
        None => println!("build          unknown ({hash})"),
    }
    // (Not with the title's FidelityFX path asked for: DLSS, frame
    // generation and `MIRANDA_FSR_PATH` take the title's FidelityFX
    // upscaler, which the known build's patches turn off.)
    apply_title_patches(&mut prepared, build, upscaler.is_none())?;

    // A 1440p output instead of the Series X's 4K one (`native_1440p`): the
    // patched image goes to a folder of its own, beside the stock one.
    let render_1080p = std::env::var("MIRANDA_RENDER_1080P").as_deref() == Ok("1");
    let native_1440p = render_1080p || std::env::var("MIRANDA_NATIVE_1440P").as_deref() == Ok("1");
    let images = if native_1440p {
        anyhow::ensure!(matches!(console, Console::SeriesX), "1440p output needs the Series X profile");
        if upscaler.is_some() && render_1080p {
            println!("display        MIRANDA_RENDER_1080P is left out: MIRANDA_DLSS_MODE sets the scene's size");
        }
        let (w, h) = native_1440p::prepare(&mut prepared, render_1080p && upscaler.is_none())
            .map_err(|e| if miranda_game::identify(&hash).is_some() { e } else { e.context(changed_copy(exe)) })?;
        // The display mode reported to the title stays the 3840x2160 default
        // (`dxgi::display_size`), as on Series S: the output is 1440p from the
        // title's own settings (`native_1440p::prepare`).
        // SAFETY: nothing else runs yet; the title reads this later.
        unsafe {
            std::env::set_var("MIRANDA_NATIVE_1440P", "1");
        }
        match upscaler.map(|mode| (mode, native_1440p::prepare_upscaler(&mut prepared, mode))) {
            Some((mode, Ok(()))) => {
                let [rw, rh] = mode.render_size([native_1440p::WIDTH, native_1440p::HEIGHT]);
                println!(
                    "display        {}x{} SDR, scene {rw}x{rh} through the title's FidelityFX path ({})",
                    native_1440p::WIDTH,
                    native_1440p::HEIGHT,
                    mode.name()
                );
                cfg.cache_subdir(&format!("images/native-1440p-upscaler-{}-sdr", mode.name()))?
            }
            other => {
                if let Some((_, Err(e))) = other {
                    println!("upscaling      the title's FidelityFX path was not patched in: {e:#}");
                }
                println!("display        {}x{} SDR, scene {w}x{h}", native_1440p::WIDTH, native_1440p::HEIGHT);
                cfg.cache_subdir(if render_1080p { "images/1080p-to-1440p-sdr" } else { "images/native-1440p-sdr" })?
            }
        }
    } else if let Some(mode) = upscaler {
        match native_1440p::prepare_upscaler(&mut prepared, mode) {
            Ok(()) => {
                println!("display        the title's output, scene at {} of it through its FidelityFX path ({})", mode.scale(), mode.name());
                cfg.cache_subdir(&format!("images/upscaler-{}", mode.name()))?
            }
            Err(e) => {
                println!("upscaling      the title's FidelityFX path was not patched in: {e:#}");
                cfg.cache_subdir("images")?
            }
        }
    } else if std::env::var("MIRANDA_RENDERER_TEMPORAL").as_deref() == Ok("1") {
        match native_1440p::prepare_temporal(&mut prepared) {
            Ok(()) => {
                println!("display        the title's own temporal pass (renderer 6), not its FidelityFX path (MIRANDA_RENDERER_TEMPORAL=1)");
                cfg.cache_subdir("images/renderer-temporal")?
            }
            Err(e) => {
                println!("display        the renderer was not patched: {e:#}");
                cfg.cache_subdir("images")?
            }
        }
    } else {
        cfg.cache_subdir("images")?
    };
    miranda_hle::modules::d3d12x::use_shader_cache(cfg.cache_subdir("shaders")?);
    let image = miranda_loader::load(&prepared, &images)?;
    // The program is mapped from the copy `load` wrote: the file's bytes
    // and their patched copy are not read again, and were held for the
    // whole run (two blocks of 114.7 MB each for the title, in
    // physical memory: run 65's memory map).
    let image_name = prepared.file_name();
    drop(prepared);
    drop(original);
    miranda_hle::runtime::set_main_image(image.base());
    miranda_hle::streamline::camprobe::set_title(
        image.base(),
        image.info().size_of_image as usize,
        miranda_loader::main_tls_index(),
    );
    if let Some(pool) = build.and_then(|b| b.stream_pool) {
        miranda_hle::modules::xmem::watch_title_pool(image.base(), pool.used, pool.budget, pool.peak);
    }
    if miranda_hle::modules::xmem::pool_hook_on() {
        // Counts only: the two calls of the title's pager that hand out and take
        // back pool memory are counted and then made as before.
        match build.and_then(|b| b.pool_map_calls) {
            None => println!("pool calls     not counted: no offsets for this build (MIRANDA_POOL_HOOK_COUNT=1)"),
            Some(calls) => {
                // SAFETY: the image is mapped at its base and no title thread
                // has run yet; the offsets are checked against its bytes first.
                let counted = unsafe {
                    miranda_hle::modules::xmem::count_pool_map_calls(
                        image.base(),
                        (calls.alloc.rva, calls.alloc.expect),
                        (calls.free.rva, calls.free.expect),
                    )
                };
                match counted {
                    Ok(()) => println!("pool calls     the title's pool map calls are counted (MIRANDA_POOL_HOOK_COUNT=1, counts only)"),
                    Err(e) => println!("pool calls     {e}"),
                }
            }
        }
    }
    miranda_hle::runtime::set_image_path(image.base(), exe);
    println!(
        "mapped at     {:#x} (preferred {:#x})",
        image.base(),
        image.info().image_base
    );
    let resolver = HleResolver::new(if strict {
        HostPolicy::none()
    } else {
        HostPolicy::default()
    });
    let wanted = |dll: &str| title_dll(&resolver.host, dll);
    let title_dir = exe.parent().unwrap_or(Path::new("."));
    // A missing manifest leaves id 0 and no storage quota.
    let manifest =
        std::fs::read_to_string(title_dir.join("MicrosoftGame.config")).unwrap_or_default();
    let title = miranda_hle::runtime::Title::from_manifest(&manifest);
    let storage = cfg.data_subdir(&format!("{:08X}/storage", title.id))?;
    println!(
        "title          {:08X}, storage {} ({} MB)",
        title.id,
        storage.display(),
        title.storage_bytes >> 20
    );
    // The console's fixed drives: the package as `G:`, temporary files `T:`.
    miranda_hle::modules::files::mount_at('G', title_dir);
    let temp = cfg.data_subdir(&format!("{:08X}/temp", title.id))?;
    miranda_hle::modules::files::mount_at('T', &temp);
    // The F1 menu's save sharing, and an import it staged put in place before the title runs.
    if let Some(data) = storage.parent()
        && let Some(line) = miranda_hle::save_share::start(data, title_dir)
    {
        println!("saves          {line}");
    }
    miranda_hle::runtime::set_title(miranda_hle::runtime::Title { storage, ..title });
    miranda_hle::console::set(match console {
        Console::SeriesX => miranda_hle::console::Console::SeriesX,
        Console::SeriesS => miranda_hle::console::Console::SeriesS,
    });
    println!("console        {}", miranda_hle::console::current().name());
    let dlls = miranda_loader::load_title_dlls(image.info(), title_dir, &images, &wanted)?;
    for (name, dll) in &dlls {
        println!("title dll      {name} at {:#x}", dll.base());
        miranda_hle::runtime::set_image_path(dll.base(), &title_dir.join(name));
    }
    let imported: Vec<&str> = image
        .info()
        .imports
        .iter()
        .map(|m| m.dll.as_str())
        .collect();
    let mapped: Vec<&str> = dlls.iter().map(|(name, _)| name.as_str()).collect();
    let absent = absent_title_dlls(&imported, &mapped, &wanted);
    if !absent.is_empty() {
        let message = format!(
            "{} not in {}, and neither the host nor Miranda provides {}: the package is \
             incomplete; copy every file of the package next to the executable",
            absent.join(", "),
            title_dir.display(),
            if absent.len() == 1 { "it" } else { "them" },
        );
        println!("missing dlls   {message}");
        // None of their imports can be bound, so the title stops at its first
        // call into one (the game, build 1.0.2.1, at +0x2237178 during
        // System Init, #930) with nothing saying why. Stubs only if asked for.
        if execute && matches!(unimplemented, Unimplemented::Trap) {
            anyhow::bail!(
                "the title's own DLLs are missing: {message} (`--unimplemented zero` runs it anyway)"
            );
        }
    }

    let policy = match unimplemented {
        Unimplemented::Trap => UnimplementedPolicy::Trap,
        Unimplemented::Zero => UnimplementedPolicy::ReturnZero,
    };
    let with_dlls = WithTitleDlls {
        inner: &resolver,
        dlls: &dlls,
    };
    // The title's Bink exports go through the movie skipper when
    // MIRANDA_SKIP_BINK asks for it (bound as before otherwise); beneath
    // the FidelityFX interposer, which only looks at its own DLL.
    let with_dlls = miranda_hle::modules::bink::SkipMovies { inner: &with_dlls };
    // The builder's two methods get wrappers when compacted sizes are
    // answered; every other import binds as before.
    #[cfg(windows)]
    let with_dlls = BuilderWatch(&with_dlls);
    let show = |name: &str, report: BindReport| {
        println!(
            "bound          {name}: {} hle, {} host, {} title, {} missing",
            report.hle,
            report.host,
            report.title,
            report.missing.len()
        );
        for m in &report.missing {
            println!("  missing      {}!{}", m.dll, m.symbol);
        }
    };
    for (name, dll) in &dlls {
        show(name, dll.bind_imports(&with_dlls, policy)?);
    }
    let exe_name = exe.file_name().unwrap_or_default().to_string_lossy();
    // The title's FidelityFX calls go through ours when DLSS or frame
    // generation is on (bound as before otherwise).
    let interposed = miranda_hle::modules::fidelityfx::Interpose { inner: &with_dlls };
    show(&exe_name, image.bind_imports(&interposed, policy)?);
    // Key caps in the title's button prompts while MOUSE AND KEYBOARD is on (issue #3:
    // the title has gamepad pictures only, and sees the keys as a gamepad).
    // `MIRANDA_PROMPTS=gamepad` keeps the gamepad pictures.
    #[cfg(windows)]
    if execute && std::env::var_os("MIRANDA_PROMPTS").is_none_or(|mode| mode != "gamepad") {
        show_keys_in_prompts(&image, build);
    }
    #[cfg(windows)]
    if execute && let Some(build) = build {
        read_pause_flags(&image, build.pause);
    }
    #[cfg(windows)]
    if execute && miranda_hle::modules::seat::wanted() {
        read_seat(&image, build);
    }
    #[cfg(windows)]
    if execute && miranda_hle::modules::uimouse::on() {
        place_menu_mouse(&image, build);
    }
    #[cfg(windows)]
    if execute && std::env::var_os("MIRANDA_MOUSE_LOOK_LOG").is_some_and(|v| v == "1") {
        probe_mouse_look(&image, build);
    }
    if execute {
        let size = image.info().size_of_image as usize;
        // SAFETY: the image stays mapped, and nothing of it has run yet.
        unsafe { miranda_loader::write_sites::apply_asked(&image_name, image.base(), size) };
    }
    // The frame rate. MIRANDA_FRAME_INTERVAL_MS, or else
    // MIRANDA_FRAME_INTERVAL_US (the launcher's no-cap default of 1000):
    // our frame clock ticks at that interval (miranda-gpu), and the title
    // is given the matching rate in place of its setting's 30
    // (MIRANDA_TITLE_FPS overrides it; `off` leaves the title alone).
    // The US switch used to move only our clock. The title then kept its
    // 30, and a frame that ran past 33.3 ms waited for the next tick of
    // that clock: the present locked at 66.7 ms while the frame was ~30 ms
    // of work.
    #[cfg(windows)]
    if execute {
        use miranda_loader::frame_rate::{
            Patched, SITES, apply, asked_interval_ms, asked_interval_us, title_interval_us, title_rate,
        };
        let clock = asked_interval_ms()
            .map(|ms| (ms, "MIRANDA_FRAME_INTERVAL_MS"))
            .or_else(|| asked_interval_us().map(|us| (us as f64 / 1000.0, "MIRANDA_FRAME_INTERVAL_US")));
        if let Some((ms, from)) = clock {
            let asked = std::env::var("MIRANDA_TITLE_FPS").ok();
            match title_rate(ms, asked.as_deref()) {
                Some(rate) => {
                    let size = image.info().size_of_image as usize;
                    // SAFETY: the image stays mapped and nothing of it has run yet.
                    let done = unsafe { apply(image.base(), size, rate, &SITES) };
                    let patched = done.iter().filter(|d| **d == Patched::Done).count();
                    println!(
                        "frame rate: our clock {ms} ms ({from}); the title's rate {rate} ({patched} of {} reads of its setting patched; it asks for {} us at 60 Hz)",
                        SITES.len(),
                        title_interval_us(rate, false)
                    );
                }
                None => println!("frame rate: our clock {ms} ms ({from}); the title's own rate (30) left as it is"),
            }
        }
    }
    if !execute {
        println!("not executing (pass --execute to start the title)");
        return Ok(());
    }
    miranda_loader::report_crashes();
    miranda_loader::log_crashes_to(temp.with_file_name("crashes.log"));
    miranda_hle::runtime::use_console_timers();
    #[cfg(feature = "diagnostics")]
    diagnostics(&image, &cfg);
    let late = LateDlls {
        host: resolver.host.clone(),
        title_dir: title_dir.to_owned(),
        cache_dir: images,
        policy,
        mapped: std::sync::Mutex::new(dlls.clone()),
        lock: LoaderLock::default(),
    };
    miranda_hle::runtime::set_title_dll_loader(Box::new(move |file| {
        late.load(file, show).map_err(|e| format!("{e:#}"))
    }));
    // SAFETY: imports are bound; from here on we run title code.
    let main = unsafe { Arc::new(image).spawn_main(dlls)? };
    let code = main
        .join()
        .map_err(|_| anyhow::anyhow!("title main thread panicked"))??;
    println!("title exited with {code}");
    Ok(())
}

/// Places the hook that redraws the title's gamepad button pictures as key caps of the
/// keys `bindings.ini` binds. Only while MOUSE AND KEYBOARD is on: a pad player keeps the gamepad pictures. The bindings
/// are read once, here: a key bound while playing shows after the next start.
#[cfg(windows)]
fn show_keys_in_prompts(image: &miranda_loader::LoadedImage, build: Option<&miranda_game::KnownBuild>) {
    let Some(keys) = miranda_hle::modules::gameinput::prompt_keys() else {
        println!("prompts        gamepad pictures: mouse and keyboard is off");
        return;
    };
    let Some(build) = build else {
        println!("prompts        gamepad pictures: key caps require a known build");
        return;
    };
    miranda_game::prompts::use_bound_keys(keys);
    // SAFETY: the original executable's hash matched this build. The mapped
    // image is bound and no title thread is running yet.
    match unsafe { miranda_game::prompts::hook::install(image, build.key_prompts, miranda_game::prompts::Style::KeyCaps) } {
        Ok(()) => println!("prompts        keyboard keys: hook placed"),
        Err(refused) => println!("prompts        gamepad pictures: {refused}"),
    }
}

/// Hands the title's pause flags to MOUSE AND KEYBOARD, after checking each lies in a
/// data section of the image (read only).
#[cfg(windows)]
fn read_pause_flags(image: &miranda_loader::LoadedImage, at: miranda_game::PauseOffsets) {
    let sizes = [(at.user_pause, 1), (at.menu_pause, 1), (at.system_pause, 1), (at.extra_pause, 4), (at.local_player, 8)];
    if let Some((rva, _)) = sizes.iter().find(|&&(rva, len)| !image.is_data(rva, len)) {
        println!("pause flags    not read: {rva:#x} is not in a data section");
        return;
    }
    let offsets = miranda_hle::modules::pause::Offsets {
        user_pause: at.user_pause,
        menu_pause: at.menu_pause,
        system_pause: at.system_pause,
        extra_pause: at.extra_pause,
        local_player: at.local_player,
    };
    // SAFETY: the build's hash matched, and every offset with its size was just checked
    // to lie in one of the mapped image's data sections.
    unsafe { miranda_hle::modules::pause::install(image.base(), offsets) };
    println!("pause flags    read: the mouse is let go while the title is paused");
}

/// Gives the menu mouse (`MIRANDA_UI_MOUSE=1`) the title's menu flags and the hook that puts
/// the focus under the cursor, after checking each flag lies in a data section of the image.
/// Another build, or a check that fails, leaves it off, and says so.
#[cfg(windows)]
fn place_menu_mouse(image: &miranda_loader::LoadedImage, build: Option<&miranda_game::KnownBuild>) {
    use miranda_hle::modules::uimouse::{Code, Offsets};
    let Some(build) = build else {
        println!("menu mouse     off: this build is not known (MIRANDA_UI_MOUSE=1)");
        return;
    };
    let at = build.ui_mouse;
    let flags = [(at.frontend_active, 1), (at.modal_manager, 8), (at.hud_manager, 8)];
    if let Some(&(rva, _)) = flags.iter().find(|&&(rva, len)| !image.is_data(rva, len)) {
        println!("menu mouse     off: {rva:#x} is not in a data section (MIRANDA_UI_MOUSE=1)");
        return;
    }
    let code = |f: miranda_game::TitleFunction| Code { rva: f.rva, expect: f.expect };
    let offsets = Offsets {
        frontend_active: at.frontend_active,
        modal_manager: at.modal_manager,
        screens_loop: code(at.screens_loop),
        get_bounds: code(at.get_bounds),
        controller_focusable: code(at.controller_focusable),
        manager_focusable: code(at.manager_focusable),
        leaf_focusable: code(at.leaf_focusable),
        dyn_list: code(at.dyn_list),
        list_item_id: code(at.list_item_id),
        controller_process_focus: code(at.controller_process_focus),
        controller_set_target: code(at.controller_set_target),
        manager_process_focus: code(at.manager_process_focus),
        manager_set_target: code(at.manager_set_target),
        screens_deactivate: code(at.screens_deactivate),
        controller_process: code(at.controller_process),
        controller_event: code(at.controller_event),
        map_update: code(at.map_update),
        map_vtable: at.map_vtable,
        controller_vtable: at.controller_vtable,
        manager_vtable: at.manager_vtable,
        manager_event: at.manager_event,
        nop_stub: at.nop_stub,
        hud_manager: at.hud_manager,
        hud_state_function: at.hud_state_function,
    };
    // SAFETY: the build's hash matched, the flags were just checked to lie in the mapped
    // image's data sections, and no title thread runs yet.
    match unsafe { miranda_hle::modules::uimouse::install(image.base(), &offsets) } {
        Ok(done) => println!("menu mouse     on for {}: {done} (MIRANDA_UI_MOUSE=1)", build.label),
        Err(e) => println!("menu mouse     {e} (MIRANDA_UI_MOUSE=1)"),
    }
}

/// `MIRANDA_MOUSE_LOOK_LOG=1`: looks for the title's look function in the image by its first
/// bytes and logs whether they begin in none, one or many places and where. Nothing is
/// changed. Any build is searched; the offset to compare with is the known build's.
#[cfg(windows)]
fn probe_mouse_look(image: &miranda_loader::LoadedImage, build: Option<&miranda_game::KnownBuild>) {
    const SCN_MEM_EXECUTE: u32 = 0x2000_0000;
    let code: Vec<(u32, u32)> = image
        .info()
        .sections
        .iter()
        .filter(|s| s.characteristics & SCN_MEM_EXECUTE != 0)
        .map(|s| (s.rva, s.virtual_size))
        .collect();
    // SAFETY: the code sections of the mapped image, which stays mapped; the title's threads
    // do not write code.
    let line = unsafe {
        miranda_hle::modules::mouselook::probe_image(
            image.base(),
            &code,
            miranda_game::mouse::LOOK_SIGNATURE,
            build.map(|_| miranda_game::mouse::LOOK_RVA),
        )
    };
    println!("{line}");
}

/// Starts the log-only seat check (`MIRANDA_KEYBOARD_DRIVING=1`) for a known build, after
/// checking each table lies in a data section of the image. Anything else leaves it off, and
/// says so in the log.
#[cfg(windows)]
fn read_seat(image: &miranda_loader::LoadedImage, build: Option<&miranda_game::KnownBuild>) {
    use miranda_hle::modules::seat;
    let Some(build) = build else {
        seat::not_installed("this build is not known, so there are no offsets for it");
        println!("seat check     off: this build is not known (MIRANDA_KEYBOARD_DRIVING=1)");
        return;
    };
    let at = build.seat;
    let tables = [
        (at.local_player, 8),
        (at.ped_comp_stride, 4),
        (at.ped_comp_map, 8),
        (at.ped_comp_pools, 8),
        (at.ped_pool, 8),
        (at.entity_pool_ped, 8),
        (at.comp_registry, at.comp_registry_len),
    ];
    if let Some((rva, _)) = tables.iter().find(|&&(rva, len)| !image.is_data(rva, len)) {
        seat::not_installed(&format!("{rva:#x} is not in a data section of build {}", build.label));
        println!("seat check     off: {rva:#x} is not in a data section (MIRANDA_KEYBOARD_DRIVING=1)");
        return;
    }
    let offsets = seat::Offsets {
        local_player: at.local_player,
        ped_comp_stride: at.ped_comp_stride,
        ped_comp_map: at.ped_comp_map,
        ped_comp_pools: at.ped_comp_pools,
        ped_pool: at.ped_pool,
        entity_pool_ped: at.entity_pool_ped,
        comp_registry: at.comp_registry,
    };
    // SAFETY: the build's hash matched and the image is mapped at its base; the reads are made
    // through the kernel and fail on an unmapped page.
    unsafe { seat::install(image.base(), offsets, build.label) };
    println!("seat check     on for {}: logs 'seat: ...' on each change; with mouse and keyboard on, a driver of a car, bike or boat gets the driving key layout (MIRANDA_KEYBOARD_DRIVING=1)", build.label);
}

/// The debugging aids (README): scheduled stack dumps, watched values and
/// memory saved on a crash.
#[cfg(all(windows, feature = "diagnostics"))]
fn diagnostics(image: &miranda_loader::LoadedImage, cfg: &miranda_core::Config) {
    miranda_loader::dump_stacks_on_schedule();
    miranda_loader::profile_on_schedule(miranda_hle::frame_phase);
    miranda_hle::modules::audio::capture::start();
    watch(image.base(), image.info().size_of_image as usize);
    timers(image.base(), image.info().size_of_image as usize);
    poke(image.base(), image.info().size_of_image as usize);
    // Debugging aid: `MIRANDA_CRASH_SAVE=<rva>:<len>,...` (hex) writes those
    // title ranges to `crash-<rva>.bin` in the cache dir on a crash.
    let size = image.info().size_of_image as usize;
    let ranges = std::env::var("MIRANDA_CRASH_SAVE").unwrap_or_default();
    let hex = |s: &str| usize::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok();
    miranda_loader::save_on_crash(
        ranges
            .split(',')
            .filter_map(|r| r.split_once(':'))
            .filter_map(|(rva, len)| Some((hex(rva)?, hex(len)?)))
            .filter(|&(rva, len)| rva.checked_add(len).is_some_and(|end| end <= size))
            .map(|(rva, len)| {
                let file = cfg.cache_dir.join(format!("crash-{rva:x}.bin"));
                (image.base() + rva, len, file)
            })
            .collect(),
    );
}

/// Debugging aid: `MIRANDA_WATCH=<rva>,...` (hex) logs the u32 at each
/// title+rva whenever it changes, polled every 5 ms (an engine's state, say).
#[cfg(all(windows, feature = "diagnostics"))]
fn watch(base: usize, size: usize) {
    let Ok(list) = std::env::var("MIRANDA_WATCH") else {
        return;
    };
    let rvas: Vec<usize> = list
        .split(',')
        .filter_map(|r| usize::from_str_radix(r.trim().trim_start_matches("0x"), 16).ok())
        .filter(|&rva| rva.checked_add(4).is_some_and(|end| end <= size))
        .collect();
    std::thread::spawn(move || {
        let mut seen = vec![None; rvas.len()];
        loop {
            for (&rva, seen) in rvas.iter().zip(&mut seen) {
                // SAFETY: four bytes inside the mapped image, checked above.
                let value = unsafe { ((base + rva) as *const u32).read_volatile() };
                if *seen != Some(value) {
                    eprintln!("Miranda: title+{rva:#x} = {value:#x}");
                    *seen = Some(value);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    });
}

/// Debugging aid: `MIRANDA_TIMER_LOG=1` logs the title's timers once a
/// second (`miranda_loader::frame_rate`): its frame time and limiter flag,
/// and each timer's two times, step in seconds and in milliseconds. Whether
/// game time keeps to the wall clock at any frame rate is read from these.
#[cfg(all(windows, feature = "diagnostics"))]
fn timers(base: usize, size: usize) {
    use miranda_loader::frame_rate::{FRAME_US, LIMITER_ON, TIMERS};
    if std::env::var("MIRANDA_TIMER_LOG").ok().as_deref() != Some("1") {
        return;
    }
    if TIMERS.iter().chain([&FRAME_US, &LIMITER_ON]).any(|&rva| rva + 0x14 > size) {
        return;
    }
    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        let u32_at = |rva: usize| {
            // SAFETY: inside the mapped image (checked above), title data.
            unsafe { ((base + rva) as *const u32).read_volatile() }
        };
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let timers: Vec<String> = TIMERS
                .iter()
                .map(|&t| {
                    let step = f32::from_bits(u32_at(t + 0xc));
                    format!("{} {} {step:.4} {}", u32_at(t), u32_at(t + 4), u32_at(t + 0x10))
                })
                .collect();
            eprintln!(
                "Miranda: the title's timers at {} ms: frame_us {} limiter {} frames {}; timers (time ms, frames, step s, step ms): {}",
                start.elapsed().as_millis(),
                u32_at(FRAME_US),
                u32_at(LIMITER_ON) & 0xff,
                miranda_hle::frames_begun(),
                timers.join(" | ")
            );
        }
    });
}

/// Debugging aid: `MIRANDA_POKE=<rva>:<byte>,...` (hex) writes the byte at
/// each title+rva twice a second. A title that ends itself when its main
/// loop has not ticked for a while (the game: 30 s) runs on
/// through slower frames with its tick flag poked. The address must be
/// writable title data.
#[cfg(all(windows, feature = "diagnostics"))]
fn poke(base: usize, size: usize) {
    let Ok(list) = std::env::var("MIRANDA_POKE") else {
        return;
    };
    let hex = |s: &str| usize::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok();
    let pokes: Vec<(usize, u8)> = list
        .split(',')
        .filter_map(|p| p.split_once(':'))
        .filter_map(|(rva, byte)| Some((hex(rva)?, u8::try_from(hex(byte)?).ok()?)))
        .filter(|&(rva, _)| rva < size)
        .collect();
    std::thread::spawn(move || {
        loop {
            for &(rva, byte) in &pokes {
                // SAFETY: a byte inside the mapped image, checked above.
                unsafe { ((base + rva) as *mut u8).write_volatile(byte) };
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    });
}

/// DLLs the host or our runtime provide are never taken from the title.
#[cfg(windows)]
fn title_dll(host: &miranda_hle::HostPolicy, dll: &str) -> bool {
    !host.allows(dll) && !miranda_hle::registry().iter().any(|m| m.serves(dll))
}

/// Binds imports of the title's acceleration-structure builder to the
/// wrappers that answer its compacted-size queries, when they are on.
#[cfg(windows)]
struct BuilderWatch<'a>(&'a dyn miranda_loader::ImportResolver);

#[cfg(windows)]
impl miranda_loader::ImportResolver for BuilderWatch<'_> {
    fn resolve(&self, dll: &str, symbol: &miranda_pe::ImportSymbol) -> miranda_loader::Resolution {
        use miranda_loader::{Provenance, Resolution};
        let found = self.0.resolve(dll, symbol);
        if let Resolution::Found {
            address,
            provenance: Provenance::Title,
        } = found
            && dll.eq_ignore_ascii_case("XboxBvhBuilder.dll")
            && let miranda_pe::ImportSymbol::Name { name, .. } = symbol
            && let Some(wrapper) = miranda_hle::dxr::hook(name, address)
        {
            return Resolution::Found {
                address: wrapper,
                provenance: Provenance::Title,
            };
        }
        found
    }
}

/// The DLLs among `imported` (the main image's static imports) that must
/// come from the title's folder (`wanted`) but were not mapped from it:
/// none of their imports can be bound. Each named once, case ignored.
#[cfg(any(windows, test))]
fn absent_title_dlls(
    imported: &[&str],
    mapped: &[&str],
    wanted: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let mut absent: Vec<String> = Vec::new();
    for &dll in imported {
        let known = |list: &[&str]| list.iter().any(|m| m.eq_ignore_ascii_case(dll));
        if wanted(dll) && !known(mapped) && !absent.iter().any(|a| a.eq_ignore_ascii_case(dll)) {
            absent.push(dll.to_owned());
        }
    }
    absent
}

/// Title DLLs the title loads itself (`LoadLibrary`) that nothing imports,
/// e.g. The title's upscaler behind its FidelityFX loader.
#[cfg(windows)]
struct LateDlls {
    host: miranda_hle::HostPolicy,
    title_dir: std::path::PathBuf,
    cache_dir: std::path::PathBuf,
    policy: miranda_loader::UnimplementedPolicy,
    /// Every title DLL mapped so far, to bind new ones against.
    mapped: std::sync::Mutex<Vec<(String, miranda_loader::LoadedImage)>>,
    lock: LoaderLock,
}

#[cfg(windows)]
impl LateDlls {
    /// Every `LoadLibrary` of the title comes here first. Returns a title
    /// image called `file`, mapping it and the title DLLs it needs first,
    /// binding them and running their `DllMain` on the calling thread, as
    /// the Windows loader would; `None` if `file` is no title image.
    fn load(
        &self,
        file: &str,
        show: impl Fn(&str, miranda_loader::BindReport),
    ) -> Result<Option<usize>> {
        use miranda_hle::runtime::{forget_image, image_named, set_image_path};
        // Waits while another thread initialises a DLL; a `DllMain` that
        // loads another DLL re-enters.
        self.lock.hold(|| {
            if let Some(base) = image_named(file) {
                return Ok(Some(base));
            }
            let new = {
                let mut mapped = self.mapped.lock().unwrap_or_else(|e| e.into_inner());
                let wanted = |dll: &str| title_dll(&self.host, dll) && image_named(dll).is_none();
                let new = miranda_loader::load_title_dll(
                    file,
                    &self.title_dir,
                    &self.cache_dir,
                    &wanted,
                )?;
                let hle = miranda_hle::HleResolver::new(self.host.clone());
                let old = miranda_loader::WithTitleDlls {
                    inner: &hle,
                    dlls: &mapped,
                };
                let resolver = miranda_loader::WithTitleDlls {
                    inner: &old,
                    dlls: &new,
                };
                // As at startup: Bink imports of DLLs loaded later too
                // (MIRANDA_SKIP_BINK; bound as before otherwise).
                let resolver = miranda_hle::modules::bink::SkipMovies { inner: &resolver };
                for (name, dll) in &new {
                    println!(
                        "title dll      {name} at {:#x} (loaded by the title)",
                        dll.base()
                    );
                    show(name, dll.bind_imports(&resolver, self.policy)?);
                    set_image_path(dll.base(), &self.title_dir.join(name));
                }
                // Visible before their `DllMain`s run, which may load more.
                mapped.extend(new.iter().cloned());
                new
            };
            let failed = new.iter().enumerate().find_map(|(i, (name, dll))| {
                // SAFETY: bound above, dependencies attached first.
                let attached = unsafe { dll.attach() };
                attached
                    .err()
                    .map(|e| (i, e.context(format!("attaching {name}"))))
            });
            let Some((i, error)) = failed else {
                return Ok(new.last().map(|(_, dll)| dll.base()));
            };
            // As `LoadLibrary` does when a `DllMain` fails: detach what this
            // load attached (the failed one too) and unmap all of it.
            let bases: Vec<_> = new.iter().map(|(_, d)| d.base()).collect();
            self.mapped
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|(_, d)| !bases.contains(&d.base()));
            for (_, done) in new[..=i].iter().rev() {
                // SAFETY: attached (or failing to) on this thread just now.
                unsafe { done.detach() };
            }
            for (_, dll) in new {
                forget_image(dll.base());
                // SAFETY: detached, and no title code holds it yet.
                unsafe { dll.unload() };
            }
            Err(error)
        })
    }
}

/// The Windows loader lock's shape: one thread at a time, re-entered by
/// the thread that holds it.
#[cfg(windows)]
#[derive(Default)]
struct LoaderLock {
    owner: std::sync::Mutex<(Option<std::thread::ThreadId>, usize)>,
    free: std::sync::Condvar,
}

#[cfg(windows)]
impl LoaderLock {
    fn hold<T>(&self, f: impl FnOnce() -> T) -> T {
        let me = std::thread::current().id();
        let lock = || self.owner.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut owner = lock();
            while owner.0.is_some_and(|o| o != me) {
                owner = self.free.wait(owner).unwrap_or_else(|e| e.into_inner());
            }
            *owner = (Some(me), owner.1 + 1);
        }
        let result = f();
        let mut owner = lock();
        owner.1 -= 1;
        if owner.1 == 0 {
            owner.0 = None;
            self.free.notify_one();
        }
        result
    }
}

#[cfg(test)]
mod absent_tests {
    use super::absent_title_dlls;

    #[test]
    fn title_dlls_missing_from_the_folder_are_named_once() {
        // The host provides kernel32, our runtime d3d12_xs; the rest are the
        // title's own (#930: the four DLLs beside the executable missing).
        let wanted = |dll: &str| {
            !["KERNEL32.dll", "d3d12_xs.dll"]
                .iter()
                .any(|h| h.eq_ignore_ascii_case(dll))
        };
        let imported = [
            "KERNEL32.dll",
            "d3d12_xs.dll",
            "XboxBvhBuilder.dll",
            "MSVCP140.dll",
            "Bink2Scarlett.dll",
            "xboxbvhbuilder.dll",
        ];
        let mapped = ["msvcp140.dll"];
        assert_eq!(
            absent_title_dlls(&imported, &mapped, &wanted),
            ["XboxBvhBuilder.dll", "Bink2Scarlett.dll"]
        );
    }

    #[test]
    fn a_complete_package_has_nothing_absent() {
        let wanted = |dll: &str| dll.starts_with("Title");
        assert!(absent_title_dlls(&["Title.dll", "Host.dll"], &["TITLE.DLL"], &wanted).is_empty());
        assert!(absent_title_dlls(&[], &[], &wanted).is_empty());
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::sync::{Arc, Mutex};

    #[test]
    fn loader_lock_is_reentrant_and_exclusive() {
        let lock = Arc::new(super::LoaderLock::default());
        assert_eq!(lock.hold(|| lock.hold(|| 7)), 7);
        let order = Arc::new(Mutex::new(Vec::new()));
        let other = lock.hold(|| {
            let (theirs, their_order) = (lock.clone(), order.clone());
            let other = std::thread::spawn(move || {
                theirs.hold(|| their_order.lock().unwrap().push(2));
            });
            std::thread::sleep(std::time::Duration::from_millis(50));
            order.lock().unwrap().push(1);
            other
        });
        other.join().unwrap();
        assert_eq!(*order.lock().unwrap(), [1, 2]);
    }

    #[test]
    fn cpu_feature_check_matches_host() {
        let skip = std::env::var(super::SKIP_CPU_CHECK_ENV).ok();
        #[cfg(target_arch = "x86_64")]
        let expected_ok =
            std::arch::is_x86_feature_detected!("avx2") || skip.as_deref() == Some("1");
        #[cfg(not(target_arch = "x86_64"))]
        let expected_ok = true;
        assert_eq!(super::check_cpu_features().is_ok(), expected_ok);
    }
}

#[cfg(test)]
mod cpu_check_tests {
    use super::{SKIP_CPU_CHECK_ENV, check_cpu_features_with};

    #[test]
    fn avx2_present_passes() {
        assert!(check_cpu_features_with(true, None).is_ok());
        assert!(check_cpu_features_with(true, Some("0")).is_ok());
        assert!(check_cpu_features_with(true, Some("1")).is_ok());
    }

    #[test]
    fn avx2_missing_fails_with_clear_error() {
        for skip in [None, Some(""), Some("0"), Some("true")] {
            let err = check_cpu_features_with(false, skip).unwrap_err();
            let msg = err.to_string();
            assert!(msg.contains("AVX2"), "unexpected error: {msg}");
            assert!(msg.contains("Xbox Series"), "unexpected error: {msg}");
            assert!(msg.contains(SKIP_CPU_CHECK_ENV), "unexpected error: {msg}");
        }
    }

    #[test]
    fn skip_env_var_bypasses_missing_avx2() {
        assert!(check_cpu_features_with(false, Some("1")).is_ok());
    }
}

#[cfg(not(windows))]
pub fn run(_: &Path, _: Unimplemented, _: bool, _: bool, _: Console) -> Result<()> {
    anyhow::bail!("running titles requires Windows")
}

/// Bytes as lower-case hex.
#[cfg(windows)]
fn hex_str(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The known build's code patches (`MIRANDA_TITLE_PATCHES=0`: none; none
/// either unless `own_upscaler`: they make the title keep its own upscaler,
/// and the FidelityFX path of DLSS and frame generation needs the title's
/// choice left alone), then
/// any from `MIRANDA_TITLE_PATCH=<rva>:<old hex>:<new hex>,...`. The old
/// bytes must be there (another build of the title is refused), and the
/// patched copy has a file name of its own.
#[cfg(windows)]
fn apply_title_patches(
    prepared: &mut miranda_loader::PreparedImage,
    build: Option<&miranda_game::KnownBuild>,
    own_upscaler: bool,
) -> Result<()> {
    let mut patches = Vec::new();
    let mut names = Vec::new();
    if !own_upscaler && build.is_some_and(|b| !b.patches.is_empty()) {
        println!("title patch    none: the title's FidelityFX path is asked for, its choice of upscaler is left to it");
    } else if std::env::var("MIRANDA_TITLE_PATCHES").as_deref() != Ok("0") {
        for p in build.map_or(&[][..], |b| b.patches) {
            patches.push((p.rva, p.expect.to_vec(), p.write.to_vec()));
            names.push(p.name.to_owned());
        }
    }
    let spec = std::env::var("MIRANDA_TITLE_PATCH").unwrap_or_default();
    for one in spec.split(',').filter(|p| !p.trim().is_empty()) {
        let parts: Vec<&str> = one.split(':').collect();
        anyhow::ensure!(
            parts.len() == 3,
            "MIRANDA_TITLE_PATCH entry is not <rva>:<old>:<new>: {one}"
        );
        let rva = u32::from_str_radix(parts[0].trim().trim_start_matches("0x"), 16)?;
        patches.push((rva, from_hex(parts[1])?, from_hex(parts[2])?));
        names.push("MIRANDA_TITLE_PATCH".to_owned());
    }
    if patches.is_empty() {
        return Ok(());
    }
    prepared.patch(&patches)?;
    for ((rva, old, new), name) in patches.iter().zip(names) {
        println!(
            "title patch    +{rva:#x} {name}: {} -> {}",
            hex_str(old),
            hex_str(new)
        );
    }
    Ok(())
}

/// Bytes from hex digits.
#[cfg(windows)]
fn from_hex(s: &str) -> Result<Vec<u8>> {
    let s = s.trim();
    anyhow::ensure!(s.len().is_multiple_of(2), "odd hex length: {s}");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(anyhow::Error::from))
        .collect()
}
