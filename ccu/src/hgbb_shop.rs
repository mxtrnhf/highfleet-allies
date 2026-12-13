//! Strategic-only HGBB crate offer in the native supplies room.

use std::{
    ffi::CStr,
    mem::{offset_of, size_of},
    sync::atomic::{AtomicBool, Ordering},
};

use crate::{
    gui, hgbb_stock,
    memory::{rd, readable_span, vector_span},
    native::{plausible, read, GUI_ROOT, OFF_ACTIVE},
    native_layout::{Ammo, Body, Gui, Node},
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
const BUY_CONFIRM: &CStr = c"BUY_BUY";
const _: () = {
    assert!(CRATE.to_bytes().len() <= 15);
    assert!(CRATE_CONTEXT.to_bytes().len() <= 15);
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
// Hover target while the transparent art is unavailable: the 85x140 tooltip
// box, converted at 7 units per pixel (the builder's own rect scale).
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
const HGBB_BLANK_RES: &[u8] = include_bytes!("../media/HGBB_BLANK.res");
const HGBB_BLANK_PNG: &[u8] = include_bytes!("../media/HGBB_BLANK.png");
const HGBB_BLANK_PNG_PATH: &str = "Media/Tex_Extra/HGBB_BLANK.png";
const HGBB_BLANK_MARKER: &[u8] = b"Animation HGBB_BLANK";
/// True when `HGBB_BLANK` was already in `Extra.res` at startup.
///
/// A block appended during this session is not in the media registry yet, and
/// passing an unknown animation name to `Gui_BuildBuyAmmoPanel` crashes it.
static BLANK_READY: AtomicBool = AtomicBool::new(false);
const COPY_STRING: usize = 0x1_4000_56e0;
// The stock shop plays these through `playSFXSound_` (kind 0xb) after the
// transaction; intercepting BUY_BUY skips that path, so we play them ourselves.
const PLAY_SFX: usize = 0x1_402e_30e0;
const SND_SOLD: &[u8] = b"sold_01\0";
const SND_SWITCH: &[u8] = b"switch_press\0";
const SHOP_SOUND_VOLUME: f32 = 30.0;
/// Calibre index of the 180mm guns (`Stats +0x144`), the only calibre the
/// shelling feature fires from: Sarmat and Squall. Used only while the purchase
/// window is built, so its board lists those hulls.
const HGBB_CALIBER_180MM: i32 = 25;
/// Calibre the record carries at rest. No weapon part uses it, so the rounds
/// appear in the supplies register but can never be loaded into a gun.
const HGBB_CALIBER_UNDEPLOYABLE: i32 = 250;
// Native trading window (`Shipworks_BuyAndSellShips`) and the ammo stock calls.
const BUILD_TRADE_PANEL: usize = 0x1_401d_1740;
const BUILD_AMMO_REGISTER: usize = 0x1_401c_bb30;
/// Where `supplyRoom` places the register: `Gui_BuildAmmoPurchasePanel(gui, {800, 650})`.
const REGISTER_SCREEN_POS: [f32; 2] = [800.0, 650.0];
const SUPPLY_ROOM: usize = 0x1_401f_99f0;
// `supplyRoom`'s first 16 bytes (`mov rax,rsp`, three register saves and
// `push rbp`) are replayed verbatim before the HGBB-record callback. The
// `push rbp` leaves RSP 16-byte aligned for the call bridge.
const SUPPLY_ROOM_ENTRY_STOLEN: usize = 16;
const PROFILE_ADD_ITEM: usize = 0x1_4029_3cf0;
const PROFILE_REMOVE_ITEM: usize = 0x1_4029_3ad0;
const PROFILE_GET_ITEM_COUNT: usize = 0x1_4028_c460;
const CRATE_REFUSE: &CStr = c"BUY_REFUSE";
// Native ammo table: `CVec<Ammo>` header (begin, end, capacity_end), 0x188-byte
// records; index 0 is ITEM_UNDEF.
const AMMO_LIST: usize = 0x1_43a1_3be0;
const AMMO_RECORD_SIZE: usize = 0x188;
/// Ceiling on records read from the global table; a live table has dozens.
const AMMO_TABLE_LIMIT: usize = 512;
/// MSVC `std::allocator` places blocks of at least 0x1000 bytes on a 32-byte
/// boundary and stores the raw backend pointer just before them. The game's
/// vector free path reads that pointer back and fastfails when it is missing,
/// so a block that lacks it must never reach `VectorAmmo_GrowInsert`.
/// Mirrors highfleet-rs `src/allocator.rs`.
const BIG_ALLOCATION_THRESHOLD: usize = 0x1000;
const BIG_ALLOCATION_ALIGNMENT: usize = 32;
const NON_USER_SIZE: usize = size_of::<usize>() + BIG_ALLOCATION_ALIGNMENT - 1;
const AMMO_CREATE_UNDEF: usize = 0x1_4028_9190;
const AMMO_VECTOR_INSERT: usize = 0x1_4019_a380;
const AMMO_DESTROY: usize = 0x1_401a_5ad0;
/// `CopyAmmoWithClear(dst, src)`: the game's copy-constructor for one ammo record.
const COPY_AMMO: usize = 0x1_4028_9080;
/// `New(size)`: the game's `operator new` over the CRT heap.
const NEW: usize = 0x1_4033_4094;
/// Smallest capacity whose block crosses `BIG_ALLOCATION_THRESHOLD`
/// (`ceil(0x1000 / 0x188)`); smaller tables carry no allocator back-pointer.
const MIN_NATIVE_CAPACITY: usize = BIG_ALLOCATION_THRESHOLD.div_ceil(AMMO_RECORD_SIZE);
const FIND_AMMO_INDEX: usize = 0x1_4021_abb0;
const BUILD_BUY_AMMO_PANEL: usize = 0x1_401c_c2a0;
const GUI_LAYOUT_TEXT: usize = 0x1_4016_36d0;
const FIND_GUI: usize = 0x1_401a_9170;
const DESTROY_GUI_PREFIX: usize = 0x1_401a_9420;
// Slider_DragValueToCursor sets the value before calling Gui_HandleSliderChange.
// RBX holds the live slider. Update our readout before replaying stock handling.

/// Install the shop icon through the free `Midground6` include slot.
///
/// The release pack may already ship the two files; writing them from the DLL
/// keeps a DLL-only install self-contained. A failed write only costs the icon,
/// not the shop, so it is logged and ignored.
pub(crate) fn install_media() {
    install_png(HGBB_ICON_PNG_PATH, HGBB_ICON_PNG);
    // Read the state before appending: only a block that predates this process
    // is registered by the media system.
    let before = std::fs::read(HGBB_EXTRA_RES_PATH).unwrap_or_default();
    BLANK_READY.store(
        before
            .windows(HGBB_BLANK_MARKER.len())
            .any(|window| window == HGBB_BLANK_MARKER),
        Ordering::Relaxed,
    );
    log::info!(
        "CCU: HGBB_BLANK art {}",
        if BLANK_READY.load(Ordering::Relaxed) {
            "available"
        } else {
            "missing until the next launch"
        },
    );
    install_png(HGBB_BLANK_PNG_PATH, HGBB_BLANK_PNG);
    install_res_block(HGBB_ICON_MARKER, HGBB_ICON_RES, "HGBB_ICON");
    install_res_block(HGBB_BLANK_MARKER, HGBB_BLANK_RES, "HGBB_BLANK");
}

/// Write one PNG next to the game's extra textures if it is missing.
pub(crate) fn install_png(path: &str, content: &[u8]) {
    match std::fs::read(path) {
        Ok(existing) if existing == content => {}
        Ok(_) => log::warn!("CCU: {path} exists with different content"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::write(path, content) {
                Ok(()) => log::info!("CCU: installed {path}"),
                Err(error) => log::warn!("CCU: could not install {path}: {error}"),
            }
        }
        Err(error) => log::warn!("CCU: could not read {path}: {error}"),
    }
}

/// Append one resource block to `Extra.res` unless its marker is present.
pub(crate) fn install_res_block(marker: &[u8], block: &[u8], name: &str) {
    let existing = std::fs::read(HGBB_EXTRA_RES_PATH).unwrap_or_default();
    if existing
        .windows(marker.len())
        .any(|window| window == marker)
    {
        return;
    }
    let mut merged = existing;
    if !merged.is_empty() && !merged.ends_with(b"\n") {
        merged.push(b'\n');
    }
    merged.extend_from_slice(block);
    match std::fs::write(HGBB_EXTRA_RES_PATH, &merged) {
        Ok(()) => log::info!("CCU: appended {name} to {HGBB_EXTRA_RES_PATH}"),
        Err(error) => log::warn!("CCU: could not append {name}: {error}"),
    }
}

/// # Safety
/// Serialized initialization against the verified Steam 1.163 image.
pub(crate) unsafe fn install(session: &mut PatchSession) -> Result<(), String> {
    // The vanilla register build runs before `SHOP_BUILD_SEAM`. A campaign
    // saved with an HGBB profile item would index past the ammo vector on the
    // first supplies entry, so create the record at room entry instead.
    session
        .patch_call(
            SUPPLY_ROOM,
            ensure_hgbb_record as *const (),
            SUPPLY_ROOM_ENTRY_STOLEN,
            true,
            ReturnType::None,
        )
        .map_err(|error| error.to_string())?;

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

    Ok(())
}

/// Creates the HGBB ammo record before the vanilla supplies register reads the
/// profile's saved `ITEM_HGBB` entry. Without it, the saved index points past
/// the live ammo vector and `Gui_BuildAmmoPurchasePanel` copies a garbage
/// `item_name` length, throwing an unhandled `std::length_error`.
///
/// # Safety
/// Runs at the game-thread `supplyRoom` entry with the ammo table loaded and a
/// live campaign profile.
unsafe extern "C" fn ensure_hgbb_record() {
    let _ = ensure_ammo_record();
}

/// # Safety
/// Called by supplyRoom on the game thread with its just-created live parent.
unsafe extern "C" fn add_crate(room: usize) {
    if room == 0 {
        return;
    }
    let Some(index) = ensure_ammo_record() else {
        log::warn!("CCU: could not register {CRATE_CONTEXT:?}; no HGBB offer this visit");
        return;
    };
    // Each city stocks its own crates in its native item list, the first time
    // it is visited.
    hgbb_stock::ensure_city_stocked();
    // Build the panel exactly as `supplyRoom` does for a real ammo type: the
    // parent gets the shelf sprite at the panel scale, the child is the native
    // tooltip (85x140 box, mesh colour, hidden at opacity 0).
    // An unknown animation name crashes the builder, so only use the blank art
    // when it was already registered by the media system at startup.
    let blank = BLANK_READY.load(Ordering::Relaxed);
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
        if blank {
            c"HGBB_BLANK".as_ptr().cast()
        } else {
            c"HGBB_ICON".as_ptr().cast()
        },
        &CRATE_SCREEN_POS,
        room,
        CRATE_LAYER_DEPTH,
        &CRATE_SHELF_ANCHOR,
        CRATE_STAGE_BUMP,
    );
    let Some(offer) = find_offer_in(room) else {
        log::warn!("CCU: native builder returned no HGBB panel");
        return;
    };
    if !blank {
        // The 53x54 ring art is too small for hover and too visible for a
        // shelf item: hide it and widen the pick box to the tooltip rectangle.
        size_hit_box(offer, HOVER_BOX_UNITS[0], HOVER_BOX_UNITS[1]);
        hide_background_sprites(offer);
    }
    // The hall painting already shows the crate, so the shelf sprite stays
    // invisible; it only provides the pick box and the panel scale. Hover then
    // reveals the tooltip's ring icon, exactly like a vanilla ammo panel.
    let left = hgbb_stock::shop_quote().map(|quote| quote.crates_left);
    match first_child(offer) {
        Some(tooltip) => {
            log::info!("CCU: HGBB tooltip child {tooltip:x}, relabelling");
            set_offer_label(tooltip, left);
        }
        None => log::warn!("CCU: native builder produced no tooltip child"),
    }
    sync_owned_items();
    rebuild_ammo_register(room);
    log::info!(
        "CCU: HGBB native panel built (ammo index {index}, anchor {:.2},{:.2})",
        CRATE_ROOM_ANCHOR[0],
        CRATE_ROOM_ANCHOR[1],
    );
}

/// # Safety
/// `element` is the live native GUI from the game-thread click callback.
pub(crate) unsafe fn on_click(name: &str, element: usize, button: usize) -> bool {
    // Diagnostic: the confirm button's identifier is what decides whether the
    // click reaches us at all.
    if name.contains("BUY_") || name.contains("OK_") || name.contains("SLIDER") {
        let parent = gui::master_node(element);
        log::info!(
            "CCU click {name:?} on {element:x} button {button} parent {parent:x} parentName {:?}",
            if parent != 0 {
                gui::cstr(parent + gui::GUI_NAME)
            } else {
                String::new()
            },
        );
    }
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
        if button as u32 == 1 && read::<u8>(SUPPLIES_SCREEN) != 0 {
            open_native_purchase();
        }
        return true;
    }
    if name.as_bytes() == BUY_CONFIRM.to_bytes() {
        return confirm_native_purchase();
    }
    if name.as_bytes() == CRATE_REFUSE.to_bytes() {
        // The native handler only closes the window; drop the seeded ownership.
        sync_owned_items();
        return false;
    }
    false
}

