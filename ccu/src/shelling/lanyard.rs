//! The artillery lanyard: a physical handle on a rope hanging under the fleet panel.
//!
//! The lanyard replaces the old FIRE button. It appears when a city is selected, swings as a
//! damped block-on-rope pendulum when the map is panned, and fires the barrage only after the
//! player grabs the handle and actually pulls it down. Its input uses the game's shared
//! `Input_PushEvent` entry so a press on the handle never starts a map click or drag underneath.

use std::{
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
        Mutex,
    },
    time::Instant,
};

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};

use crate::{
    memory::rd,
    patchy::{PatchSession, ReturnType, Trampoline},
};

use super::visual;

/// Anchor under the artillery controls, in the top-left-origin virtual 1920x1080 frame.
const ANCHOR: [f32; 2] = [1386.0, 322.0];
/// Rest distance from the anchor to the centre of the handle block, in screen pixels.
const REST_LENGTH: f32 = 205.0;
const MIN_RADIUS: f32 = 28.0;
/// The handle block is a thick stroke along the rope direction.
const HANDLE_LENGTH: f32 = 48.0;
const HANDLE_WIDTH: f32 = 24.0;
const HANDLE_BORDER: f32 = 4.0;
const HANDLE_HIT_MARGIN: f32 = 8.0;
/// Minimum downward drag from the grab point and rope extension before a pull fires.
const PULL_TRIGGER_PX: f32 = 64.0;
const PULL_MIN_EXTENSION_PX: f32 = 32.0;
/// The handle cannot be stretched further than this below its rest length while grabbed.
const PULL_MAX_PX: f32 = 96.0;
/// Screen-space gravity for the pendulum, in px/s^2.
const GRAVITY: f32 = 1800.0;
const SWING_DAMPING: f32 = 0.62;
const RECOVER_STIFF: f32 = 170.0;
const RECOVER_DAMP: f32 = 12.0;
const PAN_SWING_GAIN: f32 = 1.8;
const MAX_PAN_FORCE: f32 = 4200.0;
const MAX_ANCHOR_ACCEL: f32 = 1200.0;

const ROPE_COLOR: u32 = 0xffc7bda2;
const ROPE_GRABBED_COLOR: u32 = 0xffffffff;
const HANDLE_OUTLINE: u32 = 0xff171614;
const HANDLE_READY: u32 = 0xffd8ceb0;
const HANDLE_GRABBED: u32 = 0xffffffff;
const HANDLE_LOCKED: u32 = 0xff77736a;
const HANDLE_NOTCH: u32 = 0xff35332e;
const ROPE_SEGMENT_COLORS: [u32; 2] = [0xffc7bda2, 0xffa99f84];
const ROPE_SEGMENTS: usize = 16;
const ROPE_SEGMENT_GAP_PX: f32 = 1.2;
const ROPE_WEAVE_OFFSET: f32 = 1.15;
const ROPE_SEGMENT_WIDTH: f32 = 3.0;
/// Retract speeds in px/s: starts slow and whips the handle back up under the panel.
const RETRACT_MIN_SPEED: f32 = 260.0;
const RETRACT_ACCEL_SPEED: f32 = 2600.0;
const RETRACT_STRAIGHTEN: f32 = 5.0;

/// `TARGET_SCREEN_X` / `_Y` and the smooth map zoom scalar, for panning swing.
const TARGET_SCREEN_X: usize = 0x1_4807_5ce8;
const TARGET_SCREEN_Y: usize = 0x1_4807_5cec;
const MAP_ZOOM_LEVEL: usize = 0x1_403c_11c4;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Hidden,
    Dropping,
    Free,
    Grabbed,
    Retracting,
}

struct Lanyard {
    mode: Mode,
    armed: bool,
    angle: f32,
    omega: f32,
    radius: f32,
    radius_vel: f32,
    recovering: bool,
    anchor: [f32; 2],
    last_anchor: Option<[f32; 2]>,
    anchor_vel: [f32; 2],
    last_pan_target: Option<[f32; 2]>,
    grab_pointer_y: f32,
    grab_offset: [f32; 2],
    last_tick: Option<Instant>,
    last_lmb_down: bool,
}

