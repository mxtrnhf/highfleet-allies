//! Airborne shelling-raid flight control and live shell tracking.
//!
//! Campaign shelling of an airborne garrison spawns AI defenders with no opposing ship, so the
//! stock driver holds them at their spawn point (state 0 calls `AiShip_SteerController` with the
//! waypoint pinned to the hull). For this raid only, a waypoint override at the steer-controller
//! entry (`0x14006cb30`, not owned by hf_ai or Allies) sends each defender around a bounded
//! evasion box, and an engine-command strength raise inside the same function
//! (`0x14006d7d9`) produces boost pulses. Real shells are guided toward the live module they were
//! fired at, and `Body_DieExplode` (`0x140023ac0`) removes shells that already detonated so no
//! stale body is guided. All callbacks run synchronously on the game's AI/physics thread.
//!
//! Native evidence: `hf_notes/docs/findings/ai/ai-behaviour-states.md`,
//! `ai-steering-and-avoidance.md`, `physics/box2d-struct-layouts.md` and
//! `combat/shell-detonation-paths.md`. The AI driver, steering, engine force and shell blast are
//! untouched native code; this module only changes the inputs for the pinned defenders and tracks
//! the bodies the raid itself spawned.

use std::{
    mem::{offset_of, size_of},
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};

use crate::{
    memory::{rd, readable_span},
    native::{live_ship, plausible, read, OFF_ACTIVE},
    native_layout::{Body, Creature, Node},
    patchy::{PatchSession, ReturnType, Trampoline},
};

use super::{presentation::Point, strike};

// Function-entry detours are installed before the prologue pushes, so RSP is 8 mod 16.
const STEER_CONTROLLER: usize = 0x1_4006_cb30;
// push rbp; push rsi; push rdi; lea rbp, [rsp - 0x80]
const STEER_PROLOGUE: [u8; 9] = [0x40, 0x55, 0x56, 0x57, 0x48, 0x8d, 0x6c, 0x24, 0x80];
// Inside AiShip_SteerController, after the four stack commands were prepared and before the first
// command's code is stored. RDI is the creature; [rbp-0x70] is command 0x66 (the 0x64/0x65 servo
// records sit before it and 0x67 after it).
const BOOST_SITE: usize = 0x1_4006_d7d9;
const BOOST_BYTES: [u8; 7] = [0xc7, 0x45, 0x90, 0x66, 0, 0, 0]; // mov dword [rbp-0x70], 0x66
const BOOST_COMMAND_BASE_FROM_RBP: i8 = -0x70;

// Body_DieExplode is Body vtable slot +0x200 and is entered by Projectile_DetonateOnImpulse and
// every hp-zero death. Preserve its first two instructions (7 bytes).
const BODY_DIE_EXPLODE: usize = 0x1_4002_3ac0;
const BODY_DIE_EXPLODE_BYTES: [u8; 7] = [0x48, 0x8b, 0xc4, 0x48, 0x89, 0x58, 0x10];
const BODY_DIE_EXPLODE_RESUME: usize = BODY_DIE_EXPLODE + BODY_DIE_EXPLODE_BYTES.len();

const BODY_B2_BODY: usize = 0x178;
const B2_BODY_SIZE: usize = 0xb8;
const B2_FLAGS: usize = 0x04;
const B2_VELOCITY_X: usize = 0x40;
const B2_VELOCITY_Y: usize = 0x44;
const B2_AWAKE: u16 = 0x02;
// Game velocity is stored in game units/s; Box2D stores metres/s at 0.05 m per game unit.
const GAME_TO_BOX2: f32 = 0.05;
const GRAVITY: f32 = 9.82;

// CalculateStats 0x14008075d..0x140080785: max engine +0x2ec temperature / any +0x810 lock.
// The same fields used by hf_ally's bomber boost gate.
const OFF_MAX_ENGINE_TEMPERATURE: usize = 0x181c;
const OFF_ENGINE_LOCKED: usize = 0x1828;
const BOOST_TEMPERATURE_LIMIT: f32 = 320.0;
const RARE_BOOST_TEMPERATURE_LIMIT: f32 = 250.0;
const HOT_TEMPERATURE_LIMIT: f32 = 375.0;
// Direct engine strength replaces the stock velocity controller, so even the baseline keeps the
// ship accelerating instead of braking at a waypoint. Continuous full thrust would overheat and
// ignite near 10 s (dose (g*s)^2 * 70 * dt, engine ignite 400 / lockout 500), hence the lower
// baseline, short boost pulses and hot coast.
const BASE_THRUST_STRENGTH: f32 = 0.78;
const BOOST_THRUST_STRENGTH: f32 = 1.55;
/// Rare full panic overboost: the player Shift value of 2.0.
const RARE_BOOST_STRENGTH: f32 = 2.00;
const RARE_BOOST_CHANCE: f32 = 0.16;
const HOT_THRUST_STRENGTH: f32 = 0.38;
const WEAVE_AMPLITUDE: f32 = 0.30;
const WEAVE_RATE: f32 = 6.0;
const SEPARATION_RADIUS: f32 = 260.0;
const SEPARATION_STRENGTH: f32 = 1.15;

