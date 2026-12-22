//! Native CCU cockpit controls on `MAPMODE_FLEET`.
//!
//! The two rotary knobs, the six-digit shell counter and the artillery button are created as
//! native `Gui` children when `initializeFleetMapGui?` (`0x1401e2300`) returns. They are not
//! seam-drawn: the engine owns their stage/layer, opacity, lighting, shake, visibility and
//! lifetime, exactly like `MAPMODE_MISSILE_TYPE_SELECT`, `MAPMODE_MISSILE_FIRE` and the four
//! `MAPMODE_MISSILE_SW` lamps.
//!
//! The build is a return hook on the function's single epilogue (`pop r15/r14/r13` at
//! `0x1401e4a7c`, `RET` at `0x1401e4a85`), so the panel Link `0x143a13e90` is already set.
//! Each child uses the vanilla seven-step sequence: `New` + `GUI_DefaultConstructor` + parent
//! `+0x50` add + `Body_ConfigureGuiShell` + `SetBackground_` + `GUI_Load` + `resetGuiStrings`.
//!
//! Input is native too: the button and the knobs swallow their `ClickFunc` click, and the knob
//! wheel is handled by a `GUI_WheelFunc` (`0x140159440`) entry hook, the same body the vanilla
//! `MAPMODE_MISSILE_TYPE_SELECT` knob uses. The `Input_PushEvent` interception, the
//! `Body_UpdateRenderTransform` detour, the `hgeFont` counter draw and the M11 fallback are gone.

use std::{
    ffi::{c_char, CStr},
    sync::{
        atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering::Relaxed},
        Mutex,
    },
    time::Instant,
};

use hf_mod_support::gui;

use crate::{
    memory::{rd, readable_span},
    native::{plausible, read},
    patchy::{PatchSession, ReturnType, Trampoline},
};

/// `Animation radio_switch_01` of `Media/Tex/Mapmode3.res`.
const KNOB: &CStr = c"radio_switch_01";
/// `Animation radio_switch_01_sh`: the black silhouette the game stacks under the knob.
const KNOB_SHADOW: &CStr = c"radio_switch_01_sh";
/// Half of the 80x82 knob rect.
const KNOB_SCALE: f32 = 0.5;
/// The native shadow offset on the sprite position: +5 right, +10 down.
const SHADOW_OFFSET: [f32; 2] = [5.0, 10.0];
/// Knob centres in the top-left-origin virtual 1920x1080 frame.
const KNOB_CENTERS: [[f32; 2]; 2] = [[1355.0, 253.0], [1417.0, 253.0]];
/// The artillery button art from `Media/Tex_Extra/button_artillery.png`.
const BUTTON: &CStr = c"button_artillery";
const BUTTON_ON: &CStr = c"button_artillery_on";
const BUTTON_CHECK: &CStr = c"button_artillery_check";
const BUTTON_FLASH_FRAMES: i32 = 6;
const BUTTON_HALF: [f32; 2] = [43.0, 20.5];
const BUTTON_SFX: &CStr = c"switch_press";
const BUTTON_SFX_VOLUME: f32 = 80.0;
const BUTTON_SIZE: [f32; 2] = [86.0, 41.0];
/// Button centre in the top-left-origin virtual 1920x1080 frame.
///
/// X keeps the panel's `.5` fractional phase (`MAPMODE_FLEET` screen X is 1505.5) and Y matches
/// the panel's integer phase (screen Y 540.0). `Sprite_PrepareRenderQuad` snaps unit-scale,
/// unrotated GUI sprites to integer pixels; a `.5` Y here made the button round at a different
/// threshold than the moving panel artwork, producing 1 px vertical jitter relative to the panel
/// during the native map pan shake.
const BUTTON_CENTER: [f32; 2] = [1292.5, 280.0];
/// Counter box: centre x, top y in the 1920x1080 frame, and the 6 x 19x21 cell size.
const COUNTER_CENTER: [f32; 2] = [1414.5, 287.5];
const COUNTER_SIZE: [f32; 2] = [114.0, 21.0];
const COUNTER_DIGITS: usize = 6;
/// The font the game gives `MAPMODE_CARGO_GOLD` and `MAPMODE_RP`, the strategic map's gold and
/// spare-parts counters: 19x21 glyph cells with the dark readout background baked into the art,
/// digits and space only. This is the CCU counter's original font (`hf_ccu` before v0.3.64).
const COUNTER_FONT_NAME: &CStr = c"radio_20";
/// The glyph art carries its own beige-on-dark colour, so the element tint stays white.
const COUNTER_FONT_COLOR: u32 = 0x00ff_ffff;
/// `Gui::fontBlend` (`+0xdac`), passed to `Font_SetupByName`; the original counter used blend 2.
const COUNTER_FONT_BLEND: u32 = 2;
/// `Animation sign_shell_hi` of `Media/Tex/Midground2.res` (rect 4056,2512,13x29, hotspot 6,14):
/// the white shell that labels the counter.
const COUNTER_ICON: &CStr = c"sign_shell_hi";
/// Icon centre relative to the counter element's centre. The counter body's resting screen
/// centre is `(1414.5, 298.0)`, so this puts the icon's resting screen point at the integer
/// `(1482.0, 297.0)`, on the same pixel-snap phase as the `MAPMODE_FLEET` panel art. The render
/// seam adds the panel's subpixel snap correction because the icon is drawn at scale 0.5 and
/// therefore is not pixel-snapped by `Sprite_PrepareRenderQuad`.
const COUNTER_ICON_OFFSET: [f32; 2] = [67.5, -1.0];
/// Half size, so 6.5x14.5 px, as the seam-drawn counter had it.
const COUNTER_ICON_SCALE: f32 = 0.5;
/// `0xFFC2B7A5` as the sprite's RGBA multiplier: the white shell takes the panel's beige.
const COUNTER_ICON_TINT: [f32; 4] = [0.760_784_3, 0.717_647_1, 0.647_058_8, 1.0];
/// The lamp child itself; it carries no sprite. Its lamp glow comes from the native
/// `Gui_DrawFlashOverlay` (`vtable+0x2d0`): `alarm` arms the additive `radar_dot` quad, tinted
/// by `alarmColor`, at the child's `screenPos + alarmPos`, exactly like `MAPMODE_MISSILE_SW`.
const LAMP_GUID: &CStr = c"CCU_LAMP";
/// Lamp centre in the top-left-origin virtual 1920x1080 frame. The lamp is sheet (3857, 3860)
/// in `fleet_panel_04` (rect 3445,3411,461,660, hotspot 230,330), whose sprite sits at
/// (-187, -410) on `MAPMODE_FLEET` (centre 1505.5, 540): (3857-3445-230-187+1505.5,
/// 3860-3411-330-410+540) = (1500.5, 249.0).
const LAMP_CENTER: [f32; 2] = [1500.5, 249.0];
const LAMP_SIZE: [f32; 2] = [19.0, 19.0];
/// The orange lamp colour missile switches use (`MAPMODE_MISSILE_SW` idle, `0xffff9900`).
const LAMP_ALARM_COLOR: u32 = 0xffff_9900;
const DEFAULT_FONT: &CStr = c"flash_large_shadow";
/// The global `Link` `Gui_ShowCursorTooltip` points at the cursor body.
const CURSOR_LINK: usize = 0x1_403c_0d38;

/// GUI identifiers that `initializeFleetMapGui_` (`0x1401e2300`) builds together with the rest of
/// the strategic-map GUI. Their presence in the element list is the gate: the overlay belongs to
/// that cockpit, and it does not exist during the intro logos or the title, even though the map
/// renderer and its M11 seam are already running behind them.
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
/// `Gui::identifier` layout: length at `+0x10`, capacity at `+0x18`, inline text below 16 bytes.
const IDENTIFIER_LENGTH: usize = 0x10;
const IDENTIFIER_READ_LIMIT: usize = 48;