impl Lanyard {
    const fn new() -> Self {
        Self {
            mode: Mode::Hidden,
            armed: false,
            angle: 0.0,
            omega: 0.0,
            radius: REST_LENGTH,
            radius_vel: 0.0,
            recovering: false,
            anchor: ANCHOR,
            last_anchor: None,
            anchor_vel: [0.0; 2],
            last_pan_target: None,
            grab_pointer_y: 0.0,
            grab_offset: [0.0; 2],
            last_tick: None,
            last_lmb_down: false,
        }
    }

    fn bob(&self) -> [f32; 2] {
        [
            self.anchor[0] + self.angle.sin() * self.radius,
            self.anchor[1] + self.angle.cos() * self.radius,
        ]
    }

    fn handle_hit(&self, point: [f32; 2]) -> bool {
        let centre = self.bob();
        let direction = [self.angle.sin(), self.angle.cos()];
        let relative = [point[0] - centre[0], point[1] - centre[1]];
        let along = relative[0] * direction[0] + relative[1] * direction[1];
        let across = relative[0] * -direction[1] + relative[1] * direction[0];
        along.abs() <= HANDLE_LENGTH * 0.5 + HANDLE_HIT_MARGIN
            && across.abs() <= HANDLE_WIDTH * 0.5 + HANDLE_HIT_MARGIN
    }

    fn reset_hidden(&mut self) {
        self.mode = Mode::Hidden;
        self.armed = false;
        self.angle = 0.0;
        self.omega = 0.0;
        self.radius = REST_LENGTH;
        self.radius_vel = 0.0;
        self.recovering = false;
        self.last_anchor = None;
        self.anchor_vel = [0.0; 2];
        self.last_pan_target = None;
        self.last_lmb_down = false;
    }
}

static LANYARD: Mutex<Lanyard> = Mutex::new(Lanyard::new());

// --- input interception through Input_PushEvent ---------------------------------------------

const PUSH_EVENT: usize = 0x1_4017_3910;
const PUSH_EVENT_PROLOGUE: [u8; 6] = [0x4c, 0x8b, 0xdc, 0x53, 0x56, 0x57];
const EVENT_BUTTON_DOWN: u32 = 3;
const EVENT_BUTTON_UP: u32 = 4;
const LEFT_BUTTON_KEYS: [u32; 2] = [1, 0];
const CURSOR_LINK: usize = 0x1_403c_0d38;
const LINK_NODE: usize = 0x8;
const POSITION_X: usize = 0x128;
const POSITION_Y: usize = 0x12c;
const SCREEN_HALF_X: usize = 0x1_4801_fd10;
const SCREEN_HALF_Y: usize = 0x1_4801_fd14;

static PRESS_PENDING: AtomicBool = AtomicBool::new(false);
static PRESS_OWNED: AtomicBool = AtomicBool::new(false);
static PRESS_X: AtomicU32 = AtomicU32::new(0);
static PRESS_Y: AtomicU32 = AtomicU32::new(0);

/// Geometry of the handle as last drawn/updated, so the window-thread input hook can hit-test it.
static HIT_VALID: AtomicBool = AtomicBool::new(false);
static HIT_X: AtomicU32 = AtomicU32::new(0);
static HIT_Y: AtomicU32 = AtomicU32::new(0);
static HIT_DX: AtomicU32 = AtomicU32::new(0);
static HIT_DY: AtomicU32 = AtomicU32::new(0);

