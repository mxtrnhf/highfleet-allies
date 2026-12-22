//! Garrison lookup, preparation, aim points and calculated damage for the short shelling encounter.
//!
//! Ships the raid spawns into `Missile.seria` take real damage from the real 180 mm shells and the
//! game's own combat rules. Ships the raid never targets — the native setup limit leaves part of a
//! large garrison out of the scene — take the earlier revisions' calculated damage instead, applied
//! to their campaign record once the raid has returned.

use std::mem::{offset_of, size_of};

use crate::{
    memory::{rd, readable_span},
    native::{plausible, read, OFF_ACTIVE},
    native_layout::{
        Body, Creature, EscadraString, Link, Node, PartStats, SentinelList, NODE_OWNER,
    },
};

use super::{
    campaign_fleet_slots, fleet_ships, is_ship,
    presentation::{approach_offset, Point},
    ESCADRA_CLASS, ESCADRA_READ_SPAN, GET_STATS, MAP_POSITION, NODE_CODE,
};

const ESCADRA_ROLE: usize = 0x3a8;
/// Current strategic-map altitude in metres (`Mark + 0x168`). Vanilla landing zeroes it.
/// See `hf_notes/docs/findings/strategy/fleet-altitude-and-detection.md`.
const ESCADRA_ALTITUDE: usize = 0x168;
/// `Mark::m_unready` (`0x188`): drains to zero while the fleet is alerted/alarmed and refills while
/// quiet. Native defender deployment (`Battle_DeployFromReserve` `0x1402d24af` and
/// `BattleSpawner_SpawnShips` `0x1402d1be1`) treats `altitude == 0 && unready == 0` as airborne,
/// so an alarmed garrison still at its city still counts as airborne.
const ESCADRA_UNREADY: usize = 0x188;
// Serialized as `canBeUnloaded` by Escadra_RegisterProperties at 0x14010085b.
const ESCADRA_CAN_BE_UNLOADED: usize = 0x52c;
// Creature's resolved Escadra pointer: extraction reads it directly at 0x14020f3d3.
const CREATURE_ESCADRA: usize = 0xa70;
const GARRISON_ROLE: i32 = 2;
const SIDE_SLOT: usize = 0x178;
const CITY_RADIUS: f32 = 5.0;
const MAX_GARRISON_FLEETS: usize = 16;
const MAX_PARTS: usize = 4096;
const MODULE_CLASS: u8 = 0x0f;
const CONTAINER_CLASS_BITS: u8 = 0x30;
// Hull_CreateAntennaChain (0x1401c3bd0) creates ANTENNA_PART bodies with this
// logic ID. Ship_ExtractFromBattle (0x14020ef30) destroys them on map return.
const ANTENNA_PART_LOGIC: i32 = 0x38e;
// The native footprint radius `Body_Explode` uses to measure distance to a part's edge.
const PART_RADIUS: usize = 0x20c;
const WORLD_POSITION_SLOT: usize = 0xe8;
/// Ceiling on the modules one shell may be aimed at.
const MAX_AIM_POINTS: usize = 1024;
// Calculated damage for ships the raid never spawns: the earlier revisions' self-simulated
// 180 mm HE blast, resolved against a copied part list.
/// Stock player-fired 180 mm HE (`Body_AreaDamageFromBlast`).
const HE_EXPLOSIVE_POWER: f32 = 82.0;
/// Preserve the old per-round total HP ceiling (180 + 75 + 35), not a fixed part count.
const MAX_HP_PER_IMPACT: f32 = 290.0;
const SHADOW_BINS: usize = 360;
const ARMOUR_CATEGORY: u32 = 0x02;
/// `Body_Kill`: the native non-explosive removal slot the earlier revisions used for a part that
/// reached zero health.
const KILL_SLOT: usize = 0x48;
/// `Creature_CalculateStats(Creature*, bool bSetCreatureValues, bool bTestingEditorCraft)`:
/// refreshes derived stats, part links and bounds after parts are damaged or removed.
const CALCULATE_STATS: usize = 0x1_4007_fcf0;
const MAX_PART_DEPTH: usize = 16;

