//! Patchy detour installation, trampolines, dialogue-table injection, and pack media mounting.
//!
//! Per workspace policy, Modloader already verifies the executable is byte-identical to Steam
//! 1.163 and the shared Patchy service resolves cross-mod patch conflicts universally, so this
//! module stages detours by instruction span without byte-equality gates. Optional hooks
//! (campaign-reset clear hooks and the dev `test_event` input tick) each install in their own
//! `PatchSession` so a failure there cannot disable core dialogue injection.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{c_char, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use patchy_host::{CallBridge, FlagPolicy, KeepReturn, PatchSession, StackAlignment, Trampoline};

use crate::compiler::CompiledEventMeta;

use super::memory::{read_u32_at, read_usize_at, BorrowedRow};
use super::{actions, set_dev_config, state, DevConfig};

pub(super) const LOOKUP_RVA: usize = 0x001a_e090;
const REGISTER_ROW_RVA: usize = 0x0022_5240;
const CORE_LANGUAGE_RVA: usize = 0x003c_0e1c;
const RUSSIAN: u32 = 1;
const ENGLISH: u32 = 2;

const EVENT_COMPARE_CALL_RVA: usize = 0x002b_c589;
const STRING_COMPARE_RVA: usize = 0x0000_4a70;
const EXECUTE_CHOICE_ACTIONS_RVA: usize = 0x000b_1440;
/// `SomethingInputTask` (`0x14018dbf0`): per-frame input polling on the game thread.
const INPUT_TASK_RVA: usize = 0x0018_dbf0;
/// `Profile_Load` (`0x140293f90`): loads `profile.seria` and rebuilds scene from a new Profile.
const PROFILE_LOAD_RVA: usize = 0x0029_3f90;
/// `Profile_ResetForNewGame` / `saveEventsToProfile?` (`0x1402a37c0`): new campaign, difficulty
/// change, exit-to-hall — all are transitions where transient armed events must not survive.
const PROFILE_RESET_FOR_NEW_GAME_RVA: usize = 0x002a_37c0;

const MEDIA_MANAGER_RVA: usize = 0x03a1_19e8;
const RESOURCE_PARSER_PARSE_FILE_RVA: usize = 0x017_a620;

// Whole-instruction prologue spans (position-independent instructions only):
// - RegisterStringInGlobalTable: `SUB RSP, 0x88` (7)
// - Gui_LookupStringByKey: `PUSH RBX; PUSH RBP; PUSH RDI; PUSH R13` (6)
// - Dialog_ExecuteChoiceActions: `MOV [RSP+0x18], RBX` (5)
// - SomethingInputTask: `MOV RAX,RSP; MOV [RAX+8],RBX; MOV [RAX+0x10],RSI` (11)
// - Profile_Load / Profile_ResetForNewGame: `MOV [RSP+0x10],RBX; MOV [RSP+0x18],RSI; MOV [RSP+0x20],RDI` (15)
const REGISTER_STOLEN_LEN: usize = 7;
const LOOKUP_STOLEN_LEN: usize = 6;
const EXECUTE_CHOICE_ACTIONS_STOLEN_LEN: usize = 5;
const INPUT_TASK_STOLEN_LEN: usize = 11;
const PROFILE_HOOK_STOLEN_LEN: usize = 15;

struct Staged {
    base: usize,
    /// Language code (`en`/`ru`) to NUL-terminated `KEY<TAB>VALUE` records.
    rows: BTreeMap<&'static str, Vec<Vec<u8>>>,
}

static STAGED: OnceLock<Staged> = OnceLock::new();
static PACK_MEDIA_SCRIPTS: OnceLock<Vec<CString>> = OnceLock::new();
static MEDIA_MOUNTED: AtomicBool = AtomicBool::new(false);
static EXTRA_MEDIA_MOUNTED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Set by every table write and at install time; cleared by a successful injection.
static NEEDS_INJECT: AtomicBool = AtomicBool::new(true);
/// Guards the injector against re-entering through its own hooks.
static INJECTING: AtomicBool = AtomicBool::new(false);
static LOGGED_PANIC: AtomicBool = AtomicBool::new(false);
static LOGGED_DEV_PANIC: AtomicBool = AtomicBool::new(false);
static LOGGED_UNKNOWN_LANGUAGE: AtomicU32 = AtomicU32::new(0);

