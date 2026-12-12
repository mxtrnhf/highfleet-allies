//! The air wing of a Support Carrier: its planes are flown into the battle while the carrier itself stays out of it.
//!
//! Facts (hf_notes/docs/findings/aircraft/ownerless-plane-launch.md, standalone-plane-body-creation.md and
//! plane-permanent-loss.md; read in Ghidra, not yet seen in play):
//! * A carrier's planes are parts of the carrier creature and every stock launch walks the carrier's plane list, so
//!   a carrier that is not in the level cannot launch. This module creates a standalone plane body in the level
//!   (`DefinePart` with the plane part's own `oid`), arms it with owner 0 and flies it.
//! * An owner-less plane in the carrier mode (6) is sent out on its first tick, and mode 3 (the bomber) is the only
//!   vanilla mode that attacks without an owner, so a plane goes into mode 3 (bombs / rockets) or mode 2 (gun or
//!   K-13 loadout) as soon as its take-off sequence has finished.
//! * A plane that used up its payload leaves (the `plane_loadouts` watch sends it out), parks off-screen and counts
//!   as returned here: it goes back to the carrier's hangar, is re-armed (and charged again) and is relaunched. The
//!   game's own returned-plane bookkeeping needs a carrier in the level and is not used.
//! * A plane destroyed in battle is lost for good: its part on the carrier's fleet record is killed through the
//!   game's own kill slot, the way campaign shelling damage removes parts.
//!
//! Launch cadence: `plane_group_per_launch` planes per group with `plane_group_launch_delay_seconds` between the
//! members of a group, then the stock six-second carrier cooldown, read from `Modloader/config/hf_ai.json` (the
//! settings the combat AI already uses for its carrier groups).

use std::{
    ffi::CString,
    mem::{offset_of, size_of},
    sync::{Mutex, OnceLock},
};

use crate::aircraft_catalog::string_at;
use crate::native::{plausible, read, roster, OFF_MODE_D70, OFF_POS_X, OFF_POS_Y};
use crate::native_layout::{AircraftLogic, Body, Link, Node, SentinelList};
use crate::plane_loadouts;

/// The combat AI's carrier group settings, where the player already configures them.
const AI_CONFIG_PATH: &str = "Modloader/config/hf_ai.json";
const DEFAULT_GROUP_SIZE: u32 = 3;
const DEFAULT_GROUP_DELAY_S: f32 = 0.5;
/// The stock AI's pause after a launch group, in game seconds.
const STOCK_COOLDOWN_S: f64 = 6.0;
const GROUP_SIZE_LIMIT: i64 = 64;

