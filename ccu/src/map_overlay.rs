//! Decorative sprites over the strategic map's cockpit panels: two half-size
//! `radio_switch_01` knobs and one `detachment_button` plate.
//!
//! The knob is the stock `Animation radio_switch_01` of `Media/Tex/Mapmode3.res`
//! (rect 4011,355,80x82, hotspot 40,41), stacked over its own shadow sprite
//! `radio_switch_01_sh` exactly as the game stacks them for `MAPMODE_FUEL_HANDLE` and
//! `MAPMODE_MISSILE_TYPE_SELECT` in `initializeFleetMapGui_` (`0x1401e2300`). The button is the
//! stock `Animation detachment_button` of `Media/Tex/Mapmode6.res` (rect 3994,3,96x85, hotspot
//! 48,42), the plate the mission panel uses for its ship slot.
//!
//! ## Where they are drawn, and why the cursor stays on top
//!
//! The map scene calls `Body_UpdateRenderTransform` (`0x14004dd50`) for every body it is about to
//! draw, from several passes, and only afterwards reaches the clean screen-space seam M11
//! (`0x14030dae4`). Anything drawn from M11 therefore lands **above** the cursor.
//!
//! The overlay is drawn from a detour on `Body_UpdateRenderTransform` itself, and only when the
//! call comes from `VideoTask_RenderMapScene`'s first stage loop (`0x14030d2e2`, return address
//! `0x14030d2e7`): the overlay is submitted first and the game's own cursor draw follows, so the
//! cursor ends up above the knobs and the button while the overlay still sits above the cockpit
//! panels. M11 keeps drawing the overlay as a fallback for the renders in which that loop never
//! reaches the cursor body.
//!
//! The call site is filtered, not assumed. v0.3.36 logged every call site the cursor body is
//! transformed from, and there are at least three: `0x140313101` in `VideoTask_RenderMenuScene`
//! (the title/menu renderer, which has none of the map's render state), `0x14030d2e7` in the map
//! scene's first stage loop, and `0x14030df33` in its second loop, which only runs behind the ESC
//! shade. Whichever touched the cursor first used to take the draw, so the sprites landed in the
//! wrong scene or in a pass that runs before the game's own `MAPMODE_SHADOW` overlay — which then
//! darkened the knobs on top of the overlay's own tint.
//!
//! The M11 seam already runs behind the intro logos and the title, so the overlay additionally
//! requires the strategic-map cockpit GUI to have been built.
//!
//! ## One draw per map render, and never on the game's frame stamp
//!
//! Every pass of the scene passes the same frame stamp: an int the scene takes once, from the HGE
//! vtable `+0x108` at `0x14030b8cf`, and keeps at `[RSP+0x54]`. The overlay used to key its "already
//! drawn this frame" test on that stamp, and the fallback at M11 compared the same two values — so
//! a render whose stamp was not new drew nothing at all, neither from the detour nor from M11. That
//! is what made the knobs and the button blink while the map zoomed, and a reused stamp is now in
//! the log to prove it.
//!
//! The overlay now owns its scheduling. The detour draws on the first call it sees for the cursor in
//! a render, and M11 draws only when no draw has happened since the previous M11 — one flag, rather
//! than an inference from two values the game owns.
//!
//! ## Why the clicks do not reach the map
//!
//! Every mouse event the game can see passes through `HGE_Impl::Input_PushEvent` (`0x140173910`)
//! before `SomethingInputTask` (`0x14018dbf0`) drains it. A detour there rewrites the event type to
//! 0 for the events the overlay consumes — the left-button press that starts on a knob or the
//! button, the release that ends it, and the wheel while it is over a knob — so the game never
//! starts a map drag, a map click or a zoom from them. `Input_PushEvent` itself still runs, so the
//! engine's own key state and mouse capture are untouched.
//!
//! See hf_notes/hf_graphics/calling-guide.md ("Sprites: borrow resources, preserve state"),
//! hf_notes/hf_graphics/images-and-sprites.md,
//! hf_notes/hf_graphics/strategic-map-gui.md and
//! hf_notes/hf_graphics/gui-button-states.md.
//!
//! ## How the button looks pressed
//!
//! The technique is the game's own **art swap**, not anything drawn over the button.
//! `!ClickFunc` presses a vanilla map button with `genericPressButton(element, "<art>_check", 0, 0)`,
//! which is `Gui_SetSpriteAnimation` (`0x140052a10`) on the element's sprite 0, and in every vanilla
//! family the three arts share rect and hotspot and only the inner panel changes: `button_red` /
//! `button_red_on` / `button_red_check`, `button_std` / `button_std_on` / `button_std_check`,
//! `button_03_on` / `button_03_check`.
//!
//! The overlay's button is a sprite of its own again, so it does the same thing with the same
//! resources: `button_artillery` at rest, `button_artillery_on` while the pointer is over it and
//! `button_artillery_check` while the press is held and for six frames after a click. All three are
//! `Animation`s of one sheet in `Media/Tex_Extra` (`button_artillery.png`, 258x41, hotspot 43,20), so
//! no pixel of the button can move between states.
//!
//! The two states are generated from the base art by `hf_dev_tools/ccu_button_artillery_states.py`,
//! which measures the inner shadow of the vanilla `button_std` trio and applies it to the button's
//! inner panel; re-run it whenever the base art is re-exported.

use std::{
    ffi::{c_char, CStr},
    sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering::Relaxed},
};

use hf_mod_support::gui;

use crate::{
    memory::{rd, readable_span},
    native::{plausible, read},
    patchy::{PatchSession, ReturnType, Trampoline},
};

/// Media resource manager (`Media.res`).
const MEDIA_RES: usize = 0x1_43a1_19e8;
/// `GetAnimation(manager, name)`: resolves an `Animation` resource to its shared quad.
const GET_ANIMATION: usize = 0x1_4017_0230;
/// `hgeSprite::RenderEx(quad, x, y, rotation, hscale, vscale)`; the quad is placed by its
/// cached hotspot and scaled by `hscale`/`vscale`, with a zero `vscale` matching `hscale`.
const RENDER_EX: usize = 0x1_4017_2aa0;
/// `hgeSprite::SetColor(quad, ARGB, corner)`; `corner = -1` writes all four corners.
const SET_COLOR: usize = 0x1_4017_2ae0;
/// Vertex colour of each of the quad's four 0x58-byte corner records.
const CORNER_COLORS: [usize; 4] = [0x18, 0x70, 0xc8, 0x120];

/// `Animation radio_switch_01` of `Media/Tex/Mapmode3.res`.
const KNOB: &CStr = c"radio_switch_01";
/// `Animation radio_switch_01_sh`: the black silhouette of the same rect, which the game draws
/// underneath the knob as its drop shadow.
const KNOB_SHADOW: &CStr = c"radio_switch_01_sh";
/// Half of the 80x82 resource rect.
const KNOB_SCALE: f32 = 0.5;
/// The shadow offset the game applies to the `radio_switch_01_sh` sprite before adding the knob
/// on top: +5 right and +10 down, in the knob's own unscaled pixels. Scaled with the knob here so
/// the shadow keeps the same proportion at any `KNOB_SCALE`.
const SHADOW_OFFSET: [f32; 2] = [5.0, 10.0];
/// Knob centres in the top-left-origin virtual 1920x1080 frame.
///
/// The left knob was moved 22 px left of where it sat beside the right one, so the two are 62 px
/// apart rather than 40. The counter below stays where it was; it is centred on the old midpoint.
const KNOB_CENTERS: [[f32; 2]; 2] = [[1355.0, 253.0], [1417.0, 253.0]];

