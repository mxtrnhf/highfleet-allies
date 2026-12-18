//! Time-of-day slider for every Shipworks testing scenario.
//!
//! The game's time-of-day global is a single `f32` hour value. Scene setup writes it once
//! (`SomethingWithLevelSerias` `0x1402b3707` for the editor scenes, `Scene_InitializeForMode`
//! `0x1400bfdd3`), and nothing in a battle scene writes it again, so every test battle —
//! the editor FIGHT and the A.C.E. Airstrike, Missile Defense, Silent Strike and Shelling
//! scenarios — inherits the editor's value. Only readers remain: `Sky_ComputeColourRamp`
//! (`0x14021aca0`), `Sky_ComputeGradientBands` (`0x1402175b2`), `Gfx_LerpColour4ByTimeOfDay`
//! (`0x140216222`), `Battle_UpdateBackgrounds` (`0x1401cf997`),
//! `BattleBackground_UpdateFlares` (`0x1402712f8`), `Scene_RenderView` (`0x1402fa6ae`) and the
//! ship lights in `Creature_Update` (`0x14007f10d`). Holding the slider's hour while a test
//! battle runs therefore sets the whole battle's time of day.
//!
//! The battle renderer reads the global every frame (`VideoTask_RenderBattleScene`
//! `0x1403052c5`) unless the profile is in an endrace, where the game substitutes its own night
//! value instead.

use std::{
    ffi::CStr,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};

use crate::native::read;

use super::{write, TEST_FIGHT_FLAG};

/// Time of day in hours. The colour ramps select their stops by range (`<= 6`, `6..= 12`,
/// `12..= 18`, else) and blend them with `pow(|cos(pi * t / 12)|, 0.5)`: the stops are midnight,
/// 6:00, noon and 18:00, so the pure night and pure noon colours sit at 24.0 and 12.0.
const TIME_OF_DAY: usize = 0x1_43a1_19d0;
/// Slider range in whole hours.
pub(super) const MIN_HOUR: u8 = 0;
pub(super) const MAX_HOUR: u16 = 24;
/// Noon, the pure noon stop of every time-of-day ramp.
const DEFAULT_HOUR: u32 = 12;
/// `Sky_ComputeColourRamp` returns an all-zero colour for `t <= 0.0` instead of the night stop, so
/// the darkest slider position is applied just above zero. The ramp result there is the pure
/// night colour.
const APPLIED_FLOOR: f32 = 0.01;

/// Levels that are the editor itself; a test battle never runs in one of them.
pub(super) const EDITOR_LEVELS: [&[u8]; 3] = [
    b"Editor.seria",
    b"EditorSkirmish.seria",
    b"EditorExtended.seria",
];

/// GUI identifier; must stay within the 15-char inline string storage.
pub(super) const SLIDER: &CStr = c"SW_TIME";

static HOUR: AtomicU32 = AtomicU32::new(DEFAULT_HOUR);
/// The last level handed to the native loader was a scenario level, not the editor.
static SCENARIO_LEVEL: AtomicBool = AtomicBool::new(false);
/// A battle has already been reported, so a later change is a native overwrite.
static REPORTED: AtomicBool = AtomicBool::new(false);
/// The slider control must be pushed back to the stored hour on the next draw.
static RESTORE: AtomicBool = AtomicBool::new(true);

/// The selected hour, in whole hours.
pub(super) fn hour() -> f32 {
    HOUR.load(Ordering::Relaxed) as f32
}

/// Store a dragged slider value, rounded to the slider's whole-hour range.
pub(super) fn set_hour(value: f32) {
    if !value.is_finite() {
        return;
    }
    let hours = value.round().clamp(f32::from(MIN_HOUR), MAX_HOUR as f32) as u32;
    HOUR.store(hours, Ordering::Relaxed);
}

/// Track which level the native loader was asked for, so the slider never touches the editor's
/// own time of day while a test battle is being started.
pub(super) fn level_loaded(path: &[u8]) {
    SCENARIO_LEVEL.store(!EDITOR_LEVELS.contains(&path), Ordering::Relaxed);
    REPORTED.store(false, Ordering::Relaxed);
    RESTORE.store(true, Ordering::Relaxed);
}

/// Ask the next draw to push the stored hour back into the slider control.
pub(super) fn request_restore() {
    RESTORE.store(true, Ordering::Relaxed);
}

/// Consume a pending restore request.
pub(super) fn take_restore() -> bool {
    RESTORE.swap(false, Ordering::Relaxed)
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
    let hour = hour().max(APPLIED_FLOOR);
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