/// Open the game's own trading window for `ITEM_HGBB`.
///
/// The window samples the city stock once, when it is built, so stock is added
/// and removed around that single call: the game creates and deletes the Item
/// inside this callback, so nothing is left in the save.
///
/// # Safety
/// Game thread inside the live supplies room.
unsafe fn open_native_purchase() {
    let Some(quote) = hgbb_stock::shop_quote() else {
        refresh_offer_label(None);
        return;
    };
    let stock = quote.limit();
    if stock == 0 {
        // The offer exists; only this order is impossible. Keep the real count
        // on the shelf label instead of claiming the shop is unavailable.
        log::info!("CCU: HGBB order refused: {}", quote.unavailable_reason());
        refresh_offer_label(Some(quote.crates_left));
        return;
    }
    if ensure_ammo_record().is_none() {
        return;
    }
    // The window takes its slider start value from the profile's item count and
    // its maximum from the city's stock plus that count, so the profile must
    // hold exactly the crates the campaign owns. The register mirror already
    // does that; lending on top of it doubled the window's start value.
    sync_owned_items();
    let owned = hgbb_stock::owned_crates();
    if let Some(profile) = hgbb_stock::profile() {
        let count: unsafe extern "C" fn(usize, *const u8) -> i32 =
            std::mem::transmute(PROFILE_GET_ITEM_COUNT);
        log::info!(
            "CCU: HGBB opening window with owned {owned}, profile reports {}",
            count(profile, CRATE_CONTEXT.as_ptr().cast()),
        );
    }
    let build: unsafe extern "C" fn(*const i8, f32, f32) = std::mem::transmute(BUILD_TRADE_PANEL);
    with_shop_calibre(|| build(CRATE_CONTEXT.as_ptr(), 0.0, 0.0));
    // The cursor leaves the panel while the window is open, so the native
    // leave branch never runs; hide the tooltip child ourselves.
    hide_tooltip_child();
    log::info!("CCU: HGBB native purchase window opened (limit {stock}, owned {owned})");
}