/// Registers staged pack dialogue rows on the game thread whenever a table write happened.
/// # Safety
/// Installed detour bridge callback running on the thread reading the dialogue table.
unsafe extern "C" fn on_register() {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if !INJECTING.load(Ordering::Relaxed) {
            NEEDS_INJECT.store(true, Ordering::Relaxed);
        }
    }));
}

/// # Safety
/// Installed detour bridge callback running before `Gui_LookupStringByKey`.
unsafe extern "C" fn on_lookup() {
    if !NEEDS_INJECT.load(Ordering::Relaxed) || INJECTING.load(Ordering::Relaxed) {
        return;
    }
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: only called from a table read while `INJECTING` is cleared.
        unsafe { inject() };
    }));
    if outcome.is_err() && !LOGGED_PANIC.swap(true, Ordering::Relaxed) {
        log::error!(
            "hf_events: caught a panic while registering dialogue rows; pack rows may be missing"
        );
    }
}

/// Resolves the active game table language (`coreLanguage`: 1 = Russian, 2 = English).
pub(super) fn active_language_code(base: usize) -> &'static str {
    match unsafe { read_u32_at(base + CORE_LANGUAGE_RVA) } {
        Some(RUSSIAN) => "ru",
        _ => "en",
    }
}

/// Registers NUL-terminated `KEY<TAB>VALUE` byte records via
/// `Dialogue_RegisterStringInGlobalTable` using borrowed pointer-mode `EscadraString`s.
/// `max_length` is forced to at least `0x10` so even records shorter than 16 bytes use the
/// pointer field rather than the inline SSO buffer. Buffers are never freed or retained.
///
/// # Safety
/// Called on the game thread; each `row` is a live byte slice with a trailing NUL whose bytes
/// stay valid for the duration of this call. `base` is the verified image base.
unsafe fn register_rows_unchecked(base: usize, rows: &[Vec<u8>]) -> usize {
    // SAFETY: verified 1.163 register signature; copies bytes synchronously.
    let register: unsafe extern "C" fn(*const BorrowedRow) =
        unsafe { std::mem::transmute(base + REGISTER_ROW_RVA) };
    let mut registered = 0_usize;
    for row in rows {
        if row.is_empty() {
            continue;
        }
        let length = row.len().saturating_sub(1) as u64;
        let borrowed = BorrowedRow {
            data: row.as_ptr(),
            reserved: 0,
            length,
            max_length: length.max(0x10),
        };
        unsafe { register(&borrowed) };
        registered += 1;
    }
    registered
}

/// Registers dev-reloaded rows without triggering a launch-row re-injection over them on the
/// immediately following string lookup.
///
/// # Safety
/// Same contract as `register_rows_unchecked`; call on the game thread.
pub(super) unsafe fn register_borrowed_rows(base: usize, rows: &[Vec<u8>]) -> usize {
    struct DevInjectGuard;
    impl Drop for DevInjectGuard {
        fn drop(&mut self) {
            INJECTING.store(false, Ordering::Relaxed);
        }
    }

    // Flush any pending launch-table rebuild first so every other pack's rows are present,
    // then write dev rows last (on top) without re-arming NEEDS_INJECT from our own register calls.
    if NEEDS_INJECT.load(Ordering::Relaxed) {
        unsafe { inject() };
    }
    INJECTING.store(true, Ordering::Relaxed);
    let _guard = DevInjectGuard;
    unsafe { register_rows_unchecked(base, rows) }
}

struct InjectFlagGuard;
impl Drop for InjectFlagGuard {
    fn drop(&mut self) {
        INJECTING.store(false, Ordering::Relaxed);
    }
}