const MAX_FLIGHT_DEFENDERS: usize = 4;
const MAX_GUIDED_SHELLS: usize = 240;
// Horizontal and upward roaming box around the initial defender formation. The frame capture
// receives FRAME_MARGIN_X so the camera keeps the whole box in view.
const ROAM_X: f32 = 500.0;
const RISE_Y: f32 = 420.0;
pub(super) const FRAME_MARGIN_X: f32 = ROAM_X + 40.0;
const WAYPOINT_EDGE_INSET: f32 = 25.0;
const RETARGET_DISTANCE: f32 = 85.0;
const MIN_DASH_DISTANCE: f32 = 150.0;
const OUTSIDE_MARGIN: f32 = 25.0;
const RETARGET_MIN_S: f64 = 1.05;
const RETARGET_MAX_S: f64 = 2.10;
const BOOST_ON_MIN_S: f64 = 0.22;
const BOOST_ON_MAX_S: f64 = 0.34;
const RARE_BOOST_ON_MIN_S: f64 = 0.30;
const RARE_BOOST_ON_MAX_S: f64 = 0.44;
const BOOST_OFF_MIN_S: f64 = 0.42;
const BOOST_OFF_MAX_S: f64 = 0.82;
const JINK_MIN_S: f64 = 0.15;
const JINK_MAX_S: f64 = 0.25;
const JINK_RETARGET_MIN_S: f64 = 0.55;
const JINK_RETARGET_MAX_S: f64 = 0.95;

// Engine-command offsets from the 0x66 command record in AiShip_SteerController (the same layout
// ai_flares uses): strengths of 0x66/0x67, their angles, and the 0x64/0x65 swivel-servo angles.
const COMMAND_STRENGTH: isize = 4;
const COMMAND_NEXT_STRENGTH: isize = 0x24;
const COMMAND_ANGLE: isize = 0x10;
const COMMAND_NEXT_ANGLE: isize = 0x30;
const COMMAND_PREV2_ANGLE: isize = -0x3c;
const COMMAND_PREV_ANGLE: isize = -0x1c;
const COMMAND_SPAN_BEFORE_BASE: usize = 0x3c;
const COMMAND_READ_SPAN: usize = 0x80;

const _: () = {
    assert!(offset_of!(Creature, waypoint_y) + size_of::<f32>() <= size_of::<Creature>());
    assert!(offset_of!(Creature, bounds_center_y) + size_of::<f32>() <= size_of::<Creature>());
    assert!(offset_of!(Creature, thrust_group_0) + 2 * size_of::<f32>() <= size_of::<Creature>());
    assert!(OFF_MAX_ENGINE_TEMPERATURE + size_of::<f32>() <= size_of::<Creature>());
    assert!(OFF_ENGINE_LOCKED + size_of::<u8>() <= size_of::<Creature>());
    assert!(offset_of!(Body, position_x) + 2 * size_of::<f32>() <= size_of::<Body>());
    assert!(BODY_B2_BODY + size_of::<usize>() <= size_of::<Body>());
    assert!(offset_of!(Body, health) + size_of::<f32>() <= size_of::<Body>());
    assert!(OFF_ACTIVE + size_of::<i32>() <= size_of::<Node>());
};

#[derive(Clone, Copy)]
struct FlightBounds {
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
}

struct DefenderFlight {
    ship: usize,
    anchor: Point,
    waypoint: Point,
    sector_left: f32,
    sector_right: f32,
    dash: (f32, f32),
    strength: f32,
    boost_strength: f32,
    phase: f32,
    next_retarget: f64,
    next_boost: f64,
    boost_until: f64,
    next_jink: f64,
    boosting: bool,
    active: bool,
    rng: u64,
    retargets: u32,
    boost_pulses: u32,
    rare_boosts: u32,
    jinks: u32,
}

struct FlightState {
    bounds: FlightBounds,
    defenders: Vec<DefenderFlight>,
}

static FLIGHT_ACTIVE: AtomicBool = AtomicBool::new(false);
static FLIGHT: Mutex<Option<FlightState>> = Mutex::new(None);

struct GuidedShell {
    body: usize,
    b2_body: usize,
    ship: usize,
    part: usize,
    jitter: Point,
    fallback_offset: Point,
    target: Point,
    impact_at: f64,
}

