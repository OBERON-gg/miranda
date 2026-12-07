//! The questions of the first start's folder move, as Windows dialogs.
//!
//! [`miranda_core::legacy::migrate_home`] renames the old folder; when that
//! fails (a file in it is open in another program), the player chooses here:
//! try again, copy all of it, or change nothing. After a full copy they are
//! asked whether the old folder should go.
//!
//! The questions are Windows task dialogs with the Miranda mark and buttons
//! that say what they do. Task dialogs need version 6 of Windows' common
//! controls, which an executable gets from its manifest; miranda.exe has none,
//! so version 6 is switched on for the dialog alone, from the manifest
//! `shell32.dll` carries (resource 124), and nothing else in the process
//! changes. When that fails, a plain message box asks instead; when no box
//! can be shown at all, the old answer stands: copy what matters, delete nothing.

use std::ffi::c_void;
use std::path::Path;

use miranda_core::legacy::{Ask, Blocked, Choice};

const TITLE: &str = "Miranda";
const DISCORD: &str = "https://discord.gg/PAx54BuRSd";
/// The mark's colour, from the README banner.
const MARK: [u8; 3] = [0x2B, 0xC4, 0xDB];

const IDCANCEL: i32 = 2;
const IDYES: i32 = 6;
const IDTRYAGAIN: i32 = 10;
const IDCONTINUE: i32 = 11;
const ID_DELETE: i32 = 20;
const ID_KEEP: i32 = 21;

#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBoxW(owner: *mut c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    fn SetWindowPos(
        window: isize,
        after: isize,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> i32;
    fn SetForegroundWindow(window: isize) -> i32;
    fn SetThreadDpiAwarenessContext(context: isize) -> isize;
    fn GetDpiForSystem() -> u32;
    fn GetSystemMetricsForDpi(index: i32, dpi: u32) -> i32;
    fn CreateIconIndirect(info: *const IconInfo) -> isize;
    fn DestroyIcon(icon: isize) -> i32;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateDIBSection(
        dc: isize,
        info: *const BitmapInfo,
        usage: u32,
        bits: *mut *mut c_void,
        section: isize,
        offset: u32,
    ) -> isize;
    fn CreateBitmap(
        width: i32,
        height: i32,
        planes: u32,
        bits_per_pixel: u32,
        bits: *const c_void,
    ) -> isize;
    fn DeleteObject(object: isize) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateActCtxW(context: *const ActCtx) -> isize;
    fn ActivateActCtx(context: isize, cookie: *mut usize) -> i32;
    fn DeactivateActCtx(flags: u32, cookie: usize) -> i32;
    fn ReleaseActCtx(context: isize);
    fn LoadLibraryW(name: *const u16) -> *mut c_void;
    fn GetProcAddress(module: *mut c_void, name: *const u8) -> *const c_void;
    fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn ShellExecuteW(
        window: isize,
        verb: *const u16,
        file: *const u16,
        parameters: *const u16,
        directory: *const u16,
        show: i32,
    ) -> isize;
}

#[repr(C)]
struct ActCtx {
    size: u32,
    flags: u32,
    source: *const u16,
    architecture: u16,
    language: u16,
    assembly_directory: *const u16,
    resource_name: *const u16,
    application_name: *const u16,
    module: isize,
}

#[repr(C)]
struct IconInfo {
    is_icon: i32,
    hotspot_x: u32,
    hotspot_y: u32,
    mask: isize,
    color: isize,
}

#[repr(C)]
struct BitmapInfo {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    size_image: u32,
    x_per_meter: i32,
    y_per_meter: i32,
    used: u32,
    important: u32,
    colors: [u32; 1],
}

/// `TASKDIALOG_BUTTON` (byte-packed, as commctrl.h declares it).
#[repr(C, packed)]
struct Button {
    id: i32,
    text: *const u16,
}