unsafe fn inject() {
    let Some(staged) = STAGED.get() else {
        return;
    };
    if staged.rows.is_empty() {
        NEEDS_INJECT.store(false, Ordering::Relaxed);
        return;
    }
    if INJECTING.swap(true, Ordering::Relaxed) {
        return;
    }
    let _guard = InjectFlagGuard;
    let base = staged.base;
    // SAFETY: `coreLanguage` is a 4-byte global in the verified image.
    let language = unsafe { read_u32_at(base + CORE_LANGUAGE_RVA) }.unwrap_or(0);
    let code = match language {
        RUSSIAN => "ru",
        ENGLISH => "en",
        other => {
            if LOGGED_UNKNOWN_LANGUAGE.swap(other, Ordering::Relaxed) != other {
                log::warn!("hf_events: unknown coreLanguage {other}; no rows registered");
            }
            return;
        }
    };
    let Some(rows) = staged.rows.get(code) else {
        if LOGGED_UNKNOWN_LANGUAGE.swap(1000 + u32::from(code == "ru"), Ordering::Relaxed)
            != 1000 + u32::from(code == "ru")
        {
            log::warn!("hf_events: no staged `{code}` dialogue rows to register");
        }
        return;
    };
    // SAFETY: `base` is verified and rows are NUL-terminated buffers held by `STAGED`.
    let registered = unsafe { register_rows_unchecked(base, rows) };
    NEEDS_INJECT.store(false, Ordering::Relaxed);
    log::info!("hf_events: registered {registered} `{code}` dialogue rows before a lookup");
}

/// Installs pack resource scripts into the live `Media` manager on first use.
///
/// # Safety
/// Called on the game thread after `Init_HGE` created the `Media` manager.
pub(super) unsafe fn mount_pack_media(base: usize) {
    if MEDIA_MOUNTED.load(Ordering::Relaxed) {
        return;
    }
    let Some(scripts) = PACK_MEDIA_SCRIPTS.get() else {
        return;
    };
    if scripts.is_empty() {
        MEDIA_MOUNTED.store(true, Ordering::Release);
        return;
    }
    let Some(manager) = (unsafe { read_usize_at(base + MEDIA_MANAGER_RVA) }) else {
        return;
    };
    if manager == 0 {
        return;
    }
    if MEDIA_MOUNTED.load(Ordering::Acquire) {
        return;
    }
    // SAFETY: verified 1.163 `ResourceParser_ParseFile_(Media*, int, const char*)`.
    let parse: unsafe extern "C" fn(usize, usize, *const c_char) =
        unsafe { std::mem::transmute(base + RESOURCE_PARSER_PARSE_FILE_RVA) };
    for script in scripts {
        unsafe { parse(manager, 0, script.as_ptr()) };
    }
    MEDIA_MOUNTED.store(true, Ordering::Release);
    log::info!(
        "hf_events: mounted {} pack media script(s) at runtime",
        scripts.len()
    );
}

/// Mounts one pack's `media.res` for the dev hot-reload path, once per script per session.
///
/// # Safety
/// Called on the game thread with `game_dir` and `pack_root` from the filesystem scan.
pub(super) unsafe fn mount_single_pack_media(base: usize, game_dir: &Path, pack_root: &Path) {
    let media = pack_root.join("media.res");
    if !media.is_file() {
        return;
    }
    let relative = media
        .strip_prefix(game_dir)
        .unwrap_or(&media)
        .to_string_lossy()
        .replace('\\', "/");
    let already_scripted = PACK_MEDIA_SCRIPTS
        .get()
        .is_some_and(|scripts| scripts.iter().any(|s| s.to_str() == Ok(relative.as_str())));
    if already_scripted && MEDIA_MOUNTED.load(Ordering::Relaxed) {
        return;
    }
    {
        let mounted = EXTRA_MEDIA_MOUNTED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if mounted.contains(&relative) {
            return;
        }
    }
    let Some(manager) = (unsafe { read_usize_at(base + MEDIA_MANAGER_RVA) }) else {
        log::warn!("hf_events: dev media mount skipped: Media manager not ready");
        return;
    };
    if manager == 0 {
        return;
    }
    let Ok(script) = CString::new(relative.clone()) else {
        return;
    };
    let parse: unsafe extern "C" fn(usize, usize, *const c_char) =
        unsafe { std::mem::transmute(base + RESOURCE_PARSER_PARSE_FILE_RVA) };
    unsafe { parse(manager, 0, script.as_ptr()) };
    if let Ok(mut mounted) = EXTRA_MEDIA_MOUNTED.lock() {
        mounted.insert(relative);
    }
    log::info!(
        "hf_events: dev reload mounted pack media `{media_name}`",
        media_name = script.to_string_lossy()
    );
}