// --- native controls on MAPMODE_FLEET -------------------------------------------------------

/// `Link` whose node is the `MAPMODE_FLEET` panel (`SetLink` at `0x1401e332b`); node at `+8`.
const FLEET_PANEL_LINK: usize = 0x1_43a1_3e90;
const LINK_NODE: usize = 0x8;
const NEW: usize = 0x1_4033_4094;
const GUI_DEFAULT_CTOR: usize = 0x1_4012_a910;
const GUI_CONFIGURE_SHELL: usize = 0x1_4016_a350;
const SET_BACKGROUND: usize = 0x1_4001_be50;
const GUI_LOAD: usize = 0x1_4016_3110;
const RESET_GUI_STRINGS: usize = 0x1_4015_cc30;
/// `EscadraName_AssignFromCStr` (`0x140015390`): resets the name to SSO capacity, then calls
/// `CopyString(this, text, strlen(text))`. `CopyString` (`0x1400056e0`) is
/// `assign(dst, src, count)` and throws `stringTooLongError` when the third argument is garbage,
/// so a plain C string must go through this wrapper rather than a two-argument call.
const ASSIGN_CSTR: usize = 0x1_4001_5390;
const FIND_GUI_ELEMENT: usize = 0x1_401a_9170;
const NODE_ADD_SLOT: usize = 0x50;
/// `initializeFleetMapGui?` single epilogue: `pop r15; pop r14; pop r13`, then `pop r12`.
const INITIALIZE_RETURN_SITE: usize = 0x1_401e_4a7c;
const INITIALIZE_RETURN_SIZE: usize = 6;
const INITIALIZE_RESUME: usize = 0x1_401e_4a82;

const ELEMENT_STAGE: usize = 0x8d8;
const ELEMENT_OPACITY: usize = 0x8f8;
const ELEMENT_COMPUTED_OPACITY: usize = 0x98c;
const ELEMENT_SCREEN_X: usize = 0x95c;
const ELEMENT_SCREEN_Y: usize = 0x960;
const ELEMENT_WORLD_X: usize = 0x964;
const ELEMENT_WORLD_Y: usize = 0x968;
const ELEMENT_GUI: usize = 0x91c;
const ELEMENT_SCALABLE: usize = 0x91d;
const ELEMENT_SHAKE_ENABLED: usize = 0x91e;
const ELEMENT_SPRITES_BEGIN: usize = 0x8c0;
const ELEMENT_SPRITES_END: usize = 0x8c8;
const ELEMENT_FOCUSABLE: usize = 0xa38;
const ELEMENT_WHEELABLE: usize = 0xa3b;
const ELEMENT_CLICKABLE: usize = 0xca0;
const ELEMENT_CHECKABLE: usize = 0xca1;
const ELEMENT_TEXTABLE: usize = 0xca2;
const ELEMENT_FONTCOLOR: usize = 0xa8c;
const ELEMENT_FONTNAME: usize = 0xd88;
const ELEMENT_TEXT: usize = 0xca8;
const ELEMENT_ALIGN: usize = 0xdb4;
const ELEMENT_FONTBLEND: usize = 0xdac;
/// `Gui::alarm` / `alarmPosX` / `alarmPosY` / `alarmSpeed` / `alarmColor` / `alarmScale`
/// (`Gui_DrawFlashOverlay` `0x1401680f0`): additive `radar_dot` quad; `alarmSpeed = 0` keeps
/// it on without the flash-timer decay, as `selectMissileType` does for the four switches.
const ELEMENT_ALARM: usize = 0xe08;
const ELEMENT_ALARM_POS_X: usize = 0xe0c;
const ELEMENT_ALARM_POS_Y: usize = 0xe10;
const ELEMENT_ALARM_SPEED: usize = 0xe40;
const ELEMENT_ALARM_COLOR: usize = 0xe50;
const ELEMENT_ALARM_SCALE: usize = 0xe54;
const SPRITE_POS_X: usize = 0x58;
const SPRITE_POS_Y: usize = 0x5c;
const SPRITE_ROTATION: usize = 0x60;
const SPRITE_SCALE_X: usize = 0x68;
const SPRITE_SCALE_Y: usize = 0x6c;
const SPRITE_COLOR: usize = 0x118;

const CCU_BTN: &CStr = c"CCU_BTN";
const CCU_KNOB_L: &CStr = c"CCU_KNOB_L";
const CCU_KNOB_R: &CStr = c"CCU_KNOB_R";
const CCU_COUNT: &CStr = c"CCU_COUNT";
const PRELANDING_NAMES: [&[u8]; 2] = [b"PRELANDING_TXT", b"PRELANDING_OK"];
const BLACK_OVERLAY_SINGLETON: usize = 0x1_43a1_3b08;
const MAP_TARGET_TOOL: usize = 0x1_47fc_6fd7;
/// `CAMPAIGN_MAP` (`0x147fc6fd0`): the strategic map is up.
const CAMPAIGN_MAP: usize = 0x1_47fc_6fd0;

/// Whether the landing ship-selection screen is up.
static PRELANDING_UP: AtomicBool = AtomicBool::new(false);
/// Last counter value written to the native text element.
static COUNTER_VALUE: AtomicU32 = AtomicU32::new(u32::MAX);
/// One-shot build diagnostics.
static BUILD_LOGGED: AtomicBool = AtomicBool::new(false);
/// Frames of pressed button art left after a click.
static BUTTON_FLASH: AtomicI32 = AtomicI32::new(0);
/// Native button art state: 0 base, 1 hover, 2 pressed.
static BUTTON_ART_STATE: AtomicU32 = AtomicU32::new(0);
/// One-shot counter diagnostic.
static COUNTER_PROBE_LOGGED: AtomicBool = AtomicBool::new(false);

type NewFn = unsafe extern "win64" fn(usize) -> usize;
type CtorFn = unsafe extern "win64" fn(usize, u8) -> usize;
type ConfigureShellFn = unsafe extern "win64" fn(
    usize,
    *const c_char,
    f32,
    f32,
    f32,
    f32,
    *const c_char,
    *const c_char,
    *const c_char,
    *const c_char,
    *const c_char,
    f32,
);
type SetBackgroundFn = unsafe extern "win64" fn(usize, i32, *const c_char, f32, u8, i32) -> usize;
type LoadFn = unsafe extern "win64" fn(usize);
type AssignCStrFn = unsafe extern "win64" fn(usize, *const c_char) -> usize;
type FindGuiFn = unsafe extern "win64" fn(*const c_char) -> usize;
type SetSpriteAnimationFn = unsafe extern "win64" fn(usize, *const c_char, i32, u8, f32);

/// The mouse-cursor body, or zero while no cursor exists.
///
/// # Safety
/// Call on the game thread; the global link is a fixed Steam 1.163 address.
unsafe fn cursor_body() -> usize {
    read::<usize>(CURSOR_LINK + LINK_NODE)
}

/// Writes one 32-bit value into game memory after a readability check.
///
/// # Safety
/// `addr` must be inside a mapped, game-owned field; the check is only a page guard.
unsafe fn write_u32(addr: usize, value: u32) {
    if rd::<u32>(addr).is_some() {
        (addr as *mut u32).write_unaligned(value);
    }
}

/// Writes one float into game memory after a readability check.
///
/// # Safety
/// `addr` must be inside a mapped, game-owned field; the check is only a page guard.
unsafe fn write_f32(addr: usize, value: f32) {
    if rd::<u32>(addr).is_some() {
        (addr as *mut f32).write_unaligned(value);
    }
}