/// Replace the window's own transaction with the mod's crate purchase.
///
/// Returns true when the click belonged to our window, so the native handler is
/// skipped entirely and no native Items or gold move.
///
/// # Safety
/// Game thread; the window and its slider are live.
unsafe fn confirm_native_purchase() -> bool {
    let Some(panel) = find(c"BUY_PNL") else {
        return false;
    };
    if gui_string(panel, offset_of!(Gui, gui_s1)).as_bytes() != CRATE_CONTEXT.to_bytes() {
        return false;
    }
    let Some(slider) = find(c"BUY_SLIDER") else {
        return false;
    };
    let selected = read::<f32>(slider + offset_of!(Gui, value));
    let wanted = if selected.is_finite() && selected > 0.0 {
        selected.trunc() as i32
    } else {
        0
    };
    let owned = hgbb_stock::owned_crates() as i32;
    log::info!(
        "CCU: HGBB confirm value {wanted} (raw {selected}), owned {owned}, min {:.2}, max {:.2}",
        read::<f32>(slider + 0xa84),
        read::<f32>(slider + 0xa88),
    );
    // If the ownership seed did not reach the window its slider starts at zero,
    // and a confirm would look like "sell everything"; only then treat it as no
    // change. With the seed in place, dragging the slider to zero is a real
    // request to sell everything.
    let seeded = hgbb_stock::profile()
        .map(|profile| {
            let count: unsafe extern "C" fn(usize, *const u8) -> i32 =
                std::mem::transmute(PROFILE_GET_ITEM_COUNT);
            count(profile, CRATE_CONTEXT.as_ptr().cast())
        })
        .unwrap_or(0);
    let wanted = if seeded < owned { owned } else { wanted };
    let delta = wanted - owned;
    let order = match delta {
        d if d > 0 => hgbb_stock::buy_crates(d as u32),
        d if d < 0 => hgbb_stock::sell_crates((-d) as u32),
        _ => {
            // Nothing moved: still close the window like the native handler.
            play_shop_sound(SND_SWITCH);
            sync_owned_items();
            close_native_purchase();
            log::info!("CCU: HGBB order closed without change");
            return true;
        }
    };
    match order {
        Ok(receipt) => {
            play_shop_sound(SND_SOLD);
            sync_owned_items();
            close_native_purchase();
            log::info!(
                "CCU: HGBB order {delta:+} crates; campaign stock {}, shop has {} crates left",
                receipt.rounds,
                receipt.crates_left,
            );
            // Rebuild the room so the shelf tooltip re-quotes the stock.
            let room: unsafe extern "C" fn() = std::mem::transmute(SUPPLY_ROOM);
            room();
        }
        Err(message) => log::info!("CCU: HGBB order declined: {message}"),
    }
    true
}

