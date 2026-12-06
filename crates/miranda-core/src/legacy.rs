//! What was kept from the project's first name, `victory`.
//!
//! Until the rename the switches began with `VICTORY_`, the user's folder was
//! `%LOCALAPPDATA%\victory` and the menu's file `victory-settings.txt`. This
//! module is the only place that still knows those names, for a few releases:
//!
//! * [`env_var_os`] / [`env_var`]: a `MIRANDA_X` switch, else the old
//!   `VICTORY_X` one.
//! * [`to_new_name`], [`rewrite_settings`], [`read_settings`]: old lines of a
//!   settings file are read and written under the new names.
//! * [`migrate_home`]: the first start moves `%LOCALAPPDATA%\victory` to
//!   `%LOCALAPPDATA%\miranda`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The prefix of every switch since the rename.
pub const NEW_PREFIX: &str = "MIRANDA_";
/// The prefix switches had before it (still accepted).
pub const OLD_PREFIX: &str = "VICTORY_";
/// The folder under `%LOCALAPPDATA%` (and the name of a home) since the rename.
pub const NEW_HOME_NAME: &str = "miranda";
/// The folder before it.
pub const OLD_HOME_NAME: &str = "victory";
/// The menu's file in the home.
pub const SETTINGS_FILE: &str = "miranda-settings.txt";
/// Its name before the rename.
pub const OLD_SETTINGS_FILE: &str = "victory-settings.txt";
/// The note left in the old folder after it was moved.
pub const MOVED_NOTE: &str = "MOVED-TO-miranda.txt";

/// `VICTORY_X` as `MIRANDA_X`; `None` for any other name.
pub fn to_new_name(name: &str) -> Option<String> {
    name.strip_prefix(OLD_PREFIX)
        .map(|rest| format!("{NEW_PREFIX}{rest}"))
}

/// `MIRANDA_X` as `VICTORY_X`; `None` for any other name.
pub fn to_old_name(name: &str) -> Option<String> {
    name.strip_prefix(NEW_PREFIX)
        .map(|rest| format!("{OLD_PREFIX}{rest}"))
}

/// The value of the switch `name` (a `MIRANDA_` name): its own, else the old
/// `VICTORY_` one. The new name wins if both are set.
pub fn env_var_os(name: &str) -> Option<OsString> {
    std::env::var_os(name).or_else(|| to_old_name(name).and_then(std::env::var_os))
}

/// [`env_var_os`] as text (`None`: unset or not Unicode).
pub fn env_var(name: &str) -> Option<String> {
    env_var_os(name).and_then(|v| v.into_string().ok())
}

/// The text of a settings file: `path`, or, when that is the menu's file
/// under its new name and does not exist yet, the same folder's old one.
pub fn read_settings(path: &Path) -> String {
    if let Ok(text) = std::fs::read_to_string(path) {
        return text;
    }
    if path.file_name().is_some_and(|n| n == SETTINGS_FILE)
        && let Some(dir) = path.parent()
    {
        return std::fs::read_to_string(dir.join(OLD_SETTINGS_FILE)).unwrap_or_default();
    }
    String::new()
}

/// The `NAME=value` lines of a settings file, as `(name, value)` with every
/// name new, and the old names that were used. Lines with the old name come
/// first, so that a later lookup from the end finds the new name's line first
/// when a file has both.
pub fn parse_settings(text: &str) -> (Vec<(String, String)>, Vec<String>) {
    let (mut old, mut new, mut names) = (Vec::new(), Vec::new(), Vec::new());
    for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
        let (k, v) = (k.trim(), v.trim().to_owned());
        if !k
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        {
            continue;
        }
        if let Some(name) = to_new_name(k) {
            names.push(k.to_owned());
            old.push((name, v));
        } else if k.starts_with(NEW_PREFIX) {
            new.push((k.to_owned(), v));
        }
    }
    old.extend(new);
    names.dedup();
    (old, names)
}

