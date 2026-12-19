//! Airborne shelling-raid flight control and live shell tracking.
//!
//! Campaign shelling of an airborne garrison spawns AI defenders with no opposing ship, so the
//! stock driver holds them at their spawn point (state 0 calls `AiShip_SteerController` with the
//! waypoint pinned to the hull). For this raid only, each defender picks a random heading in the
//! upward half-plane (never downward) and continuously boosts in that direction inside a bounded
//! evasion box; a waypoint override
//! at the steer-controller entry (`0x14006cb30`, not owned by hf_ai or Allies) keeps the stock
//! controller aimed along that heading, and an engine-command override inside the same function
//! (`0x14006d7d9`) writes full boost strength on both banks. Engine temperatures, heat doses and
//! lock timers are cleared every tick so the continuous boost never ignites or locks an engine.
//! Real airborne-target shells fly honest, unguided ballistic arcs from `shell::spawn`; the
//! shell is only observed. A native `Body_DieExplode` (`0x140023ac0`) confirms a hit and removes
//! the tracked body; a shell that passes below the target without detonating is untracked and
//! reports a miss refund to the raid. All callbacks run synchronously on the game's AI/physics
//! thread.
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
    native_layout::{Body, Creature, Link, Node},
    patchy::{PatchSession, ReturnType, Trampoline},
};

use super::presentation::Point;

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
// Clamp extrapolated acceleration and lead so a frame hitch cannot aim far off the hull.
const MAX_PREDICTED_ACCEL: f32 = 3_000.0;
const MAX_LEAD_DISTANCE: f32 = 1_200.0;
const SHELL_MISS_MARGIN: f32 = 40.0;
// Hold a defender's current heading a little past the scheduled shell arrival.
const INBOUND_HOLD_MARGIN: f64 = 0.12;
const SMOOTH_VELOCITY: f32 = 0.35;
const SMOOTH_ACCEL: f32 = 0.25;
// Retry #1+ steers the ship's waypoint slightly toward the shell's intercept line.
const RETRY_NUDGE_BLEND: f32 = 0.15;
const RETRY_NUDGE_MISSES: u32 = 1;

// Engine thermal fields written by the native thermal pass (Body +0x2ec/+0x2f0/+0x810).
// Engine_ApplyThrustForce ignites at 400 and locks at 500, so zeroing these each tick keeps the
// continuous boost cool without changing the shared engine-force path.
const ENGINE_LOGIC: i32 = 200;
const MAX_CREATURE_PARTS: usize = 4096;
const OFF_ENGINE_TEMPERATURE: usize = 0x2ec;
const OFF_ENGINE_HEAT_DOSE: usize = 0x2f0;
const OFF_ENGINE_LOCK_TIMER: usize = 0x810;
const SAFE_ENGINE_TEMPERATURE: f32 = 0.0;
/// Full player Shift boost strength.
const BOOST_STRENGTH: f32 = 2.00;
const SEPARATION_RADIUS: f32 = 260.0;
const SEPARATION_STRENGTH: f32 = 1.15;

const MAX_FLIGHT_DEFENDERS: usize = 4;
const MAX_TRACKED_SHELLS: usize = 240;
// Horizontal and upward roaming box around the initial defender formation. The frame capture
// receives FRAME_MARGIN_X so the camera keeps the whole box in view.
const ROAM_X: f32 = 500.0;
const RISE_Y: f32 = 420.0;
pub(super) const FRAME_MARGIN_X: f32 = ROAM_X + 40.0;
const WAYPOINT_EDGE_INSET: f32 = 25.0;
const WAYPOINT_LOOKAHEAD: f32 = 2_000.0;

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
    assert!(offset_of!(Creature, parts) + 3 * size_of::<usize>() <= size_of::<Creature>());
    assert!(offset_of!(Creature, thrust_group_0) + 2 * size_of::<f32>() <= size_of::<Creature>());
    assert!(offset_of!(Body, position_x) + 2 * size_of::<f32>() <= size_of::<Body>());
    assert!(BODY_B2_BODY + size_of::<usize>() <= size_of::<Body>());
    assert!(offset_of!(Body, health) + size_of::<f32>() <= size_of::<Body>());
    assert!(OFF_ENGINE_LOCK_TIMER + size_of::<f32>() <= size_of::<Body>());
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
    waypoint: Point,
    dash: (f32, f32),
    active: bool,
    pos: Point,
    vel: Point,
    accel: Point,
    last_tick: Option<f64>,
    inbound_until: f64,
    inbound_nudge: Option<Point>,
    miss_streak: u32,
}

