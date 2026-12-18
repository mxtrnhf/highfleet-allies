//! Native **MOD SETTINGS** entry and page on the stock Settings screen.
//!
//! The stock `setOptions` builder (`0x1401e60d0`) creates `TITLE_CONTROLS`
//! (`УПРАВЛЕНИЕ`, 130x40 at x=-115, y=330). We hook just before its epilogue,
//! clone that native button one row higher, and move the stock button down by
//! the stock 50-unit row pitch. Clicking the clone hides the settings rows and
//! leaves the stock `TITLE_SQUARE` backdrop and `TITLE_BACK` arrow as a page
//! with a native-styled **CRASH BUTTON** toggle. The back arrow returns to
//! Settings via `setOptions`.
//!
//! RE: `hf_ml/analysis/clickfunc/options-and-difficulty.md`,
//! `hf_notes/docs/structures.md` (GUI widget) and `gui\0x2c0`
//! (`Body_ConfigureGuiShell` at `0x14016a350`).

use std::{
    ffi::{CStr, CString},
    fs,
    mem::offset_of,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::atomic::{AtomicBool, Ordering},
};

use serde_json::{Map, Value};

use hf_mod_support::{
    gui, memory,
    native::read,
    native_layout::{Body, Gui},
    native_sound, standalone,
};

use crate::patchy::{PatchSession, ReturnType, Trampoline};

const SET_OPTIONS: usize = 0x1_401e_60d0;
/// Last stock instruction sequence before `setOptions` starts freeing its locals:
/// `nop; mov rdx, [rbp-0x38]` (5 bytes). Replay it in the trampoline.
const SET_OPTIONS_HOOK: usize = 0x1_401e_81e7;
const SET_OPTIONS_REPLAY: [u8; 5] = [0x90, 0x48, 0x8b, 0x55, 0xc8];
const SET_OPTIONS_RESUME: usize = SET_OPTIONS_HOOK + SET_OPTIONS_REPLAY.len();
const COPY_STRING: usize = 0x1_4000_56e0;
const ACES_CONFIG: &str = "Modloader/config/aces.json";
const ACES_APPLY_CRASH_BUTTON: &CStr = c"hf_aces_set_crash_button_v1";
/// Stock ClickFunc menu sound: `playSFXSound(0xb, "beep_01", root, 20.0, 1.0, ...)`.
const MENU_CLICK_SOUND: &[u8] = b"beep_01\0";
const MENU_CLICK_VOLUME: f32 = 20.0;

const TITLE_MOD_NAME: &[u8] = b"TITLE_MOD\0";
const TITLE_MOD_TEXT: &CStr = c"MOD SETTINGS";
const TITLE_CRASH_NAME: &[u8] = b"TITLE_CRASH\0";
const CRASH_TEXT_ON: &CStr = c"CRASH BUTTON: ON";
const CRASH_TEXT_OFF: &CStr = c"CRASH BUTTON: OFF";
const TITLE_CONTROLS_NAME: &[u8] = b"TITLE_CONTROLS\0";
const TITLE_SQUARE_NAME: &[u8] = b"TITLE_SQUARE\0";
const TITLE_BACK_NAME: &[u8] = b"TITLE_BACK\0";

/// Geometry fields used by the stock GUI click/render path and `move_gui_rect`.
const GUI_WIDTH: usize = 0x218;
const GUI_HEIGHT: usize = 0x21c;
/// Stock vertical pitch of the Settings rows (`60, 110, 160, 210, 260, ...`).
const ROW_PITCH: f32 = 50.0;
/// Native TITLE_CONTROLS sits 70 units below the previous row while every other
/// row uses the 50-unit pitch. Pull the inserted pair up by that extra gap so
/// `НЕТ ГЛИТЧА -> MOD SETTINGS -> УПРАВЛЕНИЕ` use equal spacing.
const CONTROLS_EXTRA_GAP: f32 = 20.0;
/// Wider label for the page toggle, still inside the stock Settings panel.
const CRASH_WIDTH: f32 = 200.0;
/// Stock TITLE_CONTROLS baseline (x=-115, y=330); used only to sanity-check the
/// cloned geometry before touching the live button.
const SENSIBLE_POSITION: f32 = 1000.0;
const SENSIBLE_EXTENT: f32 = 600.0;

static PAGE_ACTIVE: AtomicBool = AtomicBool::new(false);
static PANIC_LOGGED: AtomicBool = AtomicBool::new(false);
static SOUND_READY: AtomicBool = AtomicBool::new(false);

struct ButtonStyle {
    back: CString,
    focus: CString,
    pressed: CString,
    font: CString,
    font_scale: f32,
    text_color: u32,
    font_blend: i32,
    opacity: f32,
    clickable: u8,
    focusable: u8,
    align: i32,
    gui_i1: i32,
}