static GUIDED_ACTIVE: AtomicBool = AtomicBool::new(false);
static GUIDED_SHELLS: Mutex<Vec<GuidedShell>> = Mutex::new(Vec::new());

fn next_u32(state: &mut u64) -> u32 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    (*state >> 32) as u32
}

fn unit(state: &mut u64) -> f32 {
    (next_u32(state) >> 8) as f32 / 16_777_216.0
}

fn unit_f64(state: &mut u64) -> f64 {
    f64::from(unit(state))
}

fn lerp_f64(state: &mut u64, min: f64, max: f64) -> f64 {
    min + (max - min) * unit_f64(state)
}

unsafe fn ship_center(ship: usize) -> Option<Point> {
    if !plausible(ship)
        || !readable_span(
            ship,
            offset_of!(Creature, bounds_center_y) + size_of::<f32>(),
        )
        || !live_ship(ship)
    {
        return None;
    }
    let center: Point = read(ship + offset_of!(Creature, bounds_center_x));
    center
        .iter()
        .all(|value| value.is_finite())
        .then_some(center)
}

unsafe fn boost_available(ship: usize, rare: bool) -> bool {
    let limit = if rare {
        RARE_BOOST_TEMPERATURE_LIMIT
    } else {
        BOOST_TEMPERATURE_LIMIT
    };
    rd::<f32>(ship + OFF_MAX_ENGINE_TEMPERATURE)
        .is_some_and(|temperature| temperature.is_finite() && temperature < limit)
        && rd::<u8>(ship + OFF_ENGINE_LOCKED) == Some(0)
}

/// Start a normal boost pulse, or rarely a full 2.0x panic overboost when the engines are cool
/// enough for it. Returns whether a pulse began; the caller updates its schedule.
unsafe fn start_boost(defender: &mut DefenderFlight, now: f64) -> bool {
    let wants_rare = unit(&mut defender.rng) < RARE_BOOST_CHANCE;
    let (strength, min_s, max_s) = if wants_rare && boost_available(defender.ship, true) {
        defender.rare_boosts = defender.rare_boosts.saturating_add(1);
        (
            RARE_BOOST_STRENGTH,
            RARE_BOOST_ON_MIN_S,
            RARE_BOOST_ON_MAX_S,
        )
    } else if boost_available(defender.ship, false) {
        (BOOST_THRUST_STRENGTH, BOOST_ON_MIN_S, BOOST_ON_MAX_S)
    } else {
        return false;
    };
    defender.boosting = true;
    defender.boost_strength = strength;
    defender.boost_until = now + lerp_f64(&mut defender.rng, min_s, max_s);
    defender.boost_pulses = defender.boost_pulses.saturating_add(1);
    true
}

fn normalize(x: f32, y: f32) -> Option<(f32, f32)> {
    let length = x.hypot(y);
    (length.is_finite() && length > 1.0e-4).then(|| (x / length, y / length))
}

fn dash_direction(from: Point, to: Point) -> Option<(f32, f32)> {
    normalize(to[0] - from[0], to[1] - from[1])
}

fn sample_waypoint(
    defender: &mut DefenderFlight,
    bounds: FlightBounds,
    now: f64,
    position: Point,
    outside: bool,
) {
    let left = defender.sector_left.max(bounds.left + WAYPOINT_EDGE_INSET);
    let right = defender
        .sector_right
        .min(bounds.right - WAYPOINT_EDGE_INSET)
        .max(left + 1.0);
    let top = bounds.top + WAYPOINT_EDGE_INSET;
    let low = (defender.anchor[1] + 4.0).min(bounds.bottom).max(top + 1.0);
    let chosen = if outside {
        // Pull an overshooting ship back toward the middle of the box rather than letting it
        // continue toward the edge it just crossed.
        let center_x = (left + right) * 0.5;
        let center_y = top + (low - top) * 0.30;
        let x =
            (center_x + (unit(&mut defender.rng) - 0.5) * (right - left) * 0.40).clamp(left, right);
        let y = (center_y + (unit(&mut defender.rng) - 0.5) * (low - top) * 0.35).clamp(top, low);
        [x, y]
    } else {
        let mut fallback = [
            left + unit(&mut defender.rng) * (right - left),
            top + unit(&mut defender.rng) * (low - top),
        ];
        for _ in 0..5 {
            let point = [
                left + unit(&mut defender.rng) * (right - left),
                top + unit(&mut defender.rng) * (low - top),
            ];
            fallback = point;
            if (point[0] - position[0]).hypot(point[1] - position[1]) >= MIN_DASH_DISTANCE {
                break;
            }
        }
        fallback
    };
    defender.waypoint = chosen;
    defender.next_retarget = now + lerp_f64(&mut defender.rng, RETARGET_MIN_S, RETARGET_MAX_S);
    defender.retargets = defender.retargets.saturating_add(1);
}

