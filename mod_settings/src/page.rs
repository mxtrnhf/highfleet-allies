//! Native **MOD SETTINGS** entry, provider list and settings page.
//!
//! The stock `setOptions` builder (`0x1401e60d0`) creates `TITLE_CONTROLS`
//! (`УПРАВЛЕНИЕ`, 130x40 at x=-115, y=330). We hook just before its epilogue,
//! clone that native button one row higher, and move the stock button down by
//! the stock 50-unit row pitch. Clicking the clone hides the settings rows and
//! leaves the stock `TITLE_SQUARE` backdrop and `TITLE_BACK` arrow as the
//! **MOD SETTINGS** page.
//!
//! Compatible mods export `hf_settings_provider_v5` (see `hf_mod_support::settings`).
//! The first page is built from every loaded provider's own display name; clicking
//! one opens the controls declared by that provider manifest. The handler owns
//! config reading/writing, validation, formatting and the optional live-apply hook.
//!
//! RE: `hf_ml/analysis/clickfunc/options-and-difficulty.md`,
//! `hf_notes/docs/structures.md` (GUI widget) and `gui\0x2c0`
//! (`Body_ConfigureGuiShell` at `0x14016a350`).

use std::{
    ffi::{CStr, CString},
    mem::offset_of,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Mutex,
    },
};

use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

use hf_mod_support::{
    gui, memory,
    native::read,
    native_layout::{Body, Gui},
    native_sound,
    settings::{
        ALLOW_COMMA, ALLOW_DIGITS, ALLOW_DOT, ALLOW_MINUS, CONTROL_ENUM, CONTROL_GROUP,
        CONTROL_KEY, CONTROL_TEXT, CONTROL_TOGGLE,
    },
    time,
};

use crate::patchy::{PatchSession, ReturnType, Trampoline};

const SET_OPTIONS: usize = 0x1_401e_60d0;
/// Last stock instruction sequence before `setOptions` starts freeing its locals:
/// `nop; mov rdx, [rbp-0x38]` (5 bytes). Replay it in the trampoline.
const SET_OPTIONS_HOOK: usize = 0x1_401e_81e7;
const SET_OPTIONS_REPLAY: [u8; 5] = [0x90, 0x48, 0x8b, 0x55, 0xc8];
const SET_OPTIONS_RESUME: usize = SET_OPTIONS_HOOK + SET_OPTIONS_REPLAY.len();
const COPY_STRING: usize = 0x1_4000_56e0;
/// Stock ClickFunc menu sound: `playSFXSound(0xb, "beep_01", root, 20.0, 1.0, ...)`.
const MENU_CLICK_SOUND: &[u8] = b"beep_01\0";
const MENU_CLICK_VOLUME: f32 = 20.0;
const PAGE_SIZE: usize = 8;
const NAV_PREV_INDEX: usize = PAGE_SIZE;
const NAV_NEXT_INDEX: usize = PAGE_SIZE + 1;
const NAV_PREV_LABEL: &str = "< PREV";
const NAV_NEXT_LABEL: &str = "NEXT >";

const TITLE_MOD_NAME: &[u8] = b"TITLE_MOD\0";
const TITLE_MOD_TEXT: &CStr = c"MOD SETTINGS";
const TITLE_CONTROLS_NAME: &[u8] = b"TITLE_CONTROLS\0";
const TITLE_SQUARE_NAME: &[u8] = b"TITLE_SQUARE\0";
const TITLE_BACK_NAME: &[u8] = b"TITLE_BACK\0";
const TITLE_MENU_HOOK: usize = 0x1_401f_c6c0;
const TITLE_MENU_OVERLAY: usize = 0x1_401d_0e50;
const TITLE_MENU_RESUME: usize = TITLE_MENU_HOOK + 5;
const EXIT_GAME: usize = 0x1_4021_1e10;
const RESTART_WARN_NAME: &[u8] = b"TITLE_RESTART\0";
const RESTART_WARN_TEXT: &CStr = c"RESTART THE GAME";
const MAIN_MENU_BUTTON_FONT: &CStr = c"dinpro_20_black";
const THICK_BORDER_ART: &CStr = c"diplomacy_reaction";
const RESTART_FLASH_PERIOD_MS: u64 = 160;
const RESTART_WARN_TEXT_RED: u32 = 0xffff_2020;
const RESTART_WARN_COLOR_R: f32 = 1.0;
const RESTART_WARN_COLOR_G: f32 = 0.12;
const RESTART_WARN_COLOR_B: f32 = 0.12;
const FRAME_HEIGHT: usize = 0x1_43a1_3e5c;
const GUI_MEDIA_HANDLE: usize = 0xb78;
const GUI_COLOR_R: usize = 0xb80;
const GUI_COLOR_G: usize = 0xb84;
const GUI_COLOR_B: usize = 0xb88;
const RESTART_WARN_WIDTH: f32 = 1000.0;
const RESTART_WARN_HEIGHT: f32 = 132.0;
const RESTART_WARN_FONT_SCALE: f32 = 2.4;
const RESTART_WARN_TOP_MARGIN: f32 = 52.0;