/// `TASKDIALOGCONFIG` (byte-packed, as commctrl.h declares it).
#[repr(C, packed)]
struct Config {
    size: u32,
    parent: isize,
    instance: isize,
    flags: i32,
    common_buttons: i32,
    window_title: *const u16,
    main_icon: isize,
    main_instruction: *const u16,
    content: *const u16,
    button_count: u32,
    buttons: *const Button,
    default_button: i32,
    radio_count: u32,
    radios: *const c_void,
    default_radio: i32,
    verification: *const u16,
    expanded: *const u16,
    expanded_control: *const u16,
    collapsed_control: *const u16,
    footer_icon: isize,
    footer: *const u16,
    callback: Option<unsafe extern "system" fn(isize, u32, usize, isize, isize) -> i32>,
    callback_data: isize,
    width: u32,
}

type TaskDialogIndirect =
    unsafe extern "system" fn(*const Config, *mut i32, *mut i32, *mut i32) -> i32;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// The button pressed, 0 when the box could not be shown.
fn message_box(text: &str, kind: u32) -> i32 {
    const MB_SETFOREGROUND: u32 = 0x1_0000;
    const MB_TOPMOST: u32 = 0x4_0000;
    let (text, caption) = (wide(text), wide("Miranda: moving your folder"));
    // SAFETY: both strings are NUL-terminated UTF-16 and live across the call; no owner window.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            caption.as_ptr(),
            kind | MB_SETFOREGROUND | MB_TOPMOST,
        )
    }
}

/// Whether `(x, y)` is in the box `left..=right` from `top` down to `bottom`
/// whose two top corners are rounded by `radius`.
fn in_rounded_top(x: f32, y: f32, [left, right, top, bottom]: [f32; 4], radius: f32) -> bool {
    if x < left || x > right || y < top || y > bottom {
        return false;
    }
    if y >= top + radius {
        return true;
    }
    let cx = if x < left + radius {
        left + radius
    } else if x > right - radius {
        right - radius
    } else {
        return true;
    };
    let (dx, dy) = (x - cx, y - (top + radius));
    dx * dx + dy * dy <= radius * radius
}

/// Whether `(x, y)` (in the README banner's pixels) is in the Miranda "m":
/// two arches side by side, each an outer box with round top corners less
/// an inner one. Measured from docs/images/miranda-banner-dark.png.
fn in_mark(x: f32, y: f32) -> bool {
    const BOTTOM: f32 = 416.0;
    [(64.0, 263.0, 116.0, 211.0), (211.0, 411.0, 263.0, 359.0)]
        .into_iter()
        .any(|(left, right, inner_left, inner_right)| {
            in_rounded_top(x, y, [left, right, 162.0, BOTTOM], 77.0)
                && !in_rounded_top(x, y, [inner_left, inner_right, 214.0, f32::INFINITY], 25.0)
        })
}

/// The mark drawn into a `size` x `size` square: BGRA rows, top first, straight alpha.
pub(crate) fn mark_pixels(size: usize) -> Vec<u8> {
    const SAMPLES: usize = 4;
    let (width, height) = (347.0, 254.0);
    let scale = size as f32 * 0.9 / width;
    let (ox, oy) = (
        (size as f32 - width * scale) / 2.0,
        (size as f32 - height * scale) / 2.0,
    );
    let mut out = vec![0; size * size * 4];
    for py in 0..size {
        for px in 0..size {
            let mut hits = 0;
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let x = (px as f32 + (sx as f32 + 0.5) / SAMPLES as f32 - ox) / scale + 64.0;
                    let y = (py as f32 + (sy as f32 + 0.5) / SAMPLES as f32 - oy) / scale + 162.0;
                    hits += usize::from(in_mark(x, y));
                }
            }
            let at = (py * size + px) * 4;
            out[at..at + 4].copy_from_slice(&[
                MARK[2],
                MARK[1],
                MARK[0],
                (hits * 255 / (SAMPLES * SAMPLES)) as u8,
            ]);
        }
    }
    out
}