struct FlightState {
    bounds: FlightBounds,
    defenders: Vec<DefenderFlight>,
}

static FLIGHT_ACTIVE: AtomicBool = AtomicBool::new(false);
static FLIGHT: Mutex<Option<FlightState>> = Mutex::new(None);

struct TrackedShell {
    body: usize,
    b2_body: usize,
    ship: usize,
    hull_half_height: f32,
}

static TRACKED_ACTIVE: AtomicBool = AtomicBool::new(false);
static TRACKED_SHELLS: Mutex<Vec<TrackedShell>> = Mutex::new(Vec::new());

fn next_u32(state: &mut u64) -> u32 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    (*state >> 32) as u32
}

fn unit(state: &mut u64) -> f32 {
    (next_u32(state) >> 8) as f32 / 16_777_216.0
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

/// Clear thermal accumulation on every live engine part so continuous full boost cannot
/// overheat, ignite, or lock out the engines.
unsafe fn cool_engines(ship: usize) {
    if !plausible(ship)
        || !readable_span(ship, offset_of!(Creature, parts) + size_of::<[usize; 3]>())
    {
        return;
    }
    let parts = ship + offset_of!(Creature, parts);
    let begin: usize = read(parts);
    let end: usize = read(parts + size_of::<usize>());
    let capacity: usize = read(parts + 2 * size_of::<usize>());
    if begin > end || end > capacity {
        return;
    }
    let bytes = end - begin;
    if !bytes.is_multiple_of(size_of::<Link>())
        || bytes / size_of::<Link>() > MAX_CREATURE_PARTS
        || (bytes != 0 && !readable_span(begin, bytes))
    {
        return;
    }
    for offset in (0..bytes).step_by(size_of::<Link>()) {
        let part: usize = read(begin + offset + offset_of!(Link, target));
        if part == 0
            || !readable_span(part, size_of::<Body>())
            || read::<i32>(part + OFF_ACTIVE) == 0
            || read::<i32>(part + offset_of!(Body, logic)) != ENGINE_LOGIC
        {
            continue;
        }
        ((part + OFF_ENGINE_TEMPERATURE) as *mut f32).write_unaligned(SAFE_ENGINE_TEMPERATURE);
        ((part + OFF_ENGINE_HEAT_DOSE) as *mut f32).write_unaligned(0.0);
        ((part + OFF_ENGINE_LOCK_TIMER) as *mut f32).write_unaligned(0.0);
    }
}

fn normalize(x: f32, y: f32) -> Option<(f32, f32)> {
    let length = x.hypot(y);
    (length.is_finite() && length > 1.0e-4).then(|| (x / length, y / length))
}

/// Enter the airborne shelling flight state for the staged defenders. `anchors` pairs each
/// borrowed defender creature with its initial world-space hull centre.
///
/// # Safety
/// Called on the game thread in `after_setup`; every ship in `anchors` is a live defender.
pub(super) unsafe fn start(anchors: &[(usize, Point)], seed: u64) -> bool {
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
    let mut defenders = Vec::with_capacity(valid.len());
    for (index, &(ship, anchor)) in valid.iter().enumerate() {
        let mut rng = (seed ^ (ship as u64).rotate_left((index as u32 * 13 + 7) % 53)).max(1);
        // World +y points down: keep the heading in the upper half-plane so boost never drives a
        // defender into the terrain below the spawn formation.
        let angle = std::f32::consts::PI + unit(&mut rng) * std::f32::consts::PI;
        let dash = (angle.cos(), angle.sin());
        let waypoint = [
            anchor[0] + dash.0 * WAYPOINT_LOOKAHEAD,
            anchor[1] + dash.1 * WAYPOINT_LOOKAHEAD,
        ];
        let thrust_0: f32 = read(ship + offset_of!(Creature, thrust_group_0));
        let thrust_1: f32 = read(ship + offset_of!(Creature, thrust_group_1));
        log::info!(
            "CCU: airborne raid flight defender {index} at {ship:#x}: anchor=({:.0},{:.0}), heading={:.0} deg, thrust=({thrust_0:.0},{thrust_1:.0})",
            anchor[0],
            anchor[1],
            angle.to_degrees(),
        );
        defenders.push(DefenderFlight {
            ship,
            waypoint,
            dash,
            active: true,
            pos: anchor,
            vel: [0.0, 0.0],
            accel: [0.0, 0.0],
            last_tick: None,
            inbound_until: f64::NEG_INFINITY,
            inbound_nudge: None,
            miss_streak: 0,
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
    TRACKED_ACTIVE.store(false, Ordering::Release);
    if let Ok(mut flight) = FLIGHT.lock() {
        if let Some(state) = flight.take() {
            let summary: Vec<String> = state
                .defenders
                .iter()
                .enumerate()
                .map(|(index, defender)| {
                    format!(
                        "#{index} active={} heading=({:.2},{:.2})",
                        defender.active, defender.dash.0, defender.dash.1
                    )
                })
                .collect();
            log::info!("CCU: airborne raid flight stopped: {}", summary.join(", "));
        }
    }
    if let Ok(mut shells) = TRACKED_SHELLS.lock() {
        if !shells.is_empty() {
            log::info!(
                "CCU: airborne raid shell tracking cleared with {} live shells",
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
    let left = bounds.left + WAYPOINT_EDGE_INSET;
    let right = bounds.right - WAYPOINT_EDGE_INSET;
    let top = bounds.top + WAYPOINT_EDGE_INSET;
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
        // Smoothed finite differences from live hull centre; avoids new native offsets and
        // automatically follows the game's +y-down world.
        if let Some(last_tick) = defender.last_tick {
            let dt = ((now - last_tick) as f32).clamp(0.004, 0.1);
            let instant_velocity = [
                (position[0] - defender.pos[0]) / dt,
                (position[1] - defender.pos[1]) / dt,
            ];
            let velocity = [
                defender.vel[0] + (instant_velocity[0] - defender.vel[0]) * SMOOTH_VELOCITY,
                defender.vel[1] + (instant_velocity[1] - defender.vel[1]) * SMOOTH_VELOCITY,
            ];
            let instant_accel = [
                (velocity[0] - defender.vel[0]) / dt,
                (velocity[1] - defender.vel[1]) / dt,
            ];
            let accel = [
                defender.accel[0] + (instant_accel[0] - defender.accel[0]) * SMOOTH_ACCEL,
                defender.accel[1] + (instant_accel[1] - defender.accel[1]) * SMOOTH_ACCEL,
            ];
            if velocity.iter().all(|v| v.is_finite()) {
                defender.vel = velocity;
            }
            if accel.iter().all(|v| v.is_finite()) {
                defender.accel = accel;
            }
        }
        defender.pos = position;
        defender.last_tick = Some(now);

        let inbound = now < defender.inbound_until;
        if !inbound {
            let mut vx = defender.dash.0;
            let mut vy = defender.dash.1;
            if (position[0] <= left && vx < 0.0) || (position[0] >= right && vx > 0.0) {
                vx = -vx;
            }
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
            // Never let separation or boundary handling reintroduce a downward boost.
            if vy > 0.0 {
                vy = 0.0;
            }
            if position[1] <= top && vy < 0.0 {
                vy = 0.0;
                if vx == 0.0 {
                    vx = if position[0] <= (left + right) * 0.5 {
                        1.0
                    } else {
                        -1.0
                    };
                }
            }
            if let Some(direction) = normalize(vx, vy) {
                defender.dash = direction;
            }
        }
        let mut waypoint = [
            position[0] + defender.dash.0 * WAYPOINT_LOOKAHEAD,
            position[1] + defender.dash.1 * WAYPOINT_LOOKAHEAD,
        ];
        if !inbound {
            defender.inbound_nudge = None;
        } else if let Some(aim) = defender.inbound_nudge {
            let toward = [aim[0] - position[0], aim[1] - position[1]];
            if let Some(direction) = normalize(
                defender.dash.0 * (1.0 - RETRY_NUDGE_BLEND) + toward[0] * RETRY_NUDGE_BLEND,
                defender.dash.1 * (1.0 - RETRY_NUDGE_BLEND) + toward[1] * RETRY_NUDGE_BLEND,
            ) {
                waypoint = [
                    position[0] + direction.0 * WAYPOINT_LOOKAHEAD,
                    position[1] + direction.1 * WAYPOINT_LOOKAHEAD,
                ];
            }
        }
        defender.waypoint = waypoint;
        unsafe {
            cool_engines(defender.ship);
        }
    }
}

/// Predict where a module (`offset` from the ship's hull centre) will be after `flight_time`
/// seconds using the defender's smoothed velocity and acceleration. Returns `None` when the
/// predicted hull path would hit a side wall or the top ceiling and reflect/flatten before the
/// shell arrives, so the caller can choose another target or wait a beat.
pub(super) unsafe fn predict_intercept(
    ship: usize,
    module_offset: Point,
    flight_time: f64,
) -> Option<Point> {
    if !flight_time.is_finite() || flight_time <= 0.0 {
        return None;
    }
    let Ok(slot) = FLIGHT.try_lock() else {
        return None;
    };
    let Some(state) = slot.as_ref() else {
        // Flight has not started yet (or no engines are active): use the current hull centre.
        let center = ship_center(ship)?;
        let point = [center[0] + module_offset[0], center[1] + module_offset[1]];
        return point.iter().all(|value| value.is_finite()).then_some(point);
    };
    let Some(defender) = state
        .defenders
        .iter()
        .find(|defender| defender.active && defender.ship == ship)
    else {
        let center = ship_center(ship)?;
        let point = [center[0] + module_offset[0], center[1] + module_offset[1]];
        return point.iter().all(|value| value.is_finite()).then_some(point);
    };
    let bounds = state.bounds;
    let left = bounds.left + WAYPOINT_EDGE_INSET;
    let right = bounds.right - WAYPOINT_EDGE_INSET;
    let top = bounds.top + WAYPOINT_EDGE_INSET;
    let mut accel = defender.accel;
    let accel_len = accel[0].hypot(accel[1]);
    if accel_len.is_finite() && accel_len > MAX_PREDICTED_ACCEL {
        let scale = MAX_PREDICTED_ACCEL / accel_len;
        accel = [accel[0] * scale, accel[1] * scale];
    }
    let t = flight_time as f32;
    let mut lead = [
        defender.vel[0] * t + 0.5 * accel[0] * t * t,
        defender.vel[1] * t + 0.5 * accel[1] * t * t,
    ];
    if !lead.iter().all(|value| value.is_finite()) {
        return None;
    }
    let lead_len = lead[0].hypot(lead[1]);
    if lead_len > MAX_LEAD_DISTANCE {
        let scale = MAX_LEAD_DISTANCE / lead_len;
        lead = [lead[0] * scale, lead[1] * scale];
    }
    for fraction in [0.25_f32, 0.5, 0.75, 1.0] {
        let tf = t * fraction;
        let x = defender.pos[0] + defender.vel[0] * tf + 0.5 * accel[0] * tf * tf;
        let y = defender.pos[1] + defender.vel[1] * tf + 0.5 * accel[1] * tf * tf;
        if !x.is_finite() || !y.is_finite() || x <= left || x >= right || y <= top {
            return None;
        }
    }
    let point = [
        defender.pos[0] + lead[0] + module_offset[0],
        defender.pos[1] + lead[1] + module_offset[1],
    ];
    point.iter().all(|value| value.is_finite()).then_some(point)
}

/// Start passively observing one real airborne-target shell. The shell keeps its honest
/// ballistic launch velocity; this only records the body and target hull for hit/miss outcome
/// tracking and holds the ship's current heading during the dive.
pub(super) fn track_shell(
    body: usize,
    ship: usize,
    hull_half_height: f32,
    impact_at: f64,
    intercept_aim: Point,
) {
    if body == 0 || !hull_half_height.is_finite() || hull_half_height <= 0.0 {
        return;
    }
    let b2_body = unsafe { rd::<usize>(body + BODY_B2_BODY) }.unwrap_or(0);
    if let Ok(mut slot) = FLIGHT.try_lock() {
        if let Some(state) = slot.as_mut() {
            if let Some(defender) = state
                .defenders
                .iter_mut()
                .find(|defender| defender.active && defender.ship == ship)
            {
                if impact_at.is_finite() {
                    defender.inbound_until =
                        defender.inbound_until.max(impact_at + INBOUND_HOLD_MARGIN);
                }
                defender.inbound_nudge = (defender.miss_streak >= RETRY_NUDGE_MISSES
                    && intercept_aim.iter().all(|value| value.is_finite()))
                .then_some(intercept_aim);
            }
        }
    }
    let Ok(mut shells) = TRACKED_SHELLS.lock() else {
        return;
    };
    if shells.len() >= MAX_TRACKED_SHELLS {
        return;
    }
    shells.push(TrackedShell {
        body,
        b2_body,
        ship,
        hull_half_height,
    });
    TRACKED_ACTIVE.store(true, Ordering::Release);
}

unsafe fn tracked_body_alive(shell: &TrackedShell) -> bool {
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

/// Passive outcome check. Any native detonation is removed by `on_body_die_explode`; here a live
/// shell that has fallen below its target's hull without detonating is untracked and returned as
/// a miss for the encounter to refund within its retry budget.
fn watch_shells() -> Vec<usize> {
    let mut misses = Vec::new();
    let empty = {
        let Ok(mut shells) = TRACKED_SHELLS.lock() else {
            return misses;
        };
        let mut index = 0;
        while index < shells.len() {
            if !unsafe { tracked_body_alive(&shells[index]) } {
                let shell = shells.swap_remove(index);
                super::encounter::untrack_shell_body(shell.body);
                continue;
            }
            let body = shells[index].body;
            let position: Option<Point> = unsafe {
                if readable_span(body, offset_of!(Body, position_x) + 2 * size_of::<f32>()) {
                    let position = read::<Point>(body + offset_of!(Body, position_x));
                    position
                        .iter()
                        .all(|value| value.is_finite())
                        .then_some(position)
                } else {
                    None
                }
            };
            let Some(position) = position else {
                let shell = shells.swap_remove(index);
                super::encounter::untrack_shell_body(shell.body);
                continue;
            };
            let ship = shells[index].ship;
            let Some(center) = (unsafe { ship_center(ship) }) else {
                let shell = shells.swap_remove(index);
                super::encounter::untrack_shell_body(shell.body);
                continue;
            };
            if position[1] > center[1] + shells[index].hull_half_height + SHELL_MISS_MARGIN {
                let shell = shells.swap_remove(index);
                super::encounter::untrack_shell_body(shell.body);
                misses.push(shell.ship);
                continue;
            }
            index += 1;
        }
        shells.is_empty()
    };
    if empty {
        TRACKED_ACTIVE.store(false, Ordering::Release);
    }
    if !misses.is_empty() {
        if let Ok(mut slot) = FLIGHT.try_lock() {
            if let Some(state) = slot.as_mut() {
                for ship in &misses {
                    if let Some(defender) = state
                        .defenders
                        .iter_mut()
                        .find(|defender| defender.ship == *ship)
                    {
                        defender.miss_streak = defender.miss_streak.saturating_add(1);
                    }
                }
            }
        }
    }
    misses
}

/// Advance flight targets/boosts and passively resolve tracked shells for one raid tick.
pub(super) fn tick(now: f64) -> Vec<usize> {
    if FLIGHT_ACTIVE.load(Ordering::Acquire) {
        flight_tick(now);
    }
    if TRACKED_ACTIVE.load(Ordering::Acquire) {
        return watch_shells();
    }
    Vec::new()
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
        let dash = {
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
            defender.dash
        };
        let Some(angle) = direction_angle(dash) else {
            return;
        };
        let strength = BOOST_STRENGTH;
        unsafe {
            cool_engines(creature);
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
    if body == 0 || !TRACKED_ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let result = catch_unwind(AssertUnwindSafe(|| {
        let hit_ship = {
            let Ok(mut shells) = TRACKED_SHELLS.try_lock() else {
                return;
            };
            let Some(index) = shells.iter().position(|shell| shell.body == body) else {
                return;
            };
            let shell = shells.swap_remove(index);
            super::encounter::untrack_shell_body(shell.body);
            shell.ship
        };
        if let Ok(mut slot) = FLIGHT.try_lock() {
            if let Some(state) = slot.as_mut() {
                if let Some(defender) = state
                    .defenders
                    .iter_mut()
                    .find(|defender| defender.ship == hit_ship)
                {
                    defender.miss_streak = 0;
                    defender.inbound_nudge = None;
                }
            }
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
