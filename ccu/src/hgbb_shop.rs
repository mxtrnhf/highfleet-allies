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
// Distinguish our offer from the native ammo panels in the same name family.
const CRATE_MARKER: &CStr = c"CCU_HGBB";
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
// buyAmmoToShip__ (0x1401cc2a0) converts sprite pixels to room units
// before applying panel scale and offset. The native shell panels use the
// same 1/7 conversion; the crate icon is drawn at natural size (scale 1.0).
const SHOP_PIXELS_PER_UNIT: f32 = 7.0;
// Slightly above the ammo crate painted in the hall art, in room units.
// Measured in game from the 85,23.5 anchor: the crate sits 95 px left and
// 63 px lower, which is 13.6 x 9.0 units at 7 px per unit.
const CRATE_ROOM_ANCHOR: [f32; 2] = [88.0, 44.0];
// Sprite parallax (`+0x64`) of a native ammo panel, which is what the 130mm
// incendiary panel uses. Any other value moves the drawing without moving the
// pick box, so hover and click stop lining up with the icon.
const SHELF_PARALLAX: f32 = 1.0;
// The Tex_Extra icon is cropped to the native 53x54 frame and drawn at its
// natural size: 1 unit per pixel, no upscaling.
const CRATE_ICON_SCALE: f32 = 1.0;
const CRATE_ICON_SIZE_UNITS: [f32; 2] = [53.0 / 7.0, 54.0 / 7.0];
// Gui_BuildBuyAmmoPanel prefixes its tooltip markup with font, colour and
// centre alignment, then draws a fixed 140x85 box in `0x77000000`.
const TOOLTIP_MARKUP_PREFIX: &str = "{font=flash_large}{color=4293514025}{align=2}";
const TOOLTIP_MESH_COLOR: u32 = 0x7700_0000;
const TOOLTIP_BOX_PIXELS: [f32; 2] = [140.0, 85.0];
// Extra vertical gap before the count so it lands under the 53 px icon instead
// of across it: the native four-line grid fills the 85 px box.
const TOOLTIP_ICON_GAP: u32 = 35;
// `Media/Tex_Extra` is a plain 2D texture folder (not the 4096 atlas scan),
// and `Extra.res` is already included from media.res line 1.
const HGBB_ICON_PNG_PATH: &str = "Media/Tex_Extra/HGBB_ICON.png";
const HGBB_EXTRA_RES_PATH: &str = "Media/Tex_Extra/Extra.res";
const HGBB_ICON_RES: &[u8] = include_bytes!("../media/HGBB.res");
const HGBB_ICON_PNG: &[u8] = include_bytes!("../media/HGBB_ICON.png");
const HGBB_ICON_MARKER: &[u8] = b"Animation HGBB_ICON";
const COPY_STRING: usize = 0x1_4000_56e0;
const SET_BACKGROUND: usize = 0x1_4001_be50;
const DRAW_SCALED_SHAPE: usize = 0x1_4005_2070;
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
    let position = CRATE_ROOM_ANCHOR;
    log::info!(
        "CCU: HGBB crate anchor {:.2},{:.2} room units",
        position[0],
        position[1]
    );
    let [width, height] = CRATE_ICON_SIZE_UNITS;
    let [box_width, box_height] = TOOLTIP_BOX_PIXELS.map(|pixels| pixels / SHOP_PIXELS_PER_UNIT);
    // Sit at the depth of a native ammo panel: copy the stage field of a
    // native `SUPPLIES_AMMO` child of this room, and put the tooltip one below
    // it, exactly like `Gui_BuildBuyAmmoPanel` clones its child before bumping
    // the parent's stage.
    let room_stage = read::<i32>(room + offset_of!(Body, stage));
    let native_stage = native_panel_stage(room);
    let tooltip_stage = native_stage.unwrap_or(room_stage);
    let crate_stage = tooltip_stage.saturating_add(1);
    log::info!(
        "CCU: HGBB room stage {room_stage}, native panel stage {native_stage:?} -> crate {crate_stage}, tooltip {tooltip_stage}",
    );
    // Native shape: SUPPLIES_AMMO carries the always-visible shelf icon;
    // SUPPLIES_AMMO_ICON is its hidden child tooltip. mainMap (0x1401432a0)
    // sets every child of a hovered SUPPLIES_AMMO to opacity 1.0.
    let Some(offer) = add_shop_element(
        room,
        CRATE,
        position,
        [width, height],
        c"",
        c"",
        c"",
        c"",
        true,
        crate_stage,
        1.0,
    ) else {
        return;
    };
    // Native room items clear `gui`; Body_PickAtPoint only converts the cursor
    // into room space when gui == 0 and scalable == 0.
    (offer as *mut u8).add(offset_of!(Body, gui)).write(0);
    set_gui_string(offer, offset_of!(Gui, gui_s1), CRATE_MARKER);
    set_background(offer, c"HGBB_ICON");
    size_background(offer, width, height);
    scale_background_sprites(offer, CRATE_ICON_SCALE);
    // Parallax: a sprite's +0x64 decides how far it shifts with the room
    // camera. The ammo crate is painted on the mid layer, so the icon takes
    // that layer's value instead of the front one it inherits by default.
    set_sprite_parallax(offer, SHELF_PARALLAX);
    log::info!(
        "CCU: HGBB parallax native {:?} ours {:?} body z {:.2} native z {:?} room back {:?}",
        native_panel_parallax(room),
        sprite_parallax(offer),
        read::<f32>(offer + offset_of!(Body, z)),
        native_panel_body_z(room),
        room_back_parallax(),
    );
    // The tooltip sits on the icon's own anchor, one stage lower, and starts
    // hidden at opacity 0.0. `mainMap` raises it on hover enter and the leave
    // branch lowers it again; both walk the children of a hovered SUPPLIES_AMMO.
    // A child is placed relative to its parent, so (0, 0) is the icon's anchor.
    let Some(tooltip) = add_shop_element(
        offer,
        CRATE_ICON,
        [0.0, 0.0],
        [box_width, box_height],
        c"",
        c"",
        c"",
        c"flash_large",
        false,
        tooltip_stage,
        1.0,
    ) else {
        return;
    };
    (tooltip as *mut u8).add(offset_of!(Body, gui)).write(0);
    (tooltip as *mut u8)
        .add(offset_of!(Body, focusable))
        .write(0);
    // The native tooltip centres its text grid on the box; without this the
    // lines start at the box edge and sit off the icon.
    (tooltip as *mut u8)
        .add(offset_of!(Gui, centered))
        .cast::<i32>()
        .write_unaligned(1);
    (tooltip as *mut u8)
        .add(offset_of!(Body, mesh_render))
        .write(1);
    (tooltip as *mut u8)
        .add(offset_of!(Body, mesh_color))
        .cast::<u32>()
        .write_unaligned(TOOLTIP_MESH_COLOR);
    (tooltip as *mut u8)
        .add(offset_of!(Body, opacity))
        .cast::<f32>()
        .write_unaligned(0.0);
    size_background(tooltip, box_width, box_height);
    let left = hgbb_stock::shop_quote().map(|quote| quote.crates_left);
    set_offer_label(tooltip, left);
    log::info!(
        "CCU: HGBB anchors room {room:x} parent {:?} tooltip {:?}",
        gui_position(offer),
        gui_position(tooltip),
    );
    log::info!("CCU: HGBB crate attached to supplies room");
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