/// The mark as an icon of `size` pixels, 0 when it could not be made.
fn mark_icon(size: usize) -> isize {
    let pixels = mark_pixels(size);
    let info = BitmapInfo {
        size: 40,
        width: size as i32,
        // Negative: rows top first.
        height: -(size as i32),
        planes: 1,
        bit_count: 32,
        compression: 0,
        size_image: 0,
        x_per_meter: 0,
        y_per_meter: 0,
        used: 0,
        important: 0,
        colors: [0],
    };
    // Rows of the 1-bit mask are padded to 16 bits; all clear, the alpha decides.
    let mask_bits = vec![0u8; size.div_ceil(16) * 2 * size];
    // SAFETY: a 32-bit DIB of `size` squared pixels is filled from `pixels` of exactly that
    // many bytes, a mask of matching size is made from zeros, both are freed after the icon
    // copies them.
    unsafe {
        let mut bits = std::ptr::null_mut();
        let color = CreateDIBSection(0, &info, 0, &mut bits, 0, 0);
        if color == 0 || bits.is_null() {
            return 0;
        }
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u8>(), pixels.len());
        let mask = CreateBitmap(size as i32, size as i32, 1, 1, mask_bits.as_ptr().cast());
        let icon = CreateIconIndirect(&IconInfo {
            is_icon: 1,
            hotspot_x: 0,
            hotspot_y: 0,
            mask,
            color,
        });
        DeleteObject(color);
        if mask != 0 {
            DeleteObject(mask);
        }
        icon
    }
}

/// Brings the dialog to the front, and opens a link the player clicks.
unsafe extern "system" fn on_event(
    window: isize,
    event: u32,
    _: usize,
    detail: isize,
    _: isize,
) -> i32 {
    const TDN_CREATED: u32 = 0;
    const TDN_HYPERLINK_CLICKED: u32 = 3;
    const HWND_TOPMOST: isize = -1;
    const SWP_NOSIZE_NOMOVE: u32 = 0x1 | 0x2;
    // SAFETY: `window` is the dialog's own window; for a clicked link `detail` is its
    // NUL-terminated address, valid during this call.
    unsafe {
        match event {
            TDN_CREATED => {
                SetWindowPos(window, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOSIZE_NOMOVE);
                SetForegroundWindow(window);
            }
            TDN_HYPERLINK_CLICKED if detail != 0 => {
                let verb = wide("open");
                ShellExecuteW(
                    window,
                    verb.as_ptr(),
                    detail as *const u16,
                    std::ptr::null(),
                    std::ptr::null(),
                    1,
                );
            }
            _ => {}
        }
    }
    0
}

/// One task dialog question.
struct Question<'a> {
    instruction: &'a str,
    content: &'a str,
    /// Id and text ("Label\nWhat it does") of each button.
    buttons: &'a [(i32, String)],
    default: i32,
}