fn update_dash(defender: &mut DefenderFlight, now: f64, position: Point) {
    let Some((nx, ny)) = dash_direction(position, defender.waypoint) else {
        return;
    };
    let wobble = ((now as f32) * WEAVE_RATE + defender.phase).sin() * WEAVE_AMPLITUDE;
    let vx = nx - ny * wobble;
    let vy = ny + nx * wobble;
    if let Some(direction) = normalize(vx, vy) {
        defender.dash = direction;
    }
}

/// Enter the airborne shelling flight state for the staged defenders. `anchors` pairs each
/// borrowed defender creature with its initial world-space hull centre.
///
/// # Safety
/// Called on the game thread in `after_setup`; every ship in `anchors` is a live defender.
pub(super) unsafe fn start(anchors: &[(usize, Point)], seed: u64, now: f64) -> bool {
    let mut valid: Vec<(usize, Point)> = anchors
        .iter()
        .copied()
        .filter(|(ship, center)| {
            plausible(*ship)
                && center.iter().all(|value| value.is_finite())
                && readable_span(
                    *ship,
                    offset_of!(Creature, thrust_group_1) + size_of::<f32>(),
                )
                && live_ship(*ship)
                && read::<f32>(*ship + offset_of!(Creature, thrust_group_0)) > 0.0
                && read::<f32>(*ship + offset_of!(Creature, thrust_group_1)) > 0.0
        })
        .take(MAX_FLIGHT_DEFENDERS)
        .collect();
    // Keep the initial left-to-right order so each defender gets a separate roaming sector
    // instead of all of them sharing the same central cluster.
    valid.sort_by(|left, right| {
        left.1[0]
            .total_cmp(&right.1[0])
            .then_with(|| left.1[1].total_cmp(&right.1[1]))
    });
    if valid.is_empty() {
        log::info!(
            "CCU: airborne raid flight idle: no defender has both engine banks active ({} anchors)",
            anchors.len()
        );
        return false;
    }
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for &(_, center) in &valid {
        min_x = min_x.min(center[0]);
        max_x = max_x.max(center[0]);
        min_y = min_y.min(center[1]);
        max_y = max_y.max(center[1]);
    }
    let bounds = FlightBounds {
        left: min_x - ROAM_X,
        right: max_x + ROAM_X,
        top: min_y - RISE_Y,
        bottom: max_y,
    };
    let sector_span_left = bounds.left + WAYPOINT_EDGE_INSET;
    let sector_span_right = (bounds.right - WAYPOINT_EDGE_INSET).max(sector_span_left + 1.0);
    let sector_width = (sector_span_right - sector_span_left) / valid.len() as f32;
    let mut defenders = Vec::with_capacity(valid.len());
    for (index, &(ship, anchor)) in valid.iter().enumerate() {
        let mut rng = (seed ^ (ship as u64).rotate_left((index as u32 * 13 + 7) % 53)).max(1);
        let sector_left = sector_span_left + sector_width * index as f32;
        let sector_right = sector_left + sector_width;
        let thrust_0: f32 = read(ship + offset_of!(Creature, thrust_group_0));
        let thrust_1: f32 = read(ship + offset_of!(Creature, thrust_group_1));
        let temperature = rd::<f32>(ship + OFF_MAX_ENGINE_TEMPERATURE).unwrap_or(f32::NAN);
        let locked = rd::<u8>(ship + OFF_ENGINE_LOCKED).unwrap_or(1);
        log::info!(
            "CCU: airborne raid flight defender {index} at {ship:#x}: anchor=({:.0},{:.0}), sector_x=[{:.0},{:.0}], thrust=({thrust_0:.0},{thrust_1:.0}), engine_temp={temperature:.0}, locked={locked}",
            anchor[0],
            anchor[1],
            sector_left,
            sector_right,
        );
        let next_boost = now + lerp_f64(&mut rng, 0.10, 0.55);
        let phase = unit(&mut rng) * std::f32::consts::TAU;
        defenders.push(DefenderFlight {
            ship,
            anchor,
            waypoint: anchor,
            sector_left,
            sector_right,
            dash: (0.0, -1.0),
            strength: BASE_THRUST_STRENGTH,
            boost_strength: BASE_THRUST_STRENGTH,
            phase,
            next_retarget: 0.0,
            next_boost,
            boost_until: 0.0,
            next_jink: 0.0,
            boosting: false,
            active: true,
            rng,
            retargets: 0,
            boost_pulses: 0,
            rare_boosts: 0,
            jinks: 0,
        });
    }
    let state = FlightState { bounds, defenders };
    // A defender that only has one bank is still left to the stock hold; the log above shows it.
    let Ok(mut slot) = FLIGHT.lock() else {
        return false;
    };
    *slot = Some(state);
    FLIGHT_ACTIVE.store(true, Ordering::Release);
    log::info!(
        "CCU: airborne raid flight active: {} defenders, box x=[{:.0},{:.0}] y=[{:.0},{:.0}]",
        valid.len(),
        bounds.left,
        bounds.right,
        bounds.top,
        bounds.bottom,
    );
    true
}