/// Return hook on `initializeFleetMapGui?`: builds the native controls once the cockpit exists.
pub(crate) unsafe fn install(session: &mut PatchSession) -> Result<(), String> {
    let mut build = Trampoline::new();
    build.preserved_call(
        build_native_controls as *const (),
        &[],
        &[],
        ReturnType::None,
    );
    build.bytes(&[0x41, 0x5f, 0x41, 0x5e, 0x41, 0x5d]); // pop r15; pop r14; pop r13
    build.relative_jump(INITIALIZE_RESUME);
    session
        .detour_trampoline(INITIALIZE_RETURN_SITE, INITIALIZE_RETURN_SIZE, build)
        .map(|_| ())
        .map_err(|error| error.to_string())?;

    let mut wheel = Trampoline::new();
    wheel.bytes(&[0x48, 0x83, 0xec, 0x08]); // sub rsp, 8
    wheel.preserved_call(on_wheel as *const (), &[], &[], ReturnType::Rax);
    wheel.bytes(&[0x48, 0x83, 0xc4, 0x08]); // add rsp, 8
    wheel.bytes(&[0x48, 0x85, 0xc0]); // test rax, rax
    wheel.bytes(&[0x74, 0x02]); // jz +2: run the original
    wheel.bytes(&[0xc3]); // ret: CCU consumed the wheel
    wheel.bytes(&[0x48, 0x8b, 0xc4]); // mov rax, rsp
    wheel.bytes(&[0x48, 0x89, 0x58, 0x08]); // mov [rax+8], rbx
    wheel.relative_jump(GUI_WHEEL_RESUME);
    session
        .detour_trampoline(GUI_WHEEL_HOOK, GUI_WHEEL_HOOK_SIZE, wheel)
        .map(|_| ())
        .map_err(|error| error.to_string())?;

    Ok(())
}

/// The return-hook callback. Failures are logged once and never unwind into the game.
unsafe extern "C" fn build_native_controls() {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        build_native_controls_inner()
    }))
    .is_err()
        && !BUILD_LOGGED.swap(true, Relaxed)
    {
        log::warn!("CCU: panic caught while building native map controls");
    }
}

unsafe fn build_native_controls_inner() {
    match build_controls() {
        Ok(()) => {
            if !BUILD_LOGGED.swap(true, Relaxed) {
                log::info!("CCU: native MAPMODE_FLEET controls built");
            }
        }
        Err(error) => {
            if !BUILD_LOGGED.swap(true, Relaxed) {
                log::warn!("CCU: native controls not built: {error}");
            }
        }
    }
}

/// Finds an active child by guid.
unsafe fn find_active(guid: &CStr) -> usize {
    let find: FindGuiFn = std::mem::transmute(FIND_GUI_ELEMENT);
    let element = find(guid.as_ptr());
    if element != 0 && rd::<i32>(element + ELEMENT_ACTIVE).is_some_and(|state| state >= 2) {
        element
    } else {
        0
    }
}

/// Creates one native `Gui` child and attaches it to the fleet panel.
unsafe fn create_control(
    panel: usize,
    guid: &CStr,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    text: &CStr,
    font: &CStr,
) -> Result<usize, String> {
    let new: NewFn = std::mem::transmute(NEW);
    let memory = new(0xe70);
    if !plausible(memory) {
        return Err("New(0xe70) returned null".into());
    }
    let constructor: CtorFn = std::mem::transmute(GUI_DEFAULT_CTOR);
    let child = constructor(memory, 0);
    if !plausible(child) {
        return Err("GUI_DefaultConstructor returned null".into());
    }
    let vtable = rd::<usize>(panel).ok_or("panel vtable unreadable")?;
    let add_slot = rd::<usize>(vtable + NODE_ADD_SLOT).ok_or("Node::add unreadable")?;
    let add: unsafe extern "win64" fn(usize, usize, usize, usize) = std::mem::transmute(add_slot);
    add(panel, child, 0, 0);

    let empty = c"";
    let configure: ConfigureShellFn = std::mem::transmute(GUI_CONFIGURE_SHELL);
    configure(
        child,
        guid.as_ptr(),
        x,
        y,
        width,
        height,
        text.as_ptr(),
        empty.as_ptr(),
        empty.as_ptr(),
        empty.as_ptr(),
        font.as_ptr(),
        1.0,
    );
    Ok(child)
}

/// Appends one sprite to the child.
unsafe fn add_sprite(child: usize, name: &CStr) -> usize {
    let set_background: SetBackgroundFn = std::mem::transmute(SET_BACKGROUND);
    set_background(child, 0, name.as_ptr(), -1.0, 0, -1)
}

/// Loads the child media and clears the default backname strings.
unsafe fn load_and_reset(child: usize) {
    let load: LoadFn = std::mem::transmute(GUI_LOAD);
    let reset: LoadFn = std::mem::transmute(RESET_GUI_STRINGS);
    load(child);
    reset(child);
}

/// Writes the interaction flags and final stage layer.
unsafe fn set_flags(child: usize, stage: u32, clickable: u32, focusable: u32, wheelable: u32) {
    write_u32(child + ELEMENT_STAGE, stage);
    write_u32(child + ELEMENT_CLICKABLE, clickable);
    write_u32(child + ELEMENT_CHECKABLE, 0);
    write_u32(child + ELEMENT_TEXTABLE, 0);
    write_u32(child + ELEMENT_FOCUSABLE, focusable);
    write_u32(child + ELEMENT_WHEELABLE, wheelable);
    write_f32(child + ELEMENT_OPACITY, 1.0);
}