/// Asks `question` as a task dialog: the id of the button pressed (`IDCANCEL`
/// for Esc or the close box), `None` when the dialog could not be shown.
fn task_dialog(question: &Question) -> Option<i32> {
    const ACTCTX_FLAG_RESOURCE_NAME_VALID: u32 = 0x8;
    const PER_MONITOR_AWARE_V2: isize = -4;
    const SM_CXICON: i32 = 11;
    const TDF_ENABLE_HYPERLINKS: i32 = 0x1;
    const TDF_USE_HICON_MAIN: i32 = 0x2;
    const TDF_ALLOW_DIALOG_CANCELLATION: i32 = 0x8;
    const TDF_USE_COMMAND_LINKS: i32 = 0x10;

    let mut system = [0u16; 260];
    // SAFETY: the buffer and its length in UTF-16 units.
    let len = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) } as usize;
    if len == 0 || len >= system.len() {
        return None;
    }
    let shell32 = wide(&format!(
        "{}\\shell32.dll",
        String::from_utf16_lossy(&system[..len])
    ));
    let context = ActCtx {
        size: size_of::<ActCtx>() as u32,
        flags: ACTCTX_FLAG_RESOURCE_NAME_VALID,
        source: shell32.as_ptr(),
        architecture: 0,
        language: 0,
        assembly_directory: std::ptr::null(),
        // MAKEINTRESOURCE(124): shell32's manifest naming common controls 6.
        resource_name: 124 as *const u16,
        application_name: std::ptr::null(),
        module: 0,
    };
    let (title, instruction, content) = (
        wide(TITLE),
        wide(question.instruction),
        wide(question.content),
    );
    let footer = wide(&format!(
        "Questions? Ask on <a href=\"{DISCORD}\">Discord</a>."
    ));
    let texts: Vec<Vec<u16>> = question
        .buttons
        .iter()
        .map(|(_, text)| wide(text))
        .collect();
    let buttons: Vec<Button> = question
        .buttons
        .iter()
        .zip(&texts)
        .map(|((id, _), text)| Button {
            id: *id,
            text: text.as_ptr(),
        })
        .collect();

    // SAFETY: the activation context is made from a path and resource id that live across the
    // call, activated and deactivated on this thread around the dialog, then released;
    // TaskDialogIndirect is looked up in the common controls 6 that context loads, and given a
    // config whose strings, buttons and icon all outlive the modal call. The thread's DPI
    // awareness is put back as it was.
    unsafe {
        let actctx = CreateActCtxW(&context);
        if actctx == -1 {
            return None;
        }
        let mut cookie = 0;
        if ActivateActCtx(actctx, &mut cookie) == 0 {
            ReleaseActCtx(actctx);
            return None;
        }
        let comctl = LoadLibraryW(wide("comctl32.dll").as_ptr());
        let proc = if comctl.is_null() {
            std::ptr::null()
        } else {
            GetProcAddress(comctl, c"TaskDialogIndirect".as_ptr().cast())
        };
        let mut pressed = None;
        if !proc.is_null() {
            let show: TaskDialogIndirect = std::mem::transmute(proc);
            // Sharp text on a scaled screen: this thread's windows know the monitor's DPI.
            let before = SetThreadDpiAwarenessContext(PER_MONITOR_AWARE_V2);
            let size = GetSystemMetricsForDpi(SM_CXICON, GetDpiForSystem()).clamp(16, 256) as usize;
            let icon = mark_icon(size);
            let config = Config {
                size: size_of::<Config>() as u32,
                parent: 0,
                instance: 0,
                flags: TDF_ENABLE_HYPERLINKS
                    | TDF_ALLOW_DIALOG_CANCELLATION
                    | TDF_USE_COMMAND_LINKS
                    | if icon != 0 { TDF_USE_HICON_MAIN } else { 0 },
                common_buttons: 0,
                window_title: title.as_ptr(),
                main_icon: icon,
                main_instruction: instruction.as_ptr(),
                content: content.as_ptr(),
                button_count: buttons.len() as u32,
                buttons: buttons.as_ptr(),
                default_button: question.default,
                radio_count: 0,
                radios: std::ptr::null(),
                default_radio: 0,
                verification: std::ptr::null(),
                expanded: std::ptr::null(),
                expanded_control: std::ptr::null(),
                collapsed_control: std::ptr::null(),
                footer_icon: 0,
                footer: footer.as_ptr(),
                callback: Some(on_event),
                callback_data: 0,
                width: 0,
            };
            let mut button = 0;
            if show(
                &config,
                &mut button,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            ) >= 0
            {
                pressed = Some(button);
            }
            if icon != 0 {
                DestroyIcon(icon);
            }
            if before != 0 {
                SetThreadDpiAwarenessContext(before);
            }
        }
        DeactivateActCtx(0, cookie);
        ReleaseActCtx(actctx);
        pressed
    }
}

/// `bytes` for a player: "4.6 GB", "380 MB".
pub(crate) fn size_text(bytes: u64) -> String {
    const GB: f64 = 1e9;
    const MB: f64 = 1e6;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else {
        format!("{:.0} MB", (b / MB).max(1.0))
    }
}