/// Stop flight and shell guidance; safe on native return, abandoned-state reset and fade.
pub(super) fn stop() {
    FLIGHT_ACTIVE.store(false, Ordering::Release);
    GUIDED_ACTIVE.store(false, Ordering::Release);
    if let Ok(mut flight) = FLIGHT.lock() {
        if let Some(state) = flight.take() {
            let summary: Vec<String> = state
                .defenders
                .iter()
                .enumerate()
                .map(|(index, defender)| {
                    format!(
                        "#{index} retargets={} boosts={} (rare {}) jinks={}",
                        defender.retargets,
                        defender.boost_pulses,
                        defender.rare_boosts,
                        defender.jinks
                    )
                })
                .collect();
            log::info!("CCU: airborne raid flight stopped: {}", summary.join(", "));
        }
    }
    if let Ok(mut shells) = GUIDED_SHELLS.lock() {
        if !shells.is_empty() {
            log::info!(
                "CCU: airborne raid shell guidance cleared with {} live shells",
                shells.len()
            );
        }
        shells.clear();
    }
}

fn flight_tick(now: f64) {
    let Ok(mut slot) = FLIGHT.lock() else {
        return;
    };
    let Some(state) = slot.as_mut() else {
        return;
    };
    let bounds = state.bounds;
    let mut positions = [None; MAX_FLIGHT_DEFENDERS];
    for (index, defender) in state.defenders.iter().enumerate() {
        if defender.active {
            positions[index] = unsafe { ship_center(defender.ship) };
        }
    }
    for (index, defender) in state.defenders.iter_mut().enumerate() {
        if !defender.active {
            continue;
        }
        let Some(position) = positions[index] else {
            defender.active = false;
            continue;
        };
        let distance =
            (defender.waypoint[0] - position[0]).hypot(defender.waypoint[1] - position[1]);
        let outside = position[0] < bounds.left - OUTSIDE_MARGIN
            || position[0] > bounds.right + OUTSIDE_MARGIN
            || position[1] < bounds.top - OUTSIDE_MARGIN
            || position[1] > defender.anchor[1] + 40.0;
        if outside || now >= defender.next_retarget || distance <= RETARGET_DISTANCE {
            sample_waypoint(defender, bounds, now, position, outside);
        }
        update_dash(defender, now, position);
        let mut vx = defender.dash.0;
        let mut vy = defender.dash.1;
        for (other_index, other) in positions.iter().enumerate() {
            if other_index == index {
                continue;
            }
            let Some(other) = other else {
                continue;
            };
            let dx = position[0] - other[0];
            let dy = position[1] - other[1];
            let separation = dx.hypot(dy);
            if separation.is_finite() && separation > 1.0 && separation < SEPARATION_RADIUS {
                let push =
                    (SEPARATION_RADIUS - separation) / SEPARATION_RADIUS * SEPARATION_STRENGTH;
                vx += dx / separation * push;
                vy += dy / separation * push;
            }
        }
        if let Some(direction) = normalize(vx, vy) {
            defender.dash = direction;
        }
        if defender.boosting {
            if now >= defender.boost_until {
                defender.boosting = false;
                defender.next_boost =
                    now + lerp_f64(&mut defender.rng, BOOST_OFF_MIN_S, BOOST_OFF_MAX_S);
            }
        } else if now >= defender.next_boost && !unsafe { start_boost(defender, now) } {
            defender.next_boost = now + 0.18;
        }
        let temperature = unsafe { rd::<f32>(defender.ship + OFF_MAX_ENGINE_TEMPERATURE) };
        let locked = unsafe { rd::<u8>(defender.ship + OFF_ENGINE_LOCKED) }.unwrap_or(1);
        defender.strength = if locked != 0 {
            HOT_THRUST_STRENGTH
        } else if defender.boosting
            && temperature.is_some_and(|value| value.is_finite() && value < HOT_TEMPERATURE_LIMIT)
        {
            defender.boost_strength
        } else if temperature
            .is_some_and(|value| value.is_finite() && value < HOT_TEMPERATURE_LIMIT)
        {
            BASE_THRUST_STRENGTH
        } else {
            HOT_THRUST_STRENGTH
        };
    }
}

