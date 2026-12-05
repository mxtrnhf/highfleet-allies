//! Keep the native terminal objective list clear of the custom cockpit HUD.
//!
//! The terminal/loot-screen builder at `0x140277850` (`salvageMiniGame?` in
//! Ghidra) creates the text element `TERMINAL_SCORES`. Its first line is the
//! localised `TERMINAL_TARKHANS` heading (`ВСТРЕТИТЬСЯ С ТАРХАНАМИ:`),
//! followed by the dashed rule and the TARKHANS/HIDDENS roster rows. The
//! element is placed at y = -270, or y = -302 when the roster holds more than
//! three rows, in the centre-origin 1920x1080 GUI space.
//!
//! The heading sits high enough that the cockpit HUD hides it. Nudging only
//! the text element keeps the native terminal frame where it is, and the
//! guard below makes the nudge idempotent: the base y is restored whenever the
//! terminal is rebuilt.

use std::mem::offset_of;

use crate::{gui, native::read, native_layout::Body};

/// Native element with the objective heading and roster.
const SCORES_ELEMENT: &[u8] = b"TERMINAL_SCORES";
/// Positions the builder uses for the element, before any nudge.
const BUILDER_Y: [f32; 2] = [-270.0, -302.0];
/// Element hit-box fields the 12-argument GUI initialiser leaves at 274x154.
const SIZE_X: usize = 0x218;
const SIZE_Y: usize = 0x21c;
/// How far the objective text drops below its native anchor, in GUI units.
/// Small enough to stay inside the frame; this is a readability nudge, not a
/// layout change.
const DROP: f32 = 23.0;

/// Moves the objective text down once per terminal rebuild.
///
/// # Safety
/// Called from the game-thread GUI tick while the native GUI list is live. The
/// element comes straight from that list, so no cached pointer is dereferenced.
pub(crate) unsafe fn clear_of_hud() {
    let scan = gui::scan_gui_list();
    for element in scan.elements {
        if !gui::cstr_is(element + gui::GUI_NAME, SCORES_ELEMENT) {
            continue;
        }
        let y = read::<f32>(element + offset_of!(Body, position_y));
        // Match a builder anchor rather than "above some threshold": a rebuilt
        // element is nudged again, while an already nudged one is left alone.
        if BUILDER_Y.iter().any(|base| (y - base).abs() < 0.5) {
            let x = read::<f32>(element + offset_of!(Body, position_x));
            // Keep the hit box; only the draw origin moves. `move_gui_rect`
            // also updates the attached body, as the native placement does.
            let size = [read::<f32>(element + SIZE_X), read::<f32>(element + SIZE_Y)];
            gui::move_gui_rect(element, [x, y + DROP], size);
            log::info!("CCU: objective text nudged down {DROP} from {y}");
        }
        return;
    }
}