/// The three `Animation`s of `Media/Tex_Extra/button_artillery.png`, one sheet with the states side
/// by side: the base art at `0,0,86,41`, `_check` at `86,0,86,41` and `_on` at `172,0,86,41`, all
/// with hotspot `43,20`. The states are generated from the base art by
/// `hf_dev_tools/ccu_button_artillery_states.py`, which applies the inner shadow measured from the
/// vanilla `button_std` / `button_std_on` / `button_std_check` trio to the button's inner panel.
const BUTTON: &CStr = c"button_artillery";
const BUTTON_CHECK: &CStr = c"button_artillery_check";
const BUTTON_ON: &CStr = c"button_artillery_on";
/// The art's size, and half of it for the hit test.
const BUTTON_SIZE: [f32; 2] = [86.0, 41.0];
/// Centre of the button in the top-left-origin virtual 1920x1080 frame.
///
/// The button sits where it used to be painted into the `fleet_panel_04` art of
/// `Media/Tex/Mapmode2.png` (rect 3445,3411,461x660, hotspot 230,330): its inner panel was sheet
/// x 3615..3681, y 3881..3905, and the standalone art's inner panel starts at (9, 10), so the art's
/// top-left corner is sheet (3606, 3871) — panel-rect offsets (161, 460).
///
/// Screen position, from `initializeFleetMapGui?` (`0x1401e2300`): `MAPMODE_FLEET` is created at
/// `(graphicsFrameWidth * 0.5 - 414.5, 540 - graphicsFrameHeight * 0.5)` and
/// `Body_ProjectPointToScreen` (`0x14004ec80`) adds the screen centre, so the element sits at
/// (1505.5, 540) at 1920x1080. `SetBackground_` puts the `fleet_panel_04` sprite at (-187, -410)
/// relative to it, and `Sprite_PrepareRenderQuad` (`0x1402e02c0`) adds that offset to the base
/// position, so the panel art's top-left corner is at (1088.5, -200) and the button's is at
/// (1249.5, 260).
const BUTTON_CENTER: [f32; 2] = [1292.5, 280.5];
/// How many frames the button stays visibly pressed after a click, so that a quick click still
/// reads as one.
const BUTTON_FLASH_FRAMES: i32 = 6;

/// Vertex colour applied to the knob so it sits at the brightness the game gives its own knobs.
///
/// A sprite drawn from a render seam lands after every stage 60..70 layer, so it escapes
/// `MAPMODE_SHADOW` (`pnl_shadows`, `Mapmode5` rect 3,2007,1920x1080, stage 0x3f, `opacity = 0.75`).
/// That overlay is pure black, and its alpha is 1.0 over the whole box of the vanilla
/// `MAPMODE_MISSILE_TYPE_SELECT` knob, so the game draws that knob at `1 - 0.75 * 1.0 = 0.25` of
/// the atlas art. Our knobs sit in the same region, so they take the same factor.
///
/// These two centres straddle the overlay's lower edge, which runs at y 250..268: the top of each
/// knob is fully shadowed and the bottom is not. One tint cannot be exact across that edge, so the
/// factor is a good deal above the shadowed one, which keeps the knob readable next to the vanilla
/// knobs it sits beside. Moving `KNOB_CENTERS` up by about 20 px puts both knobs entirely inside
/// the shadow and makes an exact constant possible.
const KNOB_TINT: u32 = 0xff99_9999;

// --- the shell counter under the knobs --------------------------------------------------------

/// `LoadNameIntoMedia(manager, name)` (`0x1401703e0`): resolves a media object by name, here a
/// font. It returns the object, although Ghidra types the function `void`.
const LOAD_NAME_INTO_MEDIA: usize = 0x1_4017_03e0;
/// `Font_SetGlyphParam(font, blend)` (`0x14016f0c0`): stores the blend at `+0x1028` **and** on all
/// 256 glyph sprites, so the field must never be written on its own.
const FONT_SET_GLYPH_PARAM: usize = 0x1_4016_f0c0;
/// `Font_SetColor(font, ARGB)` (`0x14016f120`): stores the colour at `+0x1020` **and** re-colours
/// all 256 glyph sprites.
const FONT_SET_COLOR: usize = 0x1_4016_f120;
/// `Text_DrawRotatedLabel(font, x, y, alignment, text, outWidth, outHeight, shadow, angle)`
/// (`0x14016eb40`): draws a string glyph by glyph and returns its width. `alignment` is 0 left,
/// 1 right, 2 centre; `x` and `y` are in the 1920x1080 frame and `y` is the top of the line.
const FONT_RENDER: usize = 0x1_4016_eb40;
/// The font the game gives `MAPMODE_CARGO_GOLD` and `MAPMODE_RP`, the strategic map's gold and
/// spare-parts counters (`changeMapStateOnClick?` at `0x140270857` and `0x1402709a1`): 19x21 glyph
/// cells with the counter background baked into the art, digits and space only.
const COUNTER_FONT: &CStr = c"radio_20";
/// Where the counter line is drawn in the top-left-origin virtual 1920x1080 frame: `x` is the centre
/// of the line, because it is drawn with alignment 2, and `y` is the top of it, because
/// `Text_DrawRotatedLabel` takes the top of the line.
///
/// The line belongs in the readout box painted into the lower part of the `fleet_panel_04` art. That
/// box's dark interior measures x 255..415 and y 477..519 inside the panel's own 461x660 rect (sheet
/// 3445,3411), so its centre is (335, 498). A line of six 19x21 `radio_20` cells — 114x21 — is drawn
/// with its left end 14 px inside the box's left border, which puts its centre at panel x 326. The
/// panel sprite's top-left corner is at (1088.5, -200) on screen, as `BUTTON_CENTER` derives, so the
/// line's centre is at x 1414.5 and the top of a 21 px line, centred on the box's y 498, at 287.5.
const COUNTER_CENTER: [f32; 2] = [1414.5, 287.5];
/// `Animation sign_shell_hi` of `Media/Tex/Midground2.res` (rect 4056,2512,13x29, hotspot 6,14): the
/// white shell that labels the counter.
const COUNTER_ICON: &CStr = c"sign_shell_hi";
/// Centre of that icon in the top-left-origin virtual 1920x1080 frame, and the scale it is drawn at:
/// half size, so 6.5x14.5, at panel (393.25, 496).
const COUNTER_ICON_CENTER: [f32; 2] = [1481.75, 296.0];
const COUNTER_ICON_SCALE: f32 = 0.5;
/// The tint the shell icon is drawn with, so the white art takes the panel's beige: `C2B7A5` at full
/// alpha.
const COUNTER_ICON_TINT: u32 = 0xffc2_b7a5;
/// `hgeFont` fields the overlay styles and puts back: scale, colour, blend.
const FONT_SCALE: usize = 0x100c;
const FONT_COLOR: usize = 0x1020;
const FONT_BLEND: usize = 0x1028;
/// The scale and blend the notes' proven recipe uses; the colour is white because the glyphs carry
/// their own beige-on-dark art and any tint would only darken it.
const COUNTER_SCALE: f32 = 1.0;
const COUNTER_BLEND: i32 = 2;
const COUNTER_COLOR: u32 = WHITE;
/// Characters in the counter, the same six `MAPMODE_CARGO_GOLD` starts with (`"     0"`).
const COUNTER_DIGITS: usize = 6;