/// The body of the question when the rename failed.
pub(crate) fn blocked_text(blocked: &Blocked, running: &[String]) -> String {
    let close = if running.is_empty() {
        String::new()
    } else {
        format!("\n\nStill running: {}. Close it first.", running.join(", "))
    };
    format!(
        "Miranda now keeps your saves and settings in\n{}\n\nYour old folder could not be moved there: {}.{close}",
        blocked.to.display(),
        blocked.why,
    )
}

/// The buttons of that question.
pub(crate) fn blocked_buttons(blocked: &Blocked) -> [(i32, String); 3] {
    [
        (
            IDTRYAGAIN,
            "Try again\nClose what uses the folder first, then move it again.".to_owned(),
        ),
        (
            IDCONTINUE,
            format!(
                "Copy everything ({}, {} files)\nYour old folder is kept. You can delete it afterwards.",
                size_text(blocked.bytes),
                blocked.files
            ),
        ),
        (
            IDCANCEL,
            "Close Miranda\nNothing changes. You are asked again next time.".to_owned(),
        ),
    ]
}

/// The body of the question after a full copy.
pub(crate) fn delete_text(from: &Path, to: &Path, bytes: u64) -> String {
    format!(
        "Your saves and settings are now in\n{}\n\nThe old folder is still there:\n{} ({})",
        to.display(),
        from.display(),
        size_text(bytes)
    )
}

/// Other copies of the program still running (by either name), which hold files in the old folder.
fn running_copies() -> Vec<String> {
    #[repr(C)]
    struct ProcessEntry {
        size: u32,
        usage: u32,
        process_id: u32,
        heap_id: usize,
        module_id: u32,
        threads: u32,
        parent_id: u32,
        priority: i32,
        flags: u32,
        exe: [u16; 260],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, process: u32) -> isize;
        fn Process32FirstW(snapshot: isize, entry: *mut ProcessEntry) -> i32;
        fn Process32NextW(snapshot: isize, entry: *mut ProcessEntry) -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }
    const TH32CS_SNAPPROCESS: u32 = 0x2;
    let me = std::process::id();
    let old = format!("{}.exe", miranda_core::legacy::OLD_HOME_NAME);
    let mut found = Vec::new();
    // SAFETY: a process snapshot, walked with an entry whose size is set, then closed.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == -1 {
            return found;
        }
        let mut entry: ProcessEntry = std::mem::zeroed();
        entry.size = size_of::<ProcessEntry>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry) != 0;
        while more {
            let len = entry
                .exe
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.exe.len());
            let name = String::from_utf16_lossy(&entry.exe[..len]);
            let lower = name.to_ascii_lowercase();
            if (lower == "miranda.exe" || lower == old)
                && entry.process_id != me
                && !found.contains(&name)
            {
                found.push(name);
            }
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    found
}

/// Asks with dialogs.
pub(crate) struct AskWithBoxes;

impl Ask for AskWithBoxes {
    fn blocked(&mut self, blocked: &Blocked) -> Choice {
        println!(
            "Miranda: could not move {} ({}); asking what to do.",
            blocked.from.display(),
            blocked.why
        );
        let running = running_copies();
        let content = blocked_text(blocked, &running);
        let buttons = blocked_buttons(blocked);
        let pressed = task_dialog(&Question {
            instruction: "Your Miranda folder could not be moved",
            content: &content,
            buttons: &buttons,
            default: IDTRYAGAIN,
        })
        .unwrap_or_else(|| {
            const MB_CANCELTRYCONTINUE: u32 = 0x6;
            const MB_ICONWARNING: u32 = 0x30;
            let text = format!(
                "{content}\n\nTry Again: move it again, after closing what uses it.\n\
                 Continue: copy all of it ({}, {} files) and keep the old folder.\n\
                 Cancel: change nothing and close Miranda. You are asked again on the next start.",
                size_text(blocked.bytes),
                blocked.files
            );
            message_box(&text, MB_CANCELTRYCONTINUE | MB_ICONWARNING)
        });
        match pressed {
            IDTRYAGAIN => Choice::TryAgain,
            IDCONTINUE => Choice::CopyAll,
            IDCANCEL => Choice::Quit,
            _ => Choice::CopyEssentials,
        }
    }