/// Make one defender jink away from the battery side when a real shell is launched at it, and
/// start a short boost when the engines are cool enough. Rate-limited per defender.
pub(super) fn jink(ship: usize, now: f64, incoming_direction: f32) {
    if !FLIGHT_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let Ok(mut slot) = FLIGHT.lock() else {
        return;
    };
    let Some(state) = slot.as_mut() else {
        return;
    };
    let bounds = state.bounds;
    for defender in &mut state.defenders {
        if !defender.active || defender.ship != ship || now < defender.next_jink {
            continue;
        }
        let Some(position) = (unsafe { ship_center(ship) }) else {
            defender.active = false;
            return;
        };
        let away = if incoming_direction > 0.0 { -1.0 } else { 1.0 };
        let side = if unit(&mut defender.rng) < 0.30 {
            -away
        } else {
            away
        };
        let sector_left = defender.sector_left.max(bounds.left + WAYPOINT_EDGE_INSET);
        let sector_right = defender
            .sector_right
            .min(bounds.right - WAYPOINT_EDGE_INSET)
            .max(sector_left + 1.0);
        let span = sector_right - sector_left;
        let mut edge = if side > 0.0 {
            sector_right
        } else {
            sector_left
        };
        if (edge - position[0]).abs() < span * 0.30 {
            edge = if side > 0.0 {
                sector_left
            } else {
                sector_right
            };
        }
        let x =
            (edge + (unit(&mut defender.rng) - 0.5) * span * 0.18).clamp(sector_left, sector_right);
        let low = (defender.anchor[1] + 8.0)
            .min(bounds.bottom)
            .max(bounds.top + WAYPOINT_EDGE_INSET + 1.0);
        let y = (position[1] - RISE_Y * (0.30 + 0.55 * unit(&mut defender.rng)))
            .clamp(bounds.top + WAYPOINT_EDGE_INSET, low);
        defender.waypoint = [x, y];
        update_dash(defender, now, position);
        defender.next_retarget =
            now + lerp_f64(&mut defender.rng, JINK_RETARGET_MIN_S, JINK_RETARGET_MAX_S);
        defender.next_jink = now + lerp_f64(&mut defender.rng, JINK_MIN_S, JINK_MAX_S);
        defender.retargets = defender.retargets.saturating_add(1);
        defender.jinks = defender.jinks.saturating_add(1);
        if !defender.boosting && unsafe { start_boost(defender, now) } {
            defender.strength = defender.boost_strength;
        }
        return;
    }
}

/// Start tracking one real shell so the raid can steer it through a moving defender and detonate
/// it on the aimed module at `impact_at`. `fallback_offset` is the aim point relative to the hull
/// centre at launch, used when the module itself is destroyed before the shell lands.
pub(super) fn track_shell(
    body: usize,
    ship: usize,
    part: usize,
    jitter: Point,
    fallback_offset: Point,
    target: Point,
    impact_at: f64,
) {
    if body == 0
        || !impact_at.is_finite()
        || !target.iter().all(|value| value.is_finite())
        || !jitter.iter().all(|value| value.is_finite())
        || !fallback_offset.iter().all(|value| value.is_finite())
    {
        return;
    }
    let b2_body = unsafe { rd::<usize>(body + BODY_B2_BODY) }.unwrap_or(0);
    let Ok(mut shells) = GUIDED_SHELLS.lock() else {
        return;
    };
    if shells.len() >= MAX_GUIDED_SHELLS {
        return;
    }
    shells.push(GuidedShell {
        body,
        b2_body,
        ship,
        part,
        jitter,
        fallback_offset,
        target,
        impact_at,
    });
    GUIDED_ACTIVE.store(true, Ordering::Release);
}

unsafe fn guided_body_alive(shell: &GuidedShell) -> bool {
    let body = shell.body;
    if shell.b2_body == 0
        || !plausible(body)
        || !readable_span(body, size_of::<Body>())
        || read::<usize>(body + BODY_B2_BODY) != shell.b2_body
        || read::<i32>(body + OFF_ACTIVE) == 0
    {
        return false;
    }
    let health: f32 = read(body + offset_of!(Body, health));
    health.is_finite() && health > 0.0
}

unsafe fn live_aim_point(shell: &GuidedShell) -> Option<Point> {
    if let Some(position) = strike::live_part_position(shell.ship, shell.part) {
        let point = [position[0] + shell.jitter[0], position[1] + shell.jitter[1]];
        if point.iter().all(|value| value.is_finite()) {
            return Some(point);
        }
    }
    let center = ship_center(shell.ship)?;
    let point = [
        center[0] + shell.fallback_offset[0],
        center[1] + shell.fallback_offset[1],
    ];
    point.iter().all(|value| value.is_finite()).then_some(point)
}