/// Stock missile staging calls this at 0x14011471e, before building side A.
const EXPAND_FLEET_SHIPS: usize = 0x1_400f_9460;
// The expansion checks the signed f64 load time at 0x1400f9533 and replaces
// negative-time entries. The name is the design key passed at 0x1400f9579.
const SHIP_LOAD_TIME: usize = 0xc80;
const SHIP_DESIGN_NAME: usize = 0xa90;
// Ship_CloneDesignAndInit looks up the design in this library at 0x140209b3a.
const SHIP_LIBRARY: usize = 0x1_43a1_3a70;
const DESIGN_LOOKUP_SLOT: usize = 0xb8;

const _: () = {
    assert!(SHIP_LOAD_TIME + size_of::<f64>() <= size_of::<Creature>());
    assert!(SHIP_DESIGN_NAME + size_of::<EscadraString>() <= size_of::<Creature>());
    assert!(PART_RADIUS + size_of::<f32>() <= size_of::<Body>());
    assert!(CREATURE_ESCADRA + size_of::<usize>() <= size_of::<Creature>());
};

/// Read the same compact/full discriminator as the native fleet preparer.
///
/// # Safety
/// `ship` is a checked, borrowed Creature in the current game-thread callback.
pub(super) unsafe fn is_expanded(ship: usize) -> bool {
    let load_time = read::<f64>(ship + SHIP_LOAD_TIME);
    load_time.is_finite() && load_time >= 0.0
}

/// Stock preparation owns the replacement of compact properties and their ships.
/// Do not feed its unchecked walker unresolved entries, or a missing design that
/// it could drop. Verify every fleet before any is changed, then verify the fresh
/// property lists after it runs. No ship pointer survives a native expansion.
///
/// # Safety
/// Game-thread campaign callback; `fleets` are borrowed hostile fleets from the
/// current profile and no scene transition or fleet mutation can interleave.
pub(super) unsafe fn prepare_garrisons(
    fleets: &[usize],
    expand_compact: bool,
) -> Result<(), &'static str> {
    let mut preparation = Vec::with_capacity(fleets.len());
    for &fleet in fleets {
        let ships = fleet_ships(fleet).ok_or("unreadable defender fleet")?;
        let mut compact = 0;
        for &ship in &ships {
            if !is_ship(ship) {
                return Err("unresolved defender property");
            }
            let load_time = read::<f64>(ship + SHIP_LOAD_TIME);
            if !load_time.is_finite() {
                return Err("invalid defender load time");
            }
            if load_time < 0.0 {
                // Shipworks ships can carry a negative campaign load time while
                // already owning their full assembled design. Only the campaign
                // path needs the stock compact-record expansion.
                if expand_compact {
                    if !has_ship_design(ship) {
                        return Err("compact defender design missing");
                    }
                    compact += 1;
                }
            }
        }
        preparation.push((fleet, ships.len(), compact));
    }

    let expand: unsafe extern "C" fn(usize) = std::mem::transmute(EXPAND_FLEET_SHIPS);
    for (fleet, expected_ships, compact) in preparation {
        if expand_compact && compact != 0 {
            // SAFETY: every property resolved and each compact design was found.
            // Native code clones full designs, reattaches them to this fleet,
            // replaces the compact properties, and distributes their fuel.
            expand(fleet);
        }
        let ships = fleet_ships(fleet).ok_or("defenders unavailable after preparation")?;
        if ships.len() != expected_ships {
            return Err("defender count changed during preparation");
        }
        let mut part_counts = Vec::with_capacity(ships.len());
        for ship in ships {
            if !is_ship(ship) || (expand_compact && !is_expanded(ship)) {
                return Err("defender unresolved or still compact after preparation");
            }
            let count = creature_parts(ship).len();
            if count == 0 {
                return Err("defender has no assembled parts");
            }
            part_counts.push(count);
        }
        log::info!(
            "CCU: shelling defenders prepared: fleet={fleet:#x}, ships={expected_ships}, expanded={compact}, parts={part_counts:?}"
        );
    }
    Ok(())
}