/// `DefinePart(allPartsLibrary, moid, parentNode, count)` and the two globals its callers pass.
const DEFINE_PART: usize = 0x1_4021_b190;
const ALL_PARTS: usize = 0x1_43a1_39f0;
const LEVEL_WORLD: usize = 0x1_47fc_6f88;
/// `Aircraft_ArmAndLaunch(body, owner, target, lowCorner, highCorner, unusedFloat)`.
const ARM: usize = 0x1_4002_e930;
/// `Aircraft_SetSide(logic, side)`: mandatory after an owner-0 arming, which leaves the side at 0.
const SET_SIDE: usize = 0x1_4000_e680;
const SET_POS: usize = 0x1_4005_20b0;
const SET_ANGLE: usize = 0x1_4005_1850;
const SET_VELOCITY: usize = 0x1_4005_1e20;
/// `AircraftLogic_SetState(logic, state)`.
const SET_STATE: usize = 0x1_4000_ebb0;
const SET_LINK: usize = 0x1_4019_4de0;
/// `Body_Kill`: the native non-explosive removal slot for a part that reached zero health.
const KILL_SLOT: usize = 0x48;
/// `Creature_CalculateStats(Creature*, bool bSetCreatureValues, bool bTestingEditorCraft)`.
const CALCULATE_STATS: usize = 0x1_4007_fcf0;
/// The ship record's resolved Escadra pointer and that fleet's `canBeUnloaded` flag (ccu/src/shelling/strike.rs).
const CREATURE_ESCADRA: usize = 0xa70;
const ESCADRA_CAN_BE_UNLOADED: usize = 0x52c;
const ESCADRA_CLASS: u16 = 0x147;
/// The ship record's design name, as the fleet preparer reads it.
const SHIP_DESIGN_NAME: usize = 0xa90;
/// `GetProfile()` and the profile's fleet vector (diag.rs reads the same header).
const GET_PROFILE: usize = 0x1_4029_2a90;
const PROFILE_FLEETS_BEGIN: usize = 0x1f8;
const PROFILE_FLEETS_END: usize = 0x200;
const PROFILE_FLEET_LIMIT: usize = 256;
/// A fleet's ship list sentinel and the bound on the entries walked.
const FLEET_SHIP_LIST: usize = 0x100;
const FLEET_SHIP_LIMIT: usize = 64;
/// `GetPropertyLinkedObject(Property*)`: the ship behind a fleet list entry.
const LINKED_OBJECT: usize = 0x1_4021_b070;
const NODE_CODE: usize = crate::native_layout::NODE_CODE;
/// Plane parts are bodies with this logic id; the body's take-off counter (`+0x3cc`) reaches this value when the
/// aircraft logic starts ticking.
const PLANE_LOGIC: i32 = 500;
const TAKEOFF_DONE: i32 = 10;
/// A plane that has not started flying this long after its launch is reported once.
const TAKEOFF_TIMEOUT_S: f64 = 15.0;
const OFF_TAKEOFF: usize = 0x3cc;
const OFF_LOGIC: usize = offset_of!(Body, aircraft_logic);
const OFF_STATE: usize = offset_of!(Node, state);
const LOGIC_MODE: usize = offset_of!(AircraftLogic, mode);
const LOGIC_STATE: usize = offset_of!(AircraftLogic, state);
const LOGIC_TARGET: usize = offset_of!(AircraftLogic, target_link) + offset_of!(Link, target);
const LOGIC_BOMB_COUNT: usize =
    offset_of!(AircraftLogic, bomb_ammo_indices) + offset_of!(SentinelList<i32>, length);
const LOGIC_ROCKET_COUNT: usize =
    offset_of!(AircraftLogic, rocket_ammo_indices) + offset_of!(SentinelList<i32>, length);
/// The logic's nominal speed, as `AircraftLogic_InitAndPickMode` stores it.
const LOGIC_SPEED: usize = 0x64;
/// Level bounds: X high, Y high, X low, Y low.
const BOUNDS: [usize; 4] = [0x1_403c_2bc0, 0x1_403c_2bc4, 0x1_403c_2bc8, 0x1_403c_2bcc];
/// How far inside the arena edge a launched plane appears.
const EDGE_MARGIN: f32 = 250.0;
/// Distance between the planes of a wing as they appear at the arena edge.
const FORMATION_SPACING: f32 = 140.0;
const PLAYER_SIDE: f32 = 1.0;
/// The bomber mode (bombs and rockets) and the interceptor mode (gun and K-13 loadouts).
const MODE_BOMBER: i32 = 3;
const MODE_INTERCEPTOR: i32 = 2;

#[derive(Clone, Copy)]
struct LaunchSettings {
    group_size: u32,
    group_delay_s: f64,
}

fn settings() -> LaunchSettings {
    static SETTINGS: OnceLock<LaunchSettings> = OnceLock::new();
    *SETTINGS.get_or_init(|| {
        let mut group_size = DEFAULT_GROUP_SIZE as i64;
        let mut delay = DEFAULT_GROUP_DELAY_S;
        if let Ok(text) = std::fs::read_to_string(AI_CONFIG_PATH) {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(size) = value.get("plane_group_per_launch").and_then(|v| v.as_i64()) {
                    group_size = size.clamp(1, GROUP_SIZE_LIMIT);
                }
                if let Some(seconds) = value
                    .get("plane_group_launch_delay_seconds")
                    .and_then(|v| v.as_f64())
                {
                    if seconds.is_finite() {
                        delay = seconds.clamp(0.05, 60.0) as f32;
                    }
                }
            } else {
                log::warn!(
                    "SUPPORT CARRIER: {AI_CONFIG_PATH} is not valid JSON: using the default launch group"
                );
            }
        } else {
            log::info!("SUPPORT CARRIER: no {AI_CONFIG_PATH}: using the default launch group");
        }
        log::info!(
            "SUPPORT CARRIER: launch group of {group_size} planes, {delay:.2} s apart, then {STOCK_COOLDOWN_S:.1} s"
        );
        LaunchSettings {
            group_size: group_size as u32,
            group_delay_s: f64::from(delay),
        }
    })
}