/// GUI identifiers that `initializeFleetMapGui_` (`0x1401e2300`) builds together with the rest of
/// the strategic-map GUI. Their presence in the element list is the gate: the overlay belongs to
/// that cockpit, and it does not exist during the intro logos or the title, even though the map
/// renderer and its M11 seam are already running behind them.
const COCKPIT_PANELS: [&[u8]; 2] = [b"MAPMODE_INSTRUMENTS", b"MAPMODE_FLEET"];
/// The prefix every element of the ESC / quit menu carries (`Gui_BuildQuitMenu` `0x1401ecb10`
/// builds `QUIT_BLACK` and the `QUIT_*` buttons).
/// The shade element's own identifier, checked before its opacity is trusted.
const QUIT_SHADE_NAME: &[u8] = b"QUIT_BLACK";
/// The `Link` `Gui_BuildQuitMenu` points at the `QUIT_BLACK` shade
/// (`SetLink(0x143a159a8, node)` at `0x1401ece76`). `VideoTask_RenderMapScene` tests the same node
/// at `0x14030d2af`.
const QUIT_SHADE_LINK: usize = 0x1_43a1_59a8;
/// The animated shade strength `VideoTask_RenderMapScene` tests first, at `0x14030d299`. It ramps
/// by 0.04 per frame in `UpdateZoom` (`0x14026b52c`), so it is still 0.0 on the frame ESC is pressed.
const SHADE_AMOUNT: usize = 0x1_43a1_1968;
/// The body fields the abort test reads: `code` and the active flag.
const ELEMENT_CODE: usize = 0x28;
const ELEMENT_ACTIVE: usize = 0x48;
/// `CODE_GUI`, as the abort test masks it.
const CODE_GUI: u32 = 0x4_000f;
const WHITE: u32 = 0xffff_ffff;
/// `Gui::identifier` layout: length at `+0x10`, capacity at `+0x18`, inline text below 16 bytes.
const IDENTIFIER_LENGTH: usize = 0x10;
const IDENTIFIER_READ_LIMIT: usize = 48;

// --- cursor ordering ------------------------------------------------------------------------

/// `Body_UpdateRenderTransform(body, frame_stamp)`: refreshes a body's cached render transform.
/// The map scene calls it for every body it is about to draw, from several passes.
const BODY_TRANSFORM: usize = 0x1_4004_dd50;
/// Its first instruction, `mov [rsp+0x18], rbx`, which the detour replays after the callback.
const BODY_TRANSFORM_PROLOGUE: [u8; 5] = [0x48, 0x89, 0x5c, 0x24, 0x18];
/// `ArrayLoadedByMedia_res`: the active D3D/HGE renderer singleton flushed by `checkD3DEngineStatus_`.
const D3D_ENGINE: usize = 0x1_43a1_3950;
/// `checkD3DEngineStatus_(engine, flush)`: flushes queued HGE/D3D quads before a shader or state change.
const D3D_FLUSH: usize = 0x1_4008_3b50;
/// `Property_SetFloat(param, &value)`: writes a scalar shader parameter.
const PROPERTY_SET_FLOAT: usize = 0x1_400a_0010;
/// The two shaders `VideoTask_RenderMapScene` updates right after `Body_UpdateRenderTransform` at
/// `0x14030d31d` and `0x14030d33a`, both with their `floatParam1` pointer at `+0x1c0`.
const MAP_SHADERS: [usize; 2] = [0x1_43a1_3a20, 0x1_43a1_3a30];
const SHADER_FLOAT_PARAM_1: usize = 0x1c0;
/// The return address of the call to it at `0x14030d2e2`, in `VideoTask_RenderMapScene`'s first
/// stage loop: the pass that draws the screen-space GUI, and the cursor right after it.
///
/// It is the only place the overlay may be submitted from, and the log of v0.3.36 is what says so.
/// The cursor body is also transformed from `0x140313101` in `VideoTask_RenderMenuScene` — the
/// title/menu renderer, which has none of the map's render state — and from `0x14030df33`, the map
/// scene's second loop, which only runs behind the ESC shade. Whichever of them touches the cursor
/// first in a frame used to take the draw, and the game's own `MAPMODE_SHADOW` overlay then
/// darkened the knobs on top of the overlay's tint, or the sprites landed in the wrong scene
/// altogether.
const STAGE_LOOP_1_RETURN: usize = 0x1_4030_d2e7;
/// The global `Link` `Gui_ShowCursorTooltip` (`0x1401c5b40`) points at the cursor body. `SetLink`
/// (`0x140194de0`) keeps the node at `+0x8` and the cached id at `+0x10`.
const CURSOR_LINK: usize = 0x1_403c_0d38;
const LINK_NODE: usize = 0x8;

/// Set by the stage-loop callback when it submits the overlay, and consumed by M11: while it is
/// set, M11 leaves the overlay alone because the stage loop already drew it in this render.
///
/// A flag rather than a frame stamp, and it is the only thing the fallback looks at. The stamp the
/// game passes is a value the scene takes once per render and reuses for every pass, so a render
/// that reuses the previous one used to switch both draw sites off at once.
static DRAWN_SINCE_M11: AtomicBool = AtomicBool::new(false);
/// The frame stamp of the previous stage-loop call, and whether a repeat has been reported. The
/// overlay no longer schedules on it; the log line is how a repeat can be confirmed from a run.
static LAST_STAGE_STAMP: AtomicI32 = AtomicI32::new(i32::MIN);
static STAMP_REUSED_LOGGED: AtomicBool = AtomicBool::new(false);
/// How often M11 has had to draw the overlay itself, reported for the first few renders.
static M11_FALLBACK_LOGS: AtomicU32 = AtomicU32::new(0);
/// The call site the cursor body's transform was last seen from, and how many changes have been
/// reported. This is what says which pass of `VideoTask_RenderMapScene` draws the cursor, and
/// whether more than one pass touches it.
static LAST_CALLER: AtomicUsize = AtomicUsize::new(0);
static CALLER_LOGS: AtomicU32 = AtomicU32::new(0);
/// Whether the strategic-map cockpit GUI exists, from the scan every draw starts with.
static COCKPIT_BUILT: AtomicBool = AtomicBool::new(false);

/// The mouse-cursor body, or zero while no cursor exists.
///
/// # Safety
/// Call on the game thread; the global link is a fixed Steam 1.163 address.
unsafe fn cursor_body() -> usize {
    read::<usize>(CURSOR_LINK + LINK_NODE)
}