/// Builds the button, two knobs and the counter as native `MAPMODE_FLEET` children.
unsafe fn build_controls() -> Result<(), String> {
    let panel = read::<usize>(FLEET_PANEL_LINK + LINK_NODE);
    if !plausible(panel) {
        return Err("MAPMODE_FLEET link is null".into());
    }
    let half_x = read::<f32>(SCREEN_HALF_X);
    let half_y = read::<f32>(SCREEN_HALF_Y);
    let base_x = rd::<f32>(panel + PANEL_BASE_X)
        .filter(|value| value.is_finite())
        .or_else(|| rd::<f32>(panel + POSITION_X))
        .unwrap_or(0.0);
    let base_y = rd::<f32>(panel + PANEL_BASE_Y)
        .filter(|value| value.is_finite())
        .or_else(|| rd::<f32>(panel + POSITION_Y))
        .unwrap_or(0.0);
    let empty = c"";

    if find_active(CCU_BTN) == 0 {
        let x = BUTTON_CENTER[0] - half_x - base_x;
        let y = BUTTON_CENTER[1] - half_y - base_y;
        let child = create_control(
            panel,
            CCU_BTN,
            x,
            y,
            BUTTON_SIZE[0],
            BUTTON_SIZE[1],
            empty,
            DEFAULT_FONT,
        )?;
        add_sprite(child, BUTTON);
        load_and_reset(child);
        set_flags(child, 2, 1, 1, 0);
        BUTTON_ART_STATE.store(0, Relaxed);
        BUTTON_FLASH.store(0, Relaxed);
    }

    for (index, guid) in [CCU_KNOB_L, CCU_KNOB_R].iter().enumerate() {
        if find_active(guid) != 0 {
            continue;
        }
        let x = KNOB_CENTERS[index][0] - half_x - base_x;
        let y = KNOB_CENTERS[index][1] - half_y - base_y;
        let child = create_control(panel, guid, x, y, 40.0, 41.0, empty, DEFAULT_FONT)?;
        let shadow = add_sprite(child, KNOB_SHADOW);
        let knob = add_sprite(child, KNOB);
        load_and_reset(child);
        for (sprite, offset) in [(shadow, SHADOW_OFFSET), (knob, [0.0, 0.0])] {
            if !plausible(sprite) {
                continue;
            }
            write_f32(sprite + SPRITE_POS_X, offset[0]);
            write_f32(sprite + SPRITE_POS_Y, offset[1]);
            write_f32(sprite + SPRITE_SCALE_X, KNOB_SCALE);
            write_f32(sprite + SPRITE_SCALE_Y, KNOB_SCALE);
        }
        set_flags(child, 2, 1, 1, 1);
    }

    if find_active(CCU_COUNT) == 0 {
        let x = COUNTER_CENTER[0] - half_x - base_x;
        let y = COUNTER_CENTER[1] + COUNTER_SIZE[1] * 0.5 - half_y - base_y;
        let child = create_control(
            panel,
            CCU_COUNT,
            x,
            y,
            COUNTER_SIZE[0],
            COUNTER_SIZE[1],
            empty,
            COUNTER_FONT_NAME,
        )?;
        // The shell icon is an ordinary sprite of the counter element, so the sprite pass draws it
        // with the panel. `radio_20` and the icon reproduce the pre-v0.3.64 counter exactly.
        let icon = add_sprite(child, COUNTER_ICON);
        load_and_reset(child);
        if plausible(icon) {
            write_f32(icon + SPRITE_POS_X, COUNTER_ICON_OFFSET[0]);
            write_f32(icon + SPRITE_POS_Y, COUNTER_ICON_OFFSET[1]);
            write_f32(icon + SPRITE_SCALE_X, COUNTER_ICON_SCALE);
            write_f32(icon + SPRITE_SCALE_Y, COUNTER_ICON_SCALE);
            for (index, value) in COUNTER_ICON_TINT.iter().enumerate() {
                write_f32(icon + SPRITE_COLOR + index * 4, *value);
            }
        }
        // `Body_UpdateHudMarkers` gives every body with opacity > 0 and the ready flag +0x910 a
        // type-1 marker, whose renderer (`Hud_MarkerType1Render` `0x1402e1140`) calls the GUI
        // draw virtual `+0x238`; `Gui_Draw` (`0x140166420`) draws `text` with `fontname` and
        // `fontcolor`. No `meta` (`+0x1c0`) change is needed for that path.
        let assign: AssignCStrFn = std::mem::transmute(ASSIGN_CSTR);
        assign(child + ELEMENT_FONTNAME, COUNTER_FONT_NAME.as_ptr());
        write_u32(child + ELEMENT_FONTCOLOR, COUNTER_FONT_COLOR);
        write_u32(child + ELEMENT_FONTBLEND, COUNTER_FONT_BLEND);
        write_u32(child + ELEMENT_ALIGN, 2);
        set_flags(child, 3, 0, 0, 0);
        COUNTER_VALUE.store(u32::MAX, Relaxed);
        update_counter_text();
        if !COUNTER_PROBE_LOGGED.swap(true, Relaxed) {
            let begin = rd::<usize>(child + ELEMENT_SPRITES_BEGIN).unwrap_or(0);
            let end = rd::<usize>(child + ELEMENT_SPRITES_END).unwrap_or(0);
            log::info!(
                "CCU: counter probe meta={:#x} code={:#x} stage={:?} ready={:?} opacity={:?} computed={:?} screen=({:?},{:?}) text_len={:?} font_len={:?} sprites={}",
                rd::<u64>(child + 0x1c0).unwrap_or(0),
                rd::<u32>(child + 0x28).unwrap_or(0),
                rd::<i32>(child + ELEMENT_STAGE),
                rd::<u8>(child + 0x910),
                rd::<f32>(child + ELEMENT_OPACITY),
                rd::<f32>(child + ELEMENT_COMPUTED_OPACITY),
                rd::<f32>(child + ELEMENT_SCREEN_X),
                rd::<f32>(child + ELEMENT_SCREEN_Y),
                rd::<usize>(child + ELEMENT_TEXT + 0x10),
                rd::<usize>(child + ELEMENT_FONTNAME + 0x10),
                if begin != 0 && end > begin { (end - begin) / 8 } else { 0 }
            );
        }
    }

    if find_active(LAMP_GUID) == 0 {
        let x = LAMP_CENTER[0] - half_x - base_x;
        let y = LAMP_CENTER[1] - half_y - base_y;
        let child = create_control(
            panel,
            LAMP_GUID,
            x,
            y,
            LAMP_SIZE[0],
            LAMP_SIZE[1],
            empty,
            DEFAULT_FONT,
        )?;
        // No sprite: the type-1 marker still calls Gui_Draw on this body, which reaches
        // Gui_DrawFlashOverlay and submits the game's radar_dot lamp quad. Match the missile
        // switch field set: orange, zero offset, zero alarm speed (no decay), unit scale.
        load_and_reset(child);
        set_flags(child, 2, 0, 0, 0);
        write_f32(child + ELEMENT_ALARM_POS_X, 0.0);
        write_f32(child + ELEMENT_ALARM_POS_Y, 0.0);
        write_f32(child + ELEMENT_ALARM_SPEED, 0.0);
        write_u32(child + ELEMENT_ALARM_COLOR, LAMP_ALARM_COLOR);
        write_f32(child + ELEMENT_ALARM_SCALE, 1.0);
        write_f32(child + ELEMENT_ALARM, 0.0);
    }
    Ok(())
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

// --- the native wheel virtual ----------------------------------------------------------------

/// `GUI_WheelFunc` (`0x140159440`): the shared wheel body behind the GUI wheel virtual
/// `Radio_HandlePanelClick` (`0x14012ee40`, vtable `+0x2b0`). It receives the highlighted element
/// in RDX and the wheel delta in XMM2. `SomethingInputTask` (`0x14018e486`) reads that delta from
/// `InputTask+0x90`, where the raw-input handler has already divided the Win32 `usButtonData` by
/// 120, so the delta is ±1 per notch. The vanilla knobs divide `delta * mouseWheel` by 20
/// (`RADIO_BEARING_SWITCH`), 15 (`MAPMODE_RADAR_BEARING`) or 30 (`MAPMODE_IRST_BEARING`); CCU
/// keeps its own `/10` feel.
const GUI_WHEEL_FUNC: usize = 0x1_4015_9440;
/// Hook point after the function's own `test rdx,rdx; jz` null guard: `mov rax,rsp` and
/// `mov [rax+8],rbx` (7 bytes), which the trampoline replays. The site is reached from the only
/// code caller, `Radio_HandlePanelClick`, which already dereferenced the element.
const GUI_WHEEL_HOOK: usize = GUI_WHEEL_FUNC + 9;
const GUI_WHEEL_HOOK_SIZE: usize = 7;
/// `push rbp`, the instruction after the two replayed bytes.
const GUI_WHEEL_RESUME: usize = 0x1_4015_9450;

/// Rotation of each knob in radians, indexed like `KNOB_CENTERS`.
static KNOB_ANGLE: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
/// One-shot diagnostic for the native wheel path.
static WHEEL_PROBE_LOGGED: AtomicBool = AtomicBool::new(false);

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

/// `GUI_WheelFunc` entry hook. Matches the two CCU knobs, turns the native angle and the shelling
/// amount, plays the vanilla `switch_on` tick and updates the counter text, then returns non-zero
/// so the trampoline skips the rest of the game function and the wheel event stays swallowed.
///
/// # Safety
/// Called by the trampoline on the input/game thread with the wheeled element in RDX and the wheel
/// delta in XMM2. It must not unwind into the game.
unsafe extern "C" fn on_wheel(context: usize, element: usize, delta: f32) -> u64 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        on_wheel_inner(context, element, delta)
    }))
    .unwrap_or(0)
}