/// Of the environment's variables `vars`, those with the old prefix: what to
/// set (`MIRANDA_X` = the value, where `is_set("MIRANDA_X")` is false: the new
/// name wins) and the old names found.
pub fn old_environment(
    vars: impl IntoIterator<Item = (String, OsString)>,
    is_set: impl Fn(&str) -> bool,
) -> (Vec<(String, OsString)>, Vec<String>) {
    let (mut set, mut names) = (Vec::new(), Vec::new());
    for (k, v) in vars {
        if let Some(new) = to_new_name(&k) {
            if !is_set(&new) {
                set.push((new, v));
            }
            names.push(k);
        }
    }
    (set, names)
}

/// A settings file's text with the old names in it made new: `VICTORY_` keys
/// become `MIRANDA_`, and a path into the old home `old_home` into the new
/// one, `new_home` (compared without regard to case, and only where the
/// folder's name ends, so `victory-data` is left alone).
pub fn rewrite_settings(text: &str, old_home: &str, new_home: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let line = match line.split_once('=') {
            Some((key, value)) if key.trim_start().starts_with(OLD_PREFIX) => {
                let key = key.replacen(OLD_PREFIX, NEW_PREFIX, 1);
                format!("{key}={value}")
            }
            _ => line.to_owned(),
        };
        if line.trim_start().starts_with('#') {
            out.push_str(&line);
        } else {
            out.push_str(&replace_home(&line, old_home, new_home));
        }
    }
    out
}

/// `text` with each path under `old_home` made one under `new_home` (the file
/// name `victory-settings.txt` too, wherever it is).
fn replace_home(text: &str, old_home: &str, new_home: &str) -> String {
    let mut text = replace_ci(text, OLD_SETTINGS_FILE, SETTINGS_FILE, |_| true);
    if !old_home.is_empty() {
        text = replace_ci(&text, old_home, new_home, |next| {
            next.is_none_or(|c| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '.')))
        });
    }
    text
}

/// Replaces each ASCII case-insensitive `find` in `text` with `with`, where
/// `ends(the character after it)` holds.
fn replace_ci(text: &str, find: &str, with: &str, ends: impl Fn(Option<char>) -> bool) -> String {
    let (hay, needle) = (text.to_ascii_lowercase(), find.to_ascii_lowercase());
    let (mut out, mut from) = (String::with_capacity(text.len()), 0);
    while let Some(at) = hay[from..].find(&needle).map(|i| i + from) {
        let end = at + needle.len();
        out.push_str(&text[from..at]);
        if ends(text[end..].chars().next()) {
            out.push_str(with);
        } else {
            out.push_str(&text[at..end]);
        }
        from = end;
    }
    out.push_str(&text[from..]);
    out
}

/// What [`migrate_home_in`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Moved {
    /// Nothing to move (no old folder, or the new one is already there).
    Nothing,
    /// The old folder was renamed.
    Renamed { from: PathBuf, to: PathBuf },
    /// The rename failed (`why`) and the old folder was copied: all of it
    /// (`all`), or only the settings, bindings, `data` and `save-sets` when
    /// nobody could be asked. `deleted`: the user chose to delete the old
    /// folder afterwards and it is gone.
    Copied {
        from: PathBuf,
        to: PathBuf,
        why: String,
        all: bool,
        deleted: bool,
    },
    /// The user chose to change nothing; the program should stop, so that
    /// the new folder is not made empty and the move offered again next start.
    Declined { from: PathBuf },
    /// Neither worked (`why`); the old folder is as it was, and the program
    /// should stop for the same reason.
    Failed { from: PathBuf, why: String },
}