/// Play one of the stock shop sounds.
///
/// The game keeps the pointer it is given and multiplies the sound volume by
/// the float behind it each frame, so the status float must stay alive: it is a
/// static, as in the ally mod's radio player.
///
/// # Safety
/// Game thread with the global node alive.
unsafe fn play_shop_sound(name: &[u8]) {
    static STATUS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000);
    let node: usize = read(GUI_ROOT);
    if node == 0 {
        return;
    }
    STATUS.store(0x3f80_0000, std::sync::atomic::Ordering::Relaxed);
    type PlaySfxFn = unsafe extern "C" fn(
        i32,
        *const u8,
        usize,
        f32,
        f32,
        *mut f32,
        u64,
        u8,
        i32,
        u8,
        u8,
        f32,
        u8,
    );
    let play: PlaySfxFn = std::mem::transmute(PLAY_SFX);
    play(
        0xb,
        name.as_ptr(),
        node,
        SHOP_SOUND_VOLUME,
        1.0,
        STATUS.as_ptr() as *mut f32,
        0,
        0,
        0,
        0,
        0,
        0.0,
        1,
    );
}

/// Rebuild the ammo register so it lists the profile's current items.
///
/// `supplyRoom` builds the register before this hook runs, so a row added here
/// would only appear on the next room entry. The panel and its rows are
/// destroyed by name prefix and built again from the profile item list.
///
/// # Safety
/// Game thread inside the live supplies room; `room` is its panel parent.
unsafe fn rebuild_ammo_register(room: usize) {
    let destroy: unsafe extern "C" fn(*const i8) = std::mem::transmute(DESTROY_GUI_PREFIX);
    destroy(c"AMMO_BUY_ENTRY".as_ptr());
    destroy(c"AMMO_BUY_PNL".as_ptr());
    let build: unsafe extern "C" fn(usize, *const [f32; 2]) =
        std::mem::transmute(BUILD_AMMO_REGISTER);
    build(room, &REGISTER_SCREEN_POS);
}

/// Force our tooltip child back to its hidden state.
///
/// # Safety
/// Game thread with the offer panel live.
unsafe fn hide_tooltip_child() {
    if let Some(offer) = find_offer() {
        if let Some(tooltip) = first_child(offer) {
            (tooltip as *mut f32)
                .byte_add(offset_of!(Body, opacity))
                .write_unaligned(0.0);
        }
    }
}