/// One aircraft of a carrier's wing.
struct WingPlane {
    /// The carrier's plane part this aircraft was made from.
    part: usize,
    /// The standalone body in the level; 0 until the plane's first launch.
    body: usize,
    /// In the air (as opposed to waiting in the hangar).
    flying: bool,
    /// Its attack mode and state have been set (after the take-off sequence).
    engaged: bool,
    /// Game time of the launch.
    launched_at: f64,
    /// The take-off sequence never finished; reported once.
    stalled: bool,
    /// Destroyed in battle: removed from the wing and from the carrier for good.
    lost: bool,
}

/// One Support Carrier and its wing.
struct Carrier {
    /// The carrier's ship record in the fleet (never in the battle).
    ship: usize,
    planes: Vec<WingPlane>,
    /// Launches left in the group being flown out.
    group_left: u32,
    /// Game time of the next launch.
    next_launch: f64,
}

static CARRIERS: Mutex<Vec<Carrier>> = Mutex::new(Vec::new());
/// (standalone plane body, carrier ship record) for every plane this module has put into the level.
static ADOPTED: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

/// The carrier ship record a standalone plane body belongs to, when the mod flew it in.
pub(crate) fn carrier_of(plane: usize) -> Option<usize> {
    ADOPTED
        .try_lock()
        .ok()?
        .iter()
        .find(|(body, _)| *body == plane)
        .map(|(_, ship)| *ship)
}

fn adopt(body: usize, ship: usize) {
    if let Ok(mut adopted) = ADOPTED.lock() {
        adopted.retain(|(plane, _)| *plane != body);
        adopted.push((body, ship));
    }
}

fn forget(body: usize) {
    if let Ok(mut adopted) = ADOPTED.lock() {
        adopted.retain(|(plane, _)| *plane != body);
    }
}

/// The plane parts of a carrier ship record that can still fly.
unsafe fn wing_parts(ship: usize) -> Vec<usize> {
    plane_loadouts::plane_parts(ship)
        .into_iter()
        .filter(|&part| {
            plausible(part)
                && read::<i32>(part + OFF_STATE) != 0
                && read::<i32>(part + offset_of!(Body, logic)) == PLANE_LOGIC
        })
        .collect()
}

/// Starts the wings of this battle's Support Carriers. `carriers` holds (ship number, ship record).
///
/// # Safety
/// Call on the game thread at battle start, while the ship records are the fleet's live creatures.
pub(crate) unsafe fn begin_battle(carriers: &[(usize, usize)]) {
    let mut wings = CARRIERS.lock().unwrap_or_else(|e| e.into_inner());
    wings.clear();
    if let Ok(mut adopted) = ADOPTED.lock() {
        adopted.clear();
    }
    for &(slot, ship) in carriers {
        let design = design_of(ship);
        // a record rebuilt from its design since the last battle has the lost planes back
        reapply_losses(ship, &design);
        let parts = wing_parts(ship);
        log::info!(
            "SUPPORT CARRIER: ship number {slot} (record {ship:#x}, design {design}) fields {} planes",
            parts.len()
        );
        if parts.is_empty() {
            continue;
        }
        wings.push(Carrier {
            ship,
            planes: parts
                .into_iter()
                .map(|part| WingPlane {
                    part,
                    body: 0,
                    flying: false,
                    engaged: false,
                    launched_at: 0.0,
                    stalled: false,
                    lost: false,
                })
                .collect(),
            group_left: 0,
            next_launch: 0.0,
        });
    }
}