/// Geometry fields used by the stock GUI click/render path and `move_gui_rect`.
const GUI_WIDTH: usize = 0x218;
const GUI_HEIGHT: usize = 0x21c;
/// Stock vertical pitch of the Settings rows (`60, 110, 160, 210, 260, ...`).
const ROW_PITCH: f32 = 50.0;
/// Native TITLE_CONTROLS sits 70 units below the previous row while every other
/// row uses the 50-unit pitch. Pull the inserted pair up by that extra gap so
/// `НЕТ ГЛИТЧА -> MOD SETTINGS -> УПРАВЛЕНИЕ` use equal spacing.
const CONTROLS_EXTRA_GAP: f32 = 20.0;
/// Page controls sit inside the stock panel below the back arrow.
const PAGE_WIDTH: f32 = 186.0;
const PAGE_HEIGHT: f32 = 52.0;
const PAGE_COLUMN_X: f32 = 100.0;
const PAGE_TOP_Y: f32 = 64.0;
const PAGE_ROW_PITCH: f32 = 60.0;
const ITEM_FONT_SCALE: f32 = 0.92;
/// Approximate character budget for one item-button line at `ITEM_FONT_SCALE`.
const ITEM_TEXT_WRAP_CHARS: usize = 18;
const PANEL_SCALE_Y: f32 = 1.06;
/// `title_empty_menue` atlas hotspot Y; scaling vertically around it lets us keep
/// the panel's top edge anchored to the stock `TITLE_BACK` X button.
const PANEL_HOTSPOT_Y: f32 = 202.0;
/// `Gui_BootTitlePass` quote (`title_osip`) Y offset when the options screen is
/// active (stock 0x19e = 414) and the version label offset (`0x1bd = 445`).
const QUOTE_OFFSET_PATCH: usize = 0x1_402a_2d2b;
const QUOTE_VERSION_OFFSET_PATCH: usize = 0x1_402a_2e89;
const QUOTE_OFFSET_DELTA: i32 = 32;
const SPRITES_BEGIN: usize = 0x8c0;
const SPRITE_POS_Y: usize = 0x5c;
const SPRITE_SCALE_Y: usize = 0x6c;
/// Stock TITLE_CONTROLS baseline (x=-115, y=330); used only to sanity-check the
/// cloned geometry before touching the live button.
const SENSIBLE_POSITION: f32 = 1000.0;
const SENSIBLE_EXTENT: f32 = 600.0;

static PAGE_ACTIVE: AtomicBool = AtomicBool::new(false);
static PANIC_LOGGED: AtomicBool = AtomicBool::new(false);
static SOUND_READY: AtomicBool = AtomicBool::new(false);
static RESTART_REQUIRED: AtomicBool = AtomicBool::new(false);
static RESTART_WARN_GUI: AtomicUsize = AtomicUsize::new(0);
static RESTART_WARN_MEDIA: AtomicUsize = AtomicUsize::new(0);
static RESTART_WARN_BEEP_PHASE: AtomicBool = AtomicBool::new(false);
static RESTART_BASELINES: Mutex<Vec<RestartBaseline>> = Mutex::new(Vec::new());
static STYLE: Mutex<Option<ButtonStyle>> = Mutex::new(None);
static UI: Mutex<UiState> = Mutex::new(UiState::new());

struct RestartBaseline {
    provider: String,
    key: CString,
    value: String,
}

#[derive(Clone)]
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
    stage: i32,
}

use crate::manifest::{self, EntryInfo, ProviderInfo};

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Closed,
    ModList,
    Provider,
}

struct EditSession {
    control: usize,
    buffer: String,
    down: u64,
    key_down: [u64; 4],
    key_primed: bool,
}

struct UiState {
    view: View,
    providers: Vec<ProviderInfo>,
    selected: usize,
    path: Vec<usize>,
    page: usize,
    edit: Option<EditSession>,
}

impl UiState {
    const fn new() -> Self {
        Self {
            view: View::Closed,
            providers: Vec::new(),
            selected: 0,
            path: Vec::new(),
            page: 0,
            edit: None,
        }
    }

    fn clear_edit(&mut self) {
        self.edit = None;
    }
}

#[derive(Clone, Copy)]
enum KeyInput {
    Char(char),
    Backspace,
    Enter,
}

const KEYS: [(u16, KeyInput); 25] = [
    (0x30, KeyInput::Char('0')),
    (0x31, KeyInput::Char('1')),
    (0x32, KeyInput::Char('2')),
    (0x33, KeyInput::Char('3')),
    (0x34, KeyInput::Char('4')),
    (0x35, KeyInput::Char('5')),
    (0x36, KeyInput::Char('6')),
    (0x37, KeyInput::Char('7')),
    (0x38, KeyInput::Char('8')),
    (0x39, KeyInput::Char('9')),
    (0x60, KeyInput::Char('0')),
    (0x61, KeyInput::Char('1')),
    (0x62, KeyInput::Char('2')),
    (0x63, KeyInput::Char('3')),
    (0x64, KeyInput::Char('4')),
    (0x65, KeyInput::Char('5')),
    (0x66, KeyInput::Char('6')),
    (0x67, KeyInput::Char('7')),
    (0x68, KeyInput::Char('8')),
    (0x69, KeyInput::Char('9')),
    (0xBC, KeyInput::Char(',')),
    (0xBE, KeyInput::Char('.')),
    (0x6E, KeyInput::Char('.')),
    (0xBD, KeyInput::Char('-')),
    (0x08, KeyInput::Backspace),
];

// Keep Enter as a separate key entry so it does not shift the 25-key table above.
const ENTER_KEY: u16 = 0x0D;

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
        .map_err(|error| error.to_string())?;
    // `Gui_BootTitlePass` positions the title quote from these immediates each
    // frame; move it further down in options so the taller panel clears it.
    session
        .overwrite(
            QUOTE_OFFSET_PATCH,
            &((0x19e + QUOTE_OFFSET_DELTA) as u32).to_le_bytes(),
        )
        .map_err(|error| error.to_string())?;
    session
        .overwrite(
            QUOTE_VERSION_OFFSET_PATCH,
            &((0x1bd + QUOTE_OFFSET_DELTA) as u32).to_le_bytes(),
        )
        .map_err(|error| error.to_string())?;

    let mut title_hook = Trampoline::new();
    title_hook.absolute_call(TITLE_MENU_OVERLAY as *const ());
    title_hook.preserved_call(on_title_menu_built as *const (), &[], &[], ReturnType::None);
    title_hook.absolute_jump(TITLE_MENU_RESUME);
    session
        .detour_trampoline(TITLE_MENU_HOOK, 5, title_hook)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