/// Destroy the trading window by name prefix.
///
/// # Safety
/// Game thread with the window in the live GUI tree.
unsafe fn close_native_purchase() {
    let destroy: unsafe extern "C" fn(*const i8) = std::mem::transmute(DESTROY_GUI_PREFIX);
    destroy(c"BUY_PNL".as_ptr());
}

/// Re-quote the shelf tooltip.
///
/// # Safety
/// Game thread with the offer panel live.
unsafe fn refresh_offer_label(left: Option<u32>) {
    if let Some(offer) = find_offer() {
        if let Some(tooltip) = first_child(offer) {
            set_offer_label(tooltip, left);
        }
    }
}

/// Hide a GUI's background sprites while keeping its pick data: scale 0 plus a
/// position far outside the room.
///
/// # Safety
/// `gui` is a live native GUI whose background sprites are loaded.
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
            (sprite as *mut f32).byte_add(0x58).write_unaligned(1.0e6);
            (sprite as *mut f32).byte_add(0x5c).write_unaligned(1.0e6);
        }
    }
}

/// Widen a GUI's hit box to `width x height` room units.
///
/// # Safety
/// `gui` is a live native GUI on the game thread.
unsafe fn size_hit_box(gui: usize, width: f32, height: f32) {
    let radius = (width * width + height * height).sqrt() / 2.0;
    (gui as *mut f32).byte_add(0x20c).write_unaligned(radius);
    (gui as *mut f32).byte_add(0x218).write_unaligned(width);
    (gui as *mut f32).byte_add(0x21c).write_unaligned(height);
}

/// Whether the live ammo vector is a block the game's own grow/free can accept.
///
/// `VectorAmmo_GrowInsert` (`0x14019a380`) always reallocates and frees the old
/// block. For a block of `BIG_ALLOCATION_THRESHOLD` bytes or more it reads the
/// raw backend pointer from `begin - 8` and calls `_invalid_parameter_noinfo_noreturn`
/// unless `begin - 8 - raw` is within `0..0x1f` (a back-shift of `8..=0x27`),
/// which is a silent fastfail with no exception and no log line. A Rust `Vec`
/// used as the table (the published ammo_extended release) has heap metadata
/// there instead, so handing it to the grow kills the process the moment the
/// supplies room opens.
///
/// The checks below mirror the game's own free-path precondition, plus the
/// header shape `CVec` maintains. A block below the threshold carries no
/// back-pointer and cannot be proved native, so it is refused as well; the live
/// table is far larger than that.
///
/// # Safety
/// Game thread; the header is read with page-checked scalar loads.
unsafe fn ammo_table_is_native() -> bool {
    let (Some(begin), Some(end), Some(capacity)) = (
        rd::<usize>(AMMO_LIST),
        rd::<usize>(AMMO_LIST + size_of::<usize>()),
        rd::<usize>(AMMO_LIST + 2 * size_of::<usize>()),
    ) else {
        return false;
    };
    // An all-null header has not been populated yet; the grow handles a null
    // begin by allocating a fresh block.
    if begin == 0 && end == 0 && capacity == 0 {
        return true;
    }
    let Some((begin, _count)) = vector_span(AMMO_LIST, AMMO_RECORD_SIZE, AMMO_TABLE_LIMIT) else {
        return false;
    };
    let Some(capacity_bytes) = capacity.checked_sub(begin) else {
        return false;
    };
    if !capacity_bytes.is_multiple_of(AMMO_RECORD_SIZE)
        || capacity_bytes / AMMO_RECORD_SIZE > AMMO_TABLE_LIMIT
        || capacity_bytes < BIG_ALLOCATION_THRESHOLD
        || !begin.is_multiple_of(BIG_ALLOCATION_ALIGNMENT)
    {
        return false;
    }
    let Some(slot) = begin.checked_sub(size_of::<usize>()) else {
        return false;
    };
    let Some(block) = rd::<usize>(slot) else {
        return false;
    };
    block != 0 && (size_of::<usize>()..=NON_USER_SIZE).contains(&begin.wrapping_sub(block))
}

/// Allocate one vector block in the layout MSVC's `std::allocator` uses.
///
/// Blocks of `BIG_ALLOCATION_THRESHOLD` bytes or more sit on a 32-byte boundary
/// with the raw `New` pointer stored just before them. `VectorAmmo_GrowInsert`
/// reads that pointer back before freeing, so a table built in this layout can
/// be grown and freed by the game exactly like the vanilla one.
///
/// # Safety
/// Call on the game thread; the returned block is handed to game-owned records.
unsafe fn allocate_native_block(bytes: usize) -> Option<*mut u8> {
    debug_assert!(bytes >= BIG_ALLOCATION_THRESHOLD);
    let new: unsafe extern "C" fn(usize) -> usize = std::mem::transmute(NEW);
    let size = bytes.checked_add(NON_USER_SIZE)?;
    let block = new(size);
    if block == 0 {
        return None;
    }
    let user = (block + NON_USER_SIZE) & !(BIG_ALLOCATION_ALIGNMENT - 1);
    (user as *mut usize).sub(1).write_unaligned(block);
    Some(user as *mut u8)
}

