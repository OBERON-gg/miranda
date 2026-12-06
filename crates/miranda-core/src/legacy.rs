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
        if !k.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_') {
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
    /// The rename failed (`why`); the settings, bindings, `data` and
    /// `save-sets` were copied, the rest left in the old folder.
    Copied {
        from: PathBuf,
        to: PathBuf,
        why: String,
    },
    /// Neither worked (`why`); the old folder is as it was.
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
            Moved::Copied { from, to, why } => Some(format!(
                "Could not rename {} ({why}). Copied the settings, bindings.ini, data and \
                 save-sets to {}; the rest stays in the old folder.",
                from.display(),
                to.display()
            )),
            Moved::Failed { from, why } => Some(format!(
                "Could not move {} to its new name ({why}); it is left as it was.",
                from.display()
            )),
        }
    }
}

/// Moves `<local>\victory` to `<local>\miranda` when the first is there and
/// the second is not. Never deletes the old folder's contents; leaves
/// `MOVED-TO-miranda.txt` where the old folder was.
pub fn migrate_home_in(local: &Path) -> Moved {
    let (old, new) = (local.join(OLD_HOME_NAME), local.join(NEW_HOME_NAME));
    if new.exists() || !old.is_dir() {
        return Moved::Nothing;
    }
    let (old_text, new_text) = (
        old.to_string_lossy().into_owned(),
        new.to_string_lossy().into_owned(),
    );
    let moved = match std::fs::rename(&old, &new) {
        Ok(()) => {
            adopt_settings(&new, &old_text, &new_text);
            Moved::Renamed {
                from: old.clone(),
                to: new.clone(),
            }
        }
        Err(e) => match copy_essentials(&old, &new, &old_text, &new_text) {
            Ok(()) => Moved::Copied {
                from: old.clone(),
                to: new.clone(),
                why: e.to_string(),
            },
            Err(copy) => {
                // What was begun is ours to remove (the new folder did not exist); the next start tries again.
                let _ = std::fs::remove_dir_all(&new);
                Moved::Failed {
                    from: old.clone(),
                    why: format!("{e}; copying: {copy}"),
                }
            }
        },
    };
    if !matches!(moved, Moved::Failed { .. }) {
        let _ = std::fs::create_dir_all(&old);
        let note = format!(
            "This folder was moved to {new_text} by a newer version of the program (it was called \
             victory, now miranda).\r\nEverything of yours is there. This folder can be deleted once \
             you have checked.\r\n"
        );
        let _ = std::fs::write(old.join(MOVED_NOTE), note);
    }
    moved
}

/// [`migrate_home_in`] for `%LOCALAPPDATA%`, unless the user chose a home with
/// `MIRANDA_HOME` (or the old `VICTORY_HOME`): then nothing is moved.
pub fn migrate_home() -> Moved {
    migrate_home_with(
        crate::config::home_override().is_some(),
        std::env::var_os("LOCALAPPDATA"),
    )
}

fn migrate_home_with(home_chosen: bool, local: Option<OsString>) -> Moved {
    match local.filter(|v| !v.is_empty()) {
        Some(local) if !home_chosen => migrate_home_in(Path::new(&local)),
        _ => Moved::Nothing,
    }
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
        let moved = migrate_home_in(tmp.path());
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
        assert_eq!(migrate_home_in(tmp.path()), Moved::Nothing);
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
        assert_eq!(migrate_home_in(tmp.path()), Moved::Nothing);
        assert!(!tmp.path().join("miranda").exists());
        // The new folder is there already: the old one is left alone.
        let old = old_home(tmp.path());
        std::fs::create_dir_all(tmp.path().join("miranda")).unwrap();
        assert_eq!(migrate_home_in(tmp.path()), Moved::Nothing);
        assert!(old.join("victory-settings.txt").is_file());
        assert!(!old.join(MOVED_NOTE).exists());
    }

    #[test]
    fn a_home_set_by_the_user_is_never_moved() {
        let tmp = tempfile::tempdir().unwrap();
        let old = old_home(tmp.path());
        let local = Some(tmp.path().as_os_str().to_owned());
        assert_eq!(migrate_home_with(true, local.clone()), Moved::Nothing);
        assert_eq!(migrate_home_with(false, None), Moved::Nothing);
        assert!(old.join("victory-settings.txt").is_file());
        assert!(!tmp.path().join("miranda").exists());
        assert!(matches!(
            migrate_home_with(false, local),
            Moved::Renamed { .. }
        ));
    }

    #[test]
    fn old_lines_are_read_as_new_and_the_new_name_wins() {
        let text = "# c\nMIRANDA_A=new\r\nVICTORY_A=old\r\nVICTORY_B=2\nnot a setting=1\nvictory_c=3\n";
        let (lines, old) = parse_settings(text);
        let last = |k: &str| lines.iter().rev().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        assert_eq!((last("MIRANDA_A"), last("MIRANDA_B")), (Some("new"), Some("2")));
        assert_eq!(lines.len(), 3);
        assert_eq!(old, ["VICTORY_A", "VICTORY_B"]);
    }

    #[test]
    fn an_old_environment_is_taken_where_the_new_name_is_not_set() {
        let vars = [("VICTORY_A".to_owned(), OsString::from("1")), ("VICTORY_B".to_owned(), OsString::from("2")), ("PATH".to_owned(), OsString::from("x"))];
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
}