unsafe fn guide_velocity(shell: &GuidedShell, target: Point, now: f64) {
    let body = shell.body;
    if !readable_span(body, offset_of!(Body, position_x) + 2 * size_of::<f32>()) {
        return;
    }
    let position: Point = read(body + offset_of!(Body, position_x));
    if !position.iter().all(|value| value.is_finite()) {
        return;
    }
    let remaining = ((shell.impact_at - now) as f32).clamp(0.02, 2.0);
    let velocity = [
        (target[0] - position[0]) / remaining,
        (target[1] - position[1]) / remaining - 0.5 * GRAVITY * remaining,
    ];
    if !velocity.iter().all(|value| value.is_finite()) {
        return;
    }
    let b2 = shell.b2_body;
    if b2 == 0 || !readable_span(b2, B2_BODY_SIZE) {
        return;
    }
    ((b2 + B2_VELOCITY_X) as *mut f32).write_unaligned(velocity[0] * GAME_TO_BOX2);
    ((b2 + B2_VELOCITY_Y) as *mut f32).write_unaligned(velocity[1] * GAME_TO_BOX2);
    let flags: u16 = read(b2 + B2_FLAGS);
    ((b2 + B2_FLAGS) as *mut u16).write_unaligned(flags | B2_AWAKE);
}

unsafe fn explode_shell(body: usize, target: Point) {
    // `setXposYpos` (`0x1400520b0`) writes Body +0x128/+0x12c and the Box2D transform; the blast
    // routine reads the shell's position from those fields. Then the native death routine does
    // the ordinary 180 mm blast and debris removal.
    let set_position: unsafe extern "C" fn(usize, *const Point) =
        std::mem::transmute(0x1_4005_20b0_usize);
    let die_explode: unsafe extern "C" fn(usize) = std::mem::transmute(BODY_DIE_EXPLODE);
    if !readable_span(body, size_of::<Body>()) || !target.iter().all(|value| value.is_finite()) {
        return;
    }
    set_position(body, &target);
    die_explode(body);
}

fn guide_shells(now: f64) {
    loop {
        let expired = {
            let Ok(mut shells) = GUIDED_SHELLS.lock() else {
                return;
            };
            let mut expired = None;
            let mut index = 0;
            while index < shells.len() {
                if !unsafe { guided_body_alive(&shells[index]) } {
                    shells.swap_remove(index);
                    continue;
                }
                let fallback = shells[index].target;
                let target = unsafe { live_aim_point(&shells[index]) }.unwrap_or(fallback);
                if target.iter().all(|value| value.is_finite()) {
                    shells[index].target = target;
                }
                unsafe {
                    guide_velocity(&shells[index], shells[index].target, now);
                }
                if now >= shells[index].impact_at {
                    expired = Some(shells.swap_remove(index));
                    break;
                }
                index += 1;
            }
            expired
        };
        let Some(shell) = expired else {
            break;
        };
        super::encounter::untrack_shell_body(shell.body);
        unsafe {
            explode_shell(shell.body, shell.target);
        }
    }
}

/// Advance flight targets/boosts and steer every live tracked shell for one raid tick.
pub(super) fn tick(now: f64) {
    if FLIGHT_ACTIVE.load(Ordering::Acquire) {
        flight_tick(now);
    }
    if GUIDED_ACTIVE.load(Ordering::Acquire) {
        guide_shells(now);
    }
}

fn direction_angle(direction: (f32, f32)) -> Option<f32> {
    let (x, y) = normalize(direction.0, direction.1)?;
    let angle = x.atan2(-y);
    Some(if angle < 0.0 {
        angle + std::f32::consts::TAU
    } else {
        angle
    })
}

fn command_field(command: usize, offset: isize) -> Option<usize> {
    if offset >= 0 {
        command.checked_add(offset as usize)
    } else {
        command.checked_sub(offset.unsigned_abs())
    }
}

extern "C" fn on_steer_entry(creature: usize) {
    if !FLIGHT_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        let Ok(slot) = FLIGHT.try_lock() else {
            return;
        };
        let Some(state) = slot.as_ref() else {
            return;
        };
        let Some(defender) = state
            .defenders
            .iter()
            .find(|defender| defender.active && defender.ship == creature)
        else {
            return;
        };
        let [x, y] = defender.waypoint;
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        unsafe {
            let first = creature + offset_of!(Creature, waypoint_x);
            if !plausible(creature)
                || !readable_span(
                    creature,
                    offset_of!(Creature, waypoint_y) + size_of::<f32>(),
                )
                || !live_ship(creature)
            {
                return;
            }
            (first as *mut f32).write_unaligned(x);
            ((first + size_of::<f32>()) as *mut f32).write_unaligned(y);
        }
    }));
    if result.is_err() {
        log::error!("CCU: panic caught in airborne steer waypoint hook");
    }
}