/// `Ship_CloneDesignAndInit` uses the same read-only lookup before cloning.
unsafe fn has_ship_design(ship: usize) -> bool {
    let Some(name) = crate::memory::native_string(ship + SHIP_DESIGN_NAME)
        .filter(|name| !name.as_bytes().is_empty())
    else {
        return false;
    };
    let library: usize = read(SHIP_LIBRARY);
    let Some(lookup) = rd::<usize>(library)
        .and_then(|vtable| vtable.checked_add(DESIGN_LOOKUP_SLOT))
        .and_then(|slot| rd::<usize>(slot))
        .filter(|&entry| plausible(entry))
    else {
        return false;
    };
    // SAFETY: the game owns the active ship library and its returned design;
    // lookup borrows our NUL-terminated copy for this synchronous call only.
    let find: unsafe extern "C" fn(usize, *const i8) -> usize = std::mem::transmute(lookup);
    let design = find(library, name.as_ptr());
    plausible(design)
        && rd::<usize>(
            design + offset_of!(Node, children) + offset_of!(SentinelList<usize>, length),
        )
        .is_some_and(|children| children != 0 && children <= MAX_PARTS)
}

/// Preserve the garrison's native assembled ship records, including in the campaign save.
///
/// Real shell damage now lands during the raid, so this runs before the first shell is spawned:
/// otherwise `UpdateStrategicFleet`'s unload helper could replace the damaged ships with a fresh
/// design on the way back to the map.
///
/// # Safety
/// `ship` is a live tactical defender on the raid thread. Its resolved fleet link is game-owned
/// and stays valid for this synchronous read and write.
pub(super) unsafe fn preserve_garrison_damage(ship: usize) {
    let fleet = read::<usize>(ship + CREATURE_ESCADRA);
    if !plausible(fleet)
        || !readable_span(fleet, ESCADRA_CAN_BE_UNLOADED + size_of::<u8>())
        || read::<u16>(fleet + NODE_CODE) != ESCADRA_CLASS
        || read::<i32>(fleet + ESCADRA_ROLE) != GARRISON_ROLE
    {
        log::warn!("CCU: shelling damage carryover: defender has no matching garrison link");
        return;
    }
    if read::<u8>(fleet + ESCADRA_CAN_BE_UNLOADED) == 0 {
        return;
    }
    // SAFETY: fixed scalar on the verified live fleet. This is the stock opt-out for full designs.
    // UpdateStrategicFleet's unload helper (0x140111e27 / 0x140111f3e) would otherwise discard
    // the assembled ship and rebuild it from the design name; partial hull HP is not consulted.
    ((fleet + ESCADRA_CAN_BE_UNLOADED) as *mut u8).write(0);
    let id = read::<i64>(fleet + offset_of!(Node, id));
    log::info!("CCU: shelling campaign damage retained: garrison {id}, unload disabled");
}

/// Current parts of a live tactical Creature, borrowed only for this synchronous callback.
pub(super) unsafe fn creature_parts(ship: usize) -> Vec<usize> {
    let mut result = Vec::new();
    if !is_ship(ship) {
        return result;
    }
    let group = ship + offset_of!(Creature, parts);
    let begin: usize = read(group);
    let end: usize = read(group + size_of::<usize>());
    let Some(bytes) = end.checked_sub(begin) else {
        return result;
    };
    if bytes == 0
        || !bytes.is_multiple_of(size_of::<Link>())
        || bytes / size_of::<Link>() > MAX_PARTS
        || !plausible(begin)
        || !readable_span(begin, bytes)
    {
        return result;
    }
    for link in (begin..end).step_by(size_of::<Link>()) {
        let part: usize = read(link + offset_of!(Link, target));
        if readable_span(part, size_of::<Body>()) && read::<usize>(part + NODE_OWNER) == ship {
            result.push(part);
        }
    }
    result
}

/// One live module a shell can be aimed at.
#[derive(Clone, Copy)]
pub(super) struct AimPoint {
    pub(super) part: usize,
    pub(super) position: Point,
    pub(super) radius: f32,
}