/// Detours `Body_UpdateRenderTransform` so the overlay can be submitted immediately before the
/// game's own cursor draw, and `Input_PushEvent` so the clicks the overlay consumes never reach the
/// game.
///
/// The hook is on the function's entry on purpose. `VideoTask_RenderMapScene` calls it from five
/// places, and the two that look like the screen-space stage loops (`0x14030d2e2`, `0x14030df2e`)
/// iterate the HUD marker layer tables — `g_pHudMarkerTable`, `0xea600` bytes per layer, counts at
/// `g_nHudMarkerCounts` (`0x143a51160 + layer * 4`) — which never contain the cursor body. The
/// cursor is transformed in one of the earlier passes, and only a detour on the entry is guaranteed
/// to run there.
///
/// # Safety
/// Call during serialized initialization after verifying the Steam 1.163 image base. Patchy
/// rejects a conflicting patch.
pub(crate) unsafe fn install(session: &mut PatchSession) -> Result<(), String> {
    let mut transform = Trampoline::new();
    // R8 is volatile, so the call site cannot be relying on it across this call; it carries the
    // game's return address into the callback and is restored by the bridge afterwards.
    transform.bytes(&[0x4c, 0x8b, 0x04, 0x24]); // mov r8, [rsp]: the call site
                                                // At a function entry RSP is 8 mod 16 and [RSP] is the return address.
    transform.bytes(&[0x48, 0x83, 0xec, 0x08]); // sub rsp, 8
    transform.preserved_call(on_body_transform as *const (), &[], &[], ReturnType::None);
    transform.bytes(&[0x48, 0x83, 0xc4, 0x08]); // add rsp, 8
    transform.bytes(&BODY_TRANSFORM_PROLOGUE);
    transform.relative_jump(BODY_TRANSFORM + BODY_TRANSFORM_PROLOGUE.len());
    session
        .detour_trampoline(BODY_TRANSFORM, BODY_TRANSFORM_PROLOGUE.len(), transform)
        .map(|_| ())
        .map_err(|error| error.to_string())?;

    let mut push = Trampoline::new();
    push.bytes(&[0x48, 0x83, 0xec, 0x08]); // sub rsp, 8
    push.preserved_call(on_push_event as *const (), &[], &[], ReturnType::Rax);
    push.bytes(&[0x48, 0x83, 0xc4, 0x08]); // add rsp, 8
    push.bytes(&[0x48, 0x85, 0xc0]); // test rax, rax
    push.bytes(&[0x74, 0x02]); // jz +2: nothing to swallow, keep the event
    push.bytes(&[0x31, 0xd2]); // xor edx, edx: event type 0, which no task handles
    push.bytes(&PUSH_EVENT_PROLOGUE);
    push.relative_jump(PUSH_EVENT + PUSH_EVENT_PROLOGUE.len());
    session
        .detour_trampoline(PUSH_EVENT, PUSH_EVENT_PROLOGUE.len(), push)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// `Body_UpdateRenderTransform` detour: draws the overlay just before the game's own cursor draw.
///
/// Only the call from `VideoTask_RenderMapScene`'s first stage loop counts — see
/// [`STAGE_LOOP_1_RETURN`]. Every other pass that touches the cursor body is reported and then
/// left alone. With the ESC shade up the callback stays out of the way and M11 draws the overlay
/// inside the shaded frame instead.
///
/// # Safety
/// Called by the trampoline with the game's own `body` and `frame_stamp` in RCX and EDX, and the
/// return address of the game's call in R8.
unsafe extern "C" fn on_body_transform(body: usize, frame: i32, caller: usize) {
    if body == 0 || body != cursor_body() {
        return;
    }
    let previous_caller = LAST_CALLER.swap(caller, Relaxed);
    if previous_caller != caller && CALLER_LOGS.load(Relaxed) < 24 {
        CALLER_LOGS.store(CALLER_LOGS.load(Relaxed) + 1, Relaxed);
        log::info!("CCU: cursor transform call site {caller:#x} (was {previous_caller:#x})");
    }
    let previous = LAST_STAGE_STAMP.swap(frame, Relaxed);
    if previous == frame && !STAMP_REUSED_LOGGED.swap(true, Relaxed) {
        log::info!("CCU: map render reused frame stamp {frame}");
    }
    if caller != STAGE_LOOP_1_RETURN {
        return;
    }
    if shade_pass_active() {
        return;
    }
    if !crate::shelling::map_ready() {
        OVERLAY_LIVE.store(false, Relaxed);
        return;
    }
    if DRAWN_SINCE_M11.swap(true, Relaxed) {
        return;
    }
    // `VideoTask_RenderMapScene` calls `Body_UpdateRenderTransform` BEFORE setting `floatParam1`
    // (`0x14030d31d` / `0x14030d33a`) for the cursor, so the previous HUD element's queued quads
    // and its `+0x954` shader lightness are still live here. Flush the prior batch, reset
    // `floatParam1` to 0.0 (normal unhighlighted shading) for our sprites, draw, and flush again
    // before the game sets the cursor's own float.
    flush_d3d();
    set_map_shader_float(0.0);
    draw_sprites();
    flush_d3d();
}

/// Flushes queued D3D/HGE quads on the active renderer singleton.
///
/// # Safety
/// Call only on the game thread during an active map render pass.
unsafe fn flush_d3d() {
    let Some(engine) = rd::<usize>(D3D_ENGINE).filter(|&ptr| plausible(ptr)) else {
        return;
    };
    let flush: unsafe extern "win64" fn(usize, u8) = std::mem::transmute(D3D_FLUSH);
    flush(engine, 1);
}

/// Sets `floatParam1` on the two map-scene HUD shaders so our overlay never inherits the previous
/// HUD element's `+0x954` fade/lightness value.
///
/// # Safety
/// Call only on the game thread during an active map render pass.
unsafe fn set_map_shader_float(value: f32) {
    let set_float: unsafe extern "win64" fn(usize, *const f32) =
        std::mem::transmute(PROPERTY_SET_FLOAT);
    for shader_slot in MAP_SHADERS {
        let Some(shader) = rd::<usize>(shader_slot).filter(|&ptr| plausible(ptr)) else {
            continue;
        };
        let Some(param) = rd::<usize>(shader + SHADER_FLOAT_PARAM_1).filter(|&ptr| plausible(ptr))
        else {
            continue;
        };
        set_float(param, &value);
    }
}

// --- pointer and interaction -----------------------------------------------------------------

/// The cursor body's own position. `Input_HandleMouseMove` (`0x140187260`) moves it with
/// `setXposYpos` and clamps it to the screen half extents, so it is **centre-origin**: adding the
/// half extents below gives the top-left-origin virtual 1920x1080 frame the overlay is drawn in.
const POSITION_X: usize = 0x128;
const POSITION_Y: usize = 0x12c;
/// `graphicsFrameWidth * 0.5` and `graphicsFrameHeight * 0.5`, written by `CInit_DAT_14801fd10`
/// (`0x1400049e0`) and `setupVideoTask?` (`0x1402e7abc`). `Sprite_PrepareRenderQuad` adds them to
/// convert to a top-left origin.
const SCREEN_HALF_X: usize = 0x1_4801_fd10;
const SCREEN_HALF_Y: usize = 0x1_4801_fd14;

/// `mouseWheel`: the sensitivity the native panels multiply their delta by.
const MOUSE_WHEEL: usize = 0x1_403c_0e0c;
/// The divisor `variousRadioIRSTPanels_` (`0x140159440`) applies to `MAPMODE_FUEL_HANDLE` before it
/// adds the result to the knob sprite's rotation: `delta * mouseWheel / 10.0`.
const KNOB_WHEEL_DIVISOR: f32 = 10.0;
/// Radians of knob rotation per pixel of drag.
const KNOB_DRAG_GAIN: f32 = 0.02;
/// A tick sound every this many radians of rotation.
const KNOB_DETENT: f32 = 0.261_799_4;
/// Shells one adjustment of each knob is worth, indexed like `KNOB_CENTERS`: the left knob moves the
/// amount by hundreds, the right one by tens. One adjustment is one wheel notch, or one detent of
/// drag.
const KNOB_STEP_SHELLS: [u32; 2] = [100, 10];

/// `SX::play`: `playSFXSound_(channel, name, owner, volume, pitch, fade, pitchScale, flag,
/// falloff, flag, persistent, pan, flag)`. The game's own GUI button press is
/// `playSFXSound_(0xb, "switch_press", Level_m_world, 80.0, 1.0, 0, 0, 0, 0, 0, 0, 0.0, 0)`.
const PLAY_SFX: usize = 0x1_402e_30e0;
const LEVEL_M_WORLD: usize = 0x1_47fc_6f88;
const SFX_CHANNEL: i32 = 0xb;
const BUTTON_SFX: &CStr = c"switch_press";
const BUTTON_SFX_VOLUME: f32 = 80.0;
/// The map instruments' metal tick, played by `Sound_UpdateMapInstruments` at `0x14013f64b`.
const KNOB_SFX: &CStr = c"switch_on";
const KNOB_SFX_VOLUME: f32 = 15.0;
/// `variousRadioIRSTPanels?` (`0x140159440`) plays `switch_on` at volume 15.0 for every knob turn;
/// the map-mode knobs take the tail call at `0x14015a5b5`, which passes pitch 0.7.
const KNOB_SFX_PITCH: f32 = 0.7;

type PlaySfxFn = unsafe extern "win64" fn(
    i32,
    *const c_char,
    usize,
    f32,
    f32,
    *const f32,
    *const f32,
    u8,
    i32,
    u8,
    u8,
    f32,
    u8,
) -> f32;

/// Half of the drawn knob (80x82 at `KNOB_SCALE`) and of the button art (86x41), used for the hit
/// test.
const KNOB_HALF: [f32; 2] = [20.0, 20.5];
const BUTTON_HALF: [f32; 2] = [BUTTON_SIZE[0] * 0.5, BUTTON_SIZE[1] * 0.5];

// --- the event source: what the overlay consumes never reaches the game ------------------------

/// `HGE_Impl::Input_PushEvent(hge, eventType, key, flags, modifiers, x, y)` (`0x140173910`): turns
/// one Win32 input message into a queued 0x28-byte event and updates the engine's key state. The
/// window procedure pushes key and mouse-move events through it and the raw-input handler
/// (`0x14017e6b0` onwards) pushes the mouse buttons and the wheel, so this is the one place every
/// mouse event passes before `SomethingInputTask` (`0x14018dbf0`) can drain it.
const PUSH_EVENT: usize = 0x1_4017_3910;
/// Its first six bytes, `mov r11, rsp` / `push rbx` / `push rsi` / `push rdi`, which the detour
/// replays after the callback.
const PUSH_EVENT_PROLOGUE: [u8; 6] = [0x4c, 0x8b, 0xdc, 0x53, 0x56, 0x57];
/// `Input_PushEvent` event types. Types 1, 2 and 5 are key down, key up and mouse move;
/// `SomethingInputTask` switches on 1 to 6 only, so an event rewritten to type 0 is queued and then
/// dropped by every task that drains the queue.
const EVENT_BUTTON_DOWN: u32 = 3;
const EVENT_BUTTON_UP: u32 = 4;
const EVENT_WHEEL: u32 = 6;
/// The `key` argument of a button event. The raw-input handler passes 1 for the left button, 2 for
/// the right, 4 for the middle and 5 / 6 for the extra buttons; 0 is accepted as well so that a
/// non-raw-input path cannot slip a left click past.
const LEFT_BUTTON_KEYS: [u32; 2] = [1, 0];
/// `PRESS_TARGET` / `RELEASE_PENDING` values: no control, and the button rather than a knob.
const NO_TARGET: i32 = -1;
const BUTTON_TARGET: i32 = 2;

/// Rotation of each knob in radians, indexed like `KNOB_CENTERS`.
static KNOB_ANGLE: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
/// The control that owns the press the game is not allowed to see: `NO_TARGET`, a knob index, or
/// `BUTTON_TARGET`. Written by the event callback, read by the draw path.
static PRESS_TARGET: AtomicI32 = AtomicI32::new(NO_TARGET);
/// The control whose press ended since the draw path last looked, for the click itself.
static RELEASE_PENDING: AtomicI32 = AtomicI32::new(NO_TARGET);
/// Wheel notches swallowed since the draw path last consumed them, as signed steps: +1 for a notch
/// up, -1 for a notch down.
static WHEEL_STEPS: AtomicI32 = AtomicI32::new(0);
/// Rotation each knob has accumulated while dragged, unwrapped, so the detents crossed are a
/// difference of two floors rather than a comparison of wrapped angles.
static DRAG_TOTAL: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
/// True while the overlay is on screen. The event callback only swallows while it is.
static OVERLAY_LIVE: AtomicBool = AtomicBool::new(false);
/// The shake of the last drawn frame, so the event callback hit-tests where the sprites are.
static LAST_SHAKE: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
/// True while the press that started on the button is still held.
static BUTTON_HELD: AtomicBool = AtomicBool::new(false);
/// Whether the button art resolved on the last drawn frame. While it does not, there is no button on
/// screen, so the overlay must not swallow clicks over its rectangle.
static BUTTON_AVAILABLE: AtomicBool = AtomicBool::new(false);
/// Frames of pressed look left after a click.
static BUTTON_FLASH: AtomicI32 = AtomicI32::new(0);
/// The pointer on the previous frame, for the drag delta.
static LAST_POINTER: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];