unsafe fn on_wheel_inner(_context: usize, element: usize, delta: f32) -> u64 {
    if element == 0 || !delta.is_finite() || delta == 0.0 {
        return 0;
    }
    let index = if element == find_active(CCU_KNOB_L) {
        0
    } else if element == find_active(CCU_KNOB_R) {
        1
    } else {
        return 0;
    };
    if !WHEEL_PROBE_LOGGED.swap(true, Relaxed) {
        log::info!("CCU: native wheel reached knob {index}");
    }
    let sensitivity: f32 = read(MOUSE_WHEEL);
    if !sensitivity.is_finite() {
        return 1;
    }
    turn(index, delta * sensitivity / KNOB_WHEEL_DIVISOR);
    play_sfx(KNOB_SFX, KNOB_SFX_VOLUME, KNOB_SFX_PITCH);
    let steps = delta.round() as i32;
    if steps != 0 {
        adjust(index, steps);
    }
    apply_knob_angles();
    update_counter_text();
    1
}

/// Turns one knob by `delta` radians, wrapping the way the native panels do.
///
/// # Safety
/// Call on the game thread with the native sound system live.
unsafe fn turn(index: usize, delta: f32) {
    if !delta.is_finite() || delta == 0.0 {
        return;
    }
    let current = f32::from_bits(KNOB_ANGLE[index].load(Relaxed));
    KNOB_ANGLE[index].store(wrap_angle(current + delta).to_bits(), Relaxed);
}