unsafe extern "C" fn on_title_menu_built() {
    if !RESTART_REQUIRED.load(Ordering::Relaxed) {
        return;
    }
    if catch_unwind(AssertUnwindSafe(|| {
        RESTART_WARN_GUI.store(0, Ordering::Relaxed);
        match create_restart_warning() {
            Some(gui) => {
                RESTART_WARN_GUI.store(gui, Ordering::Relaxed);
                log::info!("MOD SETTINGS: restart warning created on title menu");
            }
            None => log::warn!("MOD SETTINGS: could not create restart warning on title menu"),
        }
    }))
    .is_err()
        && !PANIC_LOGGED.swap(true, Ordering::Relaxed)
    {
        log::error!("MOD SETTINGS: title warning injection panicked");
    }
}

unsafe extern "C" fn after_options() {
    if catch_unwind(AssertUnwindSafe(|| inject_mod_entry())).is_err()
        && !PANIC_LOGGED.swap(true, Ordering::Relaxed)
    {
        log::error!("MOD SETTINGS: injection panicked");
    }
}

fn bare(name: &[u8]) -> &[u8] {
    name.strip_suffix(b"\0").unwrap_or(name)
}

fn item_name(index: usize) -> Vec<u8> {
    format!("TITLE_ITEM_{index:03}\0").into_bytes()
}

fn parse_item_name(name: &str) -> Option<usize> {
    name.strip_prefix("TITLE_ITEM_")?.parse().ok()
}

unsafe fn enlarge_settings_panel(scan: &gui::GuiScan) {
    let Some(square) = scan.elements.iter().copied().find(|&gui| {
        read::<i32>(gui + hf_mod_support::native::OFF_ACTIVE) == 2
            && gui::cstr_is(gui + gui::GUI_NAME, bare(TITLE_SQUARE_NAME))
    }) else {
        return;
    };
    let begin: usize = read(square + SPRITES_BEGIN);
    if !hf_mod_support::native::plausible(begin) {
        return;
    }
    let sprite: usize = read(begin);
    if !hf_mod_support::native::plausible(sprite) {
        return;
    }
    let pos_y: f32 = read(sprite + SPRITE_POS_Y);
    let scale_y: f32 = read(sprite + SPRITE_SCALE_Y);
    if ![pos_y, scale_y].iter().all(|value| value.is_finite()) {
        return;
    }
    let grow = PANEL_SCALE_Y - 1.0;
    write(sprite + SPRITE_SCALE_Y, scale_y * PANEL_SCALE_Y);
    write(
        sprite + SPRITE_POS_Y,
        pos_y + PANEL_HOTSPOT_Y * scale_y * grow,
    );
}