    fn delete_old(&mut self, from: &Path, to: &Path, bytes: u64) -> bool {
        let content = delete_text(from, to, bytes);
        let buttons = [
            (
                ID_DELETE,
                "Delete the old folder\nThis cannot be undone.".to_owned(),
            ),
            (
                ID_KEEP,
                "Keep the old folder\nYou can delete it yourself later.".to_owned(),
            ),
        ];
        // "Keep" is the default (and Esc): deleting is the one choice that cannot be undone.
        match task_dialog(&Question {
            instruction: "Everything was copied",
            content: &content,
            buttons: &buttons,
            default: ID_KEEP,
        }) {
            Some(pressed) => pressed == ID_DELETE,
            None => {
                const MB_YESNO: u32 = 0x4;
                const MB_ICONQUESTION: u32 = 0x20;
                const MB_DEFBUTTON2: u32 = 0x100;
                let text = format!("{content}\n\nDelete the old folder now?");
                message_box(&text, MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) == IDYES
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn sizes_read_as_a_player_expects() {
        assert_eq!(size_text(4_600_000_000), "4.6 GB");
        assert_eq!(size_text(383_000_000), "383 MB");
        assert_eq!(size_text(10), "1 MB");
    }

    #[test]
    fn the_question_names_the_folder_the_reason_and_what_runs() {
        let blocked = Blocked {
            from: PathBuf::from(r"C:\L\old"),
            to: PathBuf::from(r"C:\L\miranda"),
            why: "a file in it is in use by another program".into(),
            files: 12,
            bytes: 5_000_000_000,
        };
        let text = blocked_text(&blocked, &["miranda.exe".into()]);
        assert!(text.contains(r"C:\L\miranda"));
        assert!(text.contains("in use by another program"));
        assert!(text.contains("Still running: miranda.exe"));
        assert!(!blocked_text(&blocked, &[]).contains("Still running"));
        assert!(blocked_buttons(&blocked)[1].1.contains("5.0 GB, 12 files"));
        assert!(delete_text(&blocked.from, &blocked.to, 1).contains(r"C:\L\old"));
    }

    #[test]
    fn the_mark_is_drawn_with_its_arches_and_gaps() {
        let size = 64;
        let pixels = mark_pixels(size);
        let alpha = |x: usize, y: usize| pixels[(y * size + x) * 4 + 3];
        // A leg near the bottom left is solid, the gap between legs is clear, the corners are clear.
        assert_eq!(alpha(5, 48), 255);
        assert_eq!(alpha(16, 48), 0);
        assert_eq!(alpha(0, 0), 0);
        assert_eq!(alpha(63, 63), 0);
        // The colour is the banner's.
        assert_eq!(
            &pixels[(48 * size + 5) * 4..][..3],
            &[MARK[2], MARK[1], MARK[0]]
        );
    }

    /// Shows both dialogs with made-up folders, without moving anything:
    /// `cargo test -p miranda --bin miranda preview_the_dialogs -- --ignored`.
    #[test]
    #[ignore = "opens dialogs that wait for a click"]
    fn preview_the_dialogs() {
        let blocked = Blocked {
            from: Path::new(r"C:\Users\you\AppData\Local")
                .join(miranda_core::legacy::OLD_HOME_NAME),
            to: Path::new(r"C:\Users\you\AppData\Local\miranda").to_path_buf(),
            why: "a file in it is in use by another program (Access is denied. (os error 5))"
                .to_owned(),
            files: 1234,
            bytes: 4_600_000_000,
        };
        let choice = AskWithBoxes.blocked(&blocked);
        println!("Preview: chose {choice:?}.");
        let delete = AskWithBoxes.delete_old(&blocked.from, &blocked.to, blocked.bytes);
        println!("Preview: delete the old folder: {delete}.");
    }
}