/// Forgets every wing; the level teardown destroys the standalone bodies.
pub(crate) fn end_battle() {
    if let Ok(mut wings) = CARRIERS.lock() {
        wings.clear();
    }
    if let Ok(mut adopted) = ADOPTED.lock() {
        adopted.clear();
    }
}

/// True when `part` still owns entries in its `Node::children` list.
unsafe fn has_live_children(part: usize) -> bool {
    read::<usize>(part + offset_of!(Node, children) + offset_of!(SentinelList<usize>, length)) > 0
}

/// The fleet that owns `ship`: the record's own Escadra link, else the profile fleet whose ship list
/// links to it (`diag::fleet_has_ship` walks the same lists).
unsafe fn owning_fleet(ship: usize) -> usize {
    let linked = read::<usize>(ship + CREATURE_ESCADRA);
    if plausible(linked) && read::<u16>(linked + NODE_CODE) == ESCADRA_CLASS {
        return linked;
    }
    let get_profile: unsafe extern "C" fn() -> usize = std::mem::transmute(GET_PROFILE);
    let profile = get_profile();
    if !plausible(profile) {
        return 0;
    }
    let (begin, end) = (
        read::<usize>(profile + PROFILE_FLEETS_BEGIN),
        read::<usize>(profile + PROFILE_FLEETS_END),
    );
    if begin < 0x10000 || end < begin {
        return 0;
    }
    let count = (end - begin) / size_of::<usize>();
    if count > PROFILE_FLEET_LIMIT {
        return 0;
    }
    let linked_object: unsafe extern "win64" fn(usize) -> usize =
        std::mem::transmute(LINKED_OBJECT);
    for index in 0..count {
        let fleet = read::<usize>(begin + index * size_of::<usize>());
        if !plausible(fleet) {
            continue;
        }
        let sentinel = read::<usize>(fleet + FLEET_SHIP_LIST);
        if !plausible(sentinel) {
            continue;
        }
        let mut node = read::<usize>(sentinel);
        for _ in 0..FLEET_SHIP_LIMIT {
            if node == sentinel || !plausible(node) {
                break;
            }
            let property = read::<usize>(node + 0x10);
            if plausible(property) && linked_object(property) == ship {
                return fleet;
            }
            node = read::<usize>(node);
        }
    }
    0
}

/// Keeps the fleet that owns `ship` from being unloaded and rebuilt from its design name: that rebuild
/// would bring a lost plane back. Returns whether the fleet was found.
unsafe fn keep_record(ship: usize) -> bool {
    let fleet = owning_fleet(ship);
    if fleet == 0 {
        log::warn!(
            "SUPPORT CARRIER: no fleet found for record {ship:#x}: a lost plane may come back"
        );
        return false;
    }
    let address = fleet + ESCADRA_CAN_BE_UNLOADED;
    let before = read::<u8>(address);
    (address as *mut u8).write_unaligned(0);
    log::info!("SUPPORT CARRIER: record {ship:#x} fleet {fleet:#x} canBeUnloaded {before} -> 0");
    true
}

/// Loses `part` from the carrier's ship record for good: the game's own non-explosive kill of a zero-health part,
/// followed by the stats refresh the game runs after parts are removed. The fleet is also kept from being unloaded
/// and rebuilt from its design, which would bring the plane back, and the loss is noted so a record that is
/// rebuilt anyway loses the plane again.
///
/// # Safety
/// Call on the game thread while `ship` is the carrier's live fleet record and `part` one of its plane parts.
unsafe fn lose_plane(ship: usize, part: usize) {
    if !plausible(ship) || !plausible(part) || read::<i32>(part + OFF_STATE) == 0 {
        return;
    }
    let health = part + offset_of!(Body, health);
    if !read::<f32>(health).is_finite() {
        return;
    }
    if has_live_children(part) {
        // `Body_Kill` would take the children with it: a plane part is a leaf, so this should not happen.
        log::warn!(
            "SUPPORT CARRIER: plane part {part:#x} of record {ship:#x} still has children: not removed"
        );
        return;
    }
    let craft = craft_of(part);
    let design = design_of(ship);
    keep_record(ship);
    let vtable = read::<usize>(part);
    let kill: unsafe extern "win64" fn(usize) =
        std::mem::transmute(read::<usize>(vtable + KILL_SLOT));
    (health as *mut f32).write_unaligned(0.0);
    kill(part);
    let calculate_stats: unsafe extern "win64" fn(usize, u8, u8) =
        std::mem::transmute(CALCULATE_STATS);
    calculate_stats(ship, 1, 0);
    note_loss(&design, &craft);
    log::info!(
        "SUPPORT CARRIER: plane part {part:#x} ({craft}) of record {ship:#x} ({design}) is lost for good (planes left {})",
        wing_parts(ship).len()
    );
}