/// Stages a single position-independent entry detour via the shared Patchy host. Stolen bytes
/// are replayed verbatim from the span Patchy captured, and execution resumes at `site + len`.
///
/// # Safety
/// `site` must begin with `stolen_len` whole instructions, none RIP-relative, with no incoming
/// branches into their interior. `callback` is an `extern "C"` function taking no arguments.
unsafe fn stage_entry_detour(
    session: &mut PatchSession,
    site: usize,
    stolen_len: usize,
    callback: *const (),
) -> Result<(), String> {
    unsafe {
        session
            .detour_trampoline(site, stolen_len, |site| {
                let mut code = Trampoline::new();
                code.call(CallBridge {
                    callback,
                    incoming_stack: StackAlignment::Offset8,
                    flags: FlagPolicy::Preserve,
                    keep_return: KeepReturn::Neither,
                    before_call: &[],
                    after_call: &[],
                });
                site.replay_verbatim(&mut code);
                site.resume(&mut code);
                Ok(code)
            })
            .map(drop)
            .map_err(|error| format!("cannot stage detour at {site:#x}: {error}"))
    }
}

unsafe fn install_isolated_entry_hook(
    base: usize,
    rva: usize,
    stolen_len: usize,
    callback: *const (),
    label: &str,
) -> Result<(), String> {
    let mut session = PatchSession::new().map_err(|error| error.to_string())?;
    let site = base + rva;
    // SAFETY: verified 1.163 RVAs and prologue lengths; Modloader serializes `init` before game loop.
    unsafe { stage_entry_detour(&mut session, site, stolen_len, callback) }?;
    // SAFETY: staged span is verified image code; no concurrent execution during `init`.
    unsafe { session.install_permanently() }
        .map_err(|error| format!("cannot install {label} hook at {site:#x}: {error}"))
}

/// # Safety
/// `base` must be the verified Steam 1.163 image base and Modloader must serialize `init`.
pub unsafe fn install(
    base: usize,
    rows: BTreeMap<&'static str, Vec<Vec<u8>>>,
    events: Vec<CompiledEventMeta>,
    media_scripts: Vec<String>,
    dev_config: DevConfig,
) -> Result<(), String> {
    super::set_game_base(base);
    set_dev_config(dev_config.clone());
    let install_event_hooks = !events.is_empty();
    let has_dev_test = dev_config
        .test_event
        .as_deref()
        .is_some_and(|name| !name.trim().is_empty());

    let staged = Staged {
        base,
        rows: rows
            .into_iter()
            .map(|(language, records)| {
                let records = records
                    .into_iter()
                    .map(|mut record| {
                        record.push(0);
                        record
                    })
                    .collect();
                (language, records)
            })
            .collect(),
    };
    if STAGED.set(staged).is_err() {
        return Err("dialogue rows are already staged".into());
    }
    if install_event_hooks && !state::set_event_meta(events) {
        return Err("event metadata is already staged".into());
    }
    if !media_scripts.is_empty() {
        let scripts = media_scripts
            .into_iter()
            .map(|script| {
                CString::new(script)
                    .map_err(|_| "pack media script path contains a NUL byte".to_string())
            })
            .collect::<Result<Vec<_>, _>>()?;
        if PACK_MEDIA_SCRIPTS.set(scripts).is_err() {
            return Err("pack media scripts are already staged".into());
        }
    }

    let mut session = PatchSession::new().map_err(|error| error.to_string())?;
    // SAFETY: all four sites are verified 1.163 instruction spans (see stolen-length table above).
    unsafe {
        stage_entry_detour(
            &mut session,
            base + REGISTER_ROW_RVA,
            REGISTER_STOLEN_LEN,
            on_register as *const (),
        )?;
        stage_entry_detour(
            &mut session,
            base + LOOKUP_RVA,
            LOOKUP_STOLEN_LEN,
            on_lookup as *const (),
        )?;
    }
    if install_event_hooks {
        let compare_call = base + EVENT_COMPARE_CALL_RVA;
        // SAFETY: replaces the 5-byte `CALL stringCompLengthAndContent`; callback returns the
        // comparison result in RAX (`KeepReturn::Rax`), which the following `TEST AL,AL` reads.
        unsafe {
            session
                .patch_call(
                    compare_call,
                    5,
                    CallBridge {
                        callback: on_city_event_compare as *const (),
                        incoming_stack: StackAlignment::Aligned16,
                        flags: FlagPolicy::Preserve,
                        keep_return: KeepReturn::Rax,
                        before_call: &[],
                        after_call: &[],
                    },
                )
                .map(drop)
                .map_err(|error| {
                    format!("cannot stage event compare patch at {compare_call:#x}: {error}")
                })?;
        }
        // SAFETY: verified `Dialog_ExecuteChoiceActions` entry span; bridge preserves args/flags.
        unsafe {
            stage_entry_detour(
                &mut session,
                base + EXECUTE_CHOICE_ACTIONS_RVA,
                EXECUTE_CHOICE_ACTIONS_STOLEN_LEN,
                on_execute_choice_actions as *const (),
            )?;
        }
    }
    // SAFETY: staged spans verified above; `init` serialized by Modloader.
    unsafe { session.install_permanently() }.map_err(|error| error.to_string())?;

    if install_event_hooks {
        for (rva, label) in [
            (PROFILE_LOAD_RVA, "Profile_Load"),
            (PROFILE_RESET_FOR_NEW_GAME_RVA, "Profile_ResetForNewGame"),
        ] {
            // SAFETY: isolated optional reset hooks; failure logged and non-fatal because armed
            // events are also guarded by `(location, node_id, city_name)` matching.
            if let Err(error) = unsafe {
                install_isolated_entry_hook(
                    base,
                    rva,
                    PROFILE_HOOK_STOLEN_LEN,
                    on_campaign_reset as *const (),
                    label,
                )
            } {
                log::warn!("hf_events: {error}; armed events remain identity-guarded");
            }
        }
    }

    if has_dev_test {
        // SAFETY: isolated dev-only `SomethingInputTask` detour; failure disables only hotkey.
        match unsafe {
            install_isolated_entry_hook(
                base,
                INPUT_TASK_RVA,
                INPUT_TASK_STOLEN_LEN,
                on_input_task as *const (),
                "SomethingInputTask dev tick",
            )
        } {
            Ok(()) => log::info!("hf_events: dev test_event hotkey listener installed"),
            Err(error) => log::warn!(
                "hf_events: dev test_event hotkey unavailable ({error}); API calls still work"
            ),
        }
    }

    Ok(())
}