/// Live modules of `ship` a shell can be aimed at, with their world position and native radius.
///
/// Containers and temporary antenna links are skipped: they are neither real modules nor useful
/// aim points. The list is a snapshot; revalidate before each use.
///
/// # Safety
/// `ship` is a live tactical Creature on the game thread.
pub(super) unsafe fn aim_points(ship: usize) -> Vec<AimPoint> {
    creature_parts(ship)
        .into_iter()
        .filter(|&part| is_targetable_module(ship, part))
        .filter_map(|part| {
            let position = part_position(part)?;
            let radius = read::<f32>(part + PART_RADIUS);
            // Some modules have no meaningful collision radius; keep a small aim spread anyway.
            let radius = if radius.is_finite() {
                radius.clamp(1.0, 192.0)
            } else {
                1.0
            };
            Some(AimPoint {
                part,
                position,
                radius,
            })
        })
        .take(MAX_AIM_POINTS)
        .collect()
}

/// Revalidate one aimed module against its owner and return its live world position.
///
/// # Safety
/// `ship` was a live tactical Creature in this raid; `part` is revalidated before any transform.
pub(super) unsafe fn live_part_position(ship: usize, part: usize) -> Option<Point> {
    if !is_targetable_module(ship, part) || !crate::native::live_ship(ship) {
        return None;
    }
    part_position(part)
}

/// Target persistent modules regardless of role, linkage or depth.
unsafe fn is_targetable_module(ship: usize, part: usize) -> bool {
    if !readable_span(part, size_of::<Body>())
        || read::<usize>(part + NODE_OWNER) != ship
        || read::<i32>(part + OFF_ACTIVE) == 0
        || read::<i32>(part + offset_of!(Body, logic)) == ANTENNA_PART_LOGIC
    {
        return false;
    }
    let class = read::<u8>(part + NODE_CODE);
    if class & (MODULE_CLASS | CONTAINER_CLASS_BITS) != MODULE_CLASS {
        return false;
    }
    let health = read::<f32>(part + offset_of!(Body, health));
    health.is_finite() && health > 0.0
}

pub(super) unsafe fn part_position(part: usize) -> Option<Point> {
    let vtable = read::<usize>(part);
    let entry =
        rd::<usize>(vtable.checked_add(WORLD_POSITION_SLOT)?).filter(|&entry| entry != 0)?;
    // SAFETY: as in Body_AreaDamageFromBlast at 0x14002ce10, the live Body's hierarchy
    // transform converts a caller-owned copy of its local shape centre to world space.
    let to_world: unsafe extern "C" fn(usize, *mut [f32; 2]) = std::mem::transmute(entry);
    let mut position: Point = read(part + offset_of!(Body, center_x));
    to_world(part, &mut position);
    position
        .iter()
        .all(|coordinate| coordinate.is_finite())
        .then_some(position)
}

const GARRISON_READ_SPAN: usize = if ESCADRA_READ_SPAN > ESCADRA_ROLE + size_of::<i32>() {
    ESCADRA_READ_SPAN
} else {
    ESCADRA_ROLE + size_of::<i32>()
};

/// Whether `fleet` is a live hostile role-2 garrison inside `city`'s radius.
unsafe fn hostile_garrison_at(fleet: usize, city: [f32; 2]) -> bool {
    if !plausible(fleet)
        || !readable_span(
            fleet,
            GARRISON_READ_SPAN.max(ESCADRA_ALTITUDE + size_of::<f32>()),
        )
        || read::<u16>(fleet + NODE_CODE) != ESCADRA_CLASS
        || read::<i32>(fleet + ESCADRA_ROLE) != GARRISON_ROLE
    {
        return false;
    }
    let position: [f32; 2] = read(fleet + MAP_POSITION);
    if !position.iter().all(|coordinate| coordinate.is_finite())
        || (position[0] - city[0]).hypot(position[1] - city[1]) > CITY_RADIUS
    {
        return false;
    }
    let side = side_of(fleet);
    side.is_finite() && side < 0.0
}

