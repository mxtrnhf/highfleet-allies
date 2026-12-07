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
//! `VideoTask_RenderMapScene` (`0x14030a6b0`) draws the GUI bodies stage by stage, `0x3c` to
//! `0x45`, and only then reaches the clean screen-space seam M11 (`0x14030dae4`). The mouse cursor
//! is one of those bodies: `Gui_ShowCursorTooltip` (`0x1401c5b40`) creates it with `stage = 0x45`,
//! so it is the **last** body of that loop and every sprite drawn from M11 covers it.
//!
//! The overlay is therefore drawn from a detour on `Body_UpdateRenderTransform` (`0x14004dd50`),
//! which the stage loop calls for each body immediately before drawing it. When the body is the
//! cursor, the overlay is submitted first and the game's own cursor draw follows, so the cursor
//! ends up above the knobs and the button while the overlay still sits above the cockpit panels.
//! M11 keeps drawing the overlay as a fallback for the frames in which no cursor body exists.
//!
//! The M11 seam already runs behind the intro logos and the title, so the overlay additionally
//! requires the strategic-map cockpit GUI to have been built.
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
//! The technique is a **sprite swap**, and the art has to come from the button's own family. The
//! mission panel's ship card draws `detachment_button` with a `button_03_on` frame over it
//! (`setMissionBackground?` creates both), and `Sound_UpdateRadioBandNoises` at `0x14013ea08`
//! points that frame sprite at `button_03_check` through `Gui_SetSpriteAnimation` (`0x140052a10`)
//! for the pressed state. `button_03_on` (Static2 3,4038,80x54) and `button_03_check`
//! (Static1 4011,3766,80x54) share their rect and hotspot, so the swap changes only the interior:
//! transparent in the base art, dark and recessed when pressed. The overlay does the same, with
//! the plate underneath.
//!
//! `button_std_check`, which `!ClickFunc`'s `MAPMODE_INTERCOM` branch swaps in, belongs to the
//! 54x54 `button_std` family and is the wrong art for a 96x85 `detachment_button` plate.

use std::{
    ffi::{c_char, CStr},
    sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering::Relaxed},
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
const KNOB_CENTERS: [[f32; 2]; 2] = [[1377.0, 253.0], [1417.0, 253.0]];

/// `Animation detachment_button` of `Media/Tex/Mapmode6.res`.
const BUTTON: &CStr = c"detachment_button";
/// Drawn at the resource's own size; the plate is 96x85 with a centred hotspot.
const BUTTON_SCALE: f32 = 1.0;
/// Button centre in the top-left-origin virtual 1920x1080 frame. Provisional placement.
const BUTTON_CENTER: [f32; 2] = [1303.0, 279.0];
/// `Animation button_03_on` of `Media/Tex/Static2.res` (rect 3,4038,80x54, hotspot 40,27): the
/// frame the mission panel's ship card draws over its plate, with a transparent interior. It is
/// base art, not a state: `setMissionBackground?` creates it together with the plate.
const BUTTON_FRAME: &CStr = c"button_03_on";
/// `Animation button_03_check` of `Media/Tex/Static1.res` (rect 4011,3766,80x54, hotspot 40,27):
/// the same frame with a dark recessed interior. `Sound_UpdateRadioBandNoises` at `0x14013ea08`
/// points the ship card's canvas sprite at it through `Gui_SetSpriteAnimation` (`0x140052a10`), so
/// this swap — not a tint and not a mesh — is the pressed look of a button in this family. It has
/// the same rect and hotspot as `button_03_on`, so nothing changes size when it is swapped in.
const BUTTON_CHECK: &CStr = c"button_03_check";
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
/// (`SetLink(0x143a159a8, node)` at `0x1401ece76`). Reading the shade from here does not depend on
/// the shade being in the GUI list the overlay scans.
const QUIT_SHADE_LINK: usize = 0x1_43a1_59a8;
/// The shade element's opacity (`MOV dword ptr [RBX + 0x8f8], 0x3e99999a` at `0x1401ecdb0`, 0.3).
const ELEMENT_OPACITY: usize = 0x8f8;
const WHITE: u32 = 0xffff_ffff;
/// `Gui::identifier` layout: length at `+0x10`, capacity at `+0x18`, inline text below 16 bytes.
const IDENTIFIER_LENGTH: usize = 0x10;
const IDENTIFIER_READ_LIMIT: usize = 48;

// --- cursor ordering ------------------------------------------------------------------------

