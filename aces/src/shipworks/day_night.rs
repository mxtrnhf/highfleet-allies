//! Day/night toggle for every Shipworks testing scenario.
//!
//! The game's time-of-day global is a single `f32` hour value. Scene setup writes it once
//! (`SomethingWithLevelSerias` `0x1402b3707` for the editor scenes, `Scene_InitializeForMode`
//! `0x1400bfdd3`), and nothing in a battle scene writes it again, so every test battle —
//! the editor FIGHT and the A.C.E. Airstrike, Missile Defense, Silent Strike and Shelling
//! scenarios — inherits the editor's value. Only readers remain: `Sky_ComputeColourRamp`
//! (`0x14021aca0`), `Gfx_LerpColour4ByTimeOfDay` (`0x140216222`), `Battle_UpdateBackgrounds`
//! (`0x1401cf997`), `BattleBackground_UpdateFlares` (`0x1402712f8`) and the ship lights in
//! `Creature_Update` (`0x14007f10d`). Holding our own value while a test battle runs
//! therefore switches the whole battle between day and night.

use std::{
    ffi::CStr,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::native::read;

use super::{write, EDITOR_MODE, TEST_FIGHT_FLAG};

/// Time of day in hours. The colour ramps select their stops by range (`<= 6`, `6..= 12`,
/// `12..= 18`, else) and blend them with `pow(|cos(pi * t / 12)|, 0.5)`.
const TIME_OF_DAY: usize = 0x1_43a1_19d0;
/// Noon: the pure noon stop of every time-of-day ramp.
const DAY_HOUR: f32 = 12.0;
/// The game's own night value, written by the night map scene (`0x1402b02aa`) and by
/// `Gfx_LerpColour4ByTimeOfDay` while the profile is in an endrace. Ship lights switch on
/// above 20.0 or below 6.0.
const NIGHT_HOUR: f32 = 22.0;

/// GUI identifier; must stay within the 15-char inline string storage.
pub(super) const BUTTON: &CStr = c"SW_DAYNIGHT";

static NIGHT: AtomicBool = AtomicBool::new(false);

pub(super) fn night() -> bool {
    NIGHT.load(Ordering::Relaxed)
}

/// Flip the selection and return the new one.
pub(super) fn toggle() -> bool {
    !NIGHT.fetch_xor(true, Ordering::Relaxed)
}

/// The selected mode, as shown on the toolbar button.
pub(super) fn label() -> &'static CStr {
    if night() {
        c"NIGHT"
    } else {
        c"DAY"
    }
}

/// Hold the selected hour for the whole test battle, including its pre-combat screen.
///
/// # Safety
/// Game thread, from the per-frame input pass. Only the single scalar global is written, and
/// only while the editor started the current battle.
pub(super) unsafe fn apply() {
    if read::<u8>(TEST_FIGHT_FLAG) == 0 || read::<u8>(EDITOR_MODE) != 0 {
        return;
    }
    let hour = if night() { NIGHT_HOUR } else { DAY_HOUR };
    if read::<f32>(TIME_OF_DAY) != hour {
        write(TIME_OF_DAY, hour);
    }
}
