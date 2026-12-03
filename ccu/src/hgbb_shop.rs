//! Strategic-only HGBB crate offer in the native supplies room.

use std::{ffi::CStr, mem::offset_of};

use crate::{
    gui, hgbb_stock,
    native::{plausible, read, GUI_ROOT, OFF_ACTIVE},
    native_layout::{Body, Gui, Node},
    patchy::{PatchSession, ReturnType, Trampoline},
};

// Steam 1.163: City_EnterSuppliesScreen and supplyRoom, documented in
// hf_notes/hf_graphics/ui-events-and-screens.md.
const SUPPLIES_SCREEN: usize = 0x1_47fc_6fc9;
// The last direct call in supplyRoom, after the shop panels are built and
// before the native finish calls. RDI holds SUPPLIES_ROOM_BACK at this site.
const SHOP_BUILD_SEAM: usize = 0x1_401f_bc2f;
const SHOW_CURSOR_TOOLTIP: usize = 0x1_401c_5b40;
// Use the native ammo names so mainMap's hover pass shows the tooltip child.
const CRATE: &CStr = c"SUPPLIES_AMMO";
const CRATE_ICON: &CStr = c"SUPPLIES_AMMO_ICON";
// The native builder copies its context string into `gui_s1`, so this both
// names the ammo record and marks our panel.
const CRATE_CONTEXT: &CStr = c"ITEM_HGBB";
const CRATE_MARKER: &CStr = CRATE_CONTEXT;
// Native shop exit cleans up BUY_ roots, including this one.
const PURCHASE: &CStr = c"BUY_HGBB_PANEL";
const TITLE: &CStr = c"HGBB_TITLE";
const SUMMARY: &CStr = c"HGBB_SUMMARY";
const TOTAL: &CStr = c"HGBB_TOTAL";
const QUANTITY: &CStr = c"HGBB_QUANTITY";
const BUY: &CStr = c"HGBB_BUY";
const CANCEL: &CStr = c"HGBB_CANCEL";
const _: () = {
    assert!(CRATE.to_bytes().len() <= 15);
    assert!(QUANTITY.to_bytes().len() <= 15);
    assert!(BUY.to_bytes().len() <= 15 && CANCEL.to_bytes().len() <= 15);
};
// Depth of the layer that paints the ammo crate in the hall art. `Body.z`
// divides the room offset in `SetShipZoom`, so this is the field that glues an
// element to a painted layer; the sprite parallax (`+0x64`) only moves the
// sprite quad and would desync the pick box.
const CRATE_LAYER_DEPTH: f32 = 1.8;
// Anchor at `CRATE_LAYER_DEPTH`, corrected in game from the 218.4,79.2 build:
// the icon sat 420 px right and 148 px low of the crate, which at 7/1.8 px per
// unit is 108 x 38 room units.
const CRATE_ROOM_ANCHOR: [f32; 2] = [110.4, 41.2];
// `Gui_BuildBuyAmmoPanel` arguments: the panel's own screen position, the
// shared text anchor, and the stage bump (1 for the AP/LG-style panels).
const CRATE_SCREEN_POS: [f32; 2] = [479.1, 210.2];
const CRATE_SHELF_ANCHOR: [f32; 2] = [-12.85713, -12.85713];
const CRATE_STAGE_BUMP: i32 = 1;
// Hover target: the 85x140 tooltip box, converted at 7 units per pixel (the
// builder's own rect uses natural_px / 7).
const HOVER_BOX_UNITS: [f32; 2] = [85.0 / 7.0, 140.0 / 7.0];
// Gui_BuildBuyAmmoPanel prefixes its tooltip markup with font, colour and
// centre alignment, then draws a fixed 85x140 box in `0x77000000`.
const TOOLTIP_MARKUP_PREFIX: &str = "{font=flash_large}{color=4293514025}{align=2}";
// Vertical gap before the icon cell, as in Gui_BuildBuyAmmoPanel (the gap after
// the icon is a bare line break).
const TOOLTIP_ICON_GAP: u32 = 5;
// `Media/Tex_Extra` is a plain 2D texture folder (not the 4096 atlas scan),
// and `Extra.res` is already included from media.res line 1.
const HGBB_ICON_PNG_PATH: &str = "Media/Tex_Extra/HGBB_ICON.png";
const HGBB_EXTRA_RES_PATH: &str = "Media/Tex_Extra/Extra.res";
const HGBB_ICON_RES: &[u8] = include_bytes!("../media/HGBB.res");
const HGBB_ICON_PNG: &[u8] = include_bytes!("../media/HGBB_ICON.png");
const HGBB_ICON_MARKER: &[u8] = b"Animation HGBB_ICON";
const COPY_STRING: usize = 0x1_4000_56e0;
const DRAW_SCALED_SHAPE: usize = 0x1_4005_2070;
// Native ammo table: `CVec<Ammo>` header (begin, end, capacity_end), 0x188-byte
// records; index 0 is ITEM_UNDEF.
const AMMO_LIST: usize = 0x1_43a1_3be0;
const AMMO_CREATE_UNDEF: usize = 0x1_4028_9190;
const AMMO_VECTOR_INSERT: usize = 0x1_4019_a380;
const AMMO_DESTROY: usize = 0x1_401a_5ad0;
const FIND_AMMO_INDEX: usize = 0x1_4021_abb0;
const BUILD_BUY_AMMO_PANEL: usize = 0x1_401c_c2a0;
// Ammo record fields read by the builder (0x188 stride).
const AMMO_NAME: usize = 0x08;
const AMMO_DISPLAY: usize = 0x28;
const AMMO_LINE_1: usize = 0x48;
const AMMO_LINE_2: usize = 0x68;
const AMMO_ICON: usize = 0xa8;
const AMMO_PRICE: usize = 0x170;
const AMMO_TAIL_PADDING: usize = 0x184;
const GUI_LAYOUT_TEXT: usize = 0x1_4016_36d0;
const FIND_GUI: usize = 0x1_401a_9170;
const DESTROY_GUI_PREFIX: usize = 0x1_401a_9420;
const SHOP_PANEL_STAGE: i32 = 68; // Stock ammo purchase window, buyAndSellShips (0x1401d1740).
const SHOP_TEXT_COLOR: u32 = 0xffe2d7b3;
const SHOP_CENTER_ALIGN: i32 = 2;
const SLIDER_SIZE: usize = 0xea8;
const SLIDER_CTOR: usize = 0x1_4012_b4a0;
const SLIDER_INIT_SLOT: usize = 0x358;
const SLIDER_SET_VALUE: usize = 0x1_4016_bf00;
const SLIDER_RENDER_VALUE: usize = 0xe70;
const SLIDER_IS_FLOAT: usize = 0xe71;
// Slider_DragValueToCursor sets the value before calling Gui_HandleSliderChange.
// RBX holds the live slider. Update our readout before replaying stock handling.
const SLIDER_CHANGE_SEAM: usize = 0x1_4012_eba8;
const GUI_HANDLE_SLIDER_CHANGE: usize = 0x1_4015_74b0;

