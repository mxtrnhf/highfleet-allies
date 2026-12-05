//! Real 180 mm HE shells for the spectator raid.
//!
//! Native evidence (Steam 1.163, read in Ghidra): `FireShell` (`0x1400300d0`) case `0x19`
//! builds the vanilla 180 mm shell in this order:
//!
//! ```text
//! body = New(0xa40)
//! Body::Body_Constructor(body, false)
//! CreateShell(body, x, y, 0.375, 0.375, 6666.666, 3)
//! body->bullet = 1
//! (*(code **)(*Level_m_world + 0x50))(Level_m_world, body, 0, 0)
//! Body::Body_InitializeCannonShell(body, ammo, owner, side, firing_body, source_body,
//!                                  fire_dir, 1.0, player_ship, 10000.0, 1.0, 30.0,
//!                                  0x3ca3d70a, alignment_override, stage)
//! ```
//!
//! This module reproduces that order with no owner, no firing body, no source body and
//! `player_ship = false`. Consequences that are deliberate:
//!
//! * an owner-less shell has `Node::owner.id == 0`, so `b2CFilter_ShouldCollide` never grants it
//!   own-ship immunity and it collides with every defender part;
//! * `alignment = 0` keeps it neutral, so the same-side plane/bullet rule cannot filter it;
//! * `Body_Explode` finds no player owner, so the blast uses the non-player `0.66` damage scale;
//! * the shell still arms and detonates through logic id 100 (`+0x38c = mass * 25` after about
//!   20 units of flight) and its blast runs the stock `Body_AreaDamageFromBlast` pass.
//!
//! `FireShell` also stores a random launch timer at `Body+0x3c0`, which grants a launch grace
//! against a few part categories. The raid wants every shell to reach its target, so the field
//! is written as zero instead.
//!
//! The two native calls that take stack arguments are reached through assembly stubs that read
//! their arguments from a caller-owned struct and own their stack frame: stack arguments read
//! from a Patchy callback frame are not reliable (see the CCU 0.2.33 crash recorded in
//! `hf_notes/docs/findings/engine/gui-shell-initializer-frame.md`).