/// One adjustment of a knob: `steps` steps of that knob's own shell count. The shelling side decides
/// whether the amount is being dialled in at all, so a knob outside an open selection only turns.
///
/// # Safety
/// Call on the game thread with the campaign map live.
unsafe fn adjust(index: usize, steps: i32) {
    crate::shelling::adjust_rounds(steps, KNOB_STEP_SHELLS[index]);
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
/// `Body_UpdateRenderTransform`, and M11 (`0x14030dae4`) sits between the two loops and before the
/// pass. CCU no longer draws in that seam; the helper is retained as the verified reference for
/// the shade test.
///
/// # Safety
/// Call on the game thread with the native GUI live.
#[expect(
    dead_code,
    reason = "kept as the verified 1.163 shade-test reference; the native controls no longer gate input on it"
)]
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
    let mut panel = 0;
    let mut prelanding = false;
    for &element in &scan.elements {
        if rd::<i32>(element + ELEMENT_ACTIVE).is_none_or(|state| state < 2) {
            continue;
        }
        if identifier_is(element + gui::GUI_NAME, SHAKE_PANEL) {
            panel = element;
        }
        if PRELANDING_NAMES
            .iter()
            .any(|name| identifier_is(element + gui::GUI_NAME, name))
        {
            prelanding = true;
        }
    }
    if scan.complete || panel != 0 {
        SHAKE_PANEL_ELEMENT.store(panel, Relaxed);
    }
    if !prelanding {
        if let Some(black) = rd::<usize>(BLACK_OVERLAY_SINGLETON) {
            if black != 0
                && rd::<i32>(black + ELEMENT_ACTIVE).is_some_and(|state| state >= 2)
                && rd::<i32>(black + ELEMENT_STAGE) == Some(0x44)
                && rd::<f32>(black + ELEMENT_OPACITY).is_some_and(|opacity| opacity > 0.0)
            {
                prelanding = true;
            }
        }
    }
    if scan.complete {
        PRELANDING_UP.store(prelanding, Relaxed);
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

const TARGET_SCREEN_X: usize = 0x1_4807_5ce8;
const TARGET_SCREEN_Y: usize = 0x1_4807_5cec;
const FAST_SHAKE_X: usize = 0x1_4807_5cf0;
const FAST_SHAKE_Y: usize = 0x1_4807_5cf4;
const SLOW_SHAKE_X: usize = 0x1_4807_5cf8;
const SLOW_SHAKE_Y: usize = 0x1_4807_5cfc;
const NATIVE_SHAKE_CACHED_X: usize = 0x1_43a2_c5e8;
const NATIVE_SHAKE_CACHED_Y: usize = 0x1_43a2_c5ec;
const MAP_ZOOM_LEVEL: usize = 0x1_403c_11c4;
const SHAKEN_PANELS: [(&[u8], f32); 9] = [
    (b"MAPMODE_RADAR_PNL", 1.0 / 1.5),
    (b"MAPMODE_IRST", 1.0 / 1.5),
    (b"MAPMODE_ELINT_PNL", 1.0 / 1.7),
    (b"MAPMODE_FLEET", 0.5),
    (b"MAPMODE_CARGO_PANEL", 0.5),
    (b"MAPMODE_INSTRUMENTS", 0.5),
    (b"MAPMODE_WIRES", 0.5),
    (b"MAPMODE_CARGO_OVER", 0.5),
    (b"MAPMODE_RADIO_HANDSET", 1.0),
];
static NATIVE_FLEET_PANEL_SHAKE: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
/// User-selected strength multiplier for the lanyard shockwave.
static SHAKE_SCALE_BITS: AtomicU32 = AtomicU32::new(1.0f32.to_bits());

/// Sets the lanyard shockwave strength from the `shake` config choice: `off` (0x), `low` (1x),
/// `high` (3x) or `on` (10x). Backward-compatible config aliases map onto those choices:
/// `noshake`/`no shake` -> `off`, `standard` -> `low`, `strong` -> `high` (3x), and the legacy
/// 10x label -> `on`. Returns `false` for an unknown value and leaves the current strength
/// unchanged.
pub(crate) fn set_shake_mode(mode: &str) -> bool {
    let scale: f32 = match mode.trim().to_ascii_lowercase().as_str() {
        "off" | "noshake" | "no shake" => 0.0,
        "low" | "standard" => 1.0,
        "high" | "strong" => 3.0,
        "on" | "smack my bitch up" | "smack_my_bitch_up" => 10.0,
        _ => return false,
    };
    SHAKE_SCALE_BITS.store(scale.to_bits(), Relaxed);
    log::info!("CCU: shake mode set to '{mode}' (x{scale})");
    true
}
/// Diagnostic snapshot: log panel/button coordinates and shake inputs whenever they change.
static DIAG_SAMPLE: Mutex<Option<(Instant, [u32; 33])>> = Mutex::new(None);
const NATIVE_SHAKE_BURST_SECONDS: f32 = 0.45;
const NATIVE_SHAKE_BURST_SCALE: f32 = 0.18;
const SLOW_SHAKE_SOURCE_GAIN: f32 = 1.5;
const SLOW_SHAKE_SOURCE_DECAY: f32 = 0.95;
const SLOW_SHAKE_DECAY: f32 = 0.99;
const SLOW_SHAKE_MAX: f32 = 100.0;

#[derive(Clone, Copy)]
struct NativeShakeBurst {
    start: Instant,
    duration: f32,
    strength: f32,
}

/// Render-seam simulation of the native map-mode panel shake. It follows the native math exactly:
/// random `FAST_SHAKE` impulses decay by `x - 1.2x` per frame, `target = ZOOM*TARGET_SCREEN + 10*FAST_SHAKE`,
/// `cached += 0.1*delta`, panel offset = `delta/sqrt(|delta|) * factor`. Running it at the map frame
/// seam guarantees the panels are moved before they are drawn and avoids depending on the native
/// `Gui_ApplyMapModePanelShake` call path.
struct PanelShakeSim {
    fast: [f32; 2],
    cached: Option<[f32; 2]>,
    burst: Option<NativeShakeBurst>,
    pending: [f32; 2],
    slow_source: [f32; 2],
    slow: [f32; 2],
    last_log: Option<Instant>,
}

impl PanelShakeSim {
    const fn new() -> Self {
        Self {
            fast: [0.0; 2],
            cached: None,
            burst: None,
            pending: [0.0; 2],
            slow_source: [0.0; 2],
            slow: [0.0; 2],
            last_log: None,
        }
    }
}

static PANEL_SHAKE_SIM: Mutex<PanelShakeSim> = Mutex::new(PanelShakeSim::new());

/// Adds a native explosion-style shake: a strong random-direction `FAST_SHAKE` impulse plus a
/// decaying directional slow-shake source (like `Body_Explode`/missile impact) and a short
/// random rumble burst. `slow_direction` is the screen-space direction the shock pushes the view.
///
/// # Safety
/// Call on the game thread during the live campaign map; writes only the fixed 1.163 shake
/// globals after page-checked reads.
pub(crate) unsafe fn add_cockpit_shake(strength: f32, slow_direction: [f32; 2]) {
    if !strength.is_finite() || strength <= 0.0 {
        return;
    }
    let angle = crate::time::pick(360) as f32 * (std::f32::consts::TAU / 360.0);
    let impulse = [angle.cos() * strength, angle.sin() * strength];
    let slow_source = if slow_direction.iter().all(|value| value.is_finite()) {
        [
            slow_direction[0] * SLOW_SHAKE_SOURCE_GAIN,
            slow_direction[1] * SLOW_SHAKE_SOURCE_GAIN,
        ]
    } else {
        [0.0, 0.0]
    };
    let now = Instant::now();
    if let Ok(mut sim) = PANEL_SHAKE_SIM.try_lock() {
        sim.pending[0] += impulse[0];
        sim.pending[1] += impulse[1];
        sim.slow_source[0] += slow_source[0];
        sim.slow_source[1] += slow_source[1];
        sim.burst = Some(NativeShakeBurst {
            start: now,
            duration: NATIVE_SHAKE_BURST_SECONDS,
            strength: strength * NATIVE_SHAKE_BURST_SCALE,
        });
    }
    log::info!(
        "CCU: impact shake impulse={:.0} slow=({:.2},{:.2}) burst={:.1} for {:.2}s (GUI panels only)",
        strength,
        slow_source[0],
        slow_source[1],
        strength * NATIVE_SHAKE_BURST_SCALE,
        NATIVE_SHAKE_BURST_SECONDS
    );
}

/// The native panel shake `Gui_ApplyMapModePanelShake` applied to `MAPMODE_FLEET` this frame.
pub(crate) fn fleet_panel_native_shake() -> [f32; 2] {
    [
        f32::from_bits(NATIVE_FLEET_PANEL_SHAKE[0].load(Relaxed)),
        f32::from_bits(NATIVE_FLEET_PANEL_SHAKE[1].load(Relaxed)),
    ]
}

/// Aligns CCU's scaled native sprites (both knobs and the shell icon) with the pixel-snap grid of
/// `MAPMODE_FLEET`'s own art. The panel's unit-scale sprites are floored to whole pixels by
/// `Sprite_PrepareRenderQuad` (`0x1402e02c0`), while a scaled sprite fails its `finalScale == 1`
/// snap check and is drawn at the exact fractional screen position. Add the panel's subpixel
/// snap correction to the knob child bodies and the counter icon sprite offset so they step in
/// lockstep with the panel art instead of sliding subpixel against it during pan shake.
///
/// # Safety
/// Call on the game thread with the live strategic-map GUI list; only writes CCU-owned child
/// bodies and the CCU counter's icon sprite after page-checked reads.
unsafe fn align_scaled_controls_to_panel_snap(panel: usize, panel_offset: [f32; 2]) {
    if !(panel_offset[0].is_finite() && panel_offset[1].is_finite()) {
        return;
    }
    let snapped_x = (panel_offset[0] + 0.5).floor();
    let snapped_y = panel_offset[1].floor();
    let correction = [snapped_x - panel_offset[0], snapped_y - panel_offset[1]];
    if !(correction[0].is_finite() && correction[1].is_finite()) {
        return;
    }
    let half_x = read::<f32>(SCREEN_HALF_X);
    let half_y = read::<f32>(SCREEN_HALF_Y);
    let base_x = rd::<f32>(panel + PANEL_BASE_X).unwrap_or(0.0);
    let base_y = rd::<f32>(panel + PANEL_BASE_Y).unwrap_or(0.0);
    if !(half_x.is_finite() && half_y.is_finite() && base_x.is_finite() && base_y.is_finite()) {
        return;
    }
    for (index, guid) in [CCU_KNOB_L, CCU_KNOB_R].iter().enumerate() {
        let knob = find_active(guid);
        if knob == 0 {
            continue;
        }
        let base_local_x = KNOB_CENTERS[index][0] - half_x - base_x;
        let base_local_y = KNOB_CENTERS[index][1] - half_y - base_y;
        write_f32(knob + POSITION_X, base_local_x + correction[0]);
        write_f32(knob + POSITION_Y, base_local_y + correction[1]);
    }
    let counter = find_active(CCU_COUNT);
    if counter != 0 {
        if let Some(icon) = rd::<usize>(counter + ELEMENT_SPRITES_BEGIN)
            .filter(|&begin| begin != 0)
            .and_then(|begin| rd::<usize>(begin))
            .filter(|&icon| plausible(icon))
        {
            write_f32(icon + SPRITE_POS_X, COUNTER_ICON_OFFSET[0] + correction[0]);
            write_f32(icon + SPRITE_POS_Y, COUNTER_ICON_OFFSET[1] + correction[1]);
        }
    }
}

/// Applies the simulated native map-mode panel shake directly at the map render seam, before the
/// cockpit panels are drawn, using each panel's stored base position. Called once per rendered
/// campaign frame from `shelling::on_map_frame`.
///
/// # Safety
/// Call on the game thread at the Steam 1.163 map render seam.
pub(crate) unsafe fn apply_panel_shake_at_render() {
    if rd::<u8>(CAMPAIGN_MAP).unwrap_or(0) == 0 {
        if let Ok(mut sim) = PANEL_SHAKE_SIM.try_lock() {
            sim.fast = [0.0; 2];
            sim.cached = None;
            sim.burst = None;
            sim.pending = [0.0; 2];
            sim.slow_source = [0.0; 2];
            sim.slow = [0.0; 2];
        }
        NATIVE_FLEET_PANEL_SHAKE[0].store(0, Relaxed);
        NATIVE_FLEET_PANEL_SHAKE[1].store(0, Relaxed);
        return;
    }
    let now = Instant::now();
    let (shake, log) = {
        let Ok(mut sim) = PANEL_SHAKE_SIM.try_lock() else {
            return;
        };
        if let Some(burst) = sim.burst {
            let elapsed = burst.start.elapsed().as_secs_f32();
            if elapsed >= burst.duration {
                sim.burst = None;
            } else {
                let remaining = (1.0 - elapsed / burst.duration).clamp(0.0, 1.0);
                let fraction = 0.35 + 0.65 * (crate::time::pick(100) as f32 / 100.0);
                let amplitude = burst.strength * remaining * fraction;
                let angle = crate::time::pick(360) as f32 * (std::f32::consts::TAU / 360.0);
                sim.pending[0] += angle.cos() * amplitude;
                sim.pending[1] += angle.sin() * amplitude;
            }
        }
        // Native UpdateZoom decay: FAST_SHAKE -= FAST_SHAKE * 1.2  (i.e. * -0.2).
        sim.fast[0] = (sim.fast[0] + sim.pending[0]) * -0.2;
        sim.fast[1] = (sim.fast[1] + sim.pending[1]) * -0.2;
        sim.pending = [0.0; 2];
        // Native UpdateZoom slow shake: source *= 0.95; slow = (slow + source) * 0.99,
        // clamped to length 100.
        sim.slow_source[0] *= SLOW_SHAKE_SOURCE_DECAY;
        sim.slow_source[1] *= SLOW_SHAKE_SOURCE_DECAY;
        sim.slow[0] = (sim.slow[0] + sim.slow_source[0]) * SLOW_SHAKE_DECAY;
        sim.slow[1] = (sim.slow[1] + sim.slow_source[1]) * SLOW_SHAKE_DECAY;
        let slow_len = (sim.slow[0] * sim.slow[0] + sim.slow[1] * sim.slow[1]).sqrt();
        if slow_len.is_finite() && slow_len > SLOW_SHAKE_MAX {
            let scale = SLOW_SHAKE_MAX / slow_len;
            sim.slow[0] *= scale;
            sim.slow[1] *= scale;
        }
        let zoom = rd::<f32>(MAP_ZOOM_LEVEL).unwrap_or(1.0);
        let target_x = rd::<f32>(TARGET_SCREEN_X).unwrap_or(0.0);
        let target_y = rd::<f32>(TARGET_SCREEN_Y).unwrap_or(0.0);
        if !(zoom.is_finite() && target_x.is_finite() && target_y.is_finite()) {
            return;
        }
        // Apply the configurable artillery multiplier only to the lanyard's fast shake impulse.
        // The directional slow shove stays at its normal decay so amplified modes snap back as a
        // violent shake instead of leaving the cockpit displaced for seconds. Camera panning
        // (`TARGET_SCREEN`) and native gameplay shake also stay at their normal 1x strength.
        let scale = f32::from_bits(SHAKE_SCALE_BITS.load(Relaxed));
        let target = [
            zoom * target_x + sim.fast[0] * scale * 10.0,
            zoom * target_y + sim.fast[1] * scale * 10.0,
        ];
        let previous = sim.cached.unwrap_or(target);
        let delta = [target[0] - previous[0], target[1] - previous[1]];
        sim.cached = Some([previous[0] + delta[0] * 0.1, previous[1] + delta[1] * 0.1]);
        let length_sq = delta[0] * delta[0] + delta[1] * delta[1];
        let length = if length_sq > 0.0 {
            length_sq.sqrt()
        } else {
            0.0
        };
        let shake = if length.is_finite() && length > 0.0001 {
            [
                (delta[0] / length) * length.sqrt(),
                (delta[1] / length) * length.sqrt(),
            ]
        } else {
            [0.0; 2]
        };
        let combined = [shake[0] + sim.slow[0], shake[1] + sim.slow[1]];
        let log = if (length > 0.5 || sim.slow_source.iter().any(|v| v.abs() > 0.01))
            && sim
                .last_log
                .is_none_or(|last| now.duration_since(last).as_millis() >= 200)
        {
            sim.last_log = Some(now);
            Some((sim.fast, delta, combined, sim.slow))
        } else {
            None
        };
        (combined, log)
    };
    if let Some((fast, delta, shake, slow)) = log {
        log::info!(
            "CCU: panel shake fast=({:.1},{:.1}) delta=({:.1},{:.1}) vector=({:.1},{:.1}) slow=({:.1},{:.1})",
            fast[0],
            fast[1],
            delta[0],
            delta[1],
            shake[0],
            shake[1],
            slow[0],
            slow[1]
        );
    }
    let Some(head) = rd::<usize>(gui::GUI_LIST) else {
        return;
    };
    if head == 0 {
        return;
    }
    let count = rd::<usize>(gui::GUI_COUNT).unwrap_or(0);
    let limit = count.saturating_add(16).clamp(256, 4096);
    let Some(mut node) = rd::<usize>(head) else {
        return;
    };
    let mut fleet_offset = [0.0f32; 2];
    let mut fleet_panel = 0usize;
    for _ in 0..limit {
        if node == head {
            break;
        }
        let Some(next) = rd::<usize>(node) else {
            break;
        };
        let Some(element) = rd::<usize>(node + 0x10) else {
            break;
        };
        if element != 0 && rd::<i32>(element + ELEMENT_ACTIVE).is_some_and(|state| state >= 2) {
            let name = element + gui::GUI_NAME;
            if let Some(&(panel_name, factor)) = SHAKEN_PANELS
                .iter()
                .find(|&&(expected, _)| identifier_is(name, expected))
            {
                let offset_x = shake[0] * factor;
                let offset_y = shake[1] * factor;
                let current_x = rd::<f32>(element + POSITION_X).unwrap_or(0.0);
                let current_y = rd::<f32>(element + POSITION_Y).unwrap_or(0.0);
                let base_x = rd::<f32>(element + PANEL_BASE_X)
                    .filter(|value| value.is_finite())
                    .unwrap_or(current_x);
                let base_y = rd::<f32>(element + PANEL_BASE_Y)
                    .filter(|value| value.is_finite())
                    .unwrap_or(current_y);
                write_f32(element + POSITION_X, base_x + offset_x);
                write_f32(element + POSITION_Y, base_y + offset_y);
                if panel_name == b"MAPMODE_FLEET" {
                    fleet_panel = element;
                    fleet_offset = [offset_x, offset_y];
                }
            }
        }
        node = next;
    }
    NATIVE_FLEET_PANEL_SHAKE[0].store(fleet_offset[0].to_bits(), Relaxed);
    NATIVE_FLEET_PANEL_SHAKE[1].store(fleet_offset[1].to_bits(), Relaxed);
    if fleet_panel != 0 {
        align_scaled_controls_to_panel_snap(fleet_panel, fleet_offset);
    }
    log_panel_diag("render");
}

/// Debug-build diagnostic for the live `MAPMODE_FLEET` panel and `CCU_BTN` transforms plus shake
/// inputs. Short-circuits before any memory reads or GUI scans in release builds, and logs at
/// `debug` level when enabled in debug builds (throttled to ~60 Hz, 500 ms keepalive).
unsafe fn log_panel_diag(context: &str) {
    if !cfg!(debug_assertions) {
        return;
    }
    if rd::<u8>(CAMPAIGN_MAP).unwrap_or(0) == 0 {
        return;
    }
    let panel = read::<usize>(FLEET_PANEL_LINK + LINK_NODE);
    let panel = if plausible(panel) { panel } else { 0 };
    let button = find_active(CCU_BTN);
    let f = |addr: usize| rd::<f32>(addr).unwrap_or(f32::NAN);
    let fleet = fleet_panel_native_shake();
    let inst = panel_shake();
    let values = [
        f(TARGET_SCREEN_X),
        f(TARGET_SCREEN_Y),
        f(MAP_ZOOM_LEVEL),
        f(FAST_SHAKE_X),
        f(FAST_SHAKE_Y),
        f(SLOW_SHAKE_X),
        f(SLOW_SHAKE_Y),
        f(NATIVE_SHAKE_CACHED_X),
        f(NATIVE_SHAKE_CACHED_Y),
        if panel != 0 {
            f(panel + POSITION_X)
        } else {
            f32::NAN
        },
        if panel != 0 {
            f(panel + POSITION_Y)
        } else {
            f32::NAN
        },
        if panel != 0 {
            f(panel + PANEL_BASE_X)
        } else {
            f32::NAN
        },
        if panel != 0 {
            f(panel + PANEL_BASE_Y)
        } else {
            f32::NAN
        },
        if panel != 0 {
            f(panel + ELEMENT_SCREEN_X)
        } else {
            f32::NAN
        },
        if panel != 0 {
            f(panel + ELEMENT_SCREEN_Y)
        } else {
            f32::NAN
        },
        if panel != 0 {
            f(panel + ELEMENT_WORLD_X)
        } else {
            f32::NAN
        },
        if panel != 0 {
            f(panel + ELEMENT_WORLD_Y)
        } else {
            f32::NAN
        },
        if button != 0 {
            f(button + POSITION_X)
        } else {
            f32::NAN
        },
        if button != 0 {
            f(button + POSITION_Y)
        } else {
            f32::NAN
        },
        if button != 0 {
            f(button + ELEMENT_SCREEN_X)
        } else {
            f32::NAN
        },
        if button != 0 {
            f(button + ELEMENT_SCREEN_Y)
        } else {
            f32::NAN
        },
        if button != 0 {
            f(button + ELEMENT_WORLD_X)
        } else {
            f32::NAN
        },
        if button != 0 {
            f(button + ELEMENT_WORLD_Y)
        } else {
            f32::NAN
        },
        fleet[0],
        fleet[1],
        inst[0],
        inst[1],
    ];
    let byte = |addr: usize| rd::<u8>(addr).map_or(u32::MAX, u32::from);
    let flags = [
        if panel != 0 {
            byte(panel + ELEMENT_SHAKE_ENABLED)
        } else {
            u32::MAX
        },
        if button != 0 {
            byte(button + ELEMENT_SHAKE_ENABLED)
        } else {
            u32::MAX
        },
        if panel != 0 {
            byte(panel + ELEMENT_GUI)
        } else {
            u32::MAX
        },
        if button != 0 {
            byte(button + ELEMENT_GUI)
        } else {
            u32::MAX
        },
        if panel != 0 {
            byte(panel + ELEMENT_SCALABLE)
        } else {
            u32::MAX
        },
        if button != 0 {
            byte(button + ELEMENT_SCALABLE)
        } else {
            u32::MAX
        },
    ];
    let key: [u32; 33] = std::array::from_fn(|i| {
        if i < values.len() {
            values[i].to_bits()
        } else {
            flags[i - values.len()]
        }
    });
    let now = Instant::now();
    let Ok(mut last) = DIAG_SAMPLE.try_lock() else {
        return;
    };
    if let Some((last_time, last_key)) = *last {
        let elapsed = now.duration_since(last_time);
        if last_key == key {
            if elapsed.as_millis() < 500 {
                return;
            }
        } else if elapsed.as_millis() < 12 {
            return;
        }
    }
    *last = Some((now, key));
    drop(last);
    let v = values;
    log::debug!(
        "CCU diag {context}: target=({:.2},{:.2}) zoom={:.4} fast=({:.3},{:.3}) slow=({:.3},{:.3}) native_cached=({:.2},{:.2}) fleet_off=({:.2},{:.2}) inst_shake=({:.2},{:.2}) panel pos=({:.2},{:.2}) base=({:.2},{:.2}) screen=({:.2},{:.2}) world=({:.2},{:.2}) btn pos=({:.2},{:.2}) screen=({:.2},{:.2}) world=({:.2},{:.2}) flags panel[shake={} gui={} scal={}] btn[shake={} gui={} scal={}]",
        v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7], v[8], v[23], v[24], v[25], v[26],
        v[9], v[10], v[11], v[12], v[13], v[14], v[15], v[16], v[17], v[18], v[19], v[20], v[21],
        v[22], flags[0], flags[2], flags[4], flags[1], flags[3], flags[5],
    );
}