/// Whether `fleet` is airborne in the same sense the native defender deployers use: non-zero
/// altitude (`+0x168`) or zero `m_unready` (`+0x188`), which is the alarmed-ready state of a
/// garrison still parked at the city.
///
/// # Safety
/// Game-thread callback; `fleet` must be a pointer obtained from the live profile roster.
pub(super) unsafe fn fleet_airborne(fleet: usize) -> bool {
    if !plausible(fleet) || !readable_span(fleet, ESCADRA_UNREADY + size_of::<f32>()) {
        return false;
    }
    let altitude: f32 = read(fleet + ESCADRA_ALTITUDE);
    let unready: f32 = read(fleet + ESCADRA_UNREADY);
    // Match the native UCOMISS tests: any non-zero altitude (NaN included) is airborne;
    // at altitude zero, unready == 0 is the airborne branch and non-zero/NaN is grounded.
    altitude != 0.0 || unready == 0.0
}

/// Whether any hostile garrison fleet at `city` is airborne in the same sense the native
/// defender deployers use: non-zero altitude (`+0x168`) or zero `m_unready` (`+0x188`), which
/// is the alarmed-ready state of a garrison still parked at the city. A vanished garrison
/// (removed after the raid) reads as not airborne.
///
/// # Safety
/// Game-thread strategic-map callback; every fleet pointer is revalidated before reads.
pub(super) unsafe fn garrison_airborne(city: [f32; 2]) -> bool {
    let Some(slots) = campaign_fleet_slots() else {
        return false;
    };
    for slot in slots.step_by(size_of::<usize>()) {
        let fleet: usize = read(slot);
        if hostile_garrison_at(fleet, city) && fleet_airborne(fleet) {
            return true;
        }
    }
    false
}

/// Borrowed hostile garrison fleets docked at `city`. Use only in the map
/// callback that obtained them; native side links own the transition.
pub(super) unsafe fn garrison_fleets(city: [f32; 2]) -> Vec<usize> {
    let mut fleets = Vec::new();
    let Some(slots) = campaign_fleet_slots() else {
        return fleets;
    };
    for fleet in slots.step_by(size_of::<usize>()) {
        let fleet: usize = read(fleet);
        if !hostile_garrison_at(fleet, city) {
            continue;
        }
        if fleets.len() >= MAX_GARRISON_FLEETS {
            break;
        }
        if !fleets.contains(&fleet)
            && fleet_ships(fleet).is_some_and(|ships| ships.into_iter().any(|ship| is_ship(ship)))
        {
            fleets.push(fleet);
        }
    }
    fleets
}

pub(super) unsafe fn side_of(fleet: usize) -> f32 {
    let vtable: usize = read(fleet);
    if !plausible(vtable) {
        return f32::NAN;
    }
    let Some(entry) = rd::<usize>(vtable + SIDE_SLOT).filter(|entry| *entry != 0) else {
        return f32::NAN;
    };
    let get: unsafe extern "C" fn(usize) -> f32 = std::mem::transmute(entry);
    get(fleet)
}

/// One module of a ship the raid never spawns, copied for the calculated blast.
#[derive(Clone, Copy)]
struct ImpactPart {
    id: i64,
    address: usize,
    position: Point,
    radius: f32,
    armour: bool,
    health_before: f32,
    health: f32,
}

/// What one simulated blast did to the copied ship.
pub(super) struct ImpactReport {
    pub destroyed: usize,
    pub hull_hp_lost: f32,
}

/// Calculated damage for one campaign-side ship the raid never staged into `Missile.seria`.
///
/// The geometry comes from the same body-hierarchy transform the earlier revisions used, so a
/// simulated blast stays a local cluster on the hull.
///
/// # Safety
/// `ship` is a live campaign Creature on the game thread. Its parts are borrowed for the copy only.
pub(super) struct CalculatedDamage {
    ship_id: i64,
    ship_address: usize,
    parts: Vec<ImpactPart>,
}

impl CalculatedDamage {
    /// Copy the identities, geometry and HP the HE simulation needs.
    ///
    /// # Safety
    /// `ship` is a checked, borrowed campaign Creature in the current game-thread callback.
    pub(super) unsafe fn capture(ship: usize) -> Self {
        Self {
            ship_id: read(ship + offset_of!(Node, id)),
            ship_address: ship,
            parts: impact_parts(ship),
        }
    }