/// Copy a C string into one of the game's `EscadraString` fields.
///
/// # Safety
/// `element + offset` is a live, initialized native string on the game thread.
unsafe fn set_gui_string(element: usize, offset: usize, value: &CStr) {
    let assign: unsafe extern "C" fn(usize, *const u8, usize) -> usize =
        std::mem::transmute(COPY_STRING);
    assign(
        element + offset,
        value.as_ptr().cast(),
        value.to_bytes().len(),
    );
}

/// Attach a native sprite to a GUI with `SetBackground_` (0x14001be50).
///
/// This is the path `Gui_BuildBuyAmmoPanel` uses for the ammo shelf art. Unlike
/// `GUI::Load`'s name resolution, it adds the sprite to `Body.sprites`, so it
/// can be scaled and drawn by the normal body pass.
///
/// # Safety
/// `gui` is a live native GUI on the game thread.
unsafe fn set_background(gui: usize, name: &CStr) {
    let set: unsafe extern "C" fn(usize, i32, *const u8, f32, bool, i32) -> usize =
        std::mem::transmute(SET_BACKGROUND);
    set(gui, 0, name.as_ptr().cast(), -1.0, false, -1);
    gui::load_gui(gui);
}

/// Size the GUI's background sprite to the control box.
///
/// # Safety
/// `gui` is a live native GUI with a background sprite.
unsafe fn size_background(gui: usize, width: f32, height: f32) {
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

/// Scale every background sprite of a GUI by `scale`.
///
/// The animation's native size is in atlas pixels; the GUI background draws it
/// at 1 unit per pixel, so a 53 x 54 icon at scale 1.0 occupies the same room
/// as a 53/7 x 54/7 control box.
///
/// # Safety
/// `gui` is a live native GUI whose background sprites are already loaded.
unsafe fn scale_background_sprites(gui: usize, scale: f32) {
    let begin = read::<usize>(gui + offset_of!(Body, sprites));
    let end = read::<usize>(gui + offset_of!(Body, sprites) + 8);
    if begin == 0 || end < begin || end - begin > 0x1000 {
        return;
    }
    let mut cursor = begin;
    while cursor + 8 <= end {
        let sprite = read::<usize>(cursor);
        if sprite != 0 {
            (sprite as *mut f32).byte_add(0x68).write_unaligned(scale);
            (sprite as *mut f32).byte_add(0x6c).write_unaligned(scale);
        }
        cursor += 8;
    }
}

/// Build one shop GUI element without the native shell initializer.
///
/// The native initializer takes stack arguments, which are unreliable from a
/// Patchy callback. The GUI constructor already supplies the object and all
/// string/vector headers; the fields the initializer would write are set
/// directly here, and `GUI::Load` resolves the background and font.
///
/// # Safety
/// `room` is the live supplies-room GUI on the game thread.
#[allow(clippy::too_many_arguments)]
unsafe fn add_shop_element(
    room: usize,
    name: &CStr,
    position: [f32; 2],
    [width, height]: [f32; 2],
    background: &CStr,
    focus: &CStr,
    pressed: &CStr,
    font: &CStr,
    clickable: bool,
    stage: i32,
    font_scale: f32,
) -> Option<usize> {
    let control = gui::allocate_gui();
    if control.is_null() {
        return None;
    }
    attach_child(room, control);
    let address = control as usize;
    set_gui_string(address, offset_of!(Gui, identifier), name);
    set_gui_string(address, offset_of!(Gui, backname), background);
    set_gui_string(address, offset_of!(Gui, backname_focus), focus);
    set_gui_string(address, offset_of!(Gui, backname_use), pressed);
    set_gui_string(address, offset_of!(Gui, font), font);
    control
        .add(offset_of!(Body, meta))
        .cast::<u64>()
        .write_unaligned(0x8000000000000);
    control.add(offset_of!(Body, scalable)).write(0);
    control.add(offset_of!(Body, gui)).write(1);
    control
        .add(offset_of!(Body, ambient))
        .cast::<f32>()
        .write_unaligned(1.0);
    control
        .add(offset_of!(Body, help_index))
        .cast::<i32>()
        .write_unaligned(1);
    control.add(offset_of!(Body, dragable)).write(0);
    control.add(offset_of!(Body, selectable)).write(0);
    control.add(offset_of!(Body, renderlines)).write(0);
    control
        .add(offset_of!(Body, shadow))
        .cast::<f32>()
        .write_unaligned(0.0);
    control
        .add(offset_of!(Body, layer))
        .cast::<i32>()
        .write_unaligned(0);
    control
        .add(offset_of!(Body, focusable))
        .write(u8::from(clickable));
    control
        .add(offset_of!(Gui, clickable))
        .write(u8::from(clickable));
    control
        .add(offset_of!(Body, opacity))
        .cast::<f32>()
        .write_unaligned(1.0);
    control
        .add(offset_of!(Gui, font_scale))
        .cast::<f32>()
        .write_unaligned(font_scale);
    control
        .add(offset_of!(Gui, align))
        .cast::<i32>()
        .write_unaligned(SHOP_CENTER_ALIGN);
    control
        .add(offset_of!(Gui, text_color))
        .cast::<u32>()
        .write_unaligned(0xffe2d7b3);
    control
        .add(offset_of!(Body, stage))
        .cast::<i32>()
        .write_unaligned(stage);
    gui::move_gui_rect(address, position, [width, height]);
    gui::set_gui_active(address, true);
    gui::load_gui(address);
    let begin = read::<usize>(address + offset_of!(Body, sprites));
    let end = read::<usize>(address + offset_of!(Body, sprites) + 8);
    log::debug!(
        "CCU: GUI {:?} background {:?} actual_backname {:?} font {:?} media {:x} sprites {begin:x}..{end:x}",
        name,
        background,
        gui_string(address, offset_of!(Gui, backname)),
        gui_string(address, offset_of!(Gui, font)),
        read::<usize>(address + 0xb90),
    );
    if begin != 0 && begin + 8 <= end {
        let sprite = read::<usize>(begin);
        if sprite != 0 {
            log::debug!(
                "CCU:   sprite {sprite:x} size {}x{} scale {}x{}",
                read::<f32>(sprite + 0x188),
                read::<f32>(sprite + 0x18c),
                read::<f32>(sprite + 0x68),
                read::<f32>(sprite + 0x6c),
            );
        }
    }
    Some(address)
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

/// Read a GUI's body position in room units.
///
/// # Safety
/// `element` is a live native GUI on the game thread.
unsafe fn gui_position(element: usize) -> [f32; 2] {
    [
        read::<f32>(element + offset_of!(Body, position_x)),
        read::<f32>(element + offset_of!(Body, position_y)),
    ]
}

/// Stage field of the first native `SUPPLIES_AMMO` child of the room.
///
/// Native ammo panels are built by `Gui_BuildBuyAmmoPanel`, so copying their
/// stage puts the HGBB crate at the same depth in the room's draw order.
///
/// # Safety
/// `room` is the live supplies-room GUI on the game thread.
unsafe fn native_panel_stage(room: usize) -> Option<i32> {
    let head = read::<usize>(room + offset_of!(Node, children));
    if head == 0 || !plausible(head) {
        return None;
    }
    let mut node = read::<usize>(head);
    let mut visited = 0;
    while node != 0 && node != head && visited < 64 {
        visited += 1;
        let child = read::<usize>(node + 0x10);
        node = read::<usize>(node);
        if !plausible(child) || !gui::cstr_is(child + gui::GUI_NAME, CRATE.to_bytes()) {
            continue;
        }
        if gui_string(child, offset_of!(Gui, gui_s1)).as_bytes() == CRATE_MARKER.to_bytes() {
            continue;
        }
        return Some(read::<i32>(child + offset_of!(Body, stage)));
    }
    None
}

/// Parallax value of the first sprite of a native ammo panel in the room.
///
/// # Safety
/// `room` is the live supplies-room GUI on the game thread.
unsafe fn native_panel_parallax(room: usize) -> Option<f32> {
    native_panel_child(room).and_then(|panel| sprite_parallax(panel))
}

/// `Body.z` of a native ammo panel in the room.
///
/// # Safety
/// `room` is the live supplies-room GUI on the game thread.
unsafe fn native_panel_body_z(room: usize) -> Option<f32> {
    native_panel_child(room).map(|panel| read::<f32>(panel + offset_of!(Body, z)))
}

/// First native `SUPPLIES_AMMO` child of the room.
///
/// # Safety
/// `room` is the live supplies-room GUI on the game thread.
unsafe fn native_panel_child(room: usize) -> Option<usize> {
    let head = read::<usize>(room + offset_of!(Node, children));
    if head == 0 || !plausible(head) {
        return None;
    }
    let mut node = read::<usize>(head);
    let mut visited = 0;
    while node != 0 && node != head && visited < 64 {
        visited += 1;
        let child = read::<usize>(node + 0x10);
        node = read::<usize>(node);
        if !plausible(child) || !gui::cstr_is(child + gui::GUI_NAME, CRATE.to_bytes()) {
            continue;
        }
        if gui_string(child, offset_of!(Gui, gui_s1)).as_bytes() != CRATE_MARKER.to_bytes() {
            return Some(child);
        }
    }
    None
}

/// Parallax values of the room painting's layers, for diagnostics.
///
/// # Safety
/// Game thread inside the live shop.
unsafe fn room_back_parallax() -> Vec<f32> {
    let mut values = Vec::new();
    let Some(back) = find(c"SUPPLIES_ROOM_BACK") else {
        return values;
    };
    let begin = read::<usize>(back + offset_of!(Body, sprites));
    let end = read::<usize>(back + offset_of!(Body, sprites) + 8);
    if begin == 0 || end < begin || end - begin > 0x1000 {
        return values;
    }
    let mut cursor = begin;
    while cursor + 8 <= end && values.len() < 8 {
        let sprite = read::<usize>(cursor);
        cursor += 8;
        if sprite != 0 {
            values.push(read::<f32>(sprite + 0x64));
        }
    }
    values
}

/// Parallax (`+0x64`) of a GUI's first background sprite.
///
/// # Safety
/// `gui` is a live native GUI on the game thread.
unsafe fn sprite_parallax(gui: usize) -> Option<f32> {
    let begin = read::<usize>(gui + offset_of!(Body, sprites));
    let end = read::<usize>(gui + offset_of!(Body, sprites) + 8);
    if begin == 0 || end < begin || end - begin > 0x1000 {
        return None;
    }
    let sprite = read::<usize>(begin);
    (sprite != 0).then(|| read::<f32>(sprite + 0x64))
}

/// Write the parallax (`+0x64`) of every background sprite of a GUI.
///
/// # Safety
/// `gui` is a live native GUI whose background sprites are already loaded.
unsafe fn set_sprite_parallax(gui: usize, parallax: f32) {
    let begin = read::<usize>(gui + offset_of!(Body, sprites));
    let end = read::<usize>(gui + offset_of!(Body, sprites) + 8);
    if begin == 0 || end < begin || end - begin > 0x1000 {
        return;
    }
    let mut cursor = begin;
    while cursor + 8 <= end {
        let sprite = read::<usize>(cursor);
        if sprite != 0 {
            (sprite as *mut f32)
                .byte_add(0x64)
                .write_unaligned(parallax);
        }
        cursor += 8;
    }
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
        "{TOOLTIP_MARKUP_PREFIX}HGBB x{}@00{price_line}@{gap} @ {count_line}",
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