/// The pointer in the top-left-origin virtual 1920x1080 frame, or `None` while no cursor exists.
///
/// # Safety
/// Call on the game thread; the cursor link and the screen globals are fixed 1.163 addresses.
unsafe fn pointer() -> Option<[f32; 2]> {
    let body = cursor_body();
    if body == 0 {
        return None;
    }
    let x: f32 = read(body + POSITION_X);
    let y: f32 = read(body + POSITION_Y);
    let half_x: f32 = read(SCREEN_HALF_X);
    let half_y: f32 = read(SCREEN_HALF_Y);
    if !(x.is_finite() && y.is_finite() && half_x.is_finite() && half_y.is_finite()) {
        return None;
    }
    Some([x + half_x, y + half_y])
}

/// The same pointer, page-checked, for the window-procedure thread the event callback runs on.
///
/// # Safety
/// Call with the cursor link and the screen globals at their fixed 1.163 addresses.
unsafe fn pointer_checked() -> Option<[f32; 2]> {
    let body = rd::<usize>(CURSOR_LINK + LINK_NODE)?;
    if body == 0 {
        return None;
    }
    let x = rd::<f32>(body + POSITION_X)?;
    let y = rd::<f32>(body + POSITION_Y)?;
    let half_x = rd::<f32>(SCREEN_HALF_X)?;
    let half_y = rd::<f32>(SCREEN_HALF_Y)?;
    if !(x.is_finite() && y.is_finite() && half_x.is_finite() && half_y.is_finite()) {
        return None;
    }
    Some([x + half_x, y + half_y])
}

/// The shake of the last drawn frame.
fn last_shake() -> [f32; 2] {
    [
        f32::from_bits(LAST_SHAKE[0].load(Relaxed)),
        f32::from_bits(LAST_SHAKE[1].load(Relaxed)),
    ]
}

/// `Input_PushEvent` detour: swallows the left-button press that starts on a knob or the button,
/// the release that ends it, and the wheel while it is over a knob.
///
/// Returning non-zero makes the trampoline rewrite the event type to 0, which no input task
/// handles, so the game sees neither the press nor the release and never starts a map drag or a
/// zoom. Nothing else changes: the engine's own key state and capture are untouched, because
/// `Input_PushEvent` still runs.
///
/// The callback only records what it swallowed. The turning, the click sound and the pressed look
/// all happen on the render thread, where the game's own functions may be called.
///
/// # Safety
/// Called by the trampoline with the game's own `hge`, `eventType`, `key` and `flags` in RCX, EDX,
/// R8D and R9D. It runs on the window-procedure thread and must not unwind into the game.
unsafe extern "C" fn on_push_event(_hge: usize, event_type: u32, key: u32, _flags: u32) -> u64 {
    if !OVERLAY_LIVE.load(Relaxed) || !crate::shelling::map_ready() {
        return 0;
    }
    match event_type {
        EVENT_BUTTON_DOWN if LEFT_BUTTON_KEYS.contains(&key) => {
            let Some(point) = pointer_checked() else {
                return 0;
            };
            let shake = last_shake();
            let target = match knob_at(point, shake) {
                Some(index) => index as i32,
                None if BUTTON_AVAILABLE.load(Relaxed)
                    && inside(
                        point,
                        [BUTTON_CENTER[0] + shake[0], BUTTON_CENTER[1] + shake[1]],
                        BUTTON_HALF,
                    ) =>
                {
                    BUTTON_TARGET
                }
                None => return 0,
            };
            // A press while one is already owned means the previous release never arrived; the new
            // target simply replaces it.
            PRESS_TARGET.store(target, Relaxed);
            1
        }
        EVENT_BUTTON_UP if LEFT_BUTTON_KEYS.contains(&key) => {
            let previous = PRESS_TARGET.swap(NO_TARGET, Relaxed);
            if previous == NO_TARGET {
                return 0;
            }
            RELEASE_PENDING.store(previous, Relaxed);
            1
        }
        EVENT_WHEEL => {
            let Some(point) = pointer_checked() else {
                return 0;
            };
            if knob_at(point, last_shake()).is_none() {
                return 0;
            }
            // One event is one notch, so only its direction matters: one notch is one adjustment.
            let direction = (key as i32).signum();
            if direction != 0 {
                WHEEL_STEPS.fetch_add(direction, Relaxed);
            }
            1
        }
        _ => 0,
    }
}