    /// The copied parts' bounding box in the ship's own frame, for the log: a collapse to a point
    /// means the transform returned no usable layout.
    pub(super) fn extent(&self) -> (f32, f32) {
        let mut bounds = [
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
        ];
        for part in &self.parts {
            bounds[0] = bounds[0].min(part.position[0]);
            bounds[1] = bounds[1].max(part.position[0]);
            bounds[2] = bounds[2].min(part.position[1]);
            bounds[3] = bounds[3].max(part.position[1]);
        }
        if self.parts.is_empty() {
            return (0.0, 0.0);
        }
        (bounds[1] - bounds[0], bounds[3] - bounds[2])
    }

    /// Resolve one shielded HE blast entirely against the copied ship.
    pub(super) fn simulate_hit(&mut self, aim_roll: u64, direction: f32) -> Option<ImpactReport> {
        let live_parts = self.parts.iter().filter(|part| part.health > 0.0);
        let aim_index = (aim_roll as usize).checked_rem(live_parts.clone().count())?;
        let aim = live_parts.clone().nth(aim_index)?.position;
        let (surface, point) = first_contact(&self.parts, aim, direction)?;
        if !point.iter().all(|coordinate| coordinate.is_finite()) {
            return None;
        }
        let radius = HE_EXPLOSIVE_POWER.sqrt();
        let mut nearby: Vec<_> = self
            .parts
            .iter()
            .enumerate()
            .filter(|&(index, part)| index != surface && part.health > 0.0)
            .filter_map(|(index, part)| {
                let [x, y] = relative(part.position, point);
                let edge = (x.hypot(y) - part.radius).max(0.0);
                (edge < radius).then_some((edge, index))
            })
            .collect();
        nearby.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));

        let mut transmission = [1.0_f32; SHADOW_BINS];
        let mut budget = MAX_HP_PER_IMPACT;
        let mut destroyed = 0;
        let mut hull_hp_lost = 0.0;
        for (edge, index) in std::iter::once((0.0, surface)).chain(nearby) {
            if budget < 1.0 {
                break;
            }
            let Some(part) = self.parts.get_mut(index) else {
                continue;
            };
            let span = angular_span(point, *part);
            let visibility =
                span.clone().map(|bin| transmission[bin]).sum::<f32>() / span.len() as f32;
            // 1.163 divides armour damage by five only when the exploder's meta
            // has 0x405 and its explosive power is below 100 (proxy/fragment
            // rounds); a plain shell has meta 0x0d. So 180 mm HE does full damage
            // to armour, and only armour parts cast the angular shadow below.
            let damage = (10.0 * radius * (1.0 - edge / radius).powi(2) * visibility)
                .floor()
                .min(budget);
            if damage < 1.0 {
                continue;
            }
            let absorbed = part.health.min(damage);
            part.health -= absorbed;
            hull_hp_lost += absorbed;
            destroyed += usize::from(part.health == 0.0);
            if part.armour {
                for bin in span {
                    if let Some(energy) = transmission.get_mut(bin) {
                        *energy = (*energy - absorbed / damage).max(0.0);
                    }
                }
            }
            budget -= damage;
        }
        (hull_hp_lost > 0.0).then_some(ImpactReport {
            destroyed,
            hull_hp_lost,
        })
    }

    /// Write the simulated HP back to the campaign record and remove the parts it destroyed.
    ///
    /// This is the earlier revisions' outcome: surviving parts keep their reduced health and a
    /// part that reached zero is removed through its own native kill slot, so the barrage leaves
    /// missing chunks instead of a hull that is merely painted red. That slot (`Body_Kill` →
    /// `Node_KillSelf` → `KillAndQueueDead` with the delete flag) detaches the part from its
    /// master before queueing it, which is what the dead-node collector requires.
    ///
    /// # Safety
    /// Called on the game thread with the campaign back from the raid. Every part is revalidated
    /// against the ship's current part list before its health is written or it is killed, and the
    /// walk stops as soon as the ship itself is gone.
    pub(super) unsafe fn commit(&self) -> (usize, usize, usize) {
        let changes: Vec<_> = self
            .parts
            .iter()
            .filter(|part| part.health < part.health_before)
            .collect();
        let planned = changes.len();
        if planned == 0 {
            return (0, 0, 0);
        }
        let ship = self.ship_address;
        if !is_ship(ship)
            || read::<i64>(ship + offset_of!(Node, id)) != self.ship_id
            || !crate::native::live_ship(ship)
        {
            return (planned, 0, 0);
        }
        // Keep the damaged campaign record: the unload helper would otherwise rebuild the ship
        // from its design name and discard every part's remaining HP.
        preserve_garrison_damage(ship);
        let mut native_parts = creature_parts(ship);
        native_parts.sort_unstable();
        // Surviving parts first; then destroyed parts deepest-first (leaves before parents) so
        // `KillAndQueueDead` (`0x1402805e0`) cannot recursively kill a parent's children before
        // we process them or wipe out surviving children attached to a destroyed structural parent.
        let mut surviving = Vec::new();
        let mut destroyed = Vec::new();
        for impact in changes {
            if impact.health > 0.0 {
                surviving.push(impact);
            } else {
                destroyed.push((part_depth(ship, impact.address), impact));
            }
        }
        destroyed.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));

        let (mut changed, mut removed) = (0, 0);
        for impact in surviving {
            let part = impact.address;
            if native_parts.binary_search(&part).is_err()
                || !is_targetable_module(ship, part)
                || read::<i64>(part + offset_of!(Node, id)) != impact.id
            {
                continue;
            }
            if write_part_health(part, impact.health, false) {
                changed += 1;
            }
        }
        for (_, impact) in destroyed {
            let part = impact.address;
            if native_parts.binary_search(&part).is_err()
                || !is_targetable_module(ship, part)
                || read::<i64>(part + offset_of!(Node, id)) != impact.id
            {
                continue;
            }
            // If this part still owns surviving children in `Node::children`, zero its health
            // without calling `Body_Kill`, which recursively kills every child in `+0x100`.
            let kill_natively = !has_live_children(part);
            if write_part_health(part, 0.0, kill_natively) {
                changed += 1;
                removed += usize::from(kill_natively);
            }
            // The native kill queues dead nodes and may invalidate the ship hierarchy. Do not
            // touch more saved part addresses once the defender itself is gone.
            if !is_ship(ship) || !crate::native::live_ship(ship) {
                log::info!(
                    "CCU: shelling calculated damage: ship {} became inactive after {changed}/{planned} part writes ({removed} removed)",
                    self.ship_id,
                );
                break;
            }
        }
        if changed > 0 && is_ship(ship) && crate::native::live_ship(ship) {
            // SAFETY: `ship` is a verified live campaign Creature on the game thread;
            // `Creature_CalculateStats(ship, 1, 0)` refreshes derived stats and part links.
            let calculate_stats: unsafe extern "win64" fn(usize, u8, u8) =
                std::mem::transmute(CALCULATE_STATS);
            calculate_stats(ship, 1, 0);
        }
        (planned, changed, removed)
    }
}