/// `Body_UpdateRenderTransform(body, frame_stamp)`: refreshes a body's cached render transform.
/// The map scene's stage loop calls it for every body right before drawing that body.
const BODY_TRANSFORM: usize = 0x1_4004_dd50;
/// Its first instruction, `mov [rsp+0x18], rbx`, which the detour replays after the callback.
const BODY_TRANSFORM_PROLOGUE: [u8; 5] = [0x48, 0x89, 0x5c, 0x24, 0x18];
/// The global `Link` `Gui_ShowCursorTooltip` (`0x1401c5b40`) points at the cursor body. `SetLink`
/// (`0x140194de0`) keeps the node at `+0x8` and the cached id at `+0x10`.
const CURSOR_LINK: usize = 0x1_403c_0d38;
const LINK_NODE: usize = 0x8;

/// The frame stamp the cursor body was last refreshed with, and the one the overlay was last
/// drawn for. `Body_UpdateRenderTransform` returns early when its stamp equals the body's stored
/// one, so the stamp changes every frame; comparing the two keeps the overlay to one draw per
/// frame even though the map scene runs its stage loop twice.
static LAST_SEEN_FRAME: AtomicI32 = AtomicI32::new(i32::MIN);
static LAST_DRAWN_FRAME: AtomicI32 = AtomicI32::new(i32::MIN);
/// The frame the GUI list was last scanned for, so the scan runs once per frame.
static LAST_SCANNED_FRAME: AtomicI32 = AtomicI32::new(i32::MIN);
/// Whether the strategic-map cockpit GUI exists, and whether the ESC menu is open. Both come from
/// the same once-per-frame scan.
static COCKPIT_BUILT: AtomicBool = AtomicBool::new(false);
static QUIT_MENU_OPEN: AtomicBool = AtomicBool::new(false);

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
/// # Safety
/// Call during serialized initialization after verifying the Steam 1.163 image base. The entry
/// bytes must be the ones above; patchy rejects a conflicting patch.
pub(crate) unsafe fn install(session: &mut PatchSession) -> Result<(), String> {
    let mut transform = Trampoline::new();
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
/// The ESC menu's shade dims the map by drawing a black quad at `opacity = 0.3`; the overlay is
/// submitted after it, so it applies that same darkening to its own sprites rather than depending
/// on the draw order.
///
/// # Safety
/// Called by the trampoline with the game's own `body` and `frame_stamp` in RCX and EDX.
unsafe extern "C" fn on_body_transform(body: usize, frame: i32) {
    if body == 0 || body != cursor_body() {
        return;
    }
    LAST_SEEN_FRAME.store(frame, Relaxed);
    if !crate::shelling::map_ready() {
        OVERLAY_LIVE.store(false, Relaxed);
        return;
    }
    if LAST_SCANNED_FRAME.swap(frame, Relaxed) != frame {
        scan_gui_state();
    }
    if LAST_DRAWN_FRAME.swap(frame, Relaxed) == frame {
        return;
    }
    draw_sprites();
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

/// Half of the drawn knob (80x82 at `KNOB_SCALE`) and of the drawn button (96x85 at
/// `BUTTON_SCALE`), used for the hit test.
const KNOB_HALF: [f32; 2] = [20.0, 20.5];
const BUTTON_HALF: [f32; 2] = [48.0, 42.5];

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
/// Wheel notches swallowed since the draw path last consumed them.
static WHEEL_NOTCHES: AtomicI32 = AtomicI32::new(0);
/// True while the overlay is on screen. The event callback only swallows while it is.
static OVERLAY_LIVE: AtomicBool = AtomicBool::new(false);
/// The shake of the last drawn frame, so the event callback hit-tests where the sprites are.
static LAST_SHAKE: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
/// True while the press that started on the button is still held.
static BUTTON_HELD: AtomicBool = AtomicBool::new(false);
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
                None if inside(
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
            WHEEL_NOTCHES.fetch_add(key as i32, Relaxed);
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
        let dx = point[0] - last[0];
        let dy = point[1] - last[1];
        turn(target as usize, (dx - dy) * KNOB_DRAG_GAIN, true);
    }

    if RELEASE_PENDING.swap(NO_TARGET, Relaxed) == BUTTON_TARGET {
        let centre = [BUTTON_CENTER[0] + shake[0], BUTTON_CENTER[1] + shake[1]];
        if inside(point, centre, BUTTON_HALF) {
            play_sfx(BUTTON_SFX, BUTTON_SFX_VOLUME, 1.0);
            BUTTON_FLASH.store(BUTTON_FLASH_FRAMES, Relaxed);
            log::info!("CCU: map overlay button clicked");
        }
    }

    // One sound per wheel event, the way `variousRadioIRSTPanels?` plays once per turn; the drag
    // above ticks per detent instead, because it has no native counterpart.
    let notches = WHEEL_NOTCHES.swap(0, Relaxed);
    if notches != 0 && target == NO_TARGET {
        if let Some(index) = knob_at(point, shake) {
            let sensitivity: f32 = read(MOUSE_WHEEL);
            if sensitivity.is_finite() {
                turn(
                    index,
                    notches as f32 * sensitivity / KNOB_WHEEL_DIVISOR,
                    false,
                );
                play_sfx(KNOB_SFX, KNOB_SFX_VOLUME, KNOB_SFX_PITCH);
            }
        }
    }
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

/// The opacity of the ESC menu's `QUIT_BLACK` shade, or `None` while that menu is closed.
///
/// The shade is a black mesh at `opacity = 0.3` that dims everything under it. The overlay is
/// submitted after it, so it applies the same darkening to its own sprites; the opacity is read
/// live because the shade animates.
///
/// # Safety
/// Call on the game thread with the native GUI live.
unsafe fn quit_shade_opacity() -> Option<f32> {
    let shade = rd::<usize>(QUIT_SHADE_LINK + LINK_NODE)?;
    if !plausible(shade) || !identifier_is(shade + gui::GUI_NAME, QUIT_SHADE_NAME) {
        return None;
    }
    let opacity = rd::<f32>(shade + ELEMENT_OPACITY)?;
    (opacity.is_finite() && opacity > 0.0 && opacity <= 1.0).then_some(opacity)
}

/// Scans the GUI list once per frame for the strategic-map cockpit.
///
/// # Safety
/// Call on the game thread with the native GUI list live.
unsafe fn scan_gui_state() {
    let built = gui::scan_gui_list().elements.iter().any(|&element| {
        COCKPIT_PANELS
            .iter()
            .any(|name| identifier_is(element + gui::GUI_NAME, name))
    });
    COCKPIT_BUILT.store(built, Relaxed);
    QUIT_MENU_OPEN.store(quit_shade_opacity().is_some(), Relaxed);
}

// --- map-mode panel shake (Gui_ApplyMapModePanelShake, 0x1402641f0) -------------------------

/// `ZOOM_LEVEL`; the label at `0x1403c11cc` is a different global.
const ZOOM_LEVEL: usize = 0x1_403c_11c4;
const TARGET_SCREEN_X: usize = 0x1_4807_5ce8;
const TARGET_SCREEN_Y: usize = 0x1_4807_5cec;
const FAST_SHAKE_X: usize = 0x1_4807_5cf0;
const FAST_SHAKE_Y: usize = 0x1_4807_5cf4;
/// The game's own cached shake vector, written by `Gui_ApplyMapModePanelShake` every map frame
/// behind the init guard at `0x143a2c5f0`.
const PANEL_SHAKE_CACHED_X: usize = 0x1_43a2_c5e8;
const PANEL_SHAKE_CACHED_Y: usize = 0x1_43a2_c5ec;
/// The game multiplies `FAST_SHAKE_*` by ten before differencing it.
const FAST_SHAKE_GAIN: f32 = 10.0;
/// The game eases its cached vector toward the target by this much per frame.
const SHAKE_SMOOTHING: f32 = 0.1;
/// The factor `Gui_ApplyMapModePanelShake` applies to `MAPMODE_FLEET`, `MAPMODE_INSTRUMENTS`,
/// `MAPMODE_WIRES`, `MAPMODE_CARGO_PANEL` and `MAPMODE_CARGO_OVER`. The overlay sits on that
/// instrument cluster, and every plausible host panel uses this factor.
const SHAKE_FACTOR: f32 = 0.5;

type GetAnimationFn = unsafe extern "win64" fn(usize, *const c_char) -> usize;
type RenderExFn = unsafe extern "win64" fn(usize, f32, f32, f32, f32, f32);
type SetColorFn = unsafe extern "win64" fn(usize, u32, i32);

/// The current map-mode panel shake, in screen pixels.
///
/// `Gui_ApplyMapModePanelShake` computes `delta = target - cached`, applies `delta` to the panels,
/// and only then stores `cached += delta * 0.1`. This reads the game's own stored vector and
/// recovers the delta it used:
///
/// ```text
/// cached_after = cached_before + 0.1 * (target - cached_before)
/// delta        = target - cached_before = (target - cached_after) / 0.9
/// ```
///
/// Nothing is integrated here, so the value is the same however many times the overlay is drawn in
/// a frame. Integrating a private copy instead is what made the knobs and the button jitter against
/// the panels whenever the map moved and the overlay was submitted twice.
///
/// # Safety
/// Call on the game thread while the strategic map is up.
unsafe fn panel_shake() -> [f32; 2] {
    let zoom: f32 = read(ZOOM_LEVEL);
    let target = [
        zoom * read::<f32>(TARGET_SCREEN_X) + read::<f32>(FAST_SHAKE_X) * FAST_SHAKE_GAIN,
        zoom * read::<f32>(TARGET_SCREEN_Y) + read::<f32>(FAST_SHAKE_Y) * FAST_SHAKE_GAIN,
    ];
    let cached = [
        read::<f32>(PANEL_SHAKE_CACHED_X),
        read::<f32>(PANEL_SHAKE_CACHED_Y),
    ];
    if !(zoom.is_finite() && target[0].is_finite() && target[1].is_finite()) {
        return [0.0, 0.0];
    }
    if !(cached[0].is_finite() && cached[1].is_finite()) {
        return [0.0, 0.0];
    }
    let delta = [
        (target[0] - cached[0]) / (1.0 - SHAKE_SMOOTHING),
        (target[1] - cached[1]) / (1.0 - SHAKE_SMOOTHING),
    ];
    let length = delta[0].hypot(delta[1]);
    if !length.is_finite() || length <= 0.0 {
        return [0.0, 0.0];
    }
    // unit * powf(length, 0.5) == delta / sqrt(length)
    let scale = SHAKE_FACTOR / length.sqrt();
    [delta[0] * scale, delta[1] * scale]
}

// --- drawing --------------------------------------------------------------------------------

/// Draws the overlay from the map renderer's clean screen-space seam (M11).
///
/// This is the fallback for frames without a cursor body: when the cursor detour already drew the
/// overlay for this frame, the game's cursor must stay on top, so nothing is drawn here.
///
/// # Safety
/// Call on the game thread inside the strategic map's render pass, after its flush.
pub(crate) unsafe fn draw() {
    if !crate::shelling::map_ready() {
        OVERLAY_LIVE.store(false, Relaxed);
        return;
    }
    if cursor_body() != 0 && LAST_DRAWN_FRAME.load(Relaxed) == LAST_SEEN_FRAME.load(Relaxed) {
        return;
    }
    draw_sprites();
}

/// Draws every sprite, shadows first, at its fixed screen position plus the panel shake.
///
/// The lookups run per frame so no borrowed resource pointer is retained across frames. The knob
/// quad's four corner colours are saved and restored around the tint; nothing else of the shared
/// quads is written.
///
/// # Safety
/// Call on the game thread inside the strategic map's render pass, with the native renderer live.
unsafe fn draw_sprites() {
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
    let button = get_animation(manager, BUTTON.as_ptr());
    let button = plausible(button).then_some(button);
    // The frame is base art; the pressed look swaps it for the check art of the same size. A
    // missing frame or check only costs that part of the look.
    let frame = get_animation(manager, BUTTON_FRAME.as_ptr());
    let frame = plausible(frame).then_some(frame);
    let check = get_animation(manager, BUTTON_CHECK.as_ptr());
    let check = plausible(check).then_some(check);
    let render: RenderExFn = std::mem::transmute(RENDER_EX);
    let [shake_x, shake_y] = panel_shake();
    LAST_SHAKE[0].store(shake_x.to_bits(), Relaxed);
    LAST_SHAKE[1].store(shake_y.to_bits(), Relaxed);
    // The ESC menu's shade is a black mesh drawn over the map; the overlay is submitted above it, so
    // it applies the same darkening itself instead of relying on the draw order.
    let shade = quit_shade_opacity();
    OVERLAY_LIVE.store(shade.is_none(), Relaxed);
    update_input([shake_x, shake_y]);

    let factor = shade.map_or(1.0, |opacity| 1.0 - opacity);
    let knob_tint = scale_tint(KNOB_TINT, factor);
    let art_tint = scale_tint(WHITE, factor);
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
        render_quad(render, knob, x, y, angle, KNOB_SCALE, knob_tint);
    }
    if let Some(button) = button {
        let (x, y) = (BUTTON_CENTER[0] + shake_x, BUTTON_CENTER[1] + shake_y);
        render_quad(render, button, x, y, 0.0, BUTTON_SCALE, art_tint);
        let flash = BUTTON_FLASH.load(Relaxed);
        if flash > 0 {
            BUTTON_FLASH.store(flash - 1, Relaxed);
        }
        // The plate always carries its frame; a press swaps the frame art for the check art, which
        // is the same 80x54 rect, so only the interior goes dark.
        let pressed = BUTTON_HELD.load(Relaxed) || flash > 0;
        let frame_art = if pressed { check.or(frame) } else { frame };
        if let Some(frame_art) = frame_art {
            render_quad(render, frame_art, x, y, 0.0, BUTTON_SCALE, art_tint);
        }
    }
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

/// Multiplies the colour channels of an ARGB tint by `factor`, keeping the alpha.
fn scale_tint(tint: u32, factor: f32) -> u32 {
    let channel = |shift: u32| -> u32 {
        let value = ((tint >> shift) & 0xff) as f32 * factor;
        (value.round().clamp(0.0, 255.0) as u32) & 0xff
    };
    (tint & 0xff00_0000) | (channel(16) << 16) | (channel(8) << 8) | channel(0)
}
