//! Whether the title is paused, read from its own flags. Read-only: plain reads of
//! bytes in its data section, at offsets of one known build, handed over by the runner
//! (`victory_game::KnownBuild::pause`) only after the executable's hash matched. Other
//! builds leave this empty, and nothing is read.
//!
//! MOUSE AND KEYBOARD lets the mouse go while the title is paused (`gameinput::mnk`).
//! Checked in the game on 2026-12-05: the pause menu raised `system_pause` about 0.1 s
//! after Esc, and every flag fell within 0.4 s of unpausing, by Esc or by Backspace.
//! Changes are logged.

use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::OnceLock;

/// Where one build keeps its pause flags, as offsets from the image's base.
#[derive(Debug, Clone, Copy)]
pub struct Offsets {
    /// A byte, set while the player has paused.
    pub user_pause: u32,
    /// A byte, set while a menu pauses.
    pub menu_pause: u32,
    /// A byte, set while the system pauses (a system dialog, the guide).
    pub system_pause: u32,
    /// Four bytes, non-zero while another pause holds.
    pub extra_pause: u32,
    /// An 8-byte pointer to the local player, zero before one exists (start screens).
    pub local_player: u32,
}

static BASE: AtomicUsize = AtomicUsize::new(0);
static OFFSETS: OnceLock<Offsets> = OnceLock::new();

/// Has the flags read from `base` at `offsets`. Called once, before the title runs.
///
/// # Safety
///
/// `base` is the mapped image of the build `offsets` belong to, and every offset with its
/// size lies in one of its data sections (the runner checks this), so each read stays in
/// mapped, readable memory for the life of the process.
pub unsafe fn install(base: usize, offsets: Offsets) {
    if OFFSETS.set(offsets).is_ok() {
        BASE.store(base, Ordering::Release);
    }
}

/// What the flags say now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Flags {
    pub user: bool,
    pub menu: bool,
    pub system: bool,
    pub extra: bool,
    pub player: bool,
}

impl Flags {
    /// Paused by any of them while a player exists.
    pub fn paused(self) -> bool {
        self.player && (self.user || self.menu || self.system || self.extra)
    }

    fn bits(self) -> u8 {
        [self.user, self.menu, self.system, self.extra, self.player]
            .iter()
            .enumerate()
            .fold(0, |bits, (i, &on)| bits | (u8::from(on) << i))
    }
}

/// The flags, `None` for a build whose offsets are not known.
pub fn flags() -> Option<Flags> {
    let base = BASE.load(Ordering::Acquire);
    let offsets = OFFSETS.get()?;
    if base == 0 {
        return None;
    }
    let at = |offset: u32| base + offset as usize;
    // SAFETY: inside the image's data sections, per `install`'s caller; the title writes
    // these from its own threads, and a torn read of a byte or a pointer only gives an
    // old or new value, which is all a flag needs.
    unsafe {
        Some(Flags {
            user: (at(offsets.user_pause) as *const u8).read_volatile() != 0,
            menu: (at(offsets.menu_pause) as *const u8).read_volatile() != 0,
            system: (at(offsets.system_pause) as *const u8).read_volatile() != 0,
            extra: (at(offsets.extra_pause) as *const u32).read_unaligned() != 0,
            player: (at(offsets.local_player) as *const u64).read_unaligned() != 0,
        })
    }
}

/// Reads the flags and logs them when they changed since the last call.
pub fn log_changes() -> Option<Flags> {
    static LAST: AtomicU8 = AtomicU8::new(0xFF);
    let now = flags()?;
    if LAST.swap(now.bits(), Ordering::Relaxed) != now.bits() {
        tracing::info!(
            paused = now.paused(),
            user = now.user,
            menu = now.menu,
            system = now.system,
            extra = now.extra,
            player = now.player,
            "pause flags changed"
        );
    }
    Some(now)
}

#[cfg(test)]
mod tests {
    use super::Flags;

    #[test]
    fn paused_needs_a_player_and_a_flag() {
        assert!(!Flags::default().paused());
        assert!(!Flags { user: true, ..Default::default() }.paused(), "start screens");
        assert!(!Flags { player: true, ..Default::default() }.paused());
        for flags in [
            Flags { user: true, player: true, ..Default::default() },
            Flags { menu: true, player: true, ..Default::default() },
            Flags { system: true, player: true, ..Default::default() },
            Flags { extra: true, player: true, ..Default::default() },
        ] {
            assert!(flags.paused(), "{flags:?}");
        }
    }

    #[test]
    fn each_flag_has_a_bit_of_its_own() {
        let one = |f: Flags| f.bits().count_ones();
        assert_eq!(one(Flags { user: true, ..Default::default() }), 1);
        assert_eq!(Flags { user: true, menu: true, system: true, extra: true, player: true }.bits(), 0b1_1111);
    }
}