/// Fill the mod-owned fields of a freshly copied `ITEM_HGBB` record.
///
/// The game's copy-constructor skips `+0x04`, `+0xcc` and `+0x184`, so these
/// must be written after the copy. `+0xcc` is the behaviour ammo_extended reads;
/// zero means "special, never fired", which is right for a record that only
/// feeds the shop.
///
/// # Safety
/// `record` is an initialized native ammo record on the game thread.
unsafe fn initialise_hgbb_record(record: usize) {
    set_native_string(record, offset_of!(Ammo, item_name), CRATE_CONTEXT);
    set_native_string(record, offset_of!(Ammo, display_name), c"HGBB");
    set_native_string(record, offset_of!(Ammo, display_name2), c"HGBB");
    // Shown as 180mm, but never loadable: the calibre at rest is one no weapon
    // uses, so the rounds show in the register and not in any ammo selector.
    set_native_string(record, offset_of!(Ammo, milimeterage), c"180mm");
    (record as *mut i32)
        .byte_add(offset_of!(Ammo, caliber))
        .write_unaligned(HGBB_CALIBER_UNDEPLOYABLE);
    set_native_string(record, offset_of!(Ammo, sign_ammo), c"HGBB_ICON");
    (record as *mut u32)
        .byte_add(offset_of!(Ammo, shop_price))
        .write_unaligned(hgbb_stock::CRATE_PRICE as u32);
    (record as *mut u32)
        .byte_add(offset_of!(Ammo, padding_cch))
        .write_unaligned(0);
    (record as *mut f32)
        .byte_add(offset_of!(Ammo, aircraft_strength_contribution))
        .write_unaligned(0.0);
}

/// Copy a foreign ammo table into a game-native block and append `ITEM_HGBB`.
///
/// The published ammo_extended release leaves a Rust `Vec` buffer in the global
/// header, whose capacity word still points into the old vanilla block. Its
/// records are valid, so they are re-created with the game's own
/// copy-constructor (which allocates fresh game-owned strings) and the block is
/// published in the MSVC layout. The old block is intentionally leaked: its
/// owner forgot it, and neither its block header nor its allocator can be handed
/// to the game. After this the header is native, so every later grow or free is
/// safe and the shop keeps working.
///
/// Returns the new `ITEM_HGBB` index, or `None` when the header cannot be read.
///
/// # Safety
/// Game thread with the ammo table populated and its records readable.
unsafe fn rebuild_ammo_table() -> Option<usize> {
    let begin = read::<usize>(AMMO_LIST);
    let end = read::<usize>(AMMO_LIST + 8);
    if begin == 0 || end < begin {
        return None;
    }
    let span = end - begin;
    if !span.is_multiple_of(AMMO_RECORD_SIZE) {
        return None;
    }
    let count = span / AMMO_RECORD_SIZE;
    if count > AMMO_TABLE_LIMIT || !readable_span(begin, span) {
        return None;
    }
    // Keep the block over the big-allocation threshold so it carries the
    // back-pointer the game's free path expects.
    let capacity = (count + 1).max(MIN_NATIVE_CAPACITY);
    let bytes = capacity.checked_mul(AMMO_RECORD_SIZE)?;
    let block = allocate_native_block(bytes)?;
    let saved = saved_padding();

    let copy: unsafe extern "C" fn(usize, usize) -> usize = std::mem::transmute(COPY_AMMO);
    for index in 0..count {
        copy(
            block as usize + index * AMMO_RECORD_SIZE,
            begin + index * AMMO_RECORD_SIZE,
        );
    }
    let mut temp = [0u8; AMMO_RECORD_SIZE];
    let create: unsafe extern "C" fn(*mut u8) -> usize = std::mem::transmute(AMMO_CREATE_UNDEF);
    create(temp.as_mut_ptr());
    copy(
        block as usize + count * AMMO_RECORD_SIZE,
        temp.as_ptr() as usize,
    );
    let destroy: unsafe extern "C" fn(*mut u8) = std::mem::transmute(AMMO_DESTROY);
    destroy(temp.as_mut_ptr());

    // Publish the block before restoring the padding: `restore_padding` reads
    // the live header, and the copy-constructor dropped those three fields.
    (AMMO_LIST as *mut usize).write_unaligned(block as usize);
    ((AMMO_LIST + size_of::<usize>()) as *mut usize)
        .write_unaligned(block as usize + (count + 1) * AMMO_RECORD_SIZE);
    ((AMMO_LIST + 2 * size_of::<usize>()) as *mut usize).write_unaligned(block as usize + bytes);
    restore_padding(&saved);
    initialise_hgbb_record(block as usize + count * AMMO_RECORD_SIZE);

    log::warn!(
        "CCU: rebuilt the ammo table from a foreign block ({count} records) into a {capacity}-record \
         native block and appended ITEM_HGBB; the old block is left leaked because the game cannot free it"
    );
    (count > 0).then_some(count)
}

