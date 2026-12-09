//! The overlay's part of a present: the F3 HUD, the FPS counter, the start's
//! notice, the advisor and the F1 menu, drawn by one pass over the picture
//! (`ui::pass`).
//!
//! Nothing shown, nothing done. The pass and the atlas are made on a thread
//! of their own (`crate::compose::Aside`) the first time something is shown,
//! so the frame that shows it first does not wait for the shaders; it is
//! drawn from the next present on that finds them made. What is drawn is
//! built again only when it changed (new numbers, another picture size or
//! setting, a key in the menu); a frame in between copies the same boxes and
//! draws them.

use std::sync::atomic::Ordering;

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::hud::{self, Hud};
use super::menu::{self, Menu};
use super::panel::{Advisor, Notice};
use super::ui::pass::Pass;
use super::ui::{Face, Picture, Ui, colour};
use super::{Host, HostList};

/// The pass and what it draws, made together.
pub(super) struct Drawer {
    pass: Pass,
    ui: Ui,
}

/// What the overlay draws from.
pub(super) struct Parts<'a> {
    pub hud: &'a mut Hud,
    pub menu: &'a mut Menu,
    pub notice: &'a mut Notice,
    pub advisor: &'a mut Advisor,
}

/// What the boxes in the drawer were built for: the picture's size, UI SCALE, the HUD's
/// settings, and what was shown (HUD, menu, notice, advisor, the FPS counter's numbers).
type Key = ((u32, u32), u32, u32, [bool; 4], Option<(u32, u32)>);

pub(super) struct Overlay {
    drawer: Option<Drawer>,
    /// The picture format the pass could not be made for (not tried again).
    failed: Option<i32>,
    built: Option<Key>,
    /// A recording failed (told once).
    told: bool,
}

impl Overlay {
    pub(super) fn new() -> Overlay {
        Overlay { drawer: None, failed: None, built: None, told: false }
    }

    /// The pass and atlas for `format`; `None` while they are made, or if they cannot be.
    fn drawer(&mut self, format: DXGI_FORMAT) -> Option<&mut Drawer> {
        if self.drawer.as_ref().is_some_and(|d| d.pass.format() == format) {
            return self.drawer.as_mut();
        }
        if self.failed == Some(format.0) {
            return None;
        }
        static ASIDE: crate::compose::Aside<Drawer> = crate::compose::Aside::new();
        let made = ASIDE.ask(format.0, move || {
            let began = std::time::Instant::now();
            let host = crate::host::host().ok_or("no host")?;
            let pass = Pass::new(&host.device, format).map_err(|e| e.to_string())?;
            let drawer = Drawer { pass, ui: Ui::new() };
            tracing::info!(ms = began.elapsed().as_millis(), format = format.0, "the overlay's pass and atlas were made on a thread of their own");
            Ok(drawer)
        })?;
        match made {
            Ok(d) => {
                // The old one's objects stay alive in the lists that used them (`Pass::record`).
                self.drawer = Some(d);
                self.built = None;
                self.drawer.as_mut()
            }
            Err(e) => {
                tracing::warn!(error = %e, format = format.0, "the overlay's pass could not be made: the HUD, the menu and the cards are not drawn");
                self.failed = Some(format.0);
                None
            }
        }
    }