/// Install the shop icon through the free `Midground6` include slot.
///
/// The release pack may already ship the two files; writing them from the DLL
/// keeps a DLL-only install self-contained. A failed write only costs the icon,
/// not the shop, so it is logged and ignored.
pub(crate) fn install_media() {
    match std::fs::read(HGBB_ICON_PNG_PATH) {
        Ok(existing) if existing == HGBB_ICON_PNG => {}
        Ok(_) => log::warn!("CCU: {HGBB_ICON_PNG_PATH} exists with different content"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::write(HGBB_ICON_PNG_PATH, HGBB_ICON_PNG) {
                Ok(()) => log::info!("CCU: installed {HGBB_ICON_PNG_PATH}"),
                Err(error) => log::warn!("CCU: could not install {HGBB_ICON_PNG_PATH}: {error}"),
            }
        }
        Err(error) => log::warn!("CCU: could not read {HGBB_ICON_PNG_PATH}: {error}"),
    }

    let existing = std::fs::read(HGBB_EXTRA_RES_PATH).unwrap_or_default();
    if existing
        .windows(HGBB_ICON_MARKER.len())
        .any(|window| window == HGBB_ICON_MARKER)
    {
        return;
    }
    let mut merged = existing;
    if !merged.is_empty() && !merged.ends_with(b"\n") {
        merged.push(b'\n');
    }
    merged.extend_from_slice(HGBB_ICON_RES);
    match std::fs::write(HGBB_EXTRA_RES_PATH, &merged) {
        Ok(()) => log::info!("CCU: appended HGBB_ICON to {HGBB_EXTRA_RES_PATH}"),
        Err(error) => log::warn!("CCU: could not append HGBB_ICON: {error}"),
    }
}

