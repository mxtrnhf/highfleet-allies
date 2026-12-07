//! Quarter-size `radio_switch_01` knobs over the strategic map's cockpit panels.
//!
//! The knob is the stock `Animation radio_switch_01` of `Media/Tex/Mapmode3.res`
//! (rect 4011,355,80x82, hotspot 40,41). It is drawn from the map renderer's clean
//! screen-space seam (M11, `VideoTask_RenderMapScene`), which sits above the whole cockpit
//! frame and stays fixed in the virtual 1920x1080 frame while the map pans and zooms.
//! See hf_notes/hf_graphics/calling-guide.md ("Sprites: borrow resources, preserve state")
//! and hf_notes/hf_graphics/images-and-sprites.md.

use std::ffi::{c_char, CStr};

use crate::native::{plausible, read};

/// Media resource manager (`Media.res`).
const MEDIA_RES: usize = 0x1_43a1_19e8;
/// `GetAnimation(manager, name)`: resolves an `Animation` resource to its shared quad.
const GET_ANIMATION: usize = 0x1_4017_0230;
/// `hgeSprite::RenderEx(quad, x, y, rotation, hscale, vscale)`; the quad is placed by its
/// cached hotspot and scaled by `hscale`/`vscale`, with a zero `vscale` matching `hscale`.
const RENDER_EX: usize = 0x1_4017_2aa0;

/// `Animation radio_switch_01` of `Media/Tex/Mapmode3.res`.
const KNOB: &CStr = c"radio_switch_01";
/// One quarter of the 80x82 resource rect.
const KNOB_SCALE: f32 = 0.25;
/// Knob centres in the top-left-origin virtual 1920x1080 frame.
const KNOB_CENTERS: [[f32; 2]; 2] = [[1377.0, 253.0], [1417.0, 253.0]];

type GetAnimationFn = unsafe extern "win64" fn(usize, *const c_char) -> usize;
type RenderExFn = unsafe extern "win64" fn(usize, f32, f32, f32, f32, f32);

/// Draws every knob at its fixed screen position.
///
/// The lookup runs per frame so no borrowed resource pointer is retained across frames. No
/// colour, blend or Z state of the shared quad is written, so nothing needs restoring.
///
/// # Safety
/// Call on the game thread inside the strategic map's render pass, after its flush.
pub(crate) unsafe fn draw() {
    let manager: usize = read(MEDIA_RES);
    if !plausible(manager) {
        return;
    }
    let get_animation: GetAnimationFn = std::mem::transmute(GET_ANIMATION);
    let knob = get_animation(manager, KNOB.as_ptr());
    if !plausible(knob) {
        return;
    }
    let render: RenderExFn = std::mem::transmute(RENDER_EX);
    for [x, y] in KNOB_CENTERS {
        render(knob, x, y, 0.0, KNOB_SCALE, KNOB_SCALE);
    }
}