    /// Records what is shown onto `back` (a swap chain buffer of that size
    /// and format, in the state to be copied into, left so), in `list`,
    /// which uses presenter slot `slot`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw(
        &mut self,
        host: &Host,
        list: &HostList,
        back: &ID3D12Resource,
        size: (u32, u32),
        format: DXGI_FORMAT,
        slot: usize,
        parts: Parts<'_>,
    ) {
        let Parts { hud, menu, notice, advisor } = parts;
        hud.output = size;
        menu.output = size;
        let open = Menu::open();
        let shown = [hud.visible(), open, notice.visible(), advisor.visible()];
        let pill = menu::fps_pill();
        if shown == [false; 4] && pill.is_none() {
            return;
        }
        // (Each asked, so none keeps a change for later.)
        let changed = [hud.take_changed(), open && menu.take_changed(), advisor.take_changed()].contains(&true);
        let s = hud::settings();
        let key = (size, s.scale.load(Ordering::Relaxed), s.changes.load(Ordering::Relaxed), shown, pill);
        let stale = self.built != Some(key);
        let Some(d) = self.drawer(format) else { return };
        // (A drawer just made has nothing built yet.)
        let rebuild = changed || stale || d.ui.insts.is_empty() || d.ui.atlas.full();
        if rebuild {
            let mut nudge = s.nudge();
            if open {
                // The menu fits the picture, whatever UI SCALE asks.
                let base = size.1 as f32 / 1080.0;
                let most = ((size.1 as f32 - 32.0) / menu::H).min((size.0 as f32 - 32.0) / menu::W);
                nudge = nudge.min(most / base);
            }
            d.ui.begin(size.1, nudge);
            let [hud_shown, _, notice_shown, advisor_shown] = shown;
            if hud_shown {
                hud.build(&mut d.ui, size);
            }
            if let Some((tenths, per)) = pill {
                fps_pill(&mut d.ui, tenths, per);
            }
            if notice_shown {
                notice.build(&mut d.ui, size);
            } else if advisor_shown {
                advisor.build(&mut d.ui, size);
            }
            if open {
                menu.build(&mut d.ui, size);
            }
        }
        // Not the title's: the frame recorder leaves it out.
        #[cfg(feature = "diagnostics")]
        let _ours = crate::replay::record::unrecorded();
        let recorded = d.pass.record(host, slot, list, back, size, &d.ui);
        if rebuild {
            self.built = Some(key);
        }
        if let Err(e) = recorded
            && !std::mem::replace(&mut self.told, true)
        {
            tracing::warn!(error = %e, "the overlay was not drawn (told once)");
        }
    }
}

/// The FPS counter: a pill in the top left corner with the logo's symbol, the frames rendered a
/// second and, while frame generation shows more, those shown.
pub(super) fn fps_pill(ui: &mut Ui, tenths: u32, per: u32) {
    let fps = f64::from(tenths) / 10.0;
    let (x, y, h) = (16.0, 16.0, 30.0);
    let number = format!("{fps:.0}");
    let shown = (per > 1).then(|| format!("{:.0}", fps * f64::from(per)));
    let mut w = 8.0 + 16.0 + 8.0 + ui.measure(Face::MonoBold, 13.0, &number) + 4.0 + ui.measure_spaced(Face::Mono, 9.0, "FPS", 0.8);
    if let Some(s) = &shown {
        w += 10.0 + ui.measure_spaced(Face::Mono, 9.0, "FG", 0.8) + 4.0 + ui.measure(Face::MonoBold, 13.0, s);
    }
    w += 12.0;
    ui.framed(x, y, w, h, h / 2.0, colour::BG, colour::BORDER, 1.0);
    ui.picture(Picture::Symbol, x + 8.0, y + 7.0, 16.0);
    let base = y + 20.0;
    let mut at = x + 32.0;
    // Each piece `gap` after the last, on one baseline.
    let mut part = |ui: &mut Ui, gap: f32, face: Face, size: f32, c, text: &str| {
        at += gap;
        let top = ui.top_for(face, size, base);
        let spacing = if face == Face::Mono { 0.8 } else { 0.0 };
        at += ui.spaced(face, size, at, top, c, text, spacing);
    };
    part(ui, 0.0, Face::MonoBold, 13.0, colour::TEXT, &number);
    part(ui, 4.0, Face::Mono, 9.0, colour::MUTED, "FPS");
    if let Some(s) = &shown {
        part(ui, 10.0, Face::Mono, 9.0, colour::CYAN, "FG");
        part(ui, 4.0, Face::MonoBold, 13.0, colour::TEXT, s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fps_pill_holds_its_numbers() {
        for per in [1, 4] {
            let mut ui = Ui::new();
            ui.begin(1440, 1.0);
            fps_pill(&mut ui, 1423, per);
            let pill = ui.insts[0].rect;
            assert!(ui.insts[1..].iter().all(|i| i.rect[0] >= pill[0] && i.rect[2] <= pill[2] + 0.5 && i.rect[1] >= pill[1] && i.rect[3] <= pill[3]), "inside");
            // "142 FPS" (and "FG 569"): the symbol, then a quad per letter.
            let letters = if per > 1 { 3 + 3 + 2 + 3 } else { 3 + 3 };
            assert_eq!(ui.insts.len(), 2 + letters, "{per}");
        }
    }
}