/// # Safety
/// Serialized initialization against the verified Steam 1.163 image.
pub(crate) unsafe fn install(session: &mut PatchSession) -> Result<(), String> {
    let mut build = Trampoline::new();
    build.absolute_call(SHOW_CURSOR_TOOLTIP as *const ());
    build.preserved_call(
        add_crate as *const (),
        &[0x48, 0x89, 0xf9], // mov rcx, rdi (the native room)
        &[],
        ReturnType::None,
    );
    build.relative_jump(SHOP_BUILD_SEAM + 5);
    session
        .detour_trampoline(SHOP_BUILD_SEAM, 5, build)
        .map_err(|error| error.to_string())?;

    let mut slider = Trampoline::new();
    slider.preserved_call(
        update_slider as *const (),
        &[0x48, 0x89, 0xd9], // mov rcx, rbx
        &[],
        ReturnType::None,
    );
    slider.absolute_call(GUI_HANDLE_SLIDER_CHANGE as *const ());
    slider.relative_jump(SLIDER_CHANGE_SEAM + 5);
    session
        .detour_trampoline(SLIDER_CHANGE_SEAM, 5, slider)
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// # Safety
/// Called by supplyRoom on the game thread with its just-created live parent.
unsafe extern "C" fn add_crate(room: usize) {
    if room == 0 {
        return;
    }
    if find(PURCHASE).is_some() {
        close_purchase();
    }
    let Some(index) = ensure_ammo_record() else {
        log::warn!("CCU: could not register {CRATE_CONTEXT:?}; no HGBB offer this visit");
        return;
    };
    // Build the panel exactly as `supplyRoom` does for a real ammo type: the
    // parent gets the shelf sprite at the panel scale, the child is the native
    // tooltip (85x140 box, mesh colour, hidden at opacity 0).
    let build: unsafe extern "C" fn(
        *const u8,
        *const u8,
        *const [f32; 2],
        usize,
        f32,
        *const [f32; 2],
        i32,
    ) = std::mem::transmute(BUILD_BUY_AMMO_PANEL);
    build(
        CRATE_CONTEXT.as_ptr().cast(),
        c"HGBB_ICON".as_ptr().cast(),
        &CRATE_SCREEN_POS,
        room,
        CRATE_LAYER_DEPTH,
        &CRATE_SHELF_ANCHOR,
        CRATE_STAGE_BUMP,
    );
    let Some(offer) = find_offer() else {
        log::warn!("CCU: native builder returned no HGBB panel");
        return;
    };
    // The hall painting already shows the crate, so the shelf sprite stays
    // invisible; it only provides the pick box and the panel scale. Hover then
    // reveals the tooltip's ring icon, exactly like a vanilla ammo panel.
    hide_background_sprites(offer);
    // Vanilla hovers the whole shelf art, not just the ring. Match the tooltip
    // box so the rectangle's area is the hover target.
    size_hit_box(offer, HOVER_BOX_UNITS[0], HOVER_BOX_UNITS[1]);
    let left = hgbb_stock::shop_quote().map(|quote| quote.crates_left);
    if let Some(tooltip) = first_child(offer) {
        set_offer_label(tooltip, left);
    }
    log::info!(
        "CCU: HGBB native panel built (ammo index {index}, anchor {:.2},{:.2})",
        CRATE_ROOM_ANCHOR[0],
        CRATE_ROOM_ANCHOR[1],
    );
}

/// # Safety
/// `element` is the live native GUI from the game-thread click callback.
pub(crate) unsafe fn on_click(name: &str, element: usize, button: usize) -> bool {
    if name.as_bytes() == CRATE.to_bytes() || name.as_bytes() == CRATE_ICON.to_bytes() {
        let owner = if name.as_bytes() == CRATE.to_bytes() {
            element
        } else {
            gui::master_node(element)
        };
        if owner == 0 {
            return false;
        }
        if gui_string(owner, offset_of!(Gui, gui_s1)).as_bytes() != CRATE_MARKER.to_bytes() {
            // A native ammo panel with the same name family; let the game handle it.
            return false;
        }
        if button as u32 == 1 && read::<u8>(SUPPLIES_SCREEN) != 0 && find(PURCHASE).is_none() {
            open_purchase(element);
        }
        return true;
    }
    let buy = name.as_bytes() == BUY.to_bytes();
    let cancel = name.as_bytes() == CANCEL.to_bytes();
    if !buy && !cancel {
        if matches!(name, "SUPPLIES_AMMO" | "AMMO_BUY_ENTRY")
            && read::<u8>(SUPPLIES_SCREEN) != 0
            && find(PURCHASE).is_some()
        {
            close_purchase();
        }
        return false;
    }
    let Some(panel) = find(PURCHASE).filter(|&panel| gui::master_node(element) == panel) else {
        return true;
    };
    if button as u32 != 1 || read::<u8>(SUPPLIES_SCREEN) == 0 || read::<i32>(panel + OFF_ACTIVE) < 2
    {
        return true;
    }
    if cancel {
        close_purchase();
        return true;
    }
    let Some(quantity) = find_child(panel, QUANTITY).and_then(|slider| selected_crates(slider))
    else {
        return true;
    };
    match hgbb_stock::buy_crates(quantity) {
        Ok(receipt) => {
            close_purchase();
            if let Some(offer) = find_offer() {
                if let Some(tooltip) = first_child(offer) {
                    set_offer_label(tooltip, Some(receipt.crates_left));
                }
            }
            let rounds = quantity * hgbb_stock::CRATE_ROUNDS;
            let paid = quantity as i32 * hgbb_stock::CRATE_PRICE;
            log::info!(
                "CCU: bought {quantity} HGBB crates ({rounds} rounds) for {paid} gold; \
                 campaign stock {}, shop has {} crates left",
                receipt.rounds,
                receipt.crates_left,
            );
        }
        Err(message) => {
            if let Some(total) = find_child(panel, TOTAL) {
                set_label(total, message);
            }
            log::debug!("CCU: HGBB purchase declined: {message}");
        }
    }
    true
}

/// # Safety
/// Game thread; the offer and the native shop scene are live.
unsafe fn open_purchase(offer: usize) {
    let Some(quote) = hgbb_stock::shop_quote() else {
        if let Some(tooltip) = first_child(offer) {
            set_offer_label(tooltip, None);
        }
        return;
    };
    let limit = quote.limit();
    if limit == 0 {
        log::debug!("CCU: HGBB shop unavailable: {}", quote.unavailable_reason());
        if let Some(tooltip) = first_child(offer) {
            set_offer_label(tooltip, None);
        }
        return;
    }
    let root: usize = read(GUI_ROOT);
    if !plausible(root) {
        return;
    }
    let destroy: unsafe extern "C" fn(*const i8) = std::mem::transmute(DESTROY_GUI_PREFIX);
    destroy(c"BUY_PNL".as_ptr());
    let Some(panel) = add_control(root, PURCHASE, [0.0, 0.0], [340.0, 252.0]) else {
        return;
    };
    let title = format!("HGBB x{}", hgbb_stock::CRATE_ROUNDS);
    let summary = format!(
        "{} GOLD PER CRATE  |  {} LEFT",
        hgbb_stock::CRATE_PRICE,
        quote.crates_left,
    );
    let initial_total = purchase_total(1);
    for (name, position, size, text) in [
        (TITLE, [0.0, -87.0], [292.0, 34.0], title.as_str()),
        (SUMMARY, [0.0, -50.0], [292.0, 22.0], summary.as_str()),
        (TOTAL, [0.0, -13.0], [292.0, 30.0], initial_total.as_str()),
        (BUY, [-72.0, 86.0], [126.0, 42.0], "BUY"),
        (CANCEL, [72.0, 86.0], [126.0, 42.0], "CANCEL"),
    ] {
        let Some(control) = add_control(panel as usize, name, position, size) else {
            close_purchase();
            return;
        };
        set_label(control as usize, text);
    }
    if !add_slider(panel as usize, limit) {
        close_purchase();
        return;
    }
    // Like the stock shop, build the children at local stage zero and assign
    // the screen-space stage to the parent only after the complete tree exists.
    panel
        .add(offset_of!(Body, stage))
        .cast::<i32>()
        .write_unaligned(SHOP_PANEL_STAGE);
    log::info!("CCU: HGBB purchase panel opened (limit {limit})");
}

fn purchase_total(quantity: u32) -> String {
    let cost = quantity as i32 * hgbb_stock::CRATE_PRICE;
    format!("{quantity} CRATES  |  {cost} GOLD")
}

/// # Safety
/// Game thread with the slider borrowed from the native cursor-drag handler.
unsafe extern "C" fn update_slider(slider: usize) {
    if !gui::cstr_is(slider + gui::GUI_NAME, QUANTITY.to_bytes()) {
        return;
    }
    let Some(panel) = find(PURCHASE).filter(|&panel| gui::master_node(slider) == panel) else {
        return;
    };
    if let Some(quantity) = selected_crates(slider) {
        if let Some(total) = find_child(panel, TOTAL) {
            set_label(total, &purchase_total(quantity));
        }
    }
}

/// # Safety
/// `slider` is the live native slider of the HGBB purchase panel.
unsafe fn selected_crates(slider: usize) -> Option<u32> {
    let value = read::<f32>(slider + offset_of!(Gui, value));
    let max = read::<f32>(slider + offset_of!(Gui, max));
    (value.is_finite() && (0.0..=max).contains(&value) && max <= hgbb_stock::SHOP_CRATES as f32)
        .then_some(value.round() as u32)
}

/// # Safety
/// `parent` and the newly constructed `control` are live on the game thread.
/// Attaching transfers cleanup to the game's GUI tree.
unsafe fn attach_child(parent: usize, control: *mut u8) {
    let attach: unsafe extern "C" fn(usize, *mut u8, usize, usize) =
        std::mem::transmute(read::<usize>(read::<usize>(parent) + 0x50));
    attach(parent, control, 0, 0);
}

/// Register `ITEM_HGBB` in the native ammo table if it is missing.
///
/// The record only feeds `Gui_BuildBuyAmmoPanel` (display lines, icon cell,
/// price); it carries no ballistics, so nothing selects it in combat. Returns
/// the table index. Every game-owned allocation goes through the game's own
/// create/insert/destroy calls, never Rust ownership.
///
/// # Safety
/// Game thread with the ammo table already populated (`DefineAmmos`).
unsafe fn ensure_ammo_record() -> Option<usize> {
    let find: unsafe extern "C" fn(*const u8) -> i32 = std::mem::transmute(FIND_AMMO_INDEX);
    let existing = find(CRATE_CONTEXT.as_ptr().cast());
    if existing > 0 {
        return Some(existing as usize);
    }
    let mut temp = [0u8; 0x188];
    let create: unsafe extern "C" fn(*mut u8) -> usize = std::mem::transmute(AMMO_CREATE_UNDEF);
    create(temp.as_mut_ptr());
    let end = read::<usize>(AMMO_LIST + 8);
    let insert: unsafe extern "C" fn(*mut usize, usize, *const u8) -> usize =
        std::mem::transmute(AMMO_VECTOR_INSERT);
    let record = insert(AMMO_LIST as *mut usize, end, temp.as_ptr());
    let destroy: unsafe extern "C" fn(*mut u8) = std::mem::transmute(AMMO_DESTROY);
    destroy(temp.as_mut_ptr());
    if record == 0 {
        return None;
    }
    set_native_string(record, AMMO_NAME, CRATE_CONTEXT);
    set_native_string(record, AMMO_DISPLAY, c"HGBB");
    set_native_string(record, AMMO_LINE_1, c"HGBB");
    set_native_string(record, AMMO_LINE_2, c"1 GOLD");
    set_native_string(record, AMMO_ICON, c"HGBB_ICON");
    (record as *mut u32)
        .byte_add(AMMO_PRICE)
        .write_unaligned(hgbb_stock::CRATE_PRICE as u32);
    // The template never initialises the trailing padding; zero it so no
    // consumer sees stack residue.
    (record as *mut u32)
        .byte_add(AMMO_TAIL_PADDING)
        .write_unaligned(0);
    log::info!("CCU: appended ITEM_HGBB to the native ammo table");
    let index = find(CRATE_CONTEXT.as_ptr().cast());
    (index > 0).then_some(index as usize)
}

/// Assign an `EscadraString` inside a native ammo record.
///
/// # Safety
/// `record + offset` is a live game-owned string in the ammo table.
unsafe fn set_native_string(record: usize, offset: usize, value: &CStr) {
    let assign: unsafe extern "C" fn(usize, *const u8, usize) -> usize =
        std::mem::transmute(COPY_STRING);
    assign(
        record + offset,
        value.as_ptr().cast(),
        value.to_bytes().len(),
    );
}

/// Make every background sprite fully transparent while keeping its size, so
/// the panel keeps its pick box but nothing is drawn until the tooltip shows.
///
/// The sprite tint (`+0x118`) does not affect the draw, so the sprite scale is
/// zeroed instead of its alpha.
///
/// # Safety
/// `gui` is a live native GUI whose background sprites are already loaded.
unsafe fn hide_background_sprites(gui: usize) {
    let begin = read::<usize>(gui + offset_of!(Body, sprites));
    let end = read::<usize>(gui + offset_of!(Body, sprites) + 8);
    if begin == 0 || end < begin || end - begin > 0x1000 {
        return;
    }
    let mut cursor = begin;
    while cursor + 8 <= end {
        let sprite = read::<usize>(cursor);
        cursor += 8;
        if sprite != 0 {
            (sprite as *mut f32).byte_add(0x68).write_unaligned(0.0);
            (sprite as *mut f32).byte_add(0x6c).write_unaligned(0.0);
        }
    }
}

/// Resize a GUI's mesh and hit box to `width x height` room units.
///
/// `Body_PickAtPoint` tests the rect at `+0x218/+0x21c` and needs a non-zero
/// radius, so widening the box is what makes the whole tooltip area hoverable.
///
/// # Safety
/// `gui` is a live native GUI on the game thread.
unsafe fn size_hit_box(gui: usize, width: f32, height: f32) {
    let draw: unsafe extern "C" fn(usize, f32, f32, i32) = std::mem::transmute(DRAW_SCALED_SHAPE);
    draw(gui, width, height, -1);
}

/// Rebuild a GUI's text grid from a plain label.
///
/// # Safety
/// `element` is a live native GUI on the game thread.
unsafe fn layout_text(element: usize, label: &str) {
    let mut native_string = [0u8; 0x20];
    let copy: unsafe extern "C" fn(usize, *const u8, usize) -> usize =
        std::mem::transmute(COPY_STRING);
    copy(
        native_string.as_mut_ptr() as usize,
        label.as_ptr(),
        label.len(),
    );
    let layout: unsafe extern "C" fn(usize, usize) = std::mem::transmute(GUI_LAYOUT_TEXT);
    layout(element, native_string.as_mut_ptr() as usize);
}

/// Read one of the game's `EscadraString` fields for diagnostics.
///
/// # Safety
/// `element + offset` is a live native string on the game thread.
unsafe fn gui_string(element: usize, offset: usize) -> String {
    let length = read::<u64>(element + offset + 0x10) as usize;
    if length > 64 {
        return "<long>".to_string();
    }
    let max_length = read::<u64>(element + offset + 0x18);
    let pointer = if max_length > 15 {
        read::<usize>(element + offset)
    } else {
        element + offset
    };
    let mut bytes = Vec::with_capacity(length);
    for index in 0..length {
        bytes.push(read::<u8>(pointer + index));
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// # Safety
/// `parent` is the live native GUI parent and takes ownership of the control.
unsafe fn add_control(
    parent: usize,
    name: &CStr,
    [x, y]: [f32; 2],
    [width, height]: [f32; 2],
) -> Option<*mut u8> {
    let control = gui::allocate_gui();
    if control.is_null() {
        return None;
    }
    let clickable = name == CRATE || name == BUY || name == CANCEL;
    // Use the generic game assets from buyAndSellShips, with HGBB's own nodes
    // and label text. No ammo record is involved in setting up the panel.
    let [background, focus, pressed, font] = if name == CRATE {
        [
            c"gui_std",
            c"gui_std_focus",
            c"gui_std_click",
            c"flash_large",
        ]
    } else if name == PURCHASE {
        [
            c"gui_mil_7",
            c"gui_mil_7",
            c"gui_mil_7",
            c"flash_large_shadow",
        ]
    } else if clickable {
        [
            c"gui_mil",
            c"gui_mil_focus",
            c"gui_mil_click",
            c"pollock_30",
        ]
    } else if name == TITLE {
        [c"", c"", c"", c"dinpro_30_black"]
    } else {
        [c"", c"", c"", c"dinpro_14_bold"]
    };
    attach_child(parent, control);
    let init: gui::GuiInitFn =
        std::mem::transmute(read::<usize>(read::<usize>(control as usize) + 0x2c0));
    init(
        control,
        name.as_ptr().cast(),
        x,
        y,
        width,
        height,
        c"".as_ptr().cast(),
        background.as_ptr().cast(),
        focus.as_ptr().cast(),
        pressed.as_ptr().cast(),
        font.as_ptr().cast(),
        1.0,
    );
    control
        .add(offset_of!(Body, focusable))
        .write(u8::from(clickable));
    control.add(offset_of!(Body, dragable)).write(0);
    control
        .add(offset_of!(Gui, clickable))
        .write(u8::from(clickable));
    let color = if name == CRATE {
        0xffffffff
    } else {
        SHOP_TEXT_COLOR
    };
    control
        .add(offset_of!(Gui, text_color))
        .cast::<u32>()
        .write_unaligned(color);
    if name != CRATE {
        control
            .add(offset_of!(Body, stage))
            .cast::<i32>()
            .write_unaligned(0);
        control
            .add(offset_of!(Gui, align))
            .cast::<i32>()
            .write_unaligned(SHOP_CENTER_ALIGN);
    }
    gui::load_gui(control as usize);
    Some(control)
}

/// # Safety
/// `panel` is the live game-owned HGBB purchase panel on the game thread.
unsafe fn add_slider(panel: usize, limit: u32) -> bool {
    // The stock shop constructs Slider, attaches it, and calls its slot +0x358
    // with slider_std/slider_mil art (0x1401d2de5..0x1401d2e80).
    let allocate: unsafe extern "C" fn(usize) -> *mut u8 = std::mem::transmute(gui::GUI_NEW);
    let construct: unsafe extern "C" fn(*mut u8) -> *mut u8 = std::mem::transmute(SLIDER_CTOR);
    let storage = allocate(SLIDER_SIZE);
    if storage.is_null() {
        return false;
    }
    let slider = construct(storage);
    attach_child(panel, slider);
    let init: unsafe extern "C" fn(
        *mut u8,
        *const i8,
        f32,
        f32,
        f32,
        f32,
        *const i8,
        f32,
        f32,
        *const i8,
        *const i8,
    ) = std::mem::transmute(read::<usize>(
        read::<usize>(slider as usize) + SLIDER_INIT_SLOT,
    ));
    init(
        slider,
        QUANTITY.as_ptr(),
        0.0,
        31.0,
        252.0,
        32.0,
        c"".as_ptr(),
        0.0,
        limit as f32,
        c"slider_std".as_ptr(),
        c"slider_mil".as_ptr(),
    );
    slider
        .add(offset_of!(Body, stage))
        .cast::<i32>()
        .write_unaligned(0);
    slider.add(offset_of!(Body, focusable)).write(1);
    slider.add(SLIDER_RENDER_VALUE).write(0); // The separate total label shows the value.
    slider.add(SLIDER_IS_FLOAT).write(0);
    gui::load_gui(slider as usize);
    let set: unsafe extern "C" fn(usize, f32) = std::mem::transmute(SLIDER_SET_VALUE);
    set(slider as usize, 1.0);
    true
}

/// First child of a native GUI from its `Node.children` list (`+0x100`).
///
/// # Safety
/// `parent` is a live native GUI on the game thread.
unsafe fn first_child(parent: usize) -> Option<usize> {
    let head = read::<usize>(parent + offset_of!(Node, children));
    if head == 0 || !plausible(head) {
        return None;
    }
    let node = read::<usize>(head);
    if node == 0 || node == head || !plausible(node) {
        return None;
    }
    let child = read::<usize>(node + 0x10);
    plausible(child).then_some(child)
}

/// # Safety
/// `panel` is a live GUI parent on the game thread; no mutation may intervene
/// before using the returned child.
unsafe fn find_child(panel: usize, name: &CStr) -> Option<usize> {
    find(name).filter(|&child| gui::master_node(child) == panel)
}

/// Find our `SUPPLIES_AMMO` panel by its marker, skipping the native ammo panels.
///
/// # Safety
/// Game thread inside the live shop with no intervening GUI mutation.
unsafe fn find_offer() -> Option<usize> {
    let scan = gui::scan_gui_list();
    for &element in &scan.elements {
        if gui::cstr_is(element + gui::GUI_NAME, CRATE.to_bytes())
            && gui_string(element, offset_of!(Gui, gui_s1)).as_bytes() == CRATE_MARKER.to_bytes()
        {
            return Some(element);
        }
    }
    None
}

/// # Safety
/// Game thread inside the live shop; the native lookup owns the registry walk.
unsafe fn find(name: &CStr) -> Option<usize> {
    let find: unsafe extern "C" fn(*const i8) -> usize = std::mem::transmute(FIND_GUI);
    let control = find(name.as_ptr());
    (control != 0).then_some(control)
}

/// # Safety
/// Game thread inside the live shop; the native destructor owns cleanup.
unsafe fn close_purchase() {
    let destroy: unsafe extern "C" fn(*const i8) = std::mem::transmute(DESTROY_GUI_PREFIX);
    destroy(PURCHASE.as_ptr());
}

/// Copy a plain label into `Gui.text`, which renders without a text grid.
///
/// # Safety
/// `element` is a live or freshly constructed native GUI on the game thread.
unsafe fn set_label(element: usize, label: &str) {
    // The game copies the bytes into its own string before returning.
    let assign: unsafe extern "C" fn(usize, *const u8, usize) -> usize =
        std::mem::transmute(COPY_STRING);
    assign(element + offset_of!(Gui, text), label.as_ptr(), label.len());
}

/// Build the native-style tooltip markup for the current stock.
///
/// `Gui_BuildBuyAmmoPanel` builds name, calibre, an inline `{animation=}`
/// icon cell and the count. Our shelf icon is the sprite, so the third line is
/// left empty and the icon fills it instead of drawing a second copy.
fn offer_markup(crates_left: Option<u32>) -> String {
    let (price_line, count_line) = match crates_left {
        Some(0) => ("SOLD OUT".to_string(), "0 ".to_string()),
        Some(left) => (
            format!("{} GOLD", hgbb_stock::CRATE_PRICE),
            format!("{left} "),
        ),
        None => ("SHOP UNAVAILABLE".to_string(), String::new()),
    };
    format!(
        "{TOOLTIP_MARKUP_PREFIX}HGBB x{}@00{price_line}@{gap} {{animation=HGBB_ICON}} @ {count_line}",
        hgbb_stock::CRATE_ROUNDS,
        gap = TOOLTIP_ICON_GAP,
    )
}

/// Lay out the tooltip markup into the child's text grid.
///
/// The rich grid is the only renderer here: `Gui.text` must stay empty or the
/// label is drawn twice.
///
/// # Safety
/// `text` is a live native GUI on the game thread.
unsafe fn set_offer_label(text: usize, crates_left: Option<u32>) {
    let markup = offer_markup(crates_left);
    layout_text(text, &markup);
    log::info!(
        "CCU: HGBB text set ({} bytes, active {})",
        markup.len(),
        read::<i32>(text + OFF_ACTIVE),
    );
    log::info!(
        "CCU: HGBB text grid {}x{} px, pos {:.2},{:.2}, align {} centered {} shift {:.2},{:.2}",
        read::<i32>(text + 0xd70),
        read::<i32>(text + 0xd74),
        read::<f32>(text + offset_of!(Body, position_x)),
        read::<f32>(text + offset_of!(Body, position_y)),
        read::<i32>(text + offset_of!(Gui, align)),
        read::<i32>(text + offset_of!(Gui, centered)),
        read::<f32>(text + offset_of!(Gui, text_shift_x)),
        read::<f32>(text + offset_of!(Gui, text_shift_y)),
    );
    log::info!(
        "CCU: HGBB box mesh radius {:.2} center {:.2},{:.2} rect {:.2}x{:.2} render {} color {:08x} opacity {:.2}",
        read::<f32>(text + 0x20c),
        read::<f32>(text + 0x210),
        read::<f32>(text + 0x214),
        read::<f32>(text + 0x218),
        read::<f32>(text + 0x21c),
        read::<u8>(text + offset_of!(Body, mesh_render)),
        read::<u32>(text + offset_of!(Body, mesh_color)),
        read::<f32>(text + offset_of!(Body, opacity)),
    );
}