/// Remove the profile's `ITEM_HGBB` entries when the table cannot be rebuilt.
///
/// `supplyRoom` builds the vanilla ammo register before `SHOP_BUILD_SEAM`, and the
/// register resolves each profile item to a table index. A saved `ITEM_HGBB`
/// without a matching record indexes past the vector, which is the
/// `std::length_error` crash the room-entry hook exists to prevent. The crates
/// themselves live in the profile trigger map (`hgbb_stock`), so
/// `sync_owned_items` restores the item count on a later entry; nothing is lost.
///
/// # Safety
/// Game thread with a live campaign profile.
unsafe fn withdraw_profile_item() {
    let Some(profile) = hgbb_stock::profile() else {
        return;
    };
    let count: unsafe extern "C" fn(usize, *const u8) -> i32 =
        std::mem::transmute(PROFILE_GET_ITEM_COUNT);
    let held = count(profile, CRATE_CONTEXT.as_ptr().cast());
    if held <= 0 {
        return;
    }
    let remove: unsafe extern "C" fn(usize, *const u8, i32) -> i32 =
        std::mem::transmute(PROFILE_REMOVE_ITEM);
    remove(profile, CRATE_CONTEXT.as_ptr().cast(), held);
    log::warn!(
        "CCU: held {held} ITEM_HGBB profile entries, but the ammo table cannot be rebuilt; \
         removed them so the native register stays valid (the crates remain in the city stock)"
    );
}

/// One-shot diagnostic for a foreign table.
static FOREIGN_TABLE_LOGGED: AtomicBool = AtomicBool::new(false);

/// Log the header once, so a report from a user with a conflicting mod is conclusive.
///
/// # Safety
/// Game thread; header words are read with page-checked scalar loads.
unsafe fn log_foreign_ammo_table() {
    if FOREIGN_TABLE_LOGGED.swap(true, Ordering::Relaxed) {
        return;
    }
    log::warn!(
        "CCU: ammo vector header begin={:#x} end={:#x} cap={:#x} is not a native block \
         (this is what ammo_extended releases before its CVec change leave behind); \
         the HGBB shop offer is disabled to avoid the game's grow fastfailing",
        rd::<usize>(AMMO_LIST).unwrap_or(0),
        rd::<usize>(AMMO_LIST + size_of::<usize>()).unwrap_or(0),
        rd::<usize>(AMMO_LIST + 2 * size_of::<usize>()).unwrap_or(0),
    );
}

/// Register `ITEM_HGBB` in the native ammo table if it is missing.
///
/// The record only feeds `Gui_BuildBuyAmmoPanel` (display lines, icon cell,
/// price); it carries no ballistics, so nothing selects it in combat. Returns
/// the table index. Every game-owned allocation goes through the game's own
/// create/insert/destroy calls, never Rust ownership.
///
/// A foreign table (ammo_extended's Rust `Vec` release) is first rebuilt into a
/// native block; only if that fails is the profile item withdrawn and the shop
/// offer skipped.
///
/// # Safety
/// Game thread with the ammo table already populated (`DefineAmmos`).
unsafe fn ensure_ammo_record() -> Option<usize> {
    let find: unsafe extern "C" fn(*const u8) -> i32 = std::mem::transmute(FIND_AMMO_INDEX);
    let existing = find(CRATE_CONTEXT.as_ptr().cast());
    if existing > 0 {
        return Some(existing as usize);
    }
    if !ammo_table_is_native() {
        if let Some(index) = rebuild_ammo_table() {
            return Some(index);
        }
        withdraw_profile_item();
        log_foreign_ammo_table();
        return None;
    }
    let mut temp = [0u8; AMMO_RECORD_SIZE];
    let create: unsafe extern "C" fn(*mut u8) -> usize = std::mem::transmute(AMMO_CREATE_UNDEF);
    create(temp.as_mut_ptr());
    // The game's copy skips `+0x04`, `+0xcc` and `+0x184`, so if the insert has
    // to grow the vector, every record moved into the new block loses them.
    // `+0x184` is the aircraft strength contribution, which the game reads.
    let saved = saved_padding();
    let end = read::<usize>(AMMO_LIST + 8);
    let insert: unsafe extern "C" fn(*mut usize, usize, *const u8) -> usize =
        std::mem::transmute(AMMO_VECTOR_INSERT);
    let record = insert(AMMO_LIST as *mut usize, end, temp.as_ptr());
    let destroy: unsafe extern "C" fn(*mut u8) = std::mem::transmute(AMMO_DESTROY);
    destroy(temp.as_mut_ptr());
    if record == 0 {
        return None;
    }
    restore_padding(&saved);
    initialise_hgbb_record(record);
    log::info!("CCU: appended ITEM_HGBB to the native ammo table");
    let index = find(CRATE_CONTEXT.as_ptr().cast());
    (index > 0).then_some(index as usize)
}

/// Snapshot the record fields the game's copy treats as padding.
///
/// # Safety
/// Game thread with the ammo vector in its loaded state.
unsafe fn saved_padding() -> Vec<(u32, u32, f32)> {
    let begin = read::<usize>(AMMO_LIST);
    let end = read::<usize>(AMMO_LIST + 8);
    if begin == 0 || end < begin || end - begin > AMMO_RECORD_SIZE * AMMO_TABLE_LIMIT {
        return Vec::new();
    }
    let count = (end - begin) / AMMO_RECORD_SIZE;
    let mut saved = Vec::with_capacity(count);
    for index in 0..count {
        let record = begin + index * AMMO_RECORD_SIZE;
        saved.push((
            read::<u32>(record + 0x04),
            read::<u32>(record + 0xcc),
            read::<f32>(record + 0x184),
        ));
    }
    saved
}