/// What a carrier design is expected to carry per craft, and how many of those the wing has lost.
/// A fleet record can be rebuilt from its design between battles, which brings lost planes back, so the
/// wing applies its losses to the record again at the start of the next battle.
struct DesignLosses {
    design: String,
    craft: String,
    /// Planes of this craft the design had when the wing first saw it.
    baseline: u32,
    lost: u32,
}

static LOSSES: Mutex<Vec<DesignLosses>> = Mutex::new(Vec::new());

/// The craft of a plane part.
unsafe fn craft_of(part: usize) -> String {
    string_at(part + offset_of!(Body, oid)).unwrap_or_default()
}

/// The design name of a ship record.
unsafe fn design_of(ship: usize) -> String {
    string_at(ship + SHIP_DESIGN_NAME).unwrap_or_else(|| "<unnamed>".to_string())
}

/// The crafts a record's wing has planes of, in the order they appear.
unsafe fn wing_crafts(ship: usize) -> Vec<String> {
    let mut crafts: Vec<String> = Vec::new();
    for part in wing_parts(ship) {
        let craft = craft_of(part);
        if !crafts.contains(&craft) {
            crafts.push(craft);
        }
    }
    crafts
}

/// Records a loss for the design, so a rebuilt record loses the plane again.
fn note_loss(design: &str, craft: &str) {
    if let Ok(mut losses) = LOSSES.lock() {
        match losses
            .iter_mut()
            .find(|entry| entry.design == design && entry.craft == craft)
        {
            Some(entry) => entry.lost += 1,
            None => losses.push(DesignLosses {
                design: design.to_string(),
                craft: craft.to_string(),
                baseline: 0,
                lost: 1,
            }),
        }
    }
}

/// Makes the record match this session's losses: a design that carries more planes of a craft than it
/// should has the extra parts killed again. A design that gained planes is taken as the new baseline.
unsafe fn reapply_losses(ship: usize, design: &str) {
    let mut victims: Vec<usize> = Vec::new();
    {
        let Ok(mut losses) = LOSSES.lock() else {
            return;
        };
        for craft in wing_crafts(ship) {
            let parts: Vec<usize> = wing_parts(ship)
                .into_iter()
                .filter(|&part| craft_of(part) == craft)
                .collect();
            let current = parts.len() as u32;
            let Some(entry) = losses
                .iter_mut()
                .find(|entry| entry.design == design && entry.craft == craft)
            else {
                losses.push(DesignLosses {
                    design: design.to_string(),
                    craft,
                    baseline: current,
                    lost: 0,
                });
                continue;
            };
            if current > entry.baseline {
                // the design gained planes (or was rebuilt with more): it is the new baseline
                entry.baseline = current;
                entry.lost = 0;
                continue;
            }
            let expected = entry.baseline.saturating_sub(entry.lost);
            if current <= expected {
                continue;
            }
            for &part in parts.iter().skip(expected as usize) {
                log::info!(
                    "SUPPORT CARRIER: {design} carries {current} {craft} planes again, {expected} expected: losing {part:#x}"
                );
                victims.push(part);
            }
        }
    }
    for part in victims {
        // a kill may have changed the record's lists: only touch a part that is still one of its planes
        if wing_parts(ship).contains(&part) {
            lose_plane(ship, part);
        }
    }
}