impl Moved {
    /// One line for the console and the log, `None` when nothing happened.
    pub fn describe(&self) -> Option<String> {
        match self {
            Moved::Nothing => None,
            Moved::Renamed { from, to } => Some(format!(
                "Moved your folder {} to {} (the new name; nothing was lost).",
                from.display(),
                to.display()
            )),
            Moved::Copied {
                from,
                to,
                why,
                all,
                deleted,
            } => {
                let what = if *all {
                    "Copied all of it"
                } else {
                    "Copied the settings, bindings.ini, data and save-sets; the rest stays in the old folder"
                };
                let old = if *deleted {
                    " The old folder was deleted, as you chose."
                } else {
                    ""
                };
                Some(format!(
                    "Could not rename {} ({why}). {what} to {}.{old}",
                    from.display(),
                    to.display()
                ))
            }
            Moved::Declined { from } => Some(format!(
                "Your folder {} was left as it was, as you chose; the move is offered again on the next start.",
                from.display()
            )),
            Moved::Failed { from, why } => Some(format!(
                "Could not move {} to its new name ({why}); it is left as it was.",
                from.display()
            )),
        }
    }

    /// Whether the program must stop rather than go on with an empty new folder.
    pub fn must_stop(&self) -> bool {
        matches!(self, Moved::Declined { .. } | Moved::Failed { .. })
    }
}

/// The old folder could not be renamed: what the user is told.
#[derive(Debug, Clone)]
pub struct Blocked {
    pub from: PathBuf,
    pub to: PathBuf,
    /// Why the last try failed, in words.
    pub why: String,
    /// Files and bytes in the old folder, what copying all of it costs.
    pub files: u64,
    pub bytes: u64,
}

/// What the user chose when the old folder could not be renamed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Rename again (after closing what holds a file in it).
    TryAgain,
    /// Copy all of the old folder and keep it.
    CopyAll,
    /// Nobody could be asked: copy what matters only, as before the question.
    CopyEssentials,
    /// Change nothing and stop.
    Quit,
}

/// Asks the user, for [`migrate_home_in`].
pub trait Ask {
    /// The rename failed; what now?
    fn blocked(&mut self, blocked: &Blocked) -> Choice;
    /// All of the old folder was copied and checked; delete it?
    fn delete_old(&mut self, from: &Path, to: &Path, bytes: u64) -> bool;
}

/// Asks nobody: copies what matters, deletes nothing (the behaviour without a window).
pub struct AskNobody;

impl Ask for AskNobody {
    fn blocked(&mut self, _: &Blocked) -> Choice {
        Choice::CopyEssentials
    }
    fn delete_old(&mut self, _: &Path, _: &Path, _: u64) -> bool {
        false
    }
}

/// An error of a rename or copy in words a player reads.
fn in_words(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => {
            format!("a file in it is in use by another program ({e})")
        }
        _ => e.to_string(),
    }
}