/// # Safety
/// Called from the installed call-site bridge on the game thread with `RCX` (`&PENDING_EVENT`)
/// and `RDX` (comparison C string); returns comparison result in `AL`.
unsafe extern "C" fn on_city_event_compare(pending: usize, needle: usize) -> u8 {
    let base = super::game_base();
    if base == 0 {
        return 0;
    }
    // SAFETY: original callee replaced at `EVENT_COMPARE_CALL_RVA` (`stringCompLengthAndContent`).
    let compare: unsafe extern "C" fn(usize, usize) -> u8 =
        unsafe { std::mem::transmute(base + STRING_COMPARE_RVA) };
    let outcome = catch_unwind(AssertUnwindSafe(|| unsafe {
        state::try_select_pack_arrival(base, pending);
        compare(pending, needle)
    }));
    match outcome {
        Ok(result) => result,
        Err(_) => {
            log::error!("hf_events: caught a panic while selecting a city event");
            0
        }
    }
}

/// # Safety
/// Called from the installed entry detour with `RCX` action string pointer.
unsafe extern "C" fn on_execute_choice_actions(actions: usize, _context: usize) {
    let base = super::game_base();
    if base == 0 {
        return;
    }
    if catch_unwind(AssertUnwindSafe(|| unsafe {
        actions::handle_action_tokens(base, actions);
    }))
    .is_err()
    {
        log::error!("hf_events: caught a panic while running pack dialogue actions");
    }
}

/// # Safety
/// Entry detour callback on `Profile_Load` / `Profile_ResetForNewGame`; takes no arguments and
/// ignores caller registers (all preserved by `CallBridge`).
unsafe extern "C" fn on_campaign_reset() {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        state::clear_event_state("campaign load/new game hook");
    }));
}

/// # Safety
/// Entry detour callback on `SomethingInputTask` on the game thread (no arguments).
unsafe extern "C" fn on_input_task() {
    let base = super::game_base();
    if base == 0 {
        return;
    }
    if catch_unwind(AssertUnwindSafe(|| unsafe {
        state::dev_tick(base);
    }))
    .is_err()
        && !LOGGED_DEV_PANIC.swap(true, Ordering::Relaxed)
    {
        log::error!("hf_events: caught a panic in dev input tick (further panics suppressed)");
    }
}