/// Plays one of the game's own sound effects through `SX::play`.
///
/// # Safety
/// Call on the game thread with the native sound system live.
unsafe fn play_sfx(name: &CStr, volume: f32, pitch: f32) {
    let play: PlaySfxFn = std::mem::transmute(PLAY_SFX);
    play(
        SFX_CHANNEL,
        name.as_ptr(),
        read(LEVEL_M_WORLD),
        volume,
        pitch,
        std::ptr::null(),
        std::ptr::null(),
        0,
        0,
        0,
        0,
        0.0,
        0,
    );
}

fn inside(point: [f32; 2], centre: [f32; 2], half: [f32; 2]) -> bool {
    (point[0] - centre[0]).abs() <= half[0] && (point[1] - centre[1]).abs() <= half[1]
}

fn wrap_angle(angle: f32) -> f32 {
    angle - (angle / std::f32::consts::TAU).round() * std::f32::consts::TAU
}

/// Turns one knob by `delta` radians, wrapping the way the native panels do, and ticks once per
/// detent crossed.
///
/// # Safety
/// Call on the game thread with the native sound system live.
unsafe fn turn(index: usize, delta: f32, tick: bool) {
    if !delta.is_finite() || delta == 0.0 {
        return;
    }
    let current = f32::from_bits(KNOB_ANGLE[index].load(Relaxed));
    let next = wrap_angle(current + delta);
    KNOB_ANGLE[index].store(next.to_bits(), Relaxed);
    if !tick {
        return;
    }
    let before = (current / KNOB_DETENT).floor() as i32;
    let after = (next / KNOB_DETENT).floor() as i32;
    if before != after {
        play_sfx(KNOB_SFX, KNOB_SFX_VOLUME, KNOB_SFX_PITCH);
    }
}

/// Turns a knob while it is dragged or while the wheel turns over it, and reports a button click
/// when the press that started on it ends over it. Everything here is driven by what the event
/// callback swallowed; the game never saw any of it.
///
/// # Safety
/// Call on the game thread, once per frame, with the shake of the current frame.
unsafe fn update_input(shake: [f32; 2]) {
    let Some(point) = pointer() else {
        return;
    };
    let last = [
        f32::from_bits(LAST_POINTER[0].load(Relaxed)),
        f32::from_bits(LAST_POINTER[1].load(Relaxed)),
    ];
    LAST_POINTER[0].store(point[0].to_bits(), Relaxed);
    LAST_POINTER[1].store(point[1].to_bits(), Relaxed);

    let target = PRESS_TARGET.load(Relaxed);
    BUTTON_HELD.store(target == BUTTON_TARGET, Relaxed);
    if (0..KNOB_CENTERS.len() as i32).contains(&target) {
        let index = target as usize;
        let dx = point[0] - last[0];
        let dy = point[1] - last[1];
        let delta = (dx - dy) * KNOB_DRAG_GAIN;
        turn(index, delta, true);
        // Every detent of drag is one adjustment, the same as one wheel notch, in the direction the
        // knob turned. Detents crossed while the selection is closed are spent, not banked: the
        // shelling side ignores an adjustment it must not apply.
        if delta.is_finite() {
            let before = f32::from_bits(DRAG_TOTAL[index].load(Relaxed));
            let after = before + delta;
            DRAG_TOTAL[index].store(after.to_bits(), Relaxed);
            let crossed =
                (after / KNOB_DETENT).floor() as i32 - (before / KNOB_DETENT).floor() as i32;
            if crossed != 0 {
                adjust(index, crossed);
            }
        }
    }

    if RELEASE_PENDING.swap(NO_TARGET, Relaxed) == BUTTON_TARGET {
        let centre = [BUTTON_CENTER[0] + shake[0], BUTTON_CENTER[1] + shake[1]];
        if BUTTON_AVAILABLE.load(Relaxed) && inside(point, centre, BUTTON_HALF) {
            play_sfx(BUTTON_SFX, BUTTON_SFX_VOLUME, 1.0);
            BUTTON_FLASH.store(BUTTON_FLASH_FRAMES, Relaxed);
            log::info!("CCU: map overlay button clicked");
            // The panel button does what the shelling button does: it opens the shelling menu, and a
            // second press cancels the selection again.
            crate::shelling::open_menu();
        }
    }

    // One sound per wheel event, the way `variousRadioIRSTPanels?` plays once per turn; the drag
    // above ticks per detent instead, because it has no native counterpart.
    let steps = WHEEL_STEPS.swap(0, Relaxed);
    if steps != 0 && target == NO_TARGET {
        if let Some(index) = knob_at(point, shake) {
            let sensitivity: f32 = read(MOUSE_WHEEL);
            if sensitivity.is_finite() {
                turn(
                    index,
                    steps as f32 * sensitivity / KNOB_WHEEL_DIVISOR,
                    false,
                );
                play_sfx(KNOB_SFX, KNOB_SFX_VOLUME, KNOB_SFX_PITCH);
            }
            adjust(index, steps);
        }
    }
}

/// One adjustment of a knob: `steps` steps of that knob's own shell count. The shelling side decides
/// whether the amount is being dialled in at all, so a knob outside an open selection only turns.
///
/// # Safety
/// Call on the game thread with the campaign map live.
unsafe fn adjust(index: usize, steps: i32) {
    crate::shelling::adjust_rounds(steps, KNOB_STEP_SHELLS[index]);
}

/// The knob under `point` this frame, if any.
fn knob_at(point: [f32; 2], shake: [f32; 2]) -> Option<usize> {
    KNOB_CENTERS.iter().position(|centre| {
        inside(
            point,
            [centre[0] + shake[0], centre[1] + shake[1]],
            KNOB_HALF,
        )
    })
}

// --- cockpit gate ---------------------------------------------------------------------------

/// Compares one element's native identifier with `expected`.
///
/// `gui::cstr_is` reads the identifier's inline bytes, which is only correct for the inline form
/// of the native string. A name longer than 15 characters is heap-backed: `Gui::identifier` then
/// holds a pointer, not text, so `cstr_is` compares against pointer bytes and never matches.
/// `MAPMODE_INSTRUMENTS` is 19 characters, so it needs this reader. The field layout is the one
/// `memory::native_string` uses: data at `+0x00`, length at `+0x10`, capacity at `+0x18`.
///
/// # Safety
/// `element` must be a GUI object from the current game-thread list scan.
unsafe fn identifier_is(element: usize, expected: &[u8]) -> bool {
    let Some(length) = rd::<usize>(element + IDENTIFIER_LENGTH) else {
        return false;
    };
    if length != expected.len() || length > IDENTIFIER_READ_LIMIT {
        return false;
    }
    let Some(data) = identifier_data(element, length) else {
        return false;
    };
    expected
        .iter()
        .enumerate()
        .all(|(index, &byte)| read::<u8>(data + index) == byte)
}