/// Replace the slow velocity-controller output with a direct player-like dash: both engine banks
/// and both swivel servos aim along the defender's evasion direction and carry the flight state's
/// strength. Running this every tick is what keeps the ship in a constant moving/evading state.
extern "C" fn on_engine_commands(creature: usize, commands: usize) {
    if !FLIGHT_ACTIVE.load(Ordering::Acquire) || commands == 0 {
        return;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        let (dash, strength) = {
            let Ok(slot) = FLIGHT.try_lock() else {
                return;
            };
            let Some(state) = slot.as_ref() else {
                return;
            };
            let Some(defender) = state
                .defenders
                .iter()
                .find(|defender| defender.active && defender.ship == creature)
            else {
                return;
            };
            (defender.dash, defender.strength)
        };
        let Some(angle) = direction_angle(dash) else {
            return;
        };
        if !strength.is_finite() || strength <= 0.0 {
            return;
        }
        unsafe {
            if !plausible(creature)
                || !readable_span(creature, offset_of!(Creature, side) + size_of::<f32>())
            {
                return;
            }
            let Some(prefix) = commands.checked_sub(COMMAND_SPAN_BEFORE_BASE) else {
                return;
            };
            if !readable_span(prefix, COMMAND_READ_SPAN) {
                return;
            }
            for offset in [
                COMMAND_ANGLE,
                COMMAND_NEXT_ANGLE,
                COMMAND_PREV2_ANGLE,
                COMMAND_PREV_ANGLE,
            ] {
                let Some(address) = command_field(commands, offset) else {
                    return;
                };
                (address as *mut f32).write_unaligned(angle);
            }
            for offset in [COMMAND_STRENGTH, COMMAND_NEXT_STRENGTH] {
                let Some(address) = command_field(commands, offset) else {
                    return;
                };
                (address as *mut f32).write_unaligned(strength);
            }
        }
    }));
    if result.is_err() {
        log::error!("CCU: panic caught in airborne engine dash hook");
    }
}

extern "C" fn on_body_die_explode(body: usize) {
    if body == 0 || !GUIDED_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        let Ok(mut shells) = GUIDED_SHELLS.try_lock() else {
            return;
        };
        if let Some(index) = shells.iter().position(|shell| shell.body == body) {
            shells.swap_remove(index);
            super::encounter::untrack_shell_body(body);
        }
    }));
    if result.is_err() {
        log::error!("CCU: panic caught in airborne shell death hook");
    }
}

/// Stage the airborne observation hooks in the caller's shared patch session.
///
/// # Safety
/// Must run during mod initialization on Steam 1.163's fixed image; callbacks run on the game
/// thread and never unwind into native code.
pub(super) unsafe fn install(session: &mut PatchSession) -> Result<(), String> {
    let mut steer = Trampoline::new();
    steer.preserved_call_offset8(on_steer_entry as *const (), &[], &[], ReturnType::None);
    steer.bytes(&STEER_PROLOGUE);
    steer.absolute_jump(STEER_CONTROLLER + STEER_PROLOGUE.len());
    session
        .detour_trampoline(STEER_CONTROLLER, STEER_PROLOGUE.len(), steer)
        .map_err(|error| error.to_string())?;

    let mut boost = Trampoline::new();
    // rdi = creature, rbp-0x70 = command 0x66; pass both to the Rust hook.
    let mut before = vec![0x48, 0x89, 0xf9]; // mov rcx, rdi
    before.extend_from_slice(&[0x48, 0x8d, 0x55, BOOST_COMMAND_BASE_FROM_RBP as u8]); // lea rdx,[rbp-0x70]
    boost.preserved_call(
        on_engine_commands as *const (),
        &before,
        &[],
        ReturnType::None,
    );
    boost.bytes(&BOOST_BYTES);
    boost.absolute_jump(BOOST_SITE + BOOST_BYTES.len());
    session
        .detour_trampoline(BOOST_SITE, BOOST_BYTES.len(), boost)
        .map_err(|error| error.to_string())?;

    let mut die = Trampoline::new();
    die.preserved_call_offset8(on_body_die_explode as *const (), &[], &[], ReturnType::None);
    die.bytes(&BODY_DIE_EXPLODE_BYTES);
    die.absolute_jump(BODY_DIE_EXPLODE_RESUME);
    session
        .detour_trampoline(BODY_DIE_EXPLODE, BODY_DIE_EXPLODE_BYTES.len(), die)
        .map_err(|error| error.to_string())?;
    Ok(())
}