/// Runs at the end of every `setOptions` build, on the game thread.
unsafe fn inject_mod_entry() {
    PAGE_ACTIVE.store(false, Ordering::Relaxed);
    let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    ui.view = View::Closed;
    ui.edit = None;
    ui.selected = 0;
    drop(ui);
    let scan = gui::scan_gui_list();
    if !scan.complete {
        log::warn!("MOD SETTINGS: incomplete GUI scan after setOptions");
        return;
    }
    let active = |gui: usize, name: &[u8]| {
        read::<i32>(gui + hf_mod_support::native::OFF_ACTIVE) == 2
            && gui::cstr_is(gui + gui::GUI_NAME, bare(name))
    };
    if scan
        .elements
        .iter()
        .copied()
        .any(|gui| active(gui, TITLE_MOD_NAME))
    {
        return;
    }
    enlarge_settings_panel(&scan);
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
        stage: read(template + offset_of!(Body, stage)),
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
    *STYLE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(style);

    // Move the stock УПРАВЛЕНИЕ row one pitch below MOD SETTINGS while keeping
    // equal stock spacing from the previous column button.
    let position = [x, controls_y];
    let set_position: unsafe extern "C" fn(*mut u8, *const f32) =
        std::mem::transmute(gui::GUI_SETPOS);
    set_position(template as *mut u8, position.as_ptr());
    log::info!(
        "MOD SETTINGS v{}: native entry installed",
        env!("CARGO_PKG_VERSION")
    );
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
    write(gui + offset_of!(Body, stage), style.stage);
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

unsafe fn style_snapshot() -> Option<ButtonStyle> {
    STYLE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

unsafe fn clear_dynamic_controls() {
    let scan = gui::scan_gui_list();
    if !scan.complete {
        return;
    }
    let mut rows = Vec::new();
    for &gui in &scan.elements {
        if read::<i32>(gui + hf_mod_support::native::OFF_ACTIVE) != 2 {
            continue;
        }
        let Some(name) = memory::native_string(gui + offset_of!(Gui, identifier)) else {
            continue;
        };
        let name = name.as_bytes();
        if name.starts_with(b"TITLE_ITEM_") {
            rows.push(gui);
        }
    }
    for gui in rows {
        let vtable: usize = read(gui);
        if hf_mod_support::native::plausible(vtable) {
            let kill: unsafe extern "C" fn(usize) =
                std::mem::transmute(read::<usize>(vtable + 0x48));
            kill(gui);
        }
    }
}

unsafe fn find_active_by_name(name: &[u8]) -> Option<usize> {
    let scan = gui::scan_gui_list();
    if !scan.complete {
        return None;
    }
    scan.elements.iter().copied().find(|&gui| {
        read::<i32>(gui + hf_mod_support::native::OFF_ACTIVE) == 2
            && gui::cstr_is(gui + gui::GUI_NAME, bare(name))
    })
}

unsafe fn kill_gui(gui: usize) {
    let vtable: usize = read(gui);
    if hf_mod_support::native::plausible(vtable) {
        let kill: unsafe extern "C" fn(usize) = std::mem::transmute(read::<usize>(vtable + 0x48));
        kill(gui);
    }
}

unsafe fn update_control_label(name: &[u8], label: &[u8]) {
    let Some(gui) = find_active_by_name(name) else {
        return;
    };
    let copy: unsafe extern "C" fn(usize, *const u8, usize) = std::mem::transmute(COPY_STRING);
    copy(gui + offset_of!(Gui, text), label.as_ptr(), label.len());
}

fn wrap_item_text(text: &str) -> String {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let extra = if line.is_empty() { 0 } else { 1 };
        if !line.is_empty()
            && line.chars().count() + extra + word.chars().count() > ITEM_TEXT_WRAP_CHARS
        {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines.join("\n")
}

unsafe fn update_item_label(index: usize, label: &[u8]) {
    let name = item_name(index);
    let wrapped = wrap_item_text(&String::from_utf8_lossy(label));
    update_control_label(&name, wrapped.as_bytes());
}

unsafe fn update_control_item_label(control_index: usize, label: &[u8]) {
    let page = {
        let ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        ui.page
    };
    let slot = control_index.saturating_sub(page * PAGE_SIZE);
    if slot < PAGE_SIZE {
        update_item_label(slot, label);
    }
}

unsafe fn create_item_button(index: usize, text: &str) -> bool {
    let Some(mut style) = style_snapshot() else {
        return false;
    };
    style.font_scale = ITEM_FONT_SCALE;
    let name = item_name(index);
    let Ok(text) = CString::new(wrap_item_text(text)) else {
        return false;
    };
    let column = index % 2;
    let row = index / 2;
    let x = if column == 0 {
        -PAGE_COLUMN_X
    } else {
        PAGE_COLUMN_X
    };
    create_button(
        &style,
        &name,
        &text,
        x,
        PAGE_TOP_Y + row as f32 * PAGE_ROW_PITCH,
        PAGE_WIDTH,
        PAGE_HEIGHT,
    )
    .is_some()
}

fn display_value(value: &str) -> &str {
    if value.is_empty() {
        "(EMPTY)"
    } else {
        value
    }
}

fn restart_suffix(entry: &EntryInfo) -> &'static str {
    if entry.restart_required && entry.kind != CONTROL_GROUP {
        " [RESTART]"
    } else {
        ""
    }
}

fn key_name(value: &str) -> String {
    let Ok(code) = value.trim().parse::<u32>() else {
        return display_value(value).to_string();
    };
    match code {
        0 => "NONE".to_string(),
        1..=255 => virtual_key_name(code as u8),
        _ => format!("VK {code}"),
    }
}

fn virtual_key_name(code: u8) -> String {
    match code {
        0x08 => "BACKSPACE".into(),
        0x09 => "TAB".into(),
        0x0d => "ENTER".into(),
        0x10 => "SHIFT".into(),
        0x11 => "CTRL".into(),
        0x12 => "ALT".into(),
        0x13 => "PAUSE".into(),
        0x14 => "CAPSLOCK".into(),
        0x1b => "ESC".into(),
        0x20 => "SPACE".into(),
        0x21 => "PAGE UP".into(),
        0x22 => "PAGE DOWN".into(),
        0x23 => "END".into(),
        0x24 => "HOME".into(),
        0x25 => "LEFT".into(),
        0x26 => "UP".into(),
        0x27 => "RIGHT".into(),
        0x28 => "DOWN".into(),
        0x2c => "PRINT SCREEN".into(),
        0x2d => "INSERT".into(),
        0x2e => "DELETE".into(),
        0x30..=0x39 | 0x41..=0x5a => (code as char).to_string(),
        0x60..=0x69 => format!("NUM {}", code - 0x60),
        0x6a => "NUM *".into(),
        0x6b => "NUM +".into(),
        0x6d => "NUM -".into(),
        0x6e => "NUM .".into(),
        0x6f => "NUM /".into(),
        0x70..=0x87 => format!("F{}", code - 0x70 + 1),
        0x90 => "NUMLOCK".into(),
        0x91 => "SCROLLLOCK".into(),
        0xba => ";".into(),
        0xbb => "=".into(),
        0xbc => ",".into(),
        0xbd => "-".into(),
        0xbe => ".".into(),
        0xbf => "/".into(),
        0xc0 => "`".into(),
        0xdb => "[".into(),
        0xdc => "\\".into(),
        0xdd => "]".into(),
        0xde => "'".into(),
        _ => format!("VK {code:02X}"),
    }
}

fn control_label(entry: &EntryInfo, value: &str) -> String {
    if entry.kind == CONTROL_GROUP {
        format!("{} >", entry.label)
    } else if entry.kind == CONTROL_KEY {
        format!(
            "{}: {}{}",
            entry.label,
            key_name(value),
            restart_suffix(entry)
        )
    } else {
        format!(
            "{}: {}{}",
            entry.label,
            display_value(value),
            restart_suffix(entry)
        )
    }
}

unsafe fn show_mod_list() {
    let providers = manifest::discover_providers();
    clear_dynamic_controls();
    {
        let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        ui.view = View::ModList;
        ui.selected = 0;
        ui.path.clear();
        ui.page = 0;
        ui.edit = None;
        ui.providers = providers;
    }
    render_mod_list();
    PAGE_ACTIVE.store(true, Ordering::Relaxed);
}

unsafe fn render_mod_list() {
    clear_dynamic_controls();
    let (providers, page) = {
        let ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        (
            ui.providers
                .iter()
                .map(|provider| provider.name.clone())
                .collect::<Vec<_>>(),
            ui.page,
        )
    };
    if providers.is_empty() {
        let _ = create_item_button(0, "NO COMPATIBLE MODS");
        return;
    }
    let pages = (providers.len() + PAGE_SIZE - 1) / PAGE_SIZE;
    let page = page.min(pages.saturating_sub(1));
    {
        let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        ui.page = page;
    }
    let start = page * PAGE_SIZE;
    let end = (start + PAGE_SIZE).min(providers.len());
    for (display_index, name) in providers[start..end].iter().enumerate() {
        let _ = create_item_button(display_index, name);
    }
    if page > 0 {
        let _ = create_item_button(NAV_PREV_INDEX, NAV_PREV_LABEL);
    }
    if page + 1 < pages {
        let _ = create_item_button(NAV_NEXT_INDEX, NAV_NEXT_LABEL);
    }
}

unsafe fn show_provider(index: usize) {
    clear_dynamic_controls();
    {
        let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if ui.providers.get(index).is_none() {
            return;
        }
        ui.view = View::Provider;
        ui.selected = index;
        ui.path.clear();
        ui.page = 0;
        ui.edit = None;
    }
    render_provider_page();
}

unsafe fn render_provider_page() {
    clear_dynamic_controls();
    let (provider, entries, page) = {
        let ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(provider) = ui.providers.get(ui.selected).cloned() else {
            return;
        };
        let entries = manifest::current_entries(&provider, &ui.path);
        (provider, entries, ui.page)
    };
    if entries.is_empty() {
        let _ = create_item_button(0, "(EMPTY)");
        return;
    }
    let pages = (entries.len() + PAGE_SIZE - 1) / PAGE_SIZE;
    let page = page.min(pages.saturating_sub(1));
    {
        let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        ui.page = page;
    }
    let start = page * PAGE_SIZE;
    let end = (start + PAGE_SIZE).min(entries.len());
    let slice = &entries[start..end];
    let values = manifest::provider_values(&provider, slice);
    for (display_index, entry) in slice.iter().enumerate() {
        let value = values.get(display_index).cloned().unwrap_or_default();
        let label = control_label(entry, &value);
        let _ = create_item_button(display_index, &label);
    }
    if page > 0 {
        let _ = create_item_button(NAV_PREV_INDEX, NAV_PREV_LABEL);
    }
    if page + 1 < pages {
        let _ = create_item_button(NAV_NEXT_INDEX, NAV_NEXT_LABEL);
    }
}

unsafe fn refresh_provider_labels() {
    let (provider, entries, page) = {
        let ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(provider) = ui.providers.get(ui.selected).cloned() else {
            return;
        };
        let entries = manifest::current_entries(&provider, &ui.path);
        (provider, entries, ui.page)
    };
    let start = page * PAGE_SIZE;
    if start >= entries.len() {
        return;
    }
    let end = (start + PAGE_SIZE).min(entries.len());
    let slice = &entries[start..end];
    let values = manifest::provider_values(&provider, slice);
    for (display_index, entry) in slice.iter().enumerate() {
        let value = values.get(display_index).cloned().unwrap_or_default();
        let label = control_label(entry, &value);
        update_item_label(display_index, label.as_bytes());
    }
}

unsafe fn current_provider_entry(index: usize) -> Option<(ProviderInfo, EntryInfo)> {
    let ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let provider = ui.providers.get(ui.selected)?.clone();
    let entry = manifest::resolve_entries(&provider, &ui.path)?
        .get(index)?
        .clone();
    Some((provider, entry))
}

/// Native dispatcher callback; returns true when the click is consumed.
pub(crate) unsafe fn on_click(name: &str, button: usize) -> bool {
    let bytes = name.as_bytes();
    if bytes == bare(TITLE_MOD_NAME) {
        if button as u32 == 1 {
            play_menu_click();
            {
                let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                ui.clear_edit();
                ui.path.clear();
            }
            // First open removes all stock Settings rows except backdrop/back arrow.
            let scan = gui::scan_gui_list();
            if scan.complete {
                let mut rows = Vec::new();
                for &gui in &scan.elements {
                    if read::<i32>(gui + hf_mod_support::native::OFF_ACTIVE) != 2 {
                        continue;
                    }
                    let Some(identifier) = memory::native_string(gui + offset_of!(Gui, identifier))
                    else {
                        continue;
                    };
                    let identifier = identifier.as_bytes();
                    if !identifier.starts_with(b"TITLE_") {
                        continue;
                    }
                    if identifier == b"TITLE_SQUARE" || identifier == b"TITLE_BACK" {
                        continue;
                    }
                    rows.push(gui);
                }
                for gui in rows {
                    kill_gui(gui);
                }
            }
            show_mod_list();
        }
        return true;
    }
    if bytes == bare(TITLE_BACK_NAME) && PAGE_ACTIVE.load(Ordering::Relaxed) {
        if button as u32 == 1 {
            play_menu_click();
            let view = {
                let ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                ui.view
            };
            match view {
                View::Provider => {
                    settle_edit();
                    let popped = {
                        let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        let popped = ui.path.pop().is_some();
                        ui.page = 0;
                        popped
                    };
                    if popped {
                        render_provider_page();
                    } else {
                        show_mod_list();
                    }
                }
                _ => {
                    settle_edit();
                    PAGE_ACTIVE.store(false, Ordering::Relaxed);
                    clear_dynamic_controls();
                    {
                        let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        ui.view = View::Closed;
                        ui.clear_edit();
                        ui.path.clear();
                        ui.page = 0;
                        ui.providers.clear();
                    }
                    let set_options: unsafe extern "C" fn() = std::mem::transmute(SET_OPTIONS);
                    set_options();
                }
            }
        }
        return true;
    }
    if bytes == bare(RESTART_WARN_NAME) {
        if button as u32 == 1 {
            play_menu_click();
            let exit_game: unsafe extern "C" fn() = std::mem::transmute(EXIT_GAME);
            exit_game();
        }
        return true;
    }
    if !PAGE_ACTIVE.load(Ordering::Relaxed) {
        return false;
    }
    let Some(index) = parse_item_name(name) else {
        return false;
    };
    if button as u32 != 1 {
        return true;
    }
    let view = {
        let ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        ui.view
    };
    match view {
        View::ModList => {
            if index == NAV_PREV_INDEX || index == NAV_NEXT_INDEX {
                play_menu_click();
                {
                    let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    let pages = (ui.providers.len() + PAGE_SIZE - 1) / PAGE_SIZE;
                    if index == NAV_PREV_INDEX {
                        ui.page = ui.page.saturating_sub(1);
                    } else if ui.page + 1 < pages {
                        ui.page += 1;
                    }
                }
                render_mod_list();
                return true;
            }
            let provider_index = {
                let ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                ui.page * PAGE_SIZE + index
            };
            let exists = {
                let ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                provider_index < ui.providers.len()
            };
            if exists {
                play_menu_click();
                show_provider(provider_index);
            }
        }
        View::Provider => {
            if index == NAV_PREV_INDEX || index == NAV_NEXT_INDEX {
                play_menu_click();
                settle_edit();
                {
                    let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    let Some(provider) = ui.providers.get(ui.selected).cloned() else {
                        return true;
                    };
                    let total = manifest::current_entries(&provider, &ui.path).len();
                    let pages = (total + PAGE_SIZE - 1) / PAGE_SIZE;
                    if index == NAV_PREV_INDEX {
                        ui.page = ui.page.saturating_sub(1);
                    } else if ui.page + 1 < pages {
                        ui.page += 1;
                    }
                }
                render_provider_page();
                return true;
            }
            let global_index = {
                let ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                ui.page * PAGE_SIZE + index
            };
            let Some((_, entry)) = current_provider_entry(global_index) else {
                return true;
            };
            play_menu_click();
            if entry.kind == CONTROL_GROUP {
                settle_edit();
                {
                    let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    ui.path.push(global_index);
                    ui.page = 0;
                }
                render_provider_page();
            } else if entry.kind == CONTROL_TOGGLE {
                settle_edit();
                toggle_control(global_index);
            } else if entry.kind == CONTROL_ENUM {
                settle_edit();
                cycle_enum(global_index);
            } else if entry.kind == CONTROL_KEY {
                settle_edit();
                start_key_capture(global_index);
            } else {
                let editing_same = {
                    let ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    ui.edit
                        .as_ref()
                        .is_some_and(|edit| edit.control == global_index)
                };
                if editing_same {
                    if let Err(error) = try_commit_edit() {
                        log::warn!("MOD SETTINGS: invalid input: {error}");
                    }
                } else {
                    settle_edit();
                    start_edit(global_index);
                }
            }
        }
        View::Closed => {}
    }
    true
}

fn record_restart_change(
    provider: &ProviderInfo,
    entry: &EntryInfo,
    old_value: &str,
    new_value: &str,
) {
    if !entry.restart_required {
        return;
    }
    let Some(key) = entry.key.as_ref() else {
        return;
    };
    let mut baselines = RESTART_BASELINES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut position = baselines
        .iter()
        .position(|b| b.provider == provider.id && b.key.as_bytes() == key.as_bytes());
    let baseline = if let Some(index) = position {
        baselines[index].value.clone()
    } else {
        baselines.push(RestartBaseline {
            provider: provider.id.clone(),
            key: key.clone(),
            value: old_value.to_string(),
        });
        position = Some(baselines.len() - 1);
        old_value.to_string()
    };
    if new_value == baseline {
        if let Some(index) = position {
            baselines.remove(index);
        }
    }
    let required = !baselines.is_empty();
    let was = RESTART_REQUIRED.swap(required, Ordering::Relaxed);
    if required && !was {
        log::info!("MOD SETTINGS: restart required flag set");
    } else if !required && was {
        RESTART_WARN_BEEP_PHASE.store(false, Ordering::Relaxed);
        log::info!("MOD SETTINGS: restart required flag cleared (values restored)");
    }
}

unsafe fn toggle_control(index: usize) {
    let Some((provider, entry)) = current_provider_entry(index) else {
        return;
    };
    let current = manifest::provider_value(&provider, &entry);
    let next = if current == "ON" { "OFF" } else { "ON" };
    match manifest::apply_entry_value(&provider, &entry, next) {
        Ok(updated) => {
            record_restart_change(&provider, &entry, &current, &updated);
            refresh_provider_labels();
            log::info!("MOD SETTINGS: {} / {} updated", provider.id, entry.label);
        }
        Err(error) => {
            log::error!(
                "MOD SETTINGS: {} rejected {} update: {error}",
                provider.id,
                entry.label
            );
        }
    }
}

unsafe fn cycle_enum(index: usize) {
    let Some((provider, entry)) = current_provider_entry(index) else {
        return;
    };
    if entry.kind != CONTROL_ENUM || entry.choices.is_empty() {
        return;
    }
    let current = manifest::provider_value(&provider, &entry);
    let position = entry
        .choices
        .iter()
        .position(|choice| choice == &current)
        .unwrap_or(0);
    let next = &entry.choices[(position + 1) % entry.choices.len()];
    match manifest::apply_entry_value(&provider, &entry, next) {
        Ok(updated) => {
            record_restart_change(&provider, &entry, &current, &updated);
            refresh_provider_labels();
            log::info!("MOD SETTINGS: {} / {} updated", provider.id, entry.label);
        }
        Err(error) => {
            log::error!(
                "MOD SETTINGS: {} rejected {} update: {error}",
                provider.id,
                entry.label
            );
        }
    }
}

unsafe fn start_edit(index: usize) {
    let Some((provider, entry)) = current_provider_entry(index) else {
        return;
    };
    let buffer = manifest::provider_value(&provider, &entry);
    {
        let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        ui.edit = Some(EditSession {
            control: index,
            buffer: buffer.clone(),
            down: 0,
            key_down: [0; 4],
            key_primed: false,
        });
    }
    let label = format!(
        "{}: {}_{}{}",
        entry.label,
        buffer,
        "",
        restart_suffix(&entry)
    );
    update_control_item_label(index, label.as_bytes());
}

unsafe fn start_key_capture(index: usize) {
    let Some((_, entry)) = current_provider_entry(index) else {
        return;
    };
    {
        let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        ui.edit = Some(EditSession {
            control: index,
            buffer: String::new(),
            down: 0,
            key_down: [0; 4],
            key_primed: false,
        });
    }
    let label = format!("{}: PRESS A KEY{}", entry.label, restart_suffix(&entry));
    update_control_item_label(index, label.as_bytes());
}

unsafe fn settle_edit() {
    let control = {
        let ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        ui.edit.as_ref().map(|edit| edit.control)
    };
    let Some(control) = control else {
        return;
    };
    let kind = current_provider_entry(control).map(|(_, entry)| entry.kind);
    if kind != Some(CONTROL_TEXT) {
        cancel_edit();
        return;
    }
    if let Err(error) = try_commit_edit() {
        log::warn!("MOD SETTINGS: discarding invalid input: {error}");
        cancel_edit();
    }
}

unsafe fn try_commit_edit() -> Result<(), String> {
    let index = {
        let ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(edit) = ui.edit.as_ref() else {
            return Ok(());
        };
        edit.control
    };
    let buffer = {
        let ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        ui.edit
            .as_ref()
            .map(|edit| edit.buffer.clone())
            .unwrap_or_default()
    };
    let Some((provider, entry)) = current_provider_entry(index) else {
        return Err("control disappeared".into());
    };
    if entry.kind != CONTROL_TEXT {
        let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        ui.edit = None;
        return Ok(());
    }
    let old_value = manifest::provider_value(&provider, &entry);
    let updated = manifest::apply_entry_value(&provider, &entry, &buffer)?;
    {
        let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        ui.edit = None;
    }
    record_restart_change(&provider, &entry, &old_value, &updated);
    let label = control_label(&entry, &updated);
    update_control_item_label(index, label.as_bytes());
    log::info!("MOD SETTINGS: {} / {} saved", provider.id, entry.label);
    Ok(())
}

unsafe fn cancel_edit() {
    let index = {
        let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(edit) = ui.edit.take() else {
            return;
        };
        edit.control
    };
    let Some((provider, entry)) = current_provider_entry(index) else {
        return;
    };
    let value = manifest::provider_value(&provider, &entry);
    let label = control_label(&entry, &value);
    update_control_item_label(index, label.as_bytes());
}

unsafe fn poll_keyboard() {
    let control = {
        let ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        ui.edit.as_ref().map(|edit| edit.control)
    };
    let Some(control) = control else {
        return;
    };
    let Some((_, entry)) = current_provider_entry(control) else {
        cancel_edit();
        return;
    };
    if entry.kind == CONTROL_KEY {
        poll_key_capture(control);
        return;
    }
    if entry.kind != CONTROL_TEXT {
        return;
    }
    let events = {
        let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(edit) = ui.edit.as_mut() else {
            return;
        };
        let mut events = Vec::new();
        for (index, (vk, input)) in KEYS.iter().enumerate() {
            let down = GetAsyncKeyState(*vk as i32) as u16 & 0x8000 != 0;
            let mask = 1u64 << index;
            let was = edit.down & mask != 0;
            if down {
                edit.down |= mask;
            } else {
                edit.down &= !mask;
            }
            if down && !was {
                events.push(*input);
            }
        }
        let enter_down = GetAsyncKeyState(ENTER_KEY as i32) as u16 & 0x8000 != 0;
        let enter_mask = 1u64 << 63;
        let enter_was = edit.down & enter_mask != 0;
        if enter_down {
            edit.down |= enter_mask;
        } else {
            edit.down &= !enter_mask;
        }
        if enter_down && !enter_was {
            events.push(KeyInput::Enter);
        }
        events
    };
    for event in events {
        match event {
            KeyInput::Char(ch) => unsafe { type_edit_char(ch) },
            KeyInput::Backspace => unsafe { backspace_edit() },
            KeyInput::Enter => unsafe {
                if let Err(error) = try_commit_edit() {
                    log::warn!("MOD SETTINGS: invalid input: {error}");
                }
            },
        }
    }
}

unsafe fn poll_key_capture(control: usize) {
    let mut pressed = None;
    let primed = {
        let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(edit) = ui.edit.as_mut() else {
            return;
        };
        if edit.control != control {
            return;
        }
        if !edit.key_primed {
            for vk in 7usize..=255 {
                let down = GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0;
                if down {
                    edit.key_down[vk / 64] |= 1u64 << (vk % 64);
                }
            }
            edit.key_primed = true;
            false
        } else {
            for vk in 7usize..=255 {
                let down = GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0;
                let was = edit.key_down[vk / 64] & (1u64 << (vk % 64)) != 0;
                if down {
                    edit.key_down[vk / 64] |= 1u64 << (vk % 64);
                } else {
                    edit.key_down[vk / 64] &= !(1u64 << (vk % 64));
                }
                if down && !was {
                    pressed = Some(vk as u32);
                    break;
                }
            }
            true
        }
    };
    if !primed {
        return;
    }
    if let Some(vk) = pressed {
        if vk == 0x1b {
            cancel_edit();
        } else {
            commit_key_capture(control, vk);
        }
    }
}

unsafe fn commit_key_capture(index: usize, vk: u32) {
    let Some((provider, entry)) = current_provider_entry(index) else {
        cancel_edit();
        return;
    };
    if entry.kind != CONTROL_KEY {
        cancel_edit();
        return;
    }
    let old_value = manifest::provider_value(&provider, &entry);
    let updated = match manifest::apply_entry_value(&provider, &entry, &vk.to_string()) {
        Ok(updated) => updated,
        Err(error) => {
            log::warn!(
                "MOD SETTINGS: {} rejected {} binding: {error}",
                provider.id,
                entry.label
            );
            cancel_edit();
            return;
        }
    };
    {
        let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if ui.edit.as_ref().is_some_and(|edit| edit.control == index) {
            ui.edit = None;
        }
    }
    record_restart_change(&provider, &entry, &old_value, &updated);
    let label = control_label(&entry, &updated);
    update_control_item_label(index, label.as_bytes());
    log::info!(
        "MOD SETTINGS: {} / {} bound to {:?} ({updated})",
        provider.id,
        entry.label,
        key_name(&updated)
    );
}

unsafe fn type_edit_char(ch: char) {
    let updated = {
        let control_index = {
            let ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            ui.edit.as_ref().map(|edit| edit.control)
        };
        let Some(control_index) = control_index else {
            return;
        };
        let Some((_, entry)) = current_provider_entry(control_index) else {
            return;
        };
        let allowed = match ch {
            '0'..='9' => ALLOW_DIGITS,
            '.' => ALLOW_DOT,
            ',' => ALLOW_COMMA,
            '-' => ALLOW_MINUS,
            _ => 0,
        };
        let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(edit) = ui.edit.as_mut() else {
            return;
        };
        if allowed == 0 || entry.allowed & allowed == 0 || edit.buffer.len() >= entry.max_len {
            return;
        }
        edit.buffer.push(ch);
        let suffix = restart_suffix(&entry);
        (
            entry.label.clone(),
            edit.buffer.clone(),
            control_index,
            suffix,
        )
    };
    let label = format!("{}: {}_{}{}", updated.0, updated.1, "", updated.3);
    update_control_item_label(updated.2, label.as_bytes());
}

unsafe fn backspace_edit() {
    let updated = {
        let control_index = {
            let ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            ui.edit.as_ref().map(|edit| edit.control)
        };
        let Some(control_index) = control_index else {
            return;
        };
        let Some((_, entry)) = current_provider_entry(control_index) else {
            return;
        };
        let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(edit) = ui.edit.as_mut() else {
            return;
        };
        edit.buffer.pop();
        let suffix = restart_suffix(&entry);
        (
            entry.label.clone(),
            edit.buffer.clone(),
            control_index,
            suffix,
        )
    };
    let label = format!("{}: {}_{}{}", updated.0, updated.1, "", updated.3);
    update_control_item_label(updated.2, label.as_bytes());
}

unsafe fn create_restart_warning() -> Option<usize> {
    let mut style = style_snapshot()?;
    style.text_color = RESTART_WARN_TEXT_RED;
    style.font = MAIN_MENU_BUTTON_FONT.to_owned();
    style.font_scale = RESTART_WARN_FONT_SCALE;
    style.back = THICK_BORDER_ART.to_owned();
    style.focus = THICK_BORDER_ART.to_owned();
    style.pressed = THICK_BORDER_ART.to_owned();
    style.clickable = 1;
    style.focusable = 1;
    let frame_height = read::<i32>(FRAME_HEIGHT) as f32;
    let half_height = if frame_height.is_finite() && frame_height > 0.0 {
        frame_height * 0.5
    } else {
        360.0
    };
    let y = -half_height + RESTART_WARN_TOP_MARGIN + RESTART_WARN_HEIGHT * 0.5;
    let gui = create_button(
        &style,
        RESTART_WARN_NAME,
        RESTART_WARN_TEXT,
        0.0,
        y,
        RESTART_WARN_WIDTH,
        RESTART_WARN_HEIGHT,
    )?;
    write(gui + GUI_COLOR_R, RESTART_WARN_COLOR_R);
    write(gui + GUI_COLOR_G, RESTART_WARN_COLOR_G);
    write(gui + GUI_COLOR_B, RESTART_WARN_COLOR_B);
    write(gui + offset_of!(Gui, clickable), 1u8);
    write(gui + offset_of!(Body, focusable), 1u8);
    let media: usize = read(gui + GUI_MEDIA_HANDLE);
    RESTART_WARN_MEDIA.store(media, Ordering::Relaxed);
    log::info!("MOD SETTINGS: restart warning media handle {media:#x}");
    Some(gui)
}

unsafe fn flash_restart_warning() {
    if !RESTART_REQUIRED.load(Ordering::Relaxed) {
        return;
    }
    let scan = gui::scan_gui_list();
    if !scan.complete {
        return;
    }
    let Some(gui) = scan.elements.iter().copied().find(|&gui| {
        read::<i32>(gui + hf_mod_support::native::OFF_ACTIVE) == 2
            && gui::cstr_is(gui + gui::GUI_NAME, bare(RESTART_WARN_NAME))
    }) else {
        RESTART_WARN_BEEP_PHASE.store(false, Ordering::Relaxed);
        return;
    };
    let mut media = RESTART_WARN_MEDIA.load(Ordering::Relaxed);
    if media == 0 {
        media = read::<usize>(gui + GUI_MEDIA_HANDLE);
        if media != 0 {
            RESTART_WARN_MEDIA.store(media, Ordering::Relaxed);
        }
    }
    let visible = (time::now_ms() / RESTART_FLASH_PERIOD_MS) % 2 == 0;
    if media != 0 {
        write(gui + GUI_MEDIA_HANDLE, if visible { media } else { 0 });
    }
    let was = RESTART_WARN_BEEP_PHASE.swap(visible, Ordering::Relaxed);
    if visible && !was {
        play_menu_click();
    }
}

/// Per-frame safety and text-field keyboard polling.
pub(crate) fn tick() {
    if PAGE_ACTIVE.load(Ordering::Relaxed) {
        unsafe {
            let scan = gui::scan_gui_list();
            if scan.complete {
                let active = |name: &[u8]| {
                    scan.elements.iter().copied().any(|gui| {
                        read::<i32>(gui + hf_mod_support::native::OFF_ACTIVE) == 2
                            && gui::cstr_is(gui + gui::GUI_NAME, name)
                    })
                };
                if !active(bare(TITLE_SQUARE_NAME)) || !active(bare(TITLE_BACK_NAME)) {
                    PAGE_ACTIVE.store(false, Ordering::Relaxed);
                    let mut ui = UI.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    ui.view = View::Closed;
                    ui.clear_edit();
                    ui.path.clear();
                    ui.providers.clear();
                } else {
                    poll_keyboard();
                }
            }
        }
    }
    unsafe {
        flash_restart_warning();
    }
}