/// Where a launched plane appears: the arena edge on the side the player's ship is on, level with that ship.
unsafe fn spawn_point() -> [f32; 2] {
    let [x_high, y_high, x_low, y_low] = BOUNDS.map(|address| read::<f32>(address));
    let centre_x = (x_low + x_high) * 0.5;
    let player = roster()
        .into_iter()
        .find(|&ship| read::<i32>(ship + OFF_MODE_D70) == 1);
    let (px, py) = player.map_or((centre_x, (y_low + y_high) * 0.5), |ship| {
        (read::<f32>(ship + OFF_POS_X), read::<f32>(ship + OFF_POS_Y))
    });
    let x = if px <= centre_x {
        x_low + EDGE_MARGIN
    } else {
        x_high - EDGE_MARGIN
    };
    [x, py.clamp(y_low + EDGE_MARGIN, y_high - EDGE_MARGIN)]
}

/// The heading (radians) that points from `x` towards the middle of the arena.
unsafe fn heading_into_arena(x: f32) -> f32 {
    let [x_high, _, x_low, _] = BOUNDS.map(|address| read::<f32>(address));
    if x <= (x_low + x_high) * 0.5 {
        0.0
    } else {
        std::f32::consts::PI
    }
}

/// Spreads the planes of a wing along the arena edge: slot 0 is level with the player's ship, the others step
/// away from it in both directions.
fn formation_offset(slot: usize) -> f32 {
    if slot == 0 {
        return 0.0;
    }
    let step = slot.div_ceil(2) as f32 * FORMATION_SPACING;
    if slot % 2 == 0 {
        -step
    } else {
        step
    }
}

/// Two floats as the 8-byte corner value the arming call takes.
fn corner(x: f32, y: f32) -> u64 {
    u64::from(x.to_bits()) | (u64::from(y.to_bits()) << 32)
}

/// Creates the standalone body of a carrier's plane part, or 0 when the parts library has no such plane.
unsafe fn create_body(part: usize) -> usize {
    let Some(name) = string_at(part + offset_of!(Body, oid)) else {
        return 0;
    };
    let Ok(moid) = CString::new(name.as_str()) else {
        return 0;
    };
    let library = read::<usize>(ALL_PARTS);
    let world = read::<usize>(LEVEL_WORLD);
    if !plausible(library) || !plausible(world) {
        return 0;
    }
    let define: unsafe extern "win64" fn(usize, *const u8, usize, i32) -> usize =
        std::mem::transmute(DEFINE_PART);
    let body = define(library, moid.as_ptr().cast(), world, 1);
    if !plausible(body) {
        log::warn!("SUPPORT CARRIER: the parts library has no plane {name:?}");
        return 0;
    }
    if read::<i32>(body + offset_of!(Body, logic)) != PLANE_LOGIC
        || read::<i32>(body + OFF_STATE) == 0
    {
        log::warn!(
            "SUPPORT CARRIER: created {name:?} body {body:#x} is not a live plane (logic {}, state {})",
            read::<i32>(body + offset_of!(Body, logic)),
            read::<i32>(body + OFF_STATE)
        );
        return 0;
    }
    body
}