/// Write the snapshot back after a possible reallocation.
///
/// # Safety
/// Game thread; `saved` came from the same table in this callback.
unsafe fn restore_padding(saved: &[(u32, u32, f32)]) {
    let begin = read::<usize>(AMMO_LIST);
    let end = read::<usize>(AMMO_LIST + 8);
    if begin == 0 || end < begin {
        return;
    }
    let count = ((end - begin) / AMMO_RECORD_SIZE).min(saved.len());
    for (index, (padding_4, padding_cch, strength)) in saved.iter().take(count).enumerate() {
        let record = begin + index * AMMO_RECORD_SIZE;
        (record as *mut u32)
            .byte_add(0x04)
            .write_unaligned(*padding_4);
        (record as *mut u32)
            .byte_add(0xcc)
            .write_unaligned(*padding_cch);
        (record as *mut f32)
            .byte_add(0x184)
            .write_unaligned(*strength);
    }
}

/// Address of the live `ITEM_HGBB` record in the native table.
///
/// # Safety
/// Game thread with the ammo table loaded.
unsafe fn hgbb_record() -> Option<usize> {
    let find: unsafe extern "C" fn(*const u8) -> i32 = std::mem::transmute(FIND_AMMO_INDEX);
    let index = find(CRATE_CONTEXT.as_ptr().cast());
    (index > 0).then(|| read::<usize>(AMMO_LIST) + index as usize * AMMO_RECORD_SIZE)
}

/// Set the record's calibre while the purchase window is built, so its board
/// lists the hulls that can spend the rounds, then put the undeployed calibre
/// back.
///
/// # Safety
/// Game thread with the record live.
unsafe fn with_shop_calibre<R>(body: impl FnOnce() -> R) -> R {
    if let Some(record) = hgbb_record() {
        (record as *mut i32)
            .byte_add(offset_of!(Ammo, caliber))
            .write_unaligned(HGBB_CALIBER_180MM);
        let result = body();
        (record as *mut i32)
            .byte_add(offset_of!(Ammo, caliber))
            .write_unaligned(HGBB_CALIBER_UNDEPLOYABLE);
        return result;
    }
    body()
}

/// Mirror the owned crates into the profile's item list so the supplies
/// register shows them. The items are never loadable because the record's
/// calibre at rest is one no weapon uses.
///
/// # Safety
/// Game thread with an active campaign.
unsafe fn sync_owned_items() {
    let Some(profile) = hgbb_stock::profile() else {
        return;
    };
    let owned = hgbb_stock::owned_crates() as i32;
    let count: unsafe extern "C" fn(usize, *const u8) -> i32 =
        std::mem::transmute(PROFILE_GET_ITEM_COUNT);
    let held = count(profile, CRATE_CONTEXT.as_ptr().cast());
    if held == owned {
        return;
    }
    if held < owned {
        let add: unsafe extern "C" fn(usize, *const u8, i32) =
            std::mem::transmute(PROFILE_ADD_ITEM);
        add(profile, CRATE_CONTEXT.as_ptr().cast(), owned - held);
    } else {
        let remove: unsafe extern "C" fn(usize, *const u8, i32) -> i32 =
            std::mem::transmute(PROFILE_REMOVE_ITEM);
        remove(profile, CRATE_CONTEXT.as_ptr().cast(), held - owned);
    }
    log::info!("CCU: HGBB profile items {held} -> {owned}");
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

/// Newest `SUPPLIES_AMMO` child of `room` carrying our marker.
///
/// The global name lookup can return a panel from a previous room build that
/// was already destroyed, which is why the child disappeared after a rebuild.
///
/// # Safety
/// `room` is the live supplies-room GUI on the game thread.
unsafe fn find_offer_in(room: usize) -> Option<usize> {
    let head = read::<usize>(room + offset_of!(Node, children));
    if head == 0 || !plausible(head) {
        return None;
    }
    let mut node = read::<usize>(head);
    let mut newest = None;
    let mut visited = 0;
    while node != 0 && node != head && visited < 64 {
        visited += 1;
        let child = read::<usize>(node + 0x10);
        node = read::<usize>(node);
        if !plausible(child) || !gui::cstr_is(child + gui::GUI_NAME, CRATE.to_bytes()) {
            continue;
        }
        if gui_string(child, offset_of!(Gui, gui_s1)).as_bytes() == CRATE_MARKER.to_bytes() {
            newest = Some(child);
        }
    }
    newest
}

/// # Safety
/// Game thread inside the live shop; the native lookup owns the registry walk.
unsafe fn find(name: &CStr) -> Option<usize> {
    let find: unsafe extern "C" fn(*const i8) -> usize = std::mem::transmute(FIND_GUI);
    let control = find(name.as_ptr());
    (control != 0).then_some(control)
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