/// Depth of `part` below `ship` in the `Node::master` hierarchy, bounded by `MAX_PART_DEPTH`.
unsafe fn part_depth(ship: usize, part: usize) -> usize {
    let mut depth = 0;
    let mut current = part;
    while depth < MAX_PART_DEPTH {
        let Some(master) =
            rd::<usize>(current + offset_of!(Node, master) + offset_of!(Link, target))
        else {
            break;
        };
        if master == 0 || master == ship || !plausible(master) {
            break;
        }
        depth += 1;
        current = master;
    }
    depth
}

/// True when `part` still has entries in its `Node::children` list.
unsafe fn has_live_children(part: usize) -> bool {
    rd::<usize>(part + offset_of!(Node, children) + offset_of!(SentinelList<usize>, length))
        .is_some_and(|count| count > 0)
}

/// Transfer one simulated HP value. When `kill_natively` is true, zero uses the native
/// non-explosive kill path: the blast has already been simulated, so this must not start a second
/// secondary explosion.
unsafe fn write_part_health(part: usize, after: f32, kill_natively: bool) -> bool {
    let health_address = part + offset_of!(Body, health);
    let health = read::<f32>(health_address);
    if !health.is_finite() || after >= health {
        return false;
    }
    if after == 0.0 && kill_natively {
        let vtable = read::<usize>(part);
        let Some(entry) = rd::<usize>(vtable.saturating_add(KILL_SLOT)).filter(|&entry| entry != 0)
        else {
            return false;
        };
        // SAFETY: this live Body is removed through its own native lifecycle. The slot detaches
        // it from its master and queues dead-node collection; it never transfers ownership to Rust.
        let kill: unsafe extern "C" fn(usize) = std::mem::transmute(entry);
        (health_address as *mut f32).write_unaligned(after);
        kill(part);
    } else {
        // SAFETY: a scalar field of a live game-owned Body, revalidated against its ship.
        (health_address as *mut f32).write_unaligned(after);
    }
    true
}