/// Moves `<local>\victory` to `<local>\miranda` when the first is there and
/// the second is not. When the rename fails, `ask` decides: rename again,
/// copy all of it (then perhaps delete the old folder), or change nothing.
/// Leaves `MOVED-TO-miranda.txt` where the old folder was.
pub fn migrate_home_in(local: &Path, ask: &mut dyn Ask) -> Moved {
    let (old, new) = (local.join(OLD_HOME_NAME), local.join(NEW_HOME_NAME));
    if new.exists() || !old.is_dir() {
        return Moved::Nothing;
    }
    let (old_text, new_text) = (
        old.to_string_lossy().into_owned(),
        new.to_string_lossy().into_owned(),
    );
    let mut why = match std::fs::rename(&old, &new) {
        Ok(()) => {
            adopt_settings(&new, &old_text, &new_text);
            leave_note(&old, &new_text);
            return Moved::Renamed { from: old, to: new };
        }
        Err(e) => in_words(&e),
    };
    let (files, bytes) = tally(&old).unwrap_or((0, 0));
    let first_why = why.clone();
    let moved = loop {
        let blocked = Blocked {
            from: old.clone(),
            to: new.clone(),
            why: why.clone(),
            files,
            bytes,
        };
        match ask.blocked(&blocked) {
            Choice::Quit => break Moved::Declined { from: old.clone() },
            Choice::TryAgain => match std::fs::rename(&old, &new) {
                Ok(()) => {
                    adopt_settings(&new, &old_text, &new_text);
                    break Moved::Renamed {
                        from: old.clone(),
                        to: new.clone(),
                    };
                }
                Err(e) => why = in_words(&e),
            },
            Choice::CopyAll => match copy_all(&old, &new, &old_text, &new_text) {
                Ok(()) => {
                    let deleted =
                        ask.delete_old(&old, &new, bytes) && std::fs::remove_dir_all(&old).is_ok();
                    break Moved::Copied {
                        from: old.clone(),
                        to: new.clone(),
                        why: first_why.clone(),
                        all: true,
                        deleted,
                    };
                }
                Err(e) => {
                    // What was begun is ours to remove (the new folder did not exist).
                    let _ = std::fs::remove_dir_all(&new);
                    why = format!("copying: {}", in_words(&e));
                }
            },
            Choice::CopyEssentials => {
                break match copy_essentials(&old, &new, &old_text, &new_text) {
                    Ok(()) => Moved::Copied {
                        from: old.clone(),
                        to: new.clone(),
                        why: first_why.clone(),
                        all: false,
                        deleted: false,
                    },
                    Err(copy) => {
                        let _ = std::fs::remove_dir_all(&new);
                        Moved::Failed {
                            from: old.clone(),
                            why: format!("{why}; copying: {copy}"),
                        }
                    }
                };
            }
        }
    };
    if matches!(
        moved,
        Moved::Renamed { .. } | Moved::Copied { deleted: false, .. }
    ) {
        leave_note(&old, &new_text);
    }
    moved
}

/// `MOVED-TO-miranda.txt` in the old folder (made again if it was renamed away).
fn leave_note(old: &Path, new_text: &str) {
    let _ = std::fs::create_dir_all(old);
    let note = format!(
        "This folder was moved to {new_text} by a newer version of the program (it was called \
         victory, now miranda).\r\nEverything of yours is there. This folder can be deleted once \
         you have checked.\r\n"
    );
    let _ = std::fs::write(old.join(MOVED_NOTE), note);
}

/// [`migrate_home_in`] for `%LOCALAPPDATA%`, unless the user chose a home with
/// `MIRANDA_HOME` (or the old `VICTORY_HOME`): then nothing is moved.
pub fn migrate_home(ask: &mut dyn Ask) -> Moved {
    migrate_home_with(
        crate::config::home_override().is_some(),
        std::env::var_os("LOCALAPPDATA"),
        ask,
    )
}

fn migrate_home_with(home_chosen: bool, local: Option<OsString>, ask: &mut dyn Ask) -> Moved {
    match local.filter(|v| !v.is_empty()) {
        Some(local) if !home_chosen => migrate_home_in(Path::new(&local), ask),
        _ => Moved::Nothing,
    }
}

/// All of the old folder, checked by files and size, its settings then taken
/// under the new name.
fn copy_all(old: &Path, new: &Path, old_text: &str, new_text: &str) -> std::io::Result<()> {
    copy_tree(old, new)?;
    check_same(old, new)?;
    adopt_settings(new, old_text, new_text);
    Ok(())
}

/// In a moved home: the menu's file under its new name, with new keys and paths.
fn adopt_settings(home: &Path, old_home: &str, new_home: &str) {
    let (old, new) = (home.join(OLD_SETTINGS_FILE), home.join(SETTINGS_FILE));
    if let Ok(text) = std::fs::read_to_string(&old)
        && !new.exists()
        && std::fs::write(&new, rewrite_settings(&text, old_home, new_home)).is_ok()
    {
        // Kept under a name nothing reads, in case it is wanted.
        let _ = std::fs::rename(&old, home.join(format!("{OLD_SETTINGS_FILE}.old")));
    }
}