/// The bytes of an element's identifier, once its length is known.
///
/// # Safety
/// `element` must be a GUI object from the current game-thread list scan.
unsafe fn identifier_data(element: usize, length: usize) -> Option<usize> {
    const CAPACITY: usize = 0x18;
    const INLINE_CAPACITY: usize = 15;

    let capacity = rd::<usize>(element + CAPACITY)?;
    if length > capacity {
        return None;
    }
    let data = if capacity > INLINE_CAPACITY {
        rd::<usize>(element)?
    } else {
        element
    };
    readable_span(data, length).then_some(data)
}

/// True while `VideoTask_RenderMapScene` will run its screen-shade post-process and skip the rest
/// of the first stage loop.
///
/// This mirrors the game's own abort test at `0x14030d299` to `0x14030d2cf`, in the same order: the
/// animated shade amount must be non-zero, the shade `Link` must hold a live `CODE_GUI` element that
/// is still active, and that element must be `QUIT_BLACK`. The link is re-pointed on the close path
/// (`Menu_SetupQuitScreen` `0x140243530`) and can briefly hold freed memory, so the code, active
/// and identifier checks are not optional.
///
/// With the shade up, the first stage loop aborts at `QUIT_BLACK` **before** it reaches
/// `Body_UpdateRenderTransform`, so the overlay's detour only fires in the second loop — after the
/// shade pass. M11 (`0x14030dae4`) sits between the two loops and before the pass, which is where
/// the overlay has to draw to be dimmed with everything else; the cursor is drawn in the second
/// loop and still lands on top.
///
/// # Safety
/// Call on the game thread with the native GUI live.
unsafe fn shade_pass_active() -> bool {
    let Some(amount) = rd::<f32>(SHADE_AMOUNT) else {
        return false;
    };
    if amount == 0.0 || !amount.is_finite() {
        return false;
    }
    let Some(node) = rd::<usize>(QUIT_SHADE_LINK + LINK_NODE) else {
        return false;
    };
    if !plausible(node) {
        return false;
    }
    if rd::<u32>(node + ELEMENT_CODE).is_none_or(|code| code & CODE_GUI != CODE_GUI) {
        return false;
    }
    if rd::<i32>(node + ELEMENT_ACTIVE).is_none_or(|active| active == 0) {
        return false;
    }
    identifier_is(node + gui::GUI_NAME, QUIT_SHADE_NAME)
}

/// Scans the GUI list for the strategic-map cockpit, and remembers the panel the overlay reads its
/// shake from. Both draw seams call it once per map render, immediately before they draw.
///
/// # Safety
/// Call on the game thread with the native GUI list live.
unsafe fn scan_gui_state() {
    let scan = gui::scan_gui_list();
    let mut built = false;
    let mut panel = 0;
    for &element in &scan.elements {
        if identifier_is(element + gui::GUI_NAME, SHAKE_PANEL) {
            panel = element;
            built = true;
        } else if !built
            && COCKPIT_PANELS
                .iter()
                .any(|name| identifier_is(element + gui::GUI_NAME, name))
        {
            built = true;
        }
    }
    // Never clear `COCKPIT_BUILT` on a truncated scan: an incomplete walk would otherwise blank
    // the overlay for a frame.
    if scan.complete || built {
        COCKPIT_BUILT.store(built, Relaxed);
    }
    if scan.complete || panel != 0 {
        SHAKE_PANEL_ELEMENT.store(panel, Relaxed);
    }
}

// --- map-mode panel shake (Gui_ApplyMapModePanelShake, 0x1402641f0) -------------------------

/// The stored base position `Gui_ApplyMapModePanelShake` adds the shake vector to before calling
/// `setXposYpos`: `pos = *(element + 0x488) + dx`, `*(element + 0x48c) + dy`.
const PANEL_BASE_X: usize = 0x488;
const PANEL_BASE_Y: usize = 0x48c;
/// The panel the overlay reads its shake from. `MAPMODE_INSTRUMENTS` is one of the panels the game
/// offsets by `vector * 0.5`, which is the factor the overlay sits at.
const SHAKE_PANEL: &[u8] = b"MAPMODE_INSTRUMENTS";

/// The `MAPMODE_INSTRUMENTS` element found by this frame's scan, or zero.
static SHAKE_PANEL_ELEMENT: AtomicUsize = AtomicUsize::new(0);

type GetAnimationFn = unsafe extern "win64" fn(usize, *const c_char) -> usize;
type RenderExFn = unsafe extern "win64" fn(usize, f32, f32, f32, f32, f32);
type SetColorFn = unsafe extern "win64" fn(usize, u32, i32);

/// The shake `Gui_ApplyMapModePanelShake` has applied to the instrument panel, in pixels.
///
/// The function computes `delta = target - cached`, stores `cached += delta * 0.1`, and then moves
/// each panel with `setXposYpos(panel, base + vector * factor)`, where `base` is the panel's stored
/// position at `+0x488` / `+0x48c` and `setXposYpos` (`0x1400520b0`) writes the result to
/// `+0x128` / `+0x12c`. The offset the overlay needs is therefore just `position - base` of a panel
/// the game already moved: no globals, no smoothing factor, no state of our own, and no assumption
/// about how many times the game stepped the vector. Integrating a private copy made the sprites
/// drift against the panels, and reconstructing the delta from the stored vector still assumed one
/// step per frame.
///
/// # Safety
/// Call on the game thread while the strategic map is up.
unsafe fn panel_shake() -> [f32; 2] {
    let panel = SHAKE_PANEL_ELEMENT.load(Relaxed);
    if panel == 0 {
        return [0.0, 0.0];
    }
    let (Some(x), Some(y)) = (rd::<f32>(panel + POSITION_X), rd::<f32>(panel + POSITION_Y)) else {
        return [0.0, 0.0];
    };
    let (Some(base_x), Some(base_y)) = (
        rd::<f32>(panel + PANEL_BASE_X),
        rd::<f32>(panel + PANEL_BASE_Y),
    ) else {
        return [0.0, 0.0];
    };
    let shake = [x - base_x, y - base_y];
    if shake[0].is_finite() && shake[1].is_finite() {
        shake
    } else {
        [0.0, 0.0]
    }
}

// --- drawing --------------------------------------------------------------------------------

/// Draws the overlay from the map renderer's clean screen-space seam (M11).
///
/// M11 runs after the first stage loop and before the screen-shade post-process, so while the ESC
/// menu is up this is the seam that puts the overlay inside the shaded frame; the cursor is drawn
/// afterwards, in the second stage loop, and still lands on top. Without the shade it stays the
/// fallback for the renders in which the stage loop never reached the cursor body, because here the
/// overlay would cover the cursor.
///
/// # Safety
/// Call on the game thread inside the strategic map's render pass, after its flush.
pub(crate) unsafe fn draw() {
    // Always consume the stage-loop flag here, even when `map_ready()` is false: returning before
    // clearing it would leave it armed into the next frame and drop both draw sites.
    let drawn_in_stage = DRAWN_SINCE_M11.swap(false, Relaxed);
    if !crate::shelling::map_ready() {
        OVERLAY_LIVE.store(false, Relaxed);
        return;
    }
    // The stage loop submits the overlay immediately before the game's own cursor draw, so once it
    // has, M11 must leave it alone.
    if drawn_in_stage {
        return;
    }
    if M11_FALLBACK_LOGS.load(Relaxed) < 8 {
        M11_FALLBACK_LOGS.store(M11_FALLBACK_LOGS.load(Relaxed) + 1, Relaxed);
        log::info!(
            "CCU: map overlay drawn from M11; last cursor call site {:#x}",
            LAST_CALLER.load(Relaxed)
        );
    }
    draw_sprites();
}