fn relative([x, y]: Point, [ox, oy]: Point) -> Point {
    [x - ox, y - oy]
}

/// Intersect the incoming line with the parts' native bounding circles. The first intersection,
/// not the randomly selected (possibly internal) module, gets the direct hit.
fn first_contact(parts: &[ImpactPart], aim: Point, direction: f32) -> Option<(usize, Point)> {
    let [x, y] = approach_offset(direction);
    let length = x.hypot(y);
    let [nx, ny] = [x / length, y / length];
    let (part, front) = parts
        .iter()
        .enumerate()
        .filter(|&(_, part)| part.health > 0.0)
        .filter_map(|(index, part)| {
            let [dx, dy] = relative(part.position, aim);
            let lateral = dx * ny - dy * nx;
            let chord_sq = part.radius * part.radius - lateral * lateral;
            (chord_sq >= 0.0).then(|| (index, dx * nx + dy * ny + chord_sq.sqrt()))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))?;
    Some((part, [aim[0] + front * nx, aim[1] + front * ny]))
}

/// Project the bounding circle onto the blast's one-degree armour shadow table. Treat contact
/// within rounding distance of the edge as a tangent (one hemisphere), not a fully buried blast.
fn angular_span(origin: Point, part: ImpactPart) -> impl ExactSizeIterator<Item = usize> + Clone {
    let [x, y] = relative(part.position, origin);
    let distance = x.hypot(y);
    let (begin, end) = if distance + 0.01 < part.radius {
        (0, SHADOW_BINS as i32 - 1)
    } else {
        let angle = y.atan2(x).to_degrees();
        let half_span = (part.radius / distance).min(1.0).asin().to_degrees();
        (
            (angle - half_span).floor() as i32,
            (angle + half_span).ceil() as i32,
        )
    };
    (begin..end + 1).map(|degree| degree.rem_euclid(SHADOW_BINS as i32) as usize)
}

/// Copy the parts a calculated blast may touch, positioned the way the earlier revisions did.
///
/// `Body::get_world_pos` (vtable `+0xe8`) accumulates the body hierarchy: it rotates the part's
/// local shape centre by its own matrix and adds its position, then walks up to the parent. That is
/// pure body data, so it works on a campaign record as well as in a scene, and it is what keeps a
/// blast local — a part's raw `center_x`/`center_y` is its own shape centre, so every part of a
/// ship collapses onto one point and one hit then damages the whole hull.
///
/// # Safety
/// `ship` is a live campaign Creature; the transform call only writes a caller-owned point.
unsafe fn impact_parts(ship: usize) -> Vec<ImpactPart> {
    creature_parts(ship)
        .into_iter()
        .filter(|&part| is_targetable_module(ship, part))
        .filter_map(|body| {
            let position = part_position(body)?;
            let radius = read::<f32>(body + PART_RADIUS);
            // Some modules have no meaningful collision radius; their centre remains targetable.
            let radius = if radius.is_finite() {
                radius.clamp(1.0, 192.0)
            } else {
                1.0
            };
            let health = read(body + offset_of!(Body, health));
            Some(ImpactPart {
                id: read(body + offset_of!(Node, id)),
                address: body,
                position,
                radius,
                armour: is_armour(body),
                health_before: health,
                health,
            })
        })
        .collect()
}

unsafe fn is_armour(part: usize) -> bool {
    let get_stats: unsafe extern "C" fn(i32) -> usize = std::mem::transmute(GET_STATS);
    let stats = get_stats(read(part + offset_of!(Body, part_index)));
    rd::<u32>(stats.wrapping_add(offset_of!(PartStats, category)))
        .is_some_and(|category| category & ARMOUR_CATEGORY != 0)
}