/// The copy when the rename failed: the settings (rewritten), `bindings.ini`,
/// `data` and `save-sets`, each checked by size afterwards.
fn copy_essentials(old: &Path, new: &Path, old_text: &str, new_text: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(new)?;
    if let Ok(text) = std::fs::read_to_string(old.join(OLD_SETTINGS_FILE)) {
        std::fs::write(
            new.join(SETTINGS_FILE),
            rewrite_settings(&text, old_text, new_text),
        )?;
    }
    let bindings = old.join("bindings.ini");
    if bindings.is_file() {
        std::fs::copy(&bindings, new.join("bindings.ini"))?;
        check_same(&bindings, &new.join("bindings.ini"))?;
    }
    for dir in ["data", "save-sets"] {
        let from = old.join(dir);
        if from.is_dir() {
            copy_tree(&from, &new.join(dir))?;
            check_same(&from, &new.join(dir))?;
        }
    }
    Ok(())
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// The number of files and their total size under `path` (or of that one file).
fn tally(path: &Path) -> std::io::Result<(u64, u64)> {
    let meta = std::fs::metadata(path)?;
    if !meta.is_dir() {
        return Ok((1, meta.len()));
    }
    let mut total = (0, 0);
    for entry in std::fs::read_dir(path)? {
        let (files, bytes) = tally(&entry?.path())?;
        total = (total.0 + files, total.1 + bytes);
    }
    Ok(total)
}

fn check_same(from: &Path, to: &Path) -> std::io::Result<()> {
    let (a, b) = (tally(from)?, tally(to)?);
    if a == b {
        Ok(())
    } else {
        Err(std::io::Error::other(format!(
            "{} has {} files and {} bytes, its copy {} and {}",
            from.display(),
            a.0,
            a.1,
            b.0,
            b.1
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn old_home(local: &Path) -> PathBuf {
        let old = local.join("victory");
        write(
            &old.join("victory-settings.txt"),
            "# saved\r\nVICTORY_MENU_DLSS=quality\r\nVICTORY_X=1\r\n",
        );
        write(&old.join("bindings.ini"), "[keys]\r\n");
        write(&old.join("data/7952987A/saves/slot1.bin"), "the only copy");
        write(&old.join("save-sets/a/b.bin"), "set");
        write(&old.join("cache/shaders/x.bin"), "cache");
        old
    }

    #[test]
    fn names_map_both_ways() {
        assert_eq!(to_new_name("VICTORY_LOG").as_deref(), Some("MIRANDA_LOG"));
        assert_eq!(to_old_name("MIRANDA_LOG").as_deref(), Some("VICTORY_LOG"));
        assert_eq!(to_new_name("MIRANDA_LOG"), None);
        assert_eq!(to_old_name("PATH"), None);
    }

    #[test]
    fn the_new_name_wins_over_the_old_one() {
        // SAFETY: these two names are read by no other test.
        unsafe {
            std::env::set_var("VICTORY_LEGACY_TEST_A", "old");
            std::env::set_var("VICTORY_LEGACY_TEST_B", "old");
            std::env::set_var("MIRANDA_LEGACY_TEST_B", "new");
        }
        assert_eq!(env_var("MIRANDA_LEGACY_TEST_A").as_deref(), Some("old"));
        assert_eq!(env_var("MIRANDA_LEGACY_TEST_B").as_deref(), Some("new"));
        assert_eq!(env_var("MIRANDA_LEGACY_TEST_C"), None);
    }

    #[test]
    fn a_settings_file_gets_new_keys_and_paths() {
        let old = r"C:\Users\a\AppData\Local\victory";
        let new = r"C:\Users\a\AppData\Local\miranda";
        let text = format!(
            "# kept VICTORY_X={old}\r\nVICTORY_MENU_FILE={old}\\victory-settings.txt\r\nVICTORY_DIR={}\\nvidia-sdk\r\nVICTORY_OTHER=D:\\victory-data\\x\r\nMIRANDA_Y=1",
            old.to_uppercase()
        );
        let got = rewrite_settings(&text, old, new);
        let want = format!(
            "# kept VICTORY_X={old}\r\nMIRANDA_MENU_FILE={new}\\miranda-settings.txt\r\nMIRANDA_DIR={}\\nvidia-sdk\r\nMIRANDA_OTHER=D:\\victory-data\\x\r\nMIRANDA_Y=1",
            new
        );
        assert_eq!(got, want);
    }

    #[test]
    fn the_folder_is_renamed_and_its_settings_rewritten() {
        let tmp = tempfile::tempdir().unwrap();
        let old = old_home(tmp.path());
        let moved = migrate_home_in(tmp.path(), &mut AskNobody);
        let new = tmp.path().join("miranda");
        assert_eq!(
            moved,
            Moved::Renamed {
                from: old.clone(),
                to: new.clone()
            }
        );
        assert_eq!(
            std::fs::read_to_string(new.join("data/7952987A/saves/slot1.bin")).unwrap(),
            "the only copy"
        );
        assert_eq!(
            std::fs::read_to_string(new.join("cache/shaders/x.bin")).unwrap(),
            "cache"
        );
        let settings = std::fs::read_to_string(new.join("miranda-settings.txt")).unwrap();
        assert_eq!(
            settings,
            "# saved\r\nMIRANDA_MENU_DLSS=quality\r\nMIRANDA_X=1\r\n"
        );
        assert!(old.join(MOVED_NOTE).is_file());
        assert_eq!(migrate_home_in(tmp.path(), &mut AskNobody), Moved::Nothing);
    }

    #[test]
    fn a_failed_rename_copies_what_matters_and_keeps_the_old_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let old = old_home(tmp.path());
        let (old_text, new_text) = (
            old.to_string_lossy().into_owned(),
            tmp.path().join("miranda").to_string_lossy().into_owned(),
        );
        let new = tmp.path().join("miranda");
        copy_essentials(&old, &new, &old_text, &new_text).unwrap();
        assert_eq!(
            std::fs::read_to_string(new.join("data/7952987A/saves/slot1.bin")).unwrap(),
            "the only copy"
        );
        assert_eq!(
            std::fs::read_to_string(new.join("save-sets/a/b.bin")).unwrap(),
            "set"
        );
        assert_eq!(
            std::fs::read_to_string(new.join("bindings.ini")).unwrap(),
            "[keys]\r\n"
        );
        assert!(
            std::fs::read_to_string(new.join("miranda-settings.txt"))
                .unwrap()
                .contains("MIRANDA_MENU_DLSS=quality")
        );
        // The rest stays behind, and nothing of the old folder is gone.
        assert!(!new.join("cache").exists());
        assert!(old.join("cache/shaders/x.bin").is_file());
        assert!(old.join("victory-settings.txt").is_file());
        // A copy that differs is noticed.
        std::fs::write(new.join("bindings.ini"), "x").unwrap();
        assert!(check_same(&old.join("bindings.ini"), &new.join("bindings.ini")).is_err());
    }

    #[test]
    fn nothing_is_moved_when_there_is_nothing_to_move() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(migrate_home_in(tmp.path(), &mut AskNobody), Moved::Nothing);
        assert!(!tmp.path().join("miranda").exists());
        // The new folder is there already: the old one is left alone.
        let old = old_home(tmp.path());
        std::fs::create_dir_all(tmp.path().join("miranda")).unwrap();
        assert_eq!(migrate_home_in(tmp.path(), &mut AskNobody), Moved::Nothing);
        assert!(old.join("victory-settings.txt").is_file());
        assert!(!old.join(MOVED_NOTE).exists());
    }

    #[test]
    fn a_home_set_by_the_user_is_never_moved() {
        let tmp = tempfile::tempdir().unwrap();
        let old = old_home(tmp.path());
        let local = Some(tmp.path().as_os_str().to_owned());
        assert_eq!(
            migrate_home_with(true, local.clone(), &mut AskNobody),
            Moved::Nothing
        );
        assert_eq!(
            migrate_home_with(false, None, &mut AskNobody),
            Moved::Nothing
        );
        assert!(old.join("victory-settings.txt").is_file());
        assert!(!tmp.path().join("miranda").exists());
        assert!(matches!(
            migrate_home_with(false, local, &mut AskNobody),
            Moved::Renamed { .. }
        ));
    }

    #[test]
    fn old_lines_are_read_as_new_and_the_new_name_wins() {
        let text =
            "# c\nMIRANDA_A=new\r\nVICTORY_A=old\r\nVICTORY_B=2\nnot a setting=1\nvictory_c=3\n";
        let (lines, old) = parse_settings(text);
        let last = |k: &str| {
            lines
                .iter()
                .rev()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(
            (last("MIRANDA_A"), last("MIRANDA_B")),
            (Some("new"), Some("2"))
        );
        assert_eq!(lines.len(), 3);
        assert_eq!(old, ["VICTORY_A", "VICTORY_B"]);
    }

    #[test]
    fn an_old_environment_is_taken_where_the_new_name_is_not_set() {
        let vars = [
            ("VICTORY_A".to_owned(), OsString::from("1")),
            ("VICTORY_B".to_owned(), OsString::from("2")),
            ("PATH".to_owned(), OsString::from("x")),
        ];
        let (set, old) = old_environment(vars, |name| name == "MIRANDA_B");
        assert_eq!(set, [("MIRANDA_A".to_owned(), OsString::from("1"))]);
        assert_eq!(old, ["VICTORY_A", "VICTORY_B"]);
    }

    #[test]
    fn the_old_settings_name_is_read_while_the_new_one_is_absent() {
        let tmp = tempfile::tempdir().unwrap();
        write(&tmp.path().join(OLD_SETTINGS_FILE), "VICTORY_A=1\r\n");
        let new = tmp.path().join(SETTINGS_FILE);
        assert_eq!(read_settings(&new), "VICTORY_A=1\r\n");
        write(&new, "MIRANDA_A=2\r\n");
        assert_eq!(read_settings(&new), "MIRANDA_A=2\r\n");
    }

    /// Folder moves whose rename is stopped by a held file (Windows only).
    #[cfg(windows)]
    mod held {
        use super::*;

        /// Answers from a list, and keeps what it was told.
        struct Scripted {
            choices: Vec<Choice>,
            delete: bool,
            told: Vec<String>,
            asked_delete: bool,
        }

        impl Ask for Scripted {
            fn blocked(&mut self, blocked: &Blocked) -> Choice {
                self.told.push(blocked.why.clone());
                self.choices.remove(0)
            }
            fn delete_old(&mut self, _: &Path, _: &Path, _: u64) -> bool {
                self.asked_delete = true;
                self.delete
            }
        }

        fn scripted(choices: &[Choice], delete: bool) -> Scripted {
            Scripted {
                choices: choices.to_vec(),
                delete,
                told: Vec::new(),
                asked_delete: false,
            }
        }

        /// A file in the old folder held open without leave to delete it, which
        /// stops the folder's rename on Windows (as a running copy of the program would).
        fn hold(old: &Path) -> std::fs::File {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_SHARE_READ only.
            std::fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(old.join("bindings.ini"))
                .unwrap()
        }

        #[test]
        fn a_held_folder_asks_and_try_again_renames_once_it_is_let_go() {
            let tmp = tempfile::tempdir().unwrap();
            let old = old_home(tmp.path());
            let held = hold(&old);
            let mut ask = scripted(&[Choice::TryAgain, Choice::TryAgain], false);
            // The first try is answered while the file is held, so it asks twice;
            // the file is let go before the second answer is used.
            struct LetGo<'a>(&'a mut Scripted, Option<std::fs::File>);
            impl Ask for LetGo<'_> {
                fn blocked(&mut self, b: &Blocked) -> Choice {
                    if self.0.told.len() == 1 {
                        self.1 = None;
                    }
                    self.0.blocked(b)
                }
                fn delete_old(&mut self, f: &Path, t: &Path, n: u64) -> bool {
                    self.0.delete_old(f, t, n)
                }
            }
            let moved = migrate_home_in(tmp.path(), &mut LetGo(&mut ask, Some(held)));
            assert!(matches!(moved, Moved::Renamed { .. }), "{moved:?}");
            assert_eq!(ask.told.len(), 2);
            assert!(ask.told[0].contains("in use"), "{}", ask.told[0]);
            assert!(
                tmp.path()
                    .join("miranda/data/7952987A/saves/slot1.bin")
                    .is_file()
            );
        }

        #[test]
        fn copy_all_copies_everything_and_deletes_the_old_folder_only_when_told() {
            for delete in [false, true] {
                let tmp = tempfile::tempdir().unwrap();
                let old = old_home(tmp.path());
                let held = hold(&old);
                let mut ask = scripted(&[Choice::CopyAll], delete);
                let moved = migrate_home_in(tmp.path(), &mut ask);
                drop(held);
                let new = tmp.path().join("miranda");
                assert!(
                    matches!(moved, Moved::Copied { all: true, .. }),
                    "{moved:?}"
                );
                assert!(ask.asked_delete);
                assert_eq!(
                    std::fs::read_to_string(new.join("cache/shaders/x.bin")).unwrap(),
                    "cache"
                );
                assert!(
                    std::fs::read_to_string(new.join(SETTINGS_FILE))
                        .unwrap()
                        .contains("MIRANDA_MENU_DLSS=quality")
                );
                if delete {
                    // The held file kept the folder from going: it is reported as not deleted, the copy stays.
                    assert!(matches!(moved, Moved::Copied { deleted: false, .. }));
                    std::fs::remove_dir_all(&old).unwrap();
                } else {
                    assert!(old.join("data/7952987A/saves/slot1.bin").is_file());
                    assert!(old.join(MOVED_NOTE).is_file());
                }
            }
        }

        #[test]
        fn copy_all_then_delete_removes_the_old_folder() {
            let tmp = tempfile::tempdir().unwrap();
            let old = old_home(tmp.path());
            let held = hold(&old);
            struct Release(Scripted, Option<std::fs::File>);
            impl Ask for Release {
                fn blocked(&mut self, b: &Blocked) -> Choice {
                    self.0.blocked(b)
                }
                fn delete_old(&mut self, f: &Path, t: &Path, n: u64) -> bool {
                    self.1 = None;
                    self.0.delete_old(f, t, n)
                }
            }
            let mut ask = Release(scripted(&[Choice::CopyAll], true), Some(held));
            let moved = migrate_home_in(tmp.path(), &mut ask);
            assert!(
                matches!(
                    moved,
                    Moved::Copied {
                        all: true,
                        deleted: true,
                        ..
                    }
                ),
                "{moved:?}"
            );
            assert!(!old.exists());
            assert!(
                tmp.path()
                    .join("miranda/data/7952987A/saves/slot1.bin")
                    .is_file()
            );
        }

        #[test]
        fn quit_changes_nothing_and_asks_the_program_to_stop() {
            let tmp = tempfile::tempdir().unwrap();
            let old = old_home(tmp.path());
            let held = hold(&old);
            let mut ask = scripted(&[Choice::Quit], true);
            let moved = migrate_home_in(tmp.path(), &mut ask);
            drop(held);
            assert!(moved.must_stop(), "{moved:?}");
            assert!(!tmp.path().join("miranda").exists());
            assert!(old.join("victory-settings.txt").is_file());
            assert!(!old.join(MOVED_NOTE).exists());
            assert!(!ask.asked_delete);
        }
    }
}