/// Draws every sprite, shadows first, at its fixed screen position plus the panel shake.
///
/// Both seams call this at most once per map render, so it is also where the GUI list is scanned.
/// The lookups run per frame so no borrowed resource pointer is retained across frames. The knob
/// quad's four corner colours are saved and restored around the tint; nothing else of the shared
/// quads is written.
///
/// # Safety
/// Call on the game thread inside the strategic map's render pass, with the native renderer live.
unsafe fn draw_sprites() {
    scan_gui_state();
    if !COCKPIT_BUILT.load(Relaxed) {
        OVERLAY_LIVE.store(false, Relaxed);
        return;
    }
    let manager: usize = read(MEDIA_RES);
    if !plausible(manager) {
        OVERLAY_LIVE.store(false, Relaxed);
        return;
    }
    let get_animation: GetAnimationFn = std::mem::transmute(GET_ANIMATION);
    let knob = get_animation(manager, KNOB.as_ptr());
    if !plausible(knob) {
        OVERLAY_LIVE.store(false, Relaxed);
        return;
    }
    // A missing shadow only costs the drop shadow; the knob still draws.
    let shadow = get_animation(manager, KNOB_SHADOW.as_ptr());
    let shadow = plausible(shadow).then_some(shadow);
    let render: RenderExFn = std::mem::transmute(RENDER_EX);
    let [shake_x, shake_y] = panel_shake();
    LAST_SHAKE[0].store(shake_x.to_bits(), Relaxed);
    LAST_SHAKE[1].store(shake_y.to_bits(), Relaxed);
    // With the ESC shade up the overlay is drawn from M11, before the shade pass, so the game's own
    // post-process dims it and no tint of our own is needed. The overlay must not swallow clicks
    // then, because the menu is what is under the pointer.
    let live = !shade_pass_active();
    OVERLAY_LIVE.store(live, Relaxed);
    update_input([shake_x, shake_y]);

    for (index, [x, y]) in KNOB_CENTERS.into_iter().enumerate() {
        let (x, y) = (x + shake_x, y + shake_y);
        let angle = f32::from_bits(KNOB_ANGLE[index].load(Relaxed));
        if let Some(shadow) = shadow {
            render_quad(
                render,
                shadow,
                x + SHADOW_OFFSET[0] * KNOB_SCALE,
                y + SHADOW_OFFSET[1] * KNOB_SCALE,
                angle,
                KNOB_SCALE,
                WHITE,
            );
        }
        render_quad(render, knob, x, y, angle, KNOB_SCALE, KNOB_TINT);
    }
    // The counter sits in the readout box of the panel art and moves with it. It shows the shells
    // that will be fired while the artillery selection is open, and the campaign's available shells
    // otherwise.
    draw_counter(
        COUNTER_CENTER[0] + shake_x,
        COUNTER_CENTER[1] + shake_y,
        crate::shelling::counter_shells(),
    );
    // The shell that labels the counter, tinted to the panel's beige. A missing resource only costs
    // the icon; the counter still draws.
    let icon = get_animation(manager, COUNTER_ICON.as_ptr());
    if plausible(icon) {
        render_quad(
            render,
            icon,
            COUNTER_ICON_CENTER[0] + shake_x,
            COUNTER_ICON_CENTER[1] + shake_y,
            0.0,
            COUNTER_ICON_SCALE,
            COUNTER_ICON_TINT,
        );
    }
    // The button is its own sprite, and its states are three arts of one sheet: the pressed art while
    // the press is held and for six frames after a click, the hover art while the pointer is over it,
    // the base art otherwise. A missing state only costs that state; the base art still draws.
    let flash = BUTTON_FLASH.load(Relaxed);
    if flash > 0 {
        BUTTON_FLASH.store(flash - 1, Relaxed);
    }
    let button = get_animation(manager, BUTTON.as_ptr());
    BUTTON_AVAILABLE.store(plausible(button), Relaxed);
    if plausible(button) {
        let centre = [BUTTON_CENTER[0] + shake_x, BUTTON_CENTER[1] + shake_y];
        let pressed = live && (BUTTON_HELD.load(Relaxed) || flash > 0);
        let state = if pressed {
            BUTTON_CHECK
        } else if pointer().is_some_and(|point| inside(point, centre, BUTTON_HALF)) {
            BUTTON_ON
        } else {
            BUTTON
        };
        let art = get_animation(manager, state.as_ptr());
        let art = if plausible(art) { art } else { button };
        render_quad(render, art, centre[0], centre[1], 0.0, 1.0, WHITE);
    }
}

/// Draws the shell counter under the knobs with the game's own counter font.
///
/// The font is a shared object every caller restyles before use, so its scale, colour and blend are
/// saved, set with the game's own setters — which keep the 256 glyph sprites consistent — and put
/// back afterwards. The line is the campaign's HGBB shells, right-aligned and space-padded exactly
/// like the game's own gold counter.
///
/// # Safety
/// Call on the game thread inside the strategic map's render pass, with the native renderer live.
unsafe fn draw_counter(x: f32, y: f32, shells: u32) {
    let load: unsafe extern "win64" fn(usize, *const c_char) -> usize =
        std::mem::transmute(LOAD_NAME_INTO_MEDIA);
    let font = load(read(MEDIA_RES), COUNTER_FONT.as_ptr());
    if !plausible(font) {
        return;
    }
    let saved_scale: u32 = read(font + FONT_SCALE);
    let saved_blend: i32 = read(font + FONT_BLEND);
    let saved_colour: u32 = read(font + FONT_COLOR);

    let set_param: unsafe extern "win64" fn(usize, i32) = std::mem::transmute(FONT_SET_GLYPH_PARAM);
    let set_colour: unsafe extern "win64" fn(usize, u32) = std::mem::transmute(FONT_SET_COLOR);
    ((font + FONT_SCALE) as *mut u32).write_unaligned(COUNTER_SCALE.to_bits());
    set_param(font, COUNTER_BLEND);
    set_colour(font, COUNTER_COLOR);

    let mut text = [0u8; COUNTER_DIGITS + 1];
    text[..COUNTER_DIGITS].fill(b' ');
    let mut value = shells;
    let mut index = COUNTER_DIGITS;
    loop {
        index -= 1;
        text[index] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 || index == 0 {
            break;
        }
    }
    let render: unsafe extern "win64" fn(
        usize,
        f32,
        f32,
        u32,
        *const c_char,
        *mut f32,
        *mut f32,
        f32,
        f32,
    ) -> i32 = std::mem::transmute(FONT_RENDER);
    render(
        font,
        x,
        y,
        2,
        text.as_ptr().cast(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        0.0,
        0.0,
    );

    ((font + FONT_SCALE) as *mut u32).write_unaligned(saved_scale);
    set_param(font, saved_blend);
    set_colour(font, saved_colour);
}

/// Draws one quad through `hgeSprite::RenderEx`, applying `tint` first and restoring the quad's own
/// corner colours afterwards, so a shared resource is never left modified.
unsafe fn render_quad(
    render: RenderExFn,
    quad: usize,
    x: f32,
    y: f32,
    angle: f32,
    scale: f32,
    tint: u32,
) {
    if tint == WHITE {
        render(quad, x, y, angle, scale, scale);
        return;
    }
    let saved: [u32; 4] = CORNER_COLORS.map(|offset| read(quad + offset));
    let set_color: SetColorFn = std::mem::transmute(SET_COLOR);
    set_color(quad, tint, -1);
    render(quad, x, y, angle, scale, scale);
    for (offset, colour) in CORNER_COLORS.iter().zip(saved) {
        (quad as *mut u32).byte_add(*offset).write_unaligned(colour);
    }
}