// --- frame update and click ----------------------------------------------------------------

/// Called once per game tick. The native children draw themselves; this only keeps the knob
/// angles, the counter text and the input gates in step.
pub(crate) unsafe fn tick() {
    if !crate::shelling::map_ready() {
        return;
    }
    scan_gui_state();
    if PRELANDING_UP.load(Relaxed) {
        return;
    }
    let shake = panel_shake();
    apply_knob_angles();
    update_counter_text();
    update_lamp();
    log_panel_diag("tick");
    if let Some(button) = Some(find_active(CCU_BTN)).filter(|&e| e != 0) {
        let flash = BUTTON_FLASH.load(Relaxed);
        let hover = pointer().is_some_and(|point| {
            inside(
                point,
                [BUTTON_CENTER[0] + shake[0], BUTTON_CENTER[1] + shake[1]],
                BUTTON_HALF,
            )
        });
        let desired = if flash > 0 {
            2
        } else if hover {
            1
        } else {
            0
        };
        if BUTTON_ART_STATE.swap(desired, Relaxed) != desired {
            let art = if desired == 2 {
                BUTTON_CHECK
            } else if desired == 1 {
                BUTTON_ON
            } else {
                BUTTON
            };
            let set_animation: SetSpriteAnimationFn = std::mem::transmute(0x1_4005_2a10usize);
            set_animation(button, art.as_ptr(), 0, 0, 0.0);
        }
        if flash > 0 {
            BUTTON_FLASH.store(flash - 1, Relaxed);
        }
    }
}