/// Installs the `Input_PushEvent` detour that swallows presses/releases on the handle.
pub(super) unsafe fn install(session: &mut PatchSession) -> Result<(), String> {
    let mut push = Trampoline::new();
    push.bytes(&[0x48, 0x83, 0xec, 0x08]); // sub rsp, 8
    push.preserved_call(on_push_event as *const (), &[], &[], ReturnType::Rax);
    push.bytes(&[0x48, 0x83, 0xc4, 0x08]); // add rsp, 8
    push.bytes(&[0x48, 0x85, 0xc0]); // test rax, rax
    push.bytes(&[0x74, 0x02]); // jz +2: keep the event
    push.bytes(&[0x31, 0xd2]); // xor edx, edx: event type 0
    push.bytes(&PUSH_EVENT_PROLOGUE);
    push.relative_jump(PUSH_EVENT + PUSH_EVENT_PROLOGUE.len());
    session
        .detour_trampoline(PUSH_EVENT, PUSH_EVENT_PROLOGUE.len(), push)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

unsafe fn pointer_checked() -> Option<[f32; 2]> {
    let body = rd::<usize>(CURSOR_LINK + LINK_NODE)?;
    if body == 0 {
        return None;
    }
    let x = rd::<f32>(body + POSITION_X)?;
    let y = rd::<f32>(body + POSITION_Y)?;
    let half_x = rd::<f32>(SCREEN_HALF_X)?;
    let half_y = rd::<f32>(SCREEN_HALF_Y)?;
    if !(x.is_finite() && y.is_finite() && half_x.is_finite() && half_y.is_finite()) {
        return None;
    }
    Some([x + half_x, y + half_y])
}

fn handle_contains_stored(point: [f32; 2]) -> bool {
    if !HIT_VALID.load(Relaxed) {
        return false;
    }
    let centre = [
        f32::from_bits(HIT_X.load(Relaxed)),
        f32::from_bits(HIT_Y.load(Relaxed)),
    ];
    let direction = [
        f32::from_bits(HIT_DX.load(Relaxed)),
        f32::from_bits(HIT_DY.load(Relaxed)),
    ];
    if !centre
        .iter()
        .chain(direction.iter())
        .all(|value| value.is_finite())
    {
        return false;
    }
    let relative = [point[0] - centre[0], point[1] - centre[1]];
    let along = relative[0] * direction[0] + relative[1] * direction[1];
    let across = relative[0] * -direction[1] + relative[1] * direction[0];
    along.abs() <= HANDLE_LENGTH * 0.5 + HANDLE_HIT_MARGIN
        && across.abs() <= HANDLE_WIDTH * 0.5 + HANDLE_HIT_MARGIN
}

/// `Input_PushEvent` detour. Swallows the left press that starts on the lanyard handle and its
/// matching release, so the strategic map underneath never starts a drag or click.
unsafe extern "C" fn on_push_event(_hge: usize, event_type: u32, key: u32, _flags: u32) -> u64 {
    if event_type == EVENT_BUTTON_UP && LEFT_BUTTON_KEYS.contains(&key) {
        if PRESS_OWNED.swap(false, Relaxed) {
            return 1;
        }
        return 0;
    }
    if event_type != EVENT_BUTTON_DOWN
        || !LEFT_BUTTON_KEYS.contains(&key)
        || !crate::shelling::map_ready()
    {
        return 0;
    }
    let Some(point) = pointer_checked() else {
        return 0;
    };
    if !handle_contains_stored(point) {
        return 0;
    }
    PRESS_X.store(point[0].to_bits(), Relaxed);
    PRESS_Y.store(point[1].to_bits(), Relaxed);
    PRESS_PENDING.store(true, Relaxed);
    PRESS_OWNED.store(true, Relaxed);
    1
}

// --- update and fire trigger ----------------------------------------------------------------

/// Updates the lanyard every game tick. Returns `true` on the frame the handle is pulled down far
/// enough to fire; the caller then starts the barrage.
pub(super) unsafe fn update(visible: bool) -> bool {
    let now = Instant::now();
    let Ok(mut state) = LANYARD.try_lock() else {
        return false;
    };
    let dt = state
        .last_tick
        .map(|last| {
            now.saturating_duration_since(last)
                .as_secs_f32()
                .clamp(0.0, 0.05)
        })
        .unwrap_or(0.0);
    state.last_tick = Some(now);
    if !visible {
        match state.mode {
            Mode::Hidden => {
                state.reset_hidden();
                HIT_VALID.store(false, Relaxed);
                PRESS_PENDING.store(false, Relaxed);
                return false;
            }
            Mode::Retracting => {}
            _ => {
                // Cancelled or the barrage started: reel the rope/handle back up under the panel.
                state.mode = Mode::Retracting;
                state.armed = false;
                state.recovering = false;
                state.radius_vel = 0.0;
                PRESS_PENDING.store(false, Relaxed);
            }
        }
    } else if state.mode == Mode::Hidden {
        state.mode = Mode::Dropping;
        state.armed = false;
        state.angle = 0.0;
        state.omega = 0.0;
        state.radius = HANDLE_LENGTH * 0.5 + 10.0;
        state.radius_vel = 0.0;
        state.recovering = false;
        state.last_anchor = None;
        state.anchor_vel = [0.0; 2];
        state.last_pan_target = None;
        state.last_lmb_down = false;
        PRESS_PENDING.store(false, Relaxed);
    } else if state.mode == Mode::Retracting {
        state.mode = Mode::Dropping;
        state.radius = state.radius.min(REST_LENGTH);
        state.radius_vel = 0.0;
        state.angle = 0.0;
        state.omega = 0.0;
        state.recovering = false;
        PRESS_PENDING.store(false, Relaxed);
    }
    let anchor = {
        let panel = crate::map_overlay::fleet_panel_native_shake();
        let shake = crate::map_overlay::cockpit_shake_offset();
        [
            ANCHOR[0] + panel[0] + shake[0],
            ANCHOR[1] + panel[1] + shake[1],
        ]
    };
    if !anchor.iter().all(|value| value.is_finite()) {
        state.anchor = ANCHOR;
    } else {
        state.anchor = anchor;
    }
    let anchor_vel = state
        .last_anchor
        .filter(|_| dt > 0.0)
        .map(|last| {
            [
                (state.anchor[0] - last[0]) / dt,
                (state.anchor[1] - last[1]) / dt,
            ]
        })
        .unwrap_or([0.0; 2]);
    let anchor_acc = if dt > 0.0 {
        [
            ((anchor_vel[0] - state.anchor_vel[0]) / dt).clamp(-MAX_ANCHOR_ACCEL, MAX_ANCHOR_ACCEL),
            ((anchor_vel[1] - state.anchor_vel[1]) / dt).clamp(-MAX_ANCHOR_ACCEL, MAX_ANCHOR_ACCEL),
        ]
    } else {
        [0.0; 2]
    };
    state.anchor_vel = anchor_vel;
    state.last_anchor = Some(state.anchor);

    // Camera panning moves the map backdrop; the hanging block lags opposite that screen motion.
    let mut pan_force = [0.0f32; 2];
    let target_pan = match (
        rd::<f32>(TARGET_SCREEN_X),
        rd::<f32>(TARGET_SCREEN_Y),
        rd::<f32>(MAP_ZOOM_LEVEL),
    ) {
        (Some(x), Some(y), Some(zoom)) if x.is_finite() && y.is_finite() && zoom.is_finite() => {
            Some(([x, y], zoom.abs().max(0.01)))
        }
        _ => None,
    };
    if let Some((target, zoom)) = target_pan {
        if let Some(previous) = state.last_pan_target.filter(|_| dt > 0.0) {
            let background_velocity = [
                -(target[0] - previous[0]) * zoom / dt,
                -(target[1] - previous[1]) * zoom / dt,
            ];
            pan_force = [
                (background_velocity[0] * PAN_SWING_GAIN).clamp(-MAX_PAN_FORCE, MAX_PAN_FORCE),
                (background_velocity[1] * PAN_SWING_GAIN * 0.4)
                    .clamp(-MAX_PAN_FORCE, MAX_PAN_FORCE),
            ];
        }
        state.last_pan_target = Some(target);
    } else {
        state.last_pan_target = None;
    }

    let pointer = visual::cursor_tip();
    let lmb_down = (GetAsyncKeyState(VK_LBUTTON as i32) as u16 & 0x8000) != 0;
    let event_press = PRESS_PENDING.swap(false, Relaxed);
    let poll_press =
        lmb_down && !state.last_lmb_down && pointer.is_some_and(|point| state.handle_hit(point));
    state.last_lmb_down = lmb_down;
    let pressed = visible && (event_press || poll_press);
    let held = PRESS_OWNED.load(Relaxed) || lmb_down;

    if pressed {
        if event_press {
            PRESS_OWNED.store(true, Relaxed);
        }
        let press_point = if event_press {
            let stored = [
                f32::from_bits(PRESS_X.load(Relaxed)),
                f32::from_bits(PRESS_Y.load(Relaxed)),
            ];
            stored
                .iter()
                .all(|value| value.is_finite())
                .then_some(stored)
                .or(pointer)
        } else {
            pointer
        };
        let mode_name = match state.mode {
            Mode::Hidden => "hidden",
            Mode::Dropping => "dropping",
            Mode::Free => "free",
            Mode::Grabbed => "grabbed",
            Mode::Retracting => "retracting",
        };
        match press_point {
            Some(point) if state.armed && state.mode == Mode::Free => {
                let bob = state.bob();
                state.mode = Mode::Grabbed;
                state.recovering = false;
                state.radius_vel = 0.0;
                state.omega = 0.0;
                state.grab_pointer_y = point[1];
                state.grab_offset = [bob[0] - point[0], bob[1] - point[1]];
                log::info!(
                    "CCU: lanyard grabbed at ({:.0},{:.0}), handle ({:.0},{:.0})",
                    point[0],
                    point[1],
                    bob[0],
                    bob[1]
                );
            }
            Some(point) => {
                log::info!(
                    "CCU: lanyard press ignored at ({:.0},{:.0}): armed={} mode={mode_name}",
                    point[0],
                    point[1],
                    state.armed
                );
            }
            None => {
                log::info!(
                    "CCU: lanyard press without pointer: armed={} mode={mode_name}",
                    state.armed
                );
            }
        }
    }

    let mut fired = false;
    match state.mode {
        Mode::Dropping => {
            if dt > 0.0 {
                state.radius_vel += GRAVITY * dt;
                state.radius += state.radius_vel * dt;
                if state.radius >= REST_LENGTH {
                    state.radius = REST_LENGTH;
                    state.radius_vel = 0.0;
                    state.angle = 0.0;
                    state.omega = 0.0;
                    state.mode = Mode::Free;
                }
            }
        }
        Mode::Grabbed => {
            if !held || !state.armed || pointer.is_none() || !visible {
                state.mode = if visible {
                    Mode::Free
                } else {
                    Mode::Retracting
                };
                state.recovering = state.radius > REST_LENGTH;
                state.radius_vel = 0.0;
            } else if let Some(point) = pointer {
                let raw = [
                    point[0] + state.grab_offset[0],
                    point[1] + state.grab_offset[1],
                ];
                let delta = [raw[0] - state.anchor[0], raw[1] - state.anchor[1]];
                let distance = delta[0].hypot(delta[1]);
                let clamped = distance.clamp(MIN_RADIUS, REST_LENGTH + PULL_MAX_PX);
                let scale = if distance > 0.0001 {
                    clamped / distance
                } else {
                    0.0
                };
                let new_radius = if distance > 0.0001 {
                    clamped
                } else {
                    MIN_RADIUS
                };
                let new_angle = if distance > 0.0001 {
                    (delta[0] * scale).atan2(delta[1] * scale)
                } else {
                    state.angle
                };
                let previous_bob = state.bob();
                let new_bob = [
                    state.anchor[0] + new_angle.sin() * new_radius,
                    state.anchor[1] + new_angle.cos() * new_radius,
                ];
                if dt > 0.0 {
                    let bob_velocity = [
                        ((new_bob[0] - previous_bob[0]) / dt).clamp(-4000.0, 4000.0),
                        ((new_bob[1] - previous_bob[1]) / dt).clamp(-4000.0, 4000.0),
                    ];
                    let tangent = [new_angle.cos(), -new_angle.sin()];
                    state.omega = ((bob_velocity[0] * tangent[0] + bob_velocity[1] * tangent[1])
                        / new_radius)
                        .clamp(-14.0, 14.0);
                }
                state.angle = new_angle;
                state.radius = new_radius;
                let down = point[1] - state.grab_pointer_y;
                let extension = state.radius - REST_LENGTH;
                if state.armed && down >= PULL_TRIGGER_PX && extension >= PULL_MIN_EXTENSION_PX {
                    state.mode = Mode::Retracting;
                    state.armed = false;
                    state.radius_vel = 0.0;
                    fired = true;
                }
            }
        }
        Mode::Free => {
            if dt > 0.0 {
                let direction = [state.angle.sin(), state.angle.cos()];
                let tangent = [state.angle.cos(), -state.angle.sin()];
                let effective = [
                    pan_force[0] - anchor_acc[0],
                    GRAVITY + pan_force[1] - anchor_acc[1],
                ];
                let radial_force = state.radius * state.omega * state.omega
                    + effective[0] * direction[0]
                    + effective[1] * direction[1];
                let tangential = effective[0] * tangent[0] + effective[1] * tangent[1];
                if state.recovering && state.radius > REST_LENGTH {
                    state.radius_vel += -(state.radius - REST_LENGTH) * RECOVER_STIFF * dt;
                    state.radius_vel *= (-RECOVER_DAMP * dt).exp();
                    state.radius += state.radius_vel * dt;
                    if state.radius <= REST_LENGTH {
                        state.radius = REST_LENGTH;
                        state.radius_vel = 0.0;
                        state.recovering = false;
                    }
                    state.omega += (tangential / state.radius
                        - 2.0 * state.radius_vel / state.radius * state.omega)
                        * dt;
                } else {
                    state.radius_vel += radial_force * dt;
                    state.radius += state.radius_vel * dt;
                    if state.radius >= REST_LENGTH {
                        state.radius = REST_LENGTH;
                        if state.radius_vel > 0.0 {
                            state.radius_vel = 0.0;
                        }
                    }
                    if state.radius < MIN_RADIUS {
                        state.radius = MIN_RADIUS;
                        if state.radius_vel < 0.0 {
                            state.radius_vel = 0.0;
                        }
                    }
                    state.omega += (tangential / state.radius
                        - 2.0 * state.radius_vel / state.radius * state.omega)
                        * dt;
                }
                state.omega *= (-SWING_DAMPING * dt).exp();
                state.angle += state.omega * dt;
                if !state.angle.is_finite() || !state.omega.is_finite() {
                    state.angle = 0.0;
                    state.omega = 0.0;
                    state.radius = REST_LENGTH;
                    state.radius_vel = 0.0;
                    state.recovering = false;
                }
            }
        }
        Mode::Retracting => {
            if dt > 0.0 {
                let progress = (1.0 - state.radius / REST_LENGTH).clamp(0.0, 1.0);
                let speed = RETRACT_MIN_SPEED + RETRACT_ACCEL_SPEED * progress * progress;
                state.radius -= speed * dt;
                state.angle *= (-RETRACT_STRAIGHTEN * dt).exp();
                state.omega = 0.0;
                if state.radius <= HANDLE_LENGTH * 0.5 + 2.0 {
                    state.reset_hidden();
                }
            }
        }
        Mode::Hidden => {}
    }

    if state.mode != Mode::Hidden {
        let bob = state.bob();
        let direction = [state.angle.sin(), state.angle.cos()];
        if bob
            .iter()
            .chain(direction.iter())
            .all(|value| value.is_finite())
        {
            HIT_X.store(bob[0].to_bits(), Relaxed);
            HIT_Y.store(bob[1].to_bits(), Relaxed);
            HIT_DX.store(direction[0].to_bits(), Relaxed);
            HIT_DY.store(direction[1].to_bits(), Relaxed);
            HIT_VALID.store(true, Relaxed);
        } else {
            HIT_VALID.store(false, Relaxed);
        }
    } else {
        HIT_VALID.store(false, Relaxed);
    }
    fired
}

/// Hides the lanyard immediately, e.g. when leaving the campaign map.
pub(super) fn reset() {
    if let Ok(mut state) = LANYARD.try_lock() {
        state.reset_hidden();
        state.last_tick = None;
    }
    HIT_VALID.store(false, Relaxed);
    PRESS_PENDING.store(false, Relaxed);
}

pub(super) fn set_armed(armed: bool) {
    if let Ok(mut state) = LANYARD.try_lock() {
        if state.armed != armed {
            state.armed = armed;
            log::info!("CCU: lanyard armed={armed}");
        }
    }
}

// --- drawing --------------------------------------------------------------------------------

/// Draws the rope as a chain of short alternating woven segments rather than one straight stroke.
unsafe fn draw_segmented_rope(
    anchor: [f32; 2],
    top: [f32; 2],
    direction: [f32; 2],
    _perpendicular: [f32; 2],
    rope_color: u32,
) {
    let delta = [top[0] - anchor[0], top[1] - anchor[1]];
    let length = delta[0].hypot(delta[1]);
    if !length.is_finite() || length < 1.0 {
        return;
    }
    let normal = [-direction[1], direction[0]];
    let grabbed = rope_color == ROPE_GRABBED_COLOR;
    let count = ROPE_SEGMENTS.max(1);
    let joint = |index: usize| -> [f32; 2] {
        let fraction = index as f32 / count as f32;
        let base = [
            anchor[0] + delta[0] * fraction,
            anchor[1] + delta[1] * fraction,
        ];
        let weave = if index == 0 || index == count {
            0.0
        } else if index.is_multiple_of(2) {
            ROPE_WEAVE_OFFSET
        } else {
            -ROPE_WEAVE_OFFSET
        };
        [base[0] + normal[0] * weave, base[1] + normal[1] * weave]
    };
    for index in 0..count {
        let a = joint(index);
        let b = joint(index + 1);
        let segment = [b[0] - a[0], b[1] - a[1]];
        let segment_length = segment[0].hypot(segment[1]);
        if !segment_length.is_finite() || segment_length <= 2.0 * ROPE_SEGMENT_GAP_PX {
            continue;
        }
        let shrink = ROPE_SEGMENT_GAP_PX / segment_length;
        let from = [a[0] + segment[0] * shrink, a[1] + segment[1] * shrink];
        let to = [b[0] - segment[0] * shrink, b[1] - segment[1] * shrink];
        let color = if grabbed {
            rope_color
        } else {
            ROPE_SEGMENT_COLORS[index % ROPE_SEGMENT_COLORS.len()]
        };
        visual::screen_line(from, to, ROPE_SEGMENT_WIDTH, color);
    }
}

/// Draws the rope and handle at the post-`ps_main` screen seam.
pub(super) unsafe fn draw() {
    let (anchor, angle, radius, mode, armed) = {
        let Ok(state) = LANYARD.try_lock() else {
            return;
        };
        if state.mode == Mode::Hidden {
            return;
        }
        (
            state.anchor,
            state.angle,
            state.radius,
            state.mode,
            state.armed,
        )
    };
    if !anchor
        .iter()
        .chain([angle, radius].iter())
        .all(|value| value.is_finite())
    {
        return;
    }
    let direction = [angle.sin(), angle.cos()];
    let perpendicular = [-direction[1], direction[0]];
    let centre = [
        anchor[0] + direction[0] * radius,
        anchor[1] + direction[1] * radius,
    ];
    let half = HANDLE_LENGTH * 0.5;
    let top = [
        centre[0] - direction[0] * half,
        centre[1] - direction[1] * half,
    ];
    let bottom = [
        centre[0] + direction[0] * half,
        centre[1] + direction[1] * half,
    ];
    let grabbed = mode == Mode::Grabbed;
    let rope_color = if grabbed {
        ROPE_GRABBED_COLOR
    } else {
        ROPE_COLOR
    };
    draw_segmented_rope(anchor, top, direction, perpendicular, rope_color);
    // Small anchor eyelet just under the panel edge.
    let eye_left = [
        anchor[0] - perpendicular[0] * 9.0,
        anchor[1] - perpendicular[1] * 9.0,
    ];
    let eye_right = [
        anchor[0] + perpendicular[0] * 9.0,
        anchor[1] + perpendicular[1] * 9.0,
    ];
    visual::screen_line(eye_left, eye_right, 5.0, HANDLE_OUTLINE);
    let border = HANDLE_BORDER * 0.5;
    let outer_top = [
        top[0] - direction[0] * border,
        top[1] - direction[1] * border,
    ];
    let outer_bottom = [
        bottom[0] + direction[0] * border,
        bottom[1] + direction[1] * border,
    ];
    visual::screen_line(
        outer_top,
        outer_bottom,
        HANDLE_WIDTH + HANDLE_BORDER,
        HANDLE_OUTLINE,
    );
    let fill = if grabbed {
        HANDLE_GRABBED
    } else if armed {
        HANDLE_READY
    } else {
        HANDLE_LOCKED
    };
    visual::screen_line(top, bottom, HANDLE_WIDTH, fill);
    // A couple of grip notches, still primitive strokes until a real texture replaces them.
    let notch_top = [
        centre[0] - direction[0] * 13.0,
        centre[1] - direction[1] * 13.0,
    ];
    let notch_bottom = [
        centre[0] + direction[0] * 13.0,
        centre[1] + direction[1] * 13.0,
    ];
    visual::screen_line(notch_top, notch_bottom, 4.0, HANDLE_NOTCH);
}
