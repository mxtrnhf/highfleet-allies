//! Day/night toggle for every Shipworks testing scenario.
//!
//! The game's time-of-day global is a single `f32` hour value. Scene setup writes it once
//! (`SomethingWithLevelSerias` `0x1402b3707` for the editor scenes, `Scene_InitializeForMode`
//! `0x1400bfdd3`), and nothing in a battle scene writes it again, so every test battle —
//! the editor FIGHT and the A.C.E. Airstrike, Missile Defense, Silent Strike and Shelling
//! scenarios — inherits the editor's value. Only readers remain: `Sky_ComputeColourRamp`
//! (`0x14021aca0`), `Sky_ComputeGradientBands` (`0x1402175b2`), `Gfx_LerpColour4ByTimeOfDay`
//! (`0x140216222`), `Battle_UpdateBackgrounds` (`0x1401cf997`),
//! `BattleBackground_UpdateFlares` (`0x1402712f8`), `Scene_RenderView` (`0x1402fa6ae`) and the
//! ship lights in `Creature_Update` (`0x14007f10d`). Holding our own value while a test battle
//! runs therefore switches the whole battle between day and night.
//!
//! The battle renderer reads the global every frame (`VideoTask_RenderBattleScene`
//! `0x1403052c5`) unless the profile is in an endrace, where the game substitutes its own night
//! value instead.

use std::{
    ffi::CStr,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::native::read;

use super::{write, TEST_FIGHT_FLAG};

/// Time of day in hours. The colour ramps select their stops by range (`<= 6`, `6..= 12`,
/// `12..= 18`, else) and blend them with `pow(|cos(pi * t / 12)|, 0.5)`.
const TIME_OF_DAY: usize = 0x1_43a1_19d0;
/// Noon: the pure noon stop of every time-of-day ramp.
const DAY_HOUR: f32 = 12.0;
/// The game's own night values are 22.0 (`VideoTask_RenderBattleScene` `0x1403052ba` while the
/// profile is in an endrace, and the night map scene `0x1402b02aa`) and 23.0
/// (`SomethingWithLevelSerias` `0x1402b7d67`). The ramps reach their pure night stop at 24.0;
/// 23.0 is the darkest value the game itself writes. Ship lights switch on above 20.0 or
/// below 6.0 (`Creature_Update` `0x14007f10d`).
const NIGHT_HOUR: f32 = 23.0;

/// Levels that are the editor itself; a test battle never runs in one of them.
const EDITOR_LEVELS: [&[u8]; 3] = [
    b"Editor.seria",
    b"EditorSkirmish.seria",
    b"EditorExtended.seria",
];

/// GUI identifier; must stay within the 15-char inline string storage.
pub(super) const BUTTON: &CStr = c"SW_DAYNIGHT";

static NIGHT: AtomicBool = AtomicBool::new(false);
/// The last level handed to the native loader was a scenario level, not the editor.
static SCENARIO_LEVEL: AtomicBool = AtomicBool::new(false);
/// A battle has already been reported, so a later change is a native overwrite.
static REPORTED: AtomicBool = AtomicBool::new(false);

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

/// The hour the selected mode applies.
pub(super) fn hour() -> f32 {
    if night() {
        NIGHT_HOUR
    } else {
        DAY_HOUR
    }
}

/// Track which level the native loader was asked for, so the toggle never touches the editor's
/// own time of day while a test battle is being started.
pub(super) fn level_loaded(path: &[u8]) {
    let editor = EDITOR_LEVELS.contains(&path);
    SCENARIO_LEVEL.store(!editor, Ordering::Relaxed);
    if editor {
        REPORTED.store(false, Ordering::Relaxed);
    }
}

/// Hold the selected hour for the whole test battle, including its pre-combat screen.
///
/// # Safety
/// Game thread, from the per-frame input pass. Only the single scalar global is written, and
/// only while the editor started the current battle in a scenario level.
pub(super) unsafe fn apply() {
    let test_battle = read::<u8>(TEST_FIGHT_FLAG) != 0;
    if !test_battle || !SCENARIO_LEVEL.load(Ordering::Relaxed) {
        REPORTED.store(false, Ordering::Relaxed);
        return;
    }
    let hour = hour();
    let current = read::<f32>(TIME_OF_DAY);
    if current == hour {
        return;
    }
    write(TIME_OF_DAY, hour);
    if REPORTED.swap(true, Ordering::Relaxed) {
        log::warn!("ACES: time of day was reset to {current} during a test battle; holding {hour}");
    } else {
        log::info!("ACES: test battle time of day {current} -> {hour}");
    }
}