/// `ClickFunc` handler for the native controls: swallow knob clicks so a press on a knob cannot
/// start a map drag, and run the artillery button.
pub(crate) unsafe fn on_click(name: &str, _element: usize, _button: usize) -> bool {
    if name == "CCU_KNOB_L" || name == "CCU_KNOB_R" {
        return true;
    }
    if name != "CCU_BTN" {
        return false;
    }
    log::info!(
        "CCU: button click map_ready={} prelanding={} targeting={}",
        crate::shelling::map_ready(),
        PRELANDING_UP.load(Relaxed),
        read::<u8>(MAP_TARGET_TOOL) != 0
    );
    if !crate::shelling::map_ready() || PRELANDING_UP.load(Relaxed) {
        return true;
    }
    if read::<u8>(MAP_TARGET_TOOL) != 0 {
        log::info!("CCU: artillery button ignored while missile aiming");
        return true;
    }
    play_sfx(BUTTON_SFX, BUTTON_SFX_VOLUME, 1.0);
    let opened = crate::shelling::open_menu();
    log::info!("CCU: shelling menu open={opened}");
    let button = find_active(CCU_BTN);
    if button != 0 {
        let set_animation: SetSpriteAnimationFn = std::mem::transmute(0x1_4005_2a10usize);
        set_animation(button, BUTTON_CHECK.as_ptr(), 0, 0, 0.0);
        BUTTON_FLASH.store(BUTTON_FLASH_FRAMES, Relaxed);
    }
    true
}

/// Writes the current knob angles into the native sprite vectors.
unsafe fn apply_knob_angles() {
    for (index, guid) in [CCU_KNOB_L, CCU_KNOB_R].iter().enumerate() {
        let child = find_active(guid);
        if child == 0 {
            continue;
        }
        let begin = rd::<usize>(child + ELEMENT_SPRITES_BEGIN).unwrap_or(0);
        let end = rd::<usize>(child + ELEMENT_SPRITES_END).unwrap_or(0);
        if begin == 0 || end <= begin {
            continue;
        }
        let angle = f32::from_bits(KNOB_ANGLE[index].load(Relaxed));
        let count = ((end - begin) / std::mem::size_of::<usize>()).min(8);
        for slot in 0..count {
            let Some(sprite) = rd::<usize>(begin + slot * std::mem::size_of::<usize>()) else {
                continue;
            };
            if plausible(sprite) {
                write_f32(sprite + SPRITE_ROTATION, angle);
            }
        }
    }
}

/// Arms the native alarm-lamp overlay while any city is within 100 km and scanned by the
/// selected fleet's ground-mode FCR, independent of the shelling selection.
unsafe fn update_lamp() {
    let child = find_active(LAMP_GUID);
    if child == 0 {
        return;
    }
    let alarm = if crate::shelling::lamp_on() { 1.0 } else { 0.0 };
    if rd::<f32>(child + ELEMENT_ALARM) != Some(alarm) {
        write_f32(child + ELEMENT_ALARM, alarm);
    }
}

/// Updates the native counter text when the shell count changes.
unsafe fn update_counter_text() {
    let child = find_active(CCU_COUNT);
    if child == 0 {
        return;
    }
    let shells = crate::shelling::counter_shells();
    if COUNTER_VALUE.swap(shells, Relaxed) == shells {
        return;
    }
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
    let assign: AssignCStrFn = std::mem::transmute(ASSIGN_CSTR);
    assign(child + ELEMENT_TEXT, text.as_ptr().cast());
}
