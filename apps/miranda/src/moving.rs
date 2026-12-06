//! The questions of the first start's folder move, as Windows message boxes.
//!
//! [`miranda_core::legacy::migrate_home`] renames the old folder; when that
//! fails (a file in it is open in another program), the player chooses here:
//! try again, copy all of it, or change nothing. After a full copy they are
//! asked whether the old folder should go. Without a window (the box cannot
//! be shown) the old answer stands: copy what matters, delete nothing.

use std::path::Path;

use miranda_core::legacy::{Ask, Blocked, Choice};

const TITLE: &str = "Miranda: moving your folder";

const MB_YESNO: u32 = 0x4;
const MB_CANCELTRYCONTINUE: u32 = 0x6;
const MB_ICONWARNING: u32 = 0x30;
const MB_ICONQUESTION: u32 = 0x20;
const MB_DEFBUTTON2: u32 = 0x100;
const MB_SETFOREGROUND: u32 = 0x1_0000;
const MB_TOPMOST: u32 = 0x4_0000;
const IDCANCEL: i32 = 2;
const IDYES: i32 = 6;
const IDTRYAGAIN: i32 = 10;
const IDCONTINUE: i32 = 11;

#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBoxW(
        owner: *mut core::ffi::c_void,
        text: *const u16,
        caption: *const u16,
        kind: u32,
    ) -> i32;
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// The button pressed, 0 when the box could not be shown.
fn message_box(text: &str, kind: u32) -> i32 {
    let (text, caption) = (wide(text), wide(TITLE));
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

/// The question when the rename failed.
pub(crate) fn blocked_text(blocked: &Blocked, running: &[String]) -> String {
    let close = if running.is_empty() {
        String::new()
    } else {
        format!("\n\nStill running: {}. Close it first.", running.join(", "))
    };
    format!(
        "Miranda keeps your saves and settings in a new folder:\n{to}\n\n\
         Your old folder could not be moved there: {why}.{close}\n\n\
         Try Again: move it again, after closing what uses it.\n\
         Continue: copy all of it ({size}, {files} files) to the new folder and keep the old one.\n\
         Cancel: change nothing and close Miranda. You are asked again on the next start.",
        to = blocked.to.display(),
        why = blocked.why,
        size = size_text(blocked.bytes),
        files = blocked.files,
    )
}

/// The question after a full copy.
pub(crate) fn delete_text(from: &Path, to: &Path, bytes: u64) -> String {
    format!(
        "Everything was copied to\n{}\nand checked.\n\n\
         Delete the old folder now?\n{}\n({})\n\n\
         Your saves and settings stay in the new folder.",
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
            let ours = lower == "miranda.exe"
                || lower == format!("{}.exe", miranda_core::legacy::OLD_HOME_NAME);
            if ours && entry.process_id != me && !found.contains(&name) {
                found.push(name);
            }
            more = Process32NextW(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    found
}

/// Asks with message boxes.
pub(crate) struct AskWithBoxes;

impl Ask for AskWithBoxes {
    fn blocked(&mut self, blocked: &Blocked) -> Choice {
        println!(
            "Miranda: could not move {} ({}); asking what to do.",
            blocked.from.display(),
            blocked.why
        );
        match message_box(
            &blocked_text(blocked, &running_copies()),
            MB_CANCELTRYCONTINUE | MB_ICONWARNING,
        ) {
            IDTRYAGAIN => Choice::TryAgain,
            IDCONTINUE => Choice::CopyAll,
            IDCANCEL => Choice::Quit,
            _ => Choice::CopyEssentials,
        }
    }

    fn delete_old(&mut self, from: &Path, to: &Path, bytes: u64) -> bool {
        // "No" is the default button: deleting is the one choice that cannot be undone.
        message_box(
            &delete_text(from, to, bytes),
            MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
        ) == IDYES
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
        assert!(text.contains("5.0 GB, 12 files"));
        assert!(!blocked_text(&blocked, &[]).contains("Still running"));
        assert!(delete_text(&blocked.from, &blocked.to, 1).contains(r"C:\L\old"));
    }
}