pub(crate) fn configure_sound(enabled: bool) {
    SOUND_READY.store(enabled, Ordering::Relaxed);
}

unsafe fn play_menu_click() {
    if SOUND_READY.load(Ordering::Relaxed) {
        native_sound::play_sfx_silent(MENU_CLICK_SOUND, MENU_CLICK_VOLUME, 1.0);
    }
}

/// Install the `setOptions` return-seam callback.
///
/// # Safety
/// Serialized initialization of the verified Steam 1.163 image, before callbacks run.
pub(crate) unsafe fn install(session: &mut PatchSession) -> Result<(), String> {
    let mut hook = Trampoline::new();
    hook.preserved_call(after_options as *const (), &[], &[], ReturnType::None);
    hook.bytes(&SET_OPTIONS_REPLAY);
    hook.absolute_jump(SET_OPTIONS_RESUME);
    session
        .detour_trampoline(SET_OPTIONS_HOOK, SET_OPTIONS_REPLAY.len(), hook)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

unsafe extern "C" fn after_options() {
    if catch_unwind(AssertUnwindSafe(|| inject_mod_entry())).is_err()
        && !PANIC_LOGGED.swap(true, Ordering::Relaxed)
    {
        log::error!("MOD SETTINGS: injection panicked");
    }
}

/// Runs at the end of every `setOptions` build, on the game thread.
unsafe fn inject_mod_entry() {
    PAGE_ACTIVE.store(false, Ordering::Relaxed);
    let scan = gui::scan_gui_list();
    if !scan.complete {
        log::warn!("MOD SETTINGS: incomplete GUI scan after setOptions");
        return;
    }
    let active = |gui: usize, name: &[u8]| {
        read::<i32>(gui + hf_mod_support::native::OFF_ACTIVE) == 2
            && gui::cstr_is(
                gui + gui::GUI_NAME,
                name.strip_suffix(b"\0").unwrap_or(name),
            )
    };
    if scan
        .elements
        .iter()
        .copied()
        .any(|gui| active(gui, TITLE_MOD_NAME))
    {
        return;
    }
    let Some(template) = scan
        .elements
        .iter()
        .copied()
        .find(|&gui| active(gui, TITLE_CONTROLS_NAME))
    else {
        log::warn!("MOD SETTINGS: TITLE_CONTROLS not found after setOptions");
        return;
    };

    let x: f32 = read(template + offset_of!(Body, position_x));
    let y: f32 = read(template + offset_of!(Body, position_y));
    let width: f32 = read(template + GUI_WIDTH);
    let height: f32 = read(template + GUI_HEIGHT);
    if ![x, y, width, height].iter().all(|value| value.is_finite())
        || x.abs() > SENSIBLE_POSITION
        || y.abs() > SENSIBLE_POSITION
        || width <= 0.0
        || height <= 0.0
        || width > SENSIBLE_EXTENT
        || height > SENSIBLE_EXTENT
    {
        log::warn!("MOD SETTINGS: unexpected TITLE_CONTROLS geometry");
        return;
    }

    let (Some(back), Some(focus), Some(pressed), Some(font)) = (
        memory::native_string(template + offset_of!(Gui, backname)),
        memory::native_string(template + offset_of!(Gui, backname_focus)),
        memory::native_string(template + offset_of!(Gui, backname_use)),
        memory::native_string(template + offset_of!(Gui, font)),
    ) else {
        log::warn!("MOD SETTINGS: could not read TITLE_CONTROLS style strings");
        return;
    };
    let style = ButtonStyle {
        back,
        focus,
        pressed,
        font,
        font_scale: read(template + offset_of!(Gui, font_scale)),
        text_color: read(template + offset_of!(Gui, text_color)),
        font_blend: read(template + offset_of!(Gui, font_blend)),
        opacity: read(template + offset_of!(Body, opacity)),
        clickable: read(template + offset_of!(Gui, clickable)),
        focusable: read(template + offset_of!(Body, focusable)),
        align: read(template + offset_of!(Gui, align)),
        gui_i1: read(template + offset_of!(Gui, gui_i1)),
    };

    let new_y = y - CONTROLS_EXTRA_GAP;
    let controls_y = new_y + ROW_PITCH;
    if create_button(
        &style,
        TITLE_MOD_NAME,
        TITLE_MOD_TEXT,
        x,
        new_y,
        width,
        height,
    )
    .is_none()
    {
        log::warn!("MOD SETTINGS: could not allocate entry button");
        return;
    }
    let enabled = read_crash_setting().unwrap_or(false);
    let crash_text = if enabled {
        CRASH_TEXT_ON
    } else {
        CRASH_TEXT_OFF
    };
    let Some(crash_gui) = create_button(
        &style,
        TITLE_CRASH_NAME,
        crash_text,
        0.0,
        0.0,
        CRASH_WIDTH,
        height,
    ) else {
        log::warn!("MOD SETTINGS: could not allocate crash toggle");
        return;
    };
    // Hidden until MOD SETTINGS opens its own page.
    gui::set_gui_active(crash_gui, false);

    // Move the stock УПРАВЛЕНИЕ row one pitch below MOD SETTINGS while keeping
    // equal stock spacing from the previous column button.
    let position = [x, controls_y];
    let set_position: unsafe extern "C" fn(*mut u8, *const f32) =
        std::mem::transmute(gui::GUI_SETPOS);
    set_position(template as *mut u8, position.as_ptr());
    log::info!("MOD SETTINGS v0.1.0: native entry installed");
}

/// Create one stock-styled button from the live `TITLE_CONTROLS` template.
unsafe fn create_button(
    style: &ButtonStyle,
    name: &[u8],
    text: &CStr,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
) -> Option<usize> {
    let pointer = gui::allocate_gui();
    if pointer.is_null() {
        return None;
    }
    let gui = pointer as usize;
    gui::attach_gui(pointer);
    let vtable: usize = read(gui);
    let configure: gui::GuiInitFn = std::mem::transmute(read::<usize>(vtable + 0x2c0));
    // Same native recipe as TITLE_CONTROLS in setOptions: attach first, then
    // configure the shell with the borrowed stock strings, then load it.
    configure(
        pointer,
        name.as_ptr(),
        x,
        y,
        width,
        height,
        text.as_ptr().cast(),
        style.back.as_ptr().cast(),
        style.focus.as_ptr().cast(),
        style.pressed.as_ptr().cast(),
        style.font.as_ptr().cast(),
        style.font_scale,
    );
    write(gui + offset_of!(Gui, text_color), style.text_color);
    write(gui + offset_of!(Gui, font_blend), style.font_blend);
    gui::load_gui(gui);
    write(gui + offset_of!(Body, opacity), style.opacity);
    write(gui + offset_of!(Gui, clickable), style.clickable);
    write(gui + offset_of!(Body, focusable), style.focusable);
    write(gui + offset_of!(Gui, align), style.align);
    write(gui + offset_of!(Gui, gui_i1), style.gui_i1);
    let update_markers: unsafe extern "C" fn(*mut u8, u8) =
        std::mem::transmute(read::<usize>(vtable + 0xb0));
    update_markers(pointer, 0);
    Some(gui)
}

unsafe fn write<T>(address: usize, value: T) {
    (address as *mut T).write_unaligned(value);
}

/// Native dispatcher callback; returns true when the click is consumed.
pub(crate) unsafe fn on_click(name: &str, button: usize) -> bool {
    if name.as_bytes() == TITLE_MOD_NAME.strip_suffix(b"\0").unwrap_or(TITLE_MOD_NAME) {
        if button as u32 == 1 {
            play_menu_click();
            show_empty_page();
        }
        return true;
    }
    if name.as_bytes()
        == TITLE_CRASH_NAME
            .strip_suffix(b"\0")
            .unwrap_or(TITLE_CRASH_NAME)
        && PAGE_ACTIVE.load(Ordering::Relaxed)
    {
        if button as u32 == 1 {
            play_menu_click();
            toggle_crash_button();
        }
        return true;
    }
    if name.as_bytes()
        == TITLE_BACK_NAME
            .strip_suffix(b"\0")
            .unwrap_or(TITLE_BACK_NAME)
        && PAGE_ACTIVE.load(Ordering::Relaxed)
    {
        if button as u32 == 1 {
            play_menu_click();
            PAGE_ACTIVE.store(false, Ordering::Relaxed);
            let set_options: unsafe extern "C" fn() = std::mem::transmute(SET_OPTIONS);
            set_options();
        }
        return true;
    }
    false
}

unsafe fn toggle_crash_button() {
    let enabled = !read_crash_setting().unwrap_or(false);
    if let Err(error) = write_crash_setting(enabled) {
        log::error!(
            "MOD SETTINGS: could not save crash_button={enabled} to {ACES_CONFIG}: {error}"
        );
    }
    notify_aces(enabled);
    let label = if enabled {
        CRASH_TEXT_ON
    } else {
        CRASH_TEXT_OFF
    };
    update_crash_label(label);
    log::info!("MOD SETTINGS: crash_button set to {enabled}");
}

unsafe fn notify_aces(enabled: bool) {
    let Some(address) = standalone::find_export(ACES_APPLY_CRASH_BUTTON) else {
        log::info!("MOD SETTINGS: ACES not loaded; crash_button applies on next launch");
        return;
    };
    let apply: extern "C" fn(u8) -> bool = std::mem::transmute(address);
    if !apply(u8::from(enabled)) {
        log::warn!("MOD SETTINGS: ACES rejected live crash_button update");
    }
}

unsafe fn update_crash_label(label: &CStr) {
    let scan = gui::scan_gui_list();
    if !scan.complete {
        return;
    }
    let Some(gui) = scan.elements.iter().copied().find(|&gui| {
        read::<i32>(gui + hf_mod_support::native::OFF_ACTIVE) == 2
            && gui::cstr_is(
                gui + gui::GUI_NAME,
                TITLE_CRASH_NAME
                    .strip_suffix(b"\0")
                    .unwrap_or(TITLE_CRASH_NAME),
            )
    }) else {
        return;
    };
    let copy: unsafe extern "C" fn(usize, *const u8, usize) = std::mem::transmute(COPY_STRING);
    let bytes = label.to_bytes();
    copy(gui + offset_of!(Gui, text), bytes.as_ptr(), bytes.len());
}

fn read_crash_setting() -> Result<bool, String> {
    let text = fs::read_to_string(ACES_CONFIG).map_err(|error| error.to_string())?;
    let document: Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
    Ok(document
        .get("crash_button")
        .and_then(Value::as_bool)
        .unwrap_or(false))
}

fn write_crash_setting(enabled: bool) -> Result<(), String> {
    let mut document = match fs::read_to_string(ACES_CONFIG) {
        Ok(text) => serde_json::from_str::<Value>(&text).map_err(|error| error.to_string())?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Value::Object(Map::new()),
        Err(error) => return Err(error.to_string()),
    };
    let object = document
        .as_object_mut()
        .ok_or_else(|| "config root is not a JSON object".to_string())?;
    object.insert("crash_button".into(), Value::Bool(enabled));
    let mut bytes = serde_json::to_vec_pretty(&document).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    fs::write(ACES_CONFIG, bytes).map_err(|error| error.to_string())
}

/// Hide every active `TITLE_*` row while keeping the stock backdrop and back arrow,
/// then reveal the page's crash-button toggle.
unsafe fn show_empty_page() {
    let scan = gui::scan_gui_list();
    if !scan.complete {
        log::warn!("MOD SETTINGS: incomplete GUI scan; page switch skipped");
        return;
    }
    let mut rows = Vec::new();
    let mut crash_toggle = None;
    for &gui in &scan.elements {
        let active = read::<i32>(gui + hf_mod_support::native::OFF_ACTIVE) == 2;
        // Long identifiers (TITLE_MOUSE_SENS, TITLE_WHEEL_SENS, ...) use the
        // heap std::string form, so read them with the owned-string reader.
        let Some(name) = memory::native_string(gui + offset_of!(Gui, identifier)) else {
            continue;
        };
        let name = name.as_bytes();
        if name == b"TITLE_CRASH" && !active {
            crash_toggle = Some(gui);
            continue;
        }
        if !active || !name.starts_with(b"TITLE_") {
            continue;
        }
        if name == b"TITLE_SQUARE" || name == b"TITLE_BACK" {
            continue;
        }
        rows.push(gui);
    }
    for gui in rows {
        let vtable: usize = read(gui);
        if !hf_mod_support::native::plausible(vtable) {
            continue;
        }
        let kill: unsafe extern "C" fn(usize) = std::mem::transmute(read::<usize>(vtable + 0x48));
        kill(gui);
    }
    if let Some(gui) = crash_toggle {
        gui::set_gui_active(gui, true);
        update_crash_label(if read_crash_setting().unwrap_or(false) {
            CRASH_TEXT_ON
        } else {
            CRASH_TEXT_OFF
        });
    }
    PAGE_ACTIVE.store(true, Ordering::Relaxed);
}

/// Per-frame safety: leave placeholder state if the native screen was replaced.
pub(crate) fn tick() {
    if !PAGE_ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    unsafe {
        let scan = gui::scan_gui_list();
        if !scan.complete {
            return;
        }
        let active = |name: &[u8]| {
            scan.elements.iter().copied().any(|gui| {
                read::<i32>(gui + hf_mod_support::native::OFF_ACTIVE) == 2
                    && gui::cstr_is(gui + gui::GUI_NAME, name)
            })
        };
        if !active(&TITLE_SQUARE_NAME[..TITLE_SQUARE_NAME.len() - 1])
            || !active(&TITLE_BACK_NAME[..TITLE_BACK_NAME.len() - 1])
        {
            PAGE_ACTIVE.store(false, Ordering::Relaxed);
        }
    }
}