use std::{
    arch::global_asm,
    mem::{offset_of, size_of},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

use crate::{
    memory::{rd, readable_span},
    native::{plausible, read, GUI_ROOT},
    native_layout::{Ammo, Body},
};

use super::presentation::Point;

/// `New(size_t)`; the game's `operator new`.
const NEW: usize = 0x1_4033_4094;
/// `Body::Body_Constructor(Body*, bool)`.
const BODY_CONSTRUCTOR: usize = 0x1_4001_5ed0;
/// `CreateShell(Body*, float x, float y, float extent_x, float extent_y, float density, int)`.
const CREATE_SHELL: usize = 0x1_4004_edd0;
/// `Body::Body_InitializeCannonShell`, 15 arguments, 11 of them on the stack.
const INITIALIZE_CANNON_SHELL: usize = 0x1_4005_2a80;
/// `FindAmmoIndex(const char*)`: table index of an ammo record by `item_name`, 0 on a miss.
const FIND_AMMO_INDEX: usize = 0x1_4021_abb0;
/// `AMMO_LIST_BEGIN`: the first `Ammo` record of the global table.
const AMMO_LIST_BEGIN: usize = 0x1_43a1_3be0;
/// `Level_m_world->vtable[+0x50]`, `Body::Add`: registers a body with the scene.
const NODE_ADD_SLOT: usize = 0x50;
/// `Body+0x3c0`, the launch timer `FireShell` fills with a random sample.
const LAUNCH_TIMER: usize = 0x3c0;
/// The vanilla 180 mm HE record, selected by its `item_name`.
const SHELL_ITEM: &std::ffi::CStr = c"ITEM_AMMO_180MM";
/// `Ammo::caliber` (`+0x154`): the `FireShell` dispatch key of the 180 mm shell.
const SHELL_KEY: i32 = 25;
/// `Ammo::logic` (`+0x150`): logic id 100 is the plain cannon shell.
const PLAIN_SHELL_LOGIC: i32 = 100;
/// Half extents, density and vertex count `FireShell` passes for 180 mm and 305 mm.
const SHELL_EXTENT: f32 = 0.375;
const SHELL_DENSITY: f32 = 6666.666;
const SHELL_VERTICES: u32 = 3;
/// Flash brightness, hit points and shake `FireShell` passes for the 180 mm case.
const SHELL_LIGHT_POWER: f32 = 10_000.0;
const SHELL_HEALTH: f32 = 1.0;
const SHELL_SHAKE: f32 = 30.0;
/// Angular spread half-width in radians. Vanilla uses 0.02; the raid aims at a chosen module
/// and adds its own dispersion, so it only needs the native jitter to stay inside one part.
const SHELL_SPREAD: f32 = 0.004;
/// Stage of a vanilla shell; `Body_InitializeCannonShell` clamps anything lower to `0x29`.
const SHELL_STAGE: u32 = 0x29;
/// The shell carries the hostile side tag (`Body+0x204`), as an enemy gun would pass. With no
/// owner and a neutral alignment it stays hittable by every defender either way.
const SHELL_SIDE: u32 = (-1_i32) as u32;
/// World gravity in game units per second squared, with +y pointing down
/// (`hf_notes/docs/findings/physics/box2d-physics-setup.md` section 1).
const GRAVITY: f64 = 9.82;

const _: () = {
    assert!(size_of::<Body>() == 0xa40);
    assert!(size_of::<Ammo>() == 0x188);
    assert!(offset_of!(Body, bullet) == 0x1fc);
    assert!(offset_of!(Ammo, logic) == 0x150);
    assert!(offset_of!(Ammo, caliber) == 0x154);
    assert!(offset_of!(Ammo, speed) == 0x158);
    assert!(offset_of!(CreateShellArgs, x) == 0x08);
    assert!(offset_of!(CreateShellArgs, y) == 0x10);
    assert!(offset_of!(CreateShellArgs, extent_x) == 0x18);
    assert!(offset_of!(CreateShellArgs, extent_y) == 0x20);
    assert!(offset_of!(CreateShellArgs, density) == 0x28);
    assert!(offset_of!(CreateShellArgs, vertices) == 0x30);
    assert!(offset_of!(InitCannonShellArgs, ammo) == 0x08);
    assert!(offset_of!(InitCannonShellArgs, owner) == 0x10);
    assert!(offset_of!(InitCannonShellArgs, side) == 0x18);
    assert!(offset_of!(InitCannonShellArgs, firing_body) == 0x20);
    assert!(offset_of!(InitCannonShellArgs, source_body) == 0x28);
    assert!(offset_of!(InitCannonShellArgs, fire_dir) == 0x30);
    assert!(offset_of!(InitCannonShellArgs, speed_factor) == 0x38);
    assert!(offset_of!(InitCannonShellArgs, player_ship) == 0x40);
    assert!(offset_of!(InitCannonShellArgs, light_power) == 0x48);
    assert!(offset_of!(InitCannonShellArgs, health) == 0x50);
    assert!(offset_of!(InitCannonShellArgs, shake) == 0x58);
    assert!(offset_of!(InitCannonShellArgs, spread) == 0x60);
    assert!(offset_of!(InitCannonShellArgs, alignment) == 0x68);
    assert!(offset_of!(InitCannonShellArgs, stage) == 0x70);
};

/// `CreateShell` arguments as 8-byte slots, so the stub can copy them without knowing the
/// native float layout. Floats travel as their bit pattern in the low half.
#[repr(C)]
struct CreateShellArgs {
    body: usize,
    x: u64,
    y: u64,
    extent_x: u64,
    extent_y: u64,
    density: u64,
    vertices: u64,
}

/// `Body_InitializeCannonShell` arguments as 8-byte slots, in native order. Scalars travel as
/// their bit pattern in the low half, which is where the stub reads them from.
#[repr(C)]
struct InitCannonShellArgs {
    this: usize,
    ammo: usize,
    owner: usize,
    side: u64,
    firing_body: usize,
    source_body: usize,
    fire_dir: usize,
    speed_factor: u64,
    player_ship: u64,
    light_power: u64,
    health: u64,
    shake: u64,
    spread: u64,
    alignment: u64,
    stage: u64,
}

// Both stubs take the argument struct in RCX and the native target in RDX. They align the stack
// themselves, keep the caller's RSP and the target above the callee's argument area, and lay out
// the stack arguments the native frame expects.
global_asm!(
    ".text",
    ".global ccu_create_shell",
    "ccu_create_shell:",
    "mov r11, rcx",
    "mov r10, rsp",
    "and rsp, -16",
    "sub rsp, 0x40",
    "mov [rsp + 0x38], r10",
    "mov rcx, [r11]",
    "movss xmm1, dword ptr [r11 + 8]",
    "movss xmm2, dword ptr [r11 + 0x10]",
    "movss xmm3, dword ptr [r11 + 0x18]",
    "mov eax, dword ptr [r11 + 0x20]",
    "mov dword ptr [rsp + 0x20], eax",
    "mov eax, dword ptr [r11 + 0x28]",
    "mov dword ptr [rsp + 0x28], eax",
    "mov eax, dword ptr [r11 + 0x30]",
    "mov dword ptr [rsp + 0x30], eax",
    "mov rax, rdx",
    "call rax",
    "mov rsp, [rsp + 0x38]",
    "ret",
    ".global ccu_initialize_cannon_shell",
    "ccu_initialize_cannon_shell:",
    "mov r11, rcx",
    "mov r10, rsp",
    "and rsp, -16",
    "sub rsp, 0x90",
    "mov [rsp + 0x80], r10",
    "mov [rsp + 0x88], rdx",
    "mov rcx, [r11]",
    "mov r8, [r11 + 0x10]",
    "mov r9d, dword ptr [r11 + 0x18]",
    "mov rax, [r11 + 0x20]",
    "mov [rsp + 0x20], rax",
    "mov rax, [r11 + 0x28]",
    "mov [rsp + 0x28], rax",
    "mov rax, [r11 + 0x30]",
    "mov [rsp + 0x30], rax",
    "mov eax, dword ptr [r11 + 0x38]",
    "mov dword ptr [rsp + 0x38], eax",
    "mov al, byte ptr [r11 + 0x40]",
    "mov byte ptr [rsp + 0x40], al",
    "mov eax, dword ptr [r11 + 0x48]",
    "mov dword ptr [rsp + 0x48], eax",
    "mov eax, dword ptr [r11 + 0x50]",
    "mov dword ptr [rsp + 0x50], eax",
    "mov eax, dword ptr [r11 + 0x58]",
    "mov dword ptr [rsp + 0x58], eax",
    "mov eax, dword ptr [r11 + 0x60]",
    "mov dword ptr [rsp + 0x60], eax",
    "mov eax, dword ptr [r11 + 0x68]",
    "mov dword ptr [rsp + 0x68], eax",
    "mov eax, dword ptr [r11 + 0x70]",
    "mov dword ptr [rsp + 0x70], eax",
    "mov rdx, [r11 + 8]",
    "mov rax, [rsp + 0x88]",
    "call rax",
    "mov rsp, [rsp + 0x80]",
    "ret",
);

extern "C" {
    fn ccu_create_shell(args: *const CreateShellArgs, target: usize);
    fn ccu_initialize_cannon_shell(args: *const InitCannonShellArgs, target: usize);
}

/// Cached 180 mm HE ammo record; the table is built once at startup and never moves.
static AMMO_180: AtomicUsize = AtomicUsize::new(0);

/// The live 180 mm HE ammo record.
///
/// # Safety
/// Game thread with the ammo table loaded.
unsafe fn ammo() -> Option<usize> {
    let cached = AMMO_180.load(Relaxed);
    if plausible(cached) {
        return Some(cached);
    }
    let find: unsafe extern "C" fn(*const u8) -> i32 = std::mem::transmute(FIND_AMMO_INDEX);
    let index = find(SHELL_ITEM.as_ptr().cast());
    if index <= 0 {
        return None;
    }
    let record = read::<usize>(AMMO_LIST_BEGIN).checked_add(index as usize * size_of::<Ammo>())?;
    if !plausible(record) || !readable_span(record, size_of::<Ammo>()) {
        return None;
    }
    // The name is the selector; the key and logic id prove it is the plain 180 mm shell and not
    // one of its AP/PROXY/LG/INC variants.
    if read::<i32>(record + offset_of!(Ammo, caliber)) != SHELL_KEY
        || read::<i32>(record + offset_of!(Ammo, logic)) != PLAIN_SHELL_LOGIC
    {
        return None;
    }
    AMMO_180.store(record, Relaxed);
    Some(record)
}

/// Muzzle speed of the 180 mm HE record, in game units per second.
///
/// # Safety
/// `ammo()` returned a live record on this thread.
unsafe fn ammo_speed(record: usize) -> Option<f64> {
    let speed = read::<f32>(record + offset_of!(Ammo, speed));
    (speed.is_finite() && speed > 0.0).then_some(f64::from(speed))
}

/// Spawn one real 180 mm HE shell that flies from `origin` to `target` in `flight_seconds`.
///
/// The launch direction and speed solve the ballistic arc for the world gravity, so the shell
/// passes through `target`; the native initializer then adds its own speed jitter (0.98 to 1.2)
/// and angular spread, which only shifts the arrival time and a few units of drop.
///
/// Returns the new body, or `None` when the scene root or the ammo record is unavailable. The
/// body is owned by the game from the moment it is registered.
///
/// # Safety
/// Game thread, inside the native raid scene and outside any physics traversal. `origin` and
/// `target` are finite world coordinates and `flight_seconds` is positive.
pub(super) unsafe fn spawn(origin: Point, target: Point, flight_seconds: f64) -> Option<usize> {
    if !origin
        .iter()
        .chain(target.iter())
        .all(|value| value.is_finite())
        || !flight_seconds.is_finite()
        || flight_seconds <= 0.0
    {
        return None;
    }
    let record = ammo()?;
    let speed = ammo_speed(record)?;
    let root: usize = read(GUI_ROOT);
    if !plausible(root) {
        return None;
    }
    let add = rd::<usize>(read::<usize>(root) + NODE_ADD_SLOT).filter(|&entry| plausible(entry))?;

    // +y is down, so gravity adds 0.5 * g * t^2 to the downward displacement.
    let velocity = [
        f64::from(target[0] - origin[0]) / flight_seconds,
        f64::from(target[1] - origin[1]) / flight_seconds - 0.5 * GRAVITY * flight_seconds,
    ];
    let magnitude = velocity[0].hypot(velocity[1]);
    if !magnitude.is_finite() || magnitude <= 0.0 {
        return None;
    }
    let direction = [
        (velocity[0] / magnitude) as f32,
        (velocity[1] / magnitude) as f32,
    ];
    let speed_factor = magnitude / speed;
    // The raid launches from above the frame and wants the same on-screen descent as its cosmetic
    // shells, which is several times the vanilla muzzle speed.
    if !(0.05..=8.0).contains(&speed_factor) {
        return None;
    }

    let allocate: unsafe extern "C" fn(usize) -> usize = std::mem::transmute(NEW);
    let body = allocate(size_of::<Body>());
    if !plausible(body) {
        return None;
    }
    // SAFETY: `New` returned a fresh allocation of exactly one Body; the native constructor
    // initializes every sub-object and takes ownership of the storage.
    let construct: unsafe extern "C" fn(usize, bool) -> usize =
        std::mem::transmute(BODY_CONSTRUCTOR);
    construct(body, false);

    let shell = CreateShellArgs {
        body,
        x: u64::from(origin[0].to_bits()),
        y: u64::from(origin[1].to_bits()),
        extent_x: u64::from(SHELL_EXTENT.to_bits()),
        extent_y: u64::from(SHELL_EXTENT.to_bits()),
        density: u64::from(SHELL_DENSITY.to_bits()),
        vertices: u64::from(SHELL_VERTICES),
    };
    // SAFETY: `shell` is live caller storage for this synchronous call and the stub copies every
    // field before entering the native frame.
    ccu_create_shell(&shell, CREATE_SHELL);

    // Continuous collision detection, as `FireShell` sets before registering the shell.
    ((body + offset_of!(Body, bullet)) as *mut u8).write(1);

    // Registering the body with the scene root is what gives it a Box2D body and a fixture.
    // SAFETY: `add` is the live `Body::Add` slot of the scene root; the game owns the body and
    // the root, and this is the same call the native spawners make.
    let add_node: unsafe extern "C" fn(usize, usize, usize, usize) = std::mem::transmute(add);
    add_node(root, body, 0, 0);

    let init = InitCannonShellArgs {
        this: body,
        ammo: record,
        owner: 0,
        side: u64::from(SHELL_SIDE),
        firing_body: 0,
        source_body: 0,
        fire_dir: direction.as_ptr() as usize,
        speed_factor: u64::from((speed_factor as f32).to_bits()),
        player_ship: 0,
        light_power: u64::from(SHELL_LIGHT_POWER.to_bits()),
        health: u64::from(SHELL_HEALTH.to_bits()),
        shake: u64::from(SHELL_SHAKE.to_bits()),
        spread: u64::from(SHELL_SPREAD.to_bits()),
        alignment: u64::from(0.0_f32.to_bits()),
        stage: u64::from(SHELL_STAGE),
    };
    // SAFETY: `direction` outlives this synchronous call; the native initializer copies the
    // vector before it returns.
    ccu_initialize_cannon_shell(&init, INITIALIZE_CANNON_SHELL);

    // No launch grace: the shell must reach the module it was aimed at.
    ((body + LAUNCH_TIMER) as *mut f32).write_unaligned(0.0);
    Some(body)
}