/// Sends one plane of a carrier into the battle: creates its body on first use, re-arms it with the armament the
/// pre-combat buttons chose (the arming hook charges the inventory), and puts it at the arena edge. `slot` is the
/// plane's place in the wing, so the planes of a group do not all appear on one spot.
///
/// # Safety
/// Call on the game thread inside the battle, while `ship` is the carrier's live fleet record and `part` one of
/// its plane parts.
unsafe fn launch(ship: usize, part: usize, body: &mut usize, slot: usize) -> bool {
    if *body == 0 {
        *body = create_body(part);
        if *body == 0 {
            return false;
        }
    }
    let plane = *body;
    // a parked plane keeps its old logic: the game skips the whole loadout block while one exists
    let old = read::<usize>(plane + OFF_LOGIC);
    if plausible(old) {
        let destroy: unsafe extern "win64" fn(usize, u8) =
            std::mem::transmute(read::<usize>(read::<usize>(old)));
        destroy(old, 1);
        (plane as *mut usize).byte_add(OFF_LOGIC).write_unaligned(0);
    }
    adopt(plane, ship);

    let [x_high, y_high, x_low, y_low] = BOUNDS.map(|address| read::<f32>(address));
    let edge = spawn_point();
    let position = [
        edge[0],
        (edge[1] + formation_offset(slot)).clamp(y_low + EDGE_MARGIN, y_high - EDGE_MARGIN),
    ];
    let heading = heading_into_arena(position[0]);
    let target = plane_loadouts::nearest_enemy_ship(position[0], position[1], PLAYER_SIDE);
    let arm: unsafe extern "win64" fn(usize, usize, usize, u64, f64, f32) =
        std::mem::transmute(ARM);
    arm(
        plane,
        0,
        target,
        corner(x_low, y_low),
        f64::from_bits(corner(x_high, y_high)),
        0.0,
    );
    let logic = read::<usize>(plane + OFF_LOGIC);
    if !plausible(logic) {
        log::warn!("SUPPORT CARRIER: plane {plane:#x} was not armed");
        return false;
    }
    let set_side: unsafe extern "win64" fn(usize, f32) = std::mem::transmute(SET_SIDE);
    set_side(logic, PLAYER_SIDE);
    let set_pos: unsafe extern "win64" fn(usize, *const f32) = std::mem::transmute(SET_POS);
    set_pos(plane, position.as_ptr());
    set_flight(plane, logic, heading);
    // The carrier mode would send an owner-less plane straight out on its first tick, so the attack mode is set
    // now; the state itself is set once the take-off sequence has finished (`engage`).
    let mode = if read::<u64>(logic + LOGIC_BOMB_COUNT) > 0
        || read::<u64>(logic + LOGIC_ROCKET_COUNT) > 0
    {
        MODE_BOMBER
    } else {
        MODE_INTERCEPTOR
    };
    (logic as *mut i32)
        .byte_add(LOGIC_MODE)
        .write_unaligned(mode);
    log::info!(
        "SUPPORT CARRIER: plane {plane:#x} of record {ship:#x} launched at ({:.0},{:.0}) heading {heading:.2}, mode {mode}, target {target:#x}",
        position[0],
        position[1]
    );
    true
}

/// Points the plane into the arena with its nominal speed. The take-off sequence overwrites the angle, so this
/// runs again when the plane starts flying.
unsafe fn set_flight(plane: usize, logic: usize, heading: f32) {
    let set_angle: unsafe extern "win64" fn(usize, f32) = std::mem::transmute(SET_ANGLE);
    set_angle(plane, heading);
    let speed = read::<f32>(logic + LOGIC_SPEED).clamp(100.0, 600.0);
    let set_velocity: unsafe extern "win64" fn(usize, f32, f32) = std::mem::transmute(SET_VELOCITY);
    set_velocity(plane, speed * heading.cos(), speed * heading.sin());
}

/// The plane has finished its take-off sequence: start its attack run.
unsafe fn engage(plane: usize) {
    let logic = read::<usize>(plane + OFF_LOGIC);
    if !plausible(logic) {
        return;
    }
    let heading = heading_into_arena(read::<f32>(plane + offset_of!(Body, position_x)));
    set_flight(plane, logic, heading);
    let set_state: unsafe extern "win64" fn(usize, i32) = std::mem::transmute(SET_STATE);
    set_state(logic, 3);
    log::info!(
        "SUPPORT CARRIER: plane {plane:#x} engaged (mode {}, state {})",
        read::<i32>(logic + LOGIC_MODE),
        read::<i32>(logic + LOGIC_STATE)
    );
}

