//! Weather (rain) toggle for every Shipworks testing scenario.
//!
//! `Scene_UpdateLevelScript` writes the level's cloud amount (`g_flLevelLandscapeClouds`
//! `0x147fc6fac`) once per scene start. In the stock test scenes (`Combat.seria` `SCR_COMBAT`,
//! `Missile.seria` `SCR_MISSILE`, and the other testing levels) that value is `rand(0, 1.9)`,
//! below the rain threshold. `generateCityLandscape` (`0x1402eeb90`) reads it, spawns the cloud
//! layers through `Cloud_SpawnByDistance` (`0x1402ee5f0`), and sets the rain global
//! (`0x147fc6fb3`, byte `0x1402f2d63`) when the cloud amount reaches `2.0`. `Level_ResetGlobalState`
//! (`0x1402cbe68`), `Scene_RequestLevelLoad` (`0x14025b208`) and `Scene_ExitToHall` (`0x14024cb5e`)
//! clear it again.
//!
//! Only readers remain: `Sky_ComputeGradientBands` (`0x14021863d`) darkens the sky bands to 0.75,
//! `VideoTask_RenderBattleScene` (`0x140306acd`, `0x140307ee8`, `0x140308061`) raises the
//! prebloom/outline pass and draws the `ShaderRainDrops` layer, `Creature_Update` (`0x14007fa7b`)
//! turns ship lights on, and `playAmbientMusicWeather?` (`0x1402537d9`) selects `amb_rain_01` in
//! the city/shipworks screens. Holding the rain global while a test battle runs therefore
//! switches the whole battle between clear and rainy weather, including its pre-combat screen.
//! The rain visuals also need the native death-cam (`0x147fc6fce`), city/supplies
//! (`0x147fc6fc9`), editor and video-settings gates clear, which battle scenes already satisfy.

use std::{
    ffi::CStr,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::native::read;

use super::{day_night::EDITOR_LEVELS, write, TEST_FIGHT_FLAG};

/// Rain global (`g_bRain`): 1 hides the bright sky and enables rain rendering, lights and audio.
const RAIN: usize = 0x1_47fc_6fb3;

/// GUI identifier; must stay within the 15-char inline string storage.
pub(super) const BUTTON: &CStr = c"SW_WEATHER";

static RAIN_SELECTED: AtomicBool = AtomicBool::new(false);
/// The last level handed to the native loader was a scenario level, not the editor.
static SCENARIO_LEVEL: AtomicBool = AtomicBool::new(false);
/// A battle has already been reported, so a later change is a native overwrite.
static REPORTED: AtomicBool = AtomicBool::new(false);

/// The selected weather, as shown on the toolbar button.
pub(super) fn label() -> &'static CStr {
    if RAIN_SELECTED.load(Ordering::Relaxed) {
        c"RAIN ON"
    } else {
        c"RAIN OFF"
    }
}

/// Flip the selection and return the new rain state.
pub(super) fn toggle() -> bool {
    !RAIN_SELECTED.fetch_xor(true, Ordering::Relaxed)
}

/// Track which level the native loader was asked for, so the toggle never changes the editor's
/// own weather while a test battle is being started.
pub(super) fn level_loaded(path: &[u8]) {
    SCENARIO_LEVEL.store(!EDITOR_LEVELS.contains(&path), Ordering::Relaxed);
    REPORTED.store(false, Ordering::Relaxed);
}

/// Hold the selected weather for the whole test battle, including its pre-combat screen.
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
    let rain = u8::from(RAIN_SELECTED.load(Ordering::Relaxed));
    let current = read::<u8>(RAIN);
    if current == rain {
        return;
    }
    write(RAIN, rain);
    if REPORTED.swap(true, Ordering::Relaxed) {
        log::warn!(
            "ACES: weather was reset to rain={current} during a test battle; holding rain={rain}"
        );
    } else {
        log::info!("ACES: test battle weather rain {current} -> {rain}");
    }
}