/// Keeps an interceptor on a living enemy: the vanilla mode-2 selector only hunts missiles and flies a plane
/// without a target straight off the map.
unsafe fn retarget(plane: usize) {
    let logic = read::<usize>(plane + OFF_LOGIC);
    if !plausible(logic) || read::<i32>(logic + LOGIC_MODE) != MODE_INTERCEPTOR {
        return;
    }
    let target = read::<usize>(logic + LOGIC_TARGET);
    if plane_loadouts::is_enemy(target, PLAYER_SIDE) {
        return;
    }
    let (x, y) = (
        read::<f32>(plane + offset_of!(Body, position_x)),
        read::<f32>(plane + offset_of!(Body, position_y)),
    );
    let victim = plane_loadouts::nearest_enemy_ship(x, y, PLAYER_SIDE);
    let set_link: unsafe extern "win64" fn(usize, usize) = std::mem::transmute(SET_LINK);
    set_link(logic + offset_of!(AircraftLogic, target_link), victim);
    let set_state: unsafe extern "win64" fn(usize, i32) = std::mem::transmute(SET_STATE);
    if victim != 0 {
        set_state(logic, 3);
    } else {
        // nothing left to shoot at: go home
        (logic as *mut i32).byte_add(LOGIC_MODE).write_unaligned(6);
        set_state(logic, 5);
    }
}

/// Per-frame wing management: returned planes go back to the hangar, destroyed planes are lost for good, and the
/// next launch group goes out on its schedule.
///
/// # Safety
/// Call on the game thread every battle frame, while the level's bodies are the ones this module created.
pub(crate) unsafe fn tick(now: f64) {
    let Ok(mut carriers) = CARRIERS.try_lock() else {
        return;
    };
    let launch_settings = settings();
    for carrier in carriers.iter_mut() {
        for plane in carrier.planes.iter_mut() {
            if !plane.flying {
                continue;
            }
            let body = plane.body;
            if !plausible(body) || read::<i32>(body + OFF_STATE) == 0 {
                lose_plane(carrier.ship, plane.part);
                forget(body);
                plane.body = 0;
                plane.flying = false;
                plane.lost = true;
                continue;
            }
            let logic = read::<usize>(body + OFF_LOGIC);
            if !plausible(logic) {
                continue;
            }
            let state = read::<i32>(logic + LOGIC_STATE);
            if matches!(state, 6 | 7) {
                plane.flying = false;
                plane.engaged = false;
                log::info!(
                    "SUPPORT CARRIER: plane {body:#x} of record {:#x} returned to the ship (state {state})",
                    carrier.ship
                );
                continue;
            }
            if !plane.engaged && read::<i32>(body + OFF_TAKEOFF) == TAKEOFF_DONE {
                engage(body);
                plane.engaged = true;
            } else if plane.engaged {
                retarget(body);
            } else if !plane.stalled && now - plane.launched_at > TAKEOFF_TIMEOUT_S {
                plane.stalled = true;
                log::warn!(
                    "SUPPORT CARRIER: plane {body:#x} has not finished its take-off after {TAKEOFF_TIMEOUT_S:.0} s (counter {})",
                    read::<i32>(body + OFF_TAKEOFF)
                );
            }
        }
        carrier.planes.retain(|plane| !plane.lost);

        if now < carrier.next_launch {
            continue;
        }
        let Some(index) = carrier.planes.iter().position(|plane| !plane.flying) else {
            continue;
        };
        // nothing to attack: do not send planes out to circle back immediately
        let position = spawn_point();
        if plane_loadouts::nearest_enemy_ship(position[0], position[1], PLAYER_SIDE) == 0 {
            continue;
        }
        let plane = &mut carrier.planes[index];
        if !launch(carrier.ship, plane.part, &mut plane.body, index) {
            // the body could not be created or armed: do not retry it every frame
            carrier.next_launch = now + STOCK_COOLDOWN_S;
            continue;
        }
        plane.flying = true;
        plane.engaged = false;
        plane.launched_at = now;
        plane.stalled = false;
        if carrier.group_left == 0 {
            carrier.group_left = launch_settings.group_size;
        }
        carrier.group_left -= 1;
        carrier.next_launch = now
            + if carrier.group_left > 0 {
                launch_settings.group_delay_s
            } else {
                STOCK_COOLDOWN_S
            };
    }
}
