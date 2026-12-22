# Runtime DLL: Dialogue-Table Injection, Event Dispatch & Code-Mod ABI

Target: **Steam 1.163** · Crate version: **0.12.0**

Facts marked *verified* come from static analysis of the Steam 1.163 program in Ghidra and/or verified mod behavior; in-game validation of the 0.12.0 changes is handled by the maintainer.

The compiler (`hf-events`) compiles source packs under `<HighFleet>/Modloader/events/<pack>/`. This document describes how the Modloader DLL (`hf_events_v0.12.0.dll`) publishes those entries into the game's in-memory dialogue table, dispatches events, and exports a C ABI to other Modloader DLLs — all without editing `Data/Dialogs/*.seria_enc`.

---

## 1. The dialogue table target

| Item | Value |
|---|---|
| Table object | embedded `HashMap` at `0x143a1c3a0` (the object itself, not a pointer) |
| Insert / overwrite | `Dialogue_RegisterStringInGlobalTable` `0x140225240` |
| Clear | `0x140191b90` (generic `HashMap` clear; the decompiler mislabels it `free`) |
| Table loader | `LoadDialogue` `0x1402253a0` |
| Lookup | `Gui_LookupStringByKey` `0x1401ae090` (copies the value out) |
| Hash | FNV-1a 64 (`0xcbf29ce484222325`, prime `0x100000001b3`) |
| `coreLanguage` | `0x1403c0e1c` (`1` = Russian, `2` = English) |

*Verified:* the table is cleared at the start of every `LoadDialogue`, and `LoadDialogue` runs at startup (`PrepareMainLoop` `0x1401ad5a0`) and on the Options language toggle (`!ClickFunc` `0x14012f120`). The Modloader creates its loader thread before `WinMain`, so a mod's `init()` can finish **after** startup `LoadDialogue` has already run. Hooking `LoadDialogue` alone therefore misses the first load; hooking the table's write and lookup functions instead survives both late `init` and language toggles.

---

## 2. Entry ABI (verified)

A table cell is `0x50` bytes:

| Offset | Size | Field |
|---|---|---|
| `+0x00` | 0x10 | hash-map header (`next`, `prev`) |
| `+0x10` | 0x20 | `EscadraName key` |
| `+0x30` | 0x20 | `EscadraString value` |

Both string types are `{ char buf[16]; u64 length; u64 maxLength }` (`0x20` bytes). `maxLength > 0xf` means `buf` holds a heap pointer; otherwise the first 16 bytes are read inline.

`Dialogue_RegisterStringInGlobalTable` takes a pointer to one `EscadraString` holding `"KEY\tVALUE"`:
1. copies the input into a local `EscadraString`,
2. splits it at the **first tab** (`0x1400a39e0`),
3. looks the key up (`CopyEscadraName` `0x1401a1c00`) and creates a cell if absent, and
4. assigns the value into `cell+0x30` (overwriting an existing value in place and keeping the cell).

*Consequences:*
- **It only reads the caller's string buffer** (at most zeroing a length field on its copied/caller struct — we pass a fresh stack `BorrowedRow` per record). It never frees caller memory.
- **Re-registering a key overwrites its value in place.** This is how pack vanilla answer patches publish over the stock rows and how dev hot reload refreshes pack rows.
- **Borrowed pointer-mode struct:** we pass `{ ptr, 0, length, max_length = max(length, 0x10) }`. Because `max_length >= 0x10` (`> 0xf`), the game always reads through `ptr` rather than the inline union — even for records shorter than 16 bytes. Buffers are NUL-terminated owned `Vec<u8>`s kept alive for process lifetime in `STAGED` (launch rows) or on the stack frame during a synchronous dev reload call. Nothing native is freed by Rust.

---

## 3. Installed hooks and staging pipeline

### Hooks (v0.12.0)

| Target | Address / RVA | Stolen span / bridge | Installed when |
|---|---|---|---|
| `Dialogue_RegisterStringInGlobalTable` (`0x140225240`) | RVA `0x225240` | 7 bytes (`SUB RSP, 0x88`) entry detour → `on_register` | Core hooks (`runtime::install`) |
| `Gui_LookupStringByKey` (`0x1401ae090`) | RVA `0x1ae090` | 6 bytes (`PUSH RBX; PUSH RBP; PUSH RDI; PUSH R13`) entry detour → `on_lookup` | Core hooks |
| Pending-event `stringCompLengthAndContent(&PENDING_EVENT, "EVENT_DISASTER")` call in `Screen_UpdateLevelSeria` | call RVA `0x2bc589` (`0x1402bc589`) | 5-byte call replacement (`patch_call`); callback `on_city_event_compare` returns original comparison in `RAX` (`KeepReturn::Rax`) | Events staged (`events` non-empty) |
| `Dialog_ExecuteChoiceActions` (`0x1400b1440`) | RVA `0xb1440` | 5 bytes (`MOV [RSP+0x18], RBX`) entry detour → `on_execute_choice_actions` | Events staged |
| `Profile_Load` (`0x140293f90`, called by `Scene_LoadMapSeria`) | RVA `0x293f90` | 15 bytes (`MOV [RSP+0x10],RBX; MOV [RSP+0x18],RSI; MOV [RSP+0x20],RDI`) entry detour → `on_campaign_reset` | Events staged; **own `PatchSession`** |
| `Profile_ResetForNewGame` / `saveEventsToProfile?` (`0x1402a37c0`; also called on exit-to-hall / difficulty change) | RVA `0x2a37c0` | 15 bytes (same prologue) entry detour → `on_campaign_reset` | Events staged; **own `PatchSession`** |
| `SomethingInputTask` (`0x14018dbf0`, per-frame game-thread input poll) | RVA `0x18dbf0` | 11 bytes (`MOV RAX,RSP; MOV [RAX+8],RBX; MOV [RAX+0x10],RSI`) entry detour → `on_input_task` | **Only when `test_event` is configured**; **own `PatchSession`** |

Policy and containment notes:

- **No hook-byte checks:** Modloader already verifies the executable is byte-identical to Steam 1.163, and Modloader's shared Patchy registry resolves cross-mod conflicts/chaining universally (workspace `AGENTS.md` rule). Stolen spans are whole position-independent instructions (no RIP-relative operands) replayed verbatim by Patchy before resuming at `site + len`.
- **Isolated optional hook sessions:** core dialogue/event hooks install in one `PatchSession` (if this fails, `init` fails and `GAME_BASE` is reset to `0` so no `hf_events_v*` export returns non-null). Campaign-reset hooks and the dev input-tick hook each install in their **own** `PatchSession`; if one fails (for example a site conflict), a warning is logged and core features keep working.
- **Register preservation:** `CallBridge` saves and restores `RAX, RCX, RDX, R8, R9, R10, R11` and XMM registers (`KeepReturn::Neither` restores all GPRs, so incoming function arguments in `RCX` etc. are untouched; `on_city_event_compare` uses `KeepReturn::Rax` to return the comparison result). All entry bridges use `StackAlignment::Offset8` with `FlagPolicy::Preserve`.
- **Panic containment:** every `extern "C"` hook callback (`on_register`, `on_lookup`, `on_city_event_compare`, `on_execute_choice_actions`, `on_campaign_reset`, `on_input_task`) and every C ABI function wraps its body in `catch_unwind`, so Rust never unwinds into HighFleet. `on_lookup` and `on_input_task` log a panic only once to avoid log storms on repeated frames. `version` and `init` also catch panics and fail closed (`false`).

### Two-phase multi-pack staging (`staging.rs` + `modloader.rs`)

1. **Phase 1 — compile packs in isolation:** enumerate `<game>/Modloader/events/*/pack.toml`, run `compile_source_pack` per pack with its own `Diagnostics`. Compiler warnings (including deprecation, trigger, fallback, and unimplemented-attribute warnings) are logged with `log::warn!` at launch — so **compile-time warnings are also runtime load-time warnings**. A pack with errors is logged via `log::error!` with all rendered diagnostics and contributes nothing.
2. **Ordering:** `order_packs` runs Kahn's topological sort on `load_after` dependencies among installed packs (ignoring `load_after` entries for packs that are not installed). Ties break by `pack.id`; cycles break deterministically by `pack.id` with a warning.
3. **Phase 2 — workspace composition (`compose_workspace`):**
   - Reads `english.seria_enc` and `russian.seria_enc` **at most once per launch** (instead of once per pack).
   - Rejects duplicate `pack.toml` `id`s (all folders sharing that `id` are skipped).
   - Checks cross-pack custom key collisions (all generated keys across all declared languages, including `HELLO_HFE_*` greeting keys) and collisions against both stock vanilla tables. A colliding pack is **skipped whole**; previously accepted packs and other candidates are unaffected.
   - Composes `vanilla-patches.toml` **once** across all accepted packs in load order via `compose_isolated`:
     - `replace_answer` checks `expect_target` against each target language's own stock row and rejects slot collisions within that language. If a vanilla key has a conflict (same slot edited twice, failed `expect_target`, >3 answers), only that vanilla key is skipped (left stock) with an error log; other keys from the same packs still apply.
     - `append_answer` from multiple packs to the same key composes together in load order (subject to the 3-answer maximum).
     - Only keys actually modified in a given language are emitted for that language's table — stock rows untouched by a language's patches are never re-registered over other mods' runtime edits.
   - Packs declaring a single language have their primary-locale rows also staged for the other game language **when encodable** in that code page (so an `en` pack also works in a Russian game with English text). If fallback encoding is impossible (Cyrillic `ru` text into cp1252), only that undeclared language's rows are omitted with a warning — the pack's declared rows still stage.

### Runtime code layout (`src/runtime/`)

`runtime.rs` is split into `runtime/mod.rs` (facade/config/game dir), `memory.rs` (`VirtualQuery` `readable_span`/`writable_span`, bounded `read_cstr_bounded`, `GameString`/`BorrowedRow`, scalar read/write helpers that each validate their span), `hooks.rs` (detours, injection, media mounting), `actions.rs` (`HFE_*`/`NO_REFUEL` action tokens and city effects), `state.rs` (armed/active queue, `city_arrival` pool, campaign-reset handling, dev hotkey/reload), and `api.rs` (`hf_events_v1`/`v2`/`v3` exports with `catch_unwind` and compile-time layout assertions).

---

## 4. City event lifecycle: armed queue, `city_arrival` pool, and campaign reset

### Seams

- `PENDING_EVENT` global is at `0x143c2ba0` (RVA `0x3c2ba0`). At `0x1402bc589`, `Screen_UpdateLevelSeria` compares `PENDING_EVENT` against `"EVENT_DISASTER"` **after** the native city-event selector block, and this instruction also runs when the selector was skipped (already-visited cities, Tarkhan cities, fixed-event paths). The bridge runs once per landing pass before the display step, which opens `PENDING_EVENT + "_1"`.
- To open a pack event on that landing, `swap_pending_to_pack` saves the current `PENDING_EVENT` bytes into `active.native_base` and writes the event's `base_key` (`HFE_..._<NS>_<EVENT>`) into `PENDING_EVENT` via `CopyString`, then mounts pack media.
- `continue_native_event` (`HFE_CONTINUE_NATIVE_EVENT` token) takes `active.native_base` and writes it back to `PENDING_EVENT`, letting the normal pending-event display open the native city event after the pack event.

### Priority order on a landing

1. **Armed external events (`schedule_city_event`):** checked first. An entry matches only if:
   - `armed.location == CURRENT_LOCATION` **and**
   - `armed.node_id == *(Location+0x78)` (`Node.m_id`, `i64`) **and**
   - `armed.city_name` equals the `EscadraString` at `Location+0xc8` (`Node.name`, e.g. `"KHIVA"`, verified by `Profile_FindLocationByName` `0x140292ce0`).

   The matching entry is removed from `armed` before swapping `PENDING_EVENT` (so it cannot re-fire if the comparison is reached again), and pushed back only if `write_game_string` failed.
2. **`on: city_arrival` pool roll:** if no armed entry matched, the runtime draws one event from `trigger == "city_arrival"` with `weight > 0` proportional to `weight` (skipping zero-weight events), guarded by `(location, campaign_hour_clock_bits)` (`hourCount_` `0x143a119c8`) so a single landing cannot draw twice. `weight` defaults to `10`.

### Anti-stale-pointer / campaign-reset protections (H2)

`Location` inherits `Mark` (`0x248` bytes) which inherits `Node` (`0x128` bytes) — verified via Ghidra structs and `Profile_FindLocationByName` / `Location_DisplayNameOnUI` (`0x1400f3b20`). An armed event stores `(location, node_id, city_name)` captured from a page-validated `0x2a8`-byte `Location` span at scheduling time. `armed` and `active` are cleared:

- at entry of `Profile_Load` (`0x140293f90`, save load),
- at entry of `Profile_ResetForNewGame` (`0x1402a37c0`, called on new game, difficulty rebuild, and exit to hall — clearing transient armed events on all of those callers is intentional and safe; unlike Tarkhan NPC insertion, clearing Rust state is never a save mutation),
- whenever `ProfileListStart[0]` (`0x147fc68b8` vector slot 0, read via scalar loads without calling the heap-allocating `Get_Profile_`) changes pointer to another non-null value (checked at arrival compare and periodically in dev tick),
- on explicit `clear_scheduled_events()` (`hf_events_v3`).

### Trigger matching (`schedule_city_event(location, trigger)`)

- Exact match: `event.trigger == trigger`.
- Bare suffix match: when `trigger` (the caller's string) contains no `:` and `event.trigger` is `ns:bare`, the event also matches `bare == trigger`.
  - Therefore CCU's existing `schedule_city_event(location, "shelling_retaliation")` matches all three spellings: `on: shelling_retaliation`, `on: custom("shelling_retaliation")` (`custom:shelling_retaliation`), and `on: ccu:shelling_retaliation`.
- Candidates are weighted by `weight.max(1)` (preserving v1/v2 behavior where explicit scheduling ignores `weight: 0`; `weight: 0` disables **auto** `city_arrival` rolling only).
- Scheduling the same `trigger` for the same city identity again replaces the previous armed entry instead of stacking duplicates.

### `city_arrival` / `max_fires` / `cooldown_days` honesty

`city_arrival` now auto-rolls at runtime, but `max_fires` and `cooldown_days` remain **metadata-only and unenforced**. Both the compiler (`event-attribute-unimplemented`) and the Modloader startup log warn loudly whenever they appear. `campaign_start` and `intercom` emit `event-trigger-unimplemented` warnings and never auto-fire; external triggers emit `event-trigger-external` warnings.

---

## 5. What is still open

| Item | Current state |
|---|---|
| `campaign_start` / `intercom` auto-dispatch | Planned; runtime warns `event-trigger-unimplemented` and never auto-fires them. |
| `max_fires` / `cooldown_days` enforcement | Planned; metadata only, warns `event-attribute-unimplemented` at compile and launch. |
| Save-persistent fire counts / cooldowns | Planned (no custom serialization into `profile.seria` yet). |
| `vanilla-patches` vs non-`hf_events` mods editing the same key in memory | `hf_events` composes its own packs together at launch from stock `Data/Dialogs` tables and publishes on string lookup. A non-`hf_events` mod that writes the same dialogue key at runtime can still overwrite it (or be overwritten on next re-injection). |
| Direct table readers bypassing `Gui_LookupStringByKey` | Unverified; injector publishes on lookup, not on arbitrary raw hash-map scans. |
| Native Tarkhan NPC creation / pier spawn / bar icons | Not implemented (host compilation and greeting rows only). |
| `CALL`/`RETURN`, `splice_before`/`after`, signal pub/sub | Not implemented (design proposals only). |

---

## 6. Code-mod API: city effects and scheduled pack events

All three exports return `NULL` while `hf_events` is disabled (`enabled = false` in `Modloader/config/hf_events.toml`, missing/invalid config, or failed `version("Steam 1.163")`) and after a failed core hook installation. All function pointers are `extern "C"` (Windows x64 on Steam), catch panics internally, and must be called on the game thread (`clear_scheduled_events` touches only Rust mutex state and is thread-safe, though game-thread use is recommended for deterministic ordering).

Strings passed to them must be NUL-terminated and remain alive for the duration of the call. `hf_events` reads them with bounded page-checked byte loops (`64` bytes for `effect`, `129` for `trigger`, `256` for `event_name`) rather than unbounded `CStr::from_ptr`.

### 6.1 C ABI layouts (x86_64, `#[repr(C)]`)

`hf_events_v1() -> *const EventsApiV1` — **unchanged, 16 bytes, align 8:**

| Offset | Field | Type |
|---|---|---|
| `+0` | `apply_city_effect` | `unsafe extern "C" fn(usize, *const c_char) -> u8` |
| `+8` | `schedule_city_event` | `unsafe extern "C" fn(usize, *const c_char) -> u8` |

`hf_events_v2() -> *const EventsApi` — **unchanged, 24 bytes, align 8** (CCU's existing hand-mirrored struct is byte-identical):

| Offset | Field | Type |
|---|---|---|
| `+0` | `apply_city_effect` | `unsafe extern "C" fn(usize, *const c_char) -> u8` |
| `+8` | `schedule_city_event` | `unsafe extern "C" fn(usize, *const c_char) -> u8` |
| `+16` | `show_event` | `unsafe extern "C" fn(*const c_char) -> u8` |

`hf_events_v3() -> *const EventsApiV3` — **new additive contract, `abi_version == 3`, `struct_size == 40` (`0x28`) on x86_64:**

| Offset | Field | Type | Meaning |
|---|---|---|---|
| `+0` | `abi_version` | `u32` | Always `3` (`EVENTS_API_ABI_VERSION_V3`). Major contract version of this struct layout. |
| `+4` | `struct_size` | `u32` | `size_of::<EventsApiV3>()` = `40`. Lets consumers validate byte span before dereferencing fields (and allows compatible tail extensions with a bumped `abi_version` or same-version `struct_size` growth). |
| `+8` | `apply_city_effect` | `unsafe extern "C" fn(usize, *const c_char) -> u8` | Same behavior as v1/v2. |
| `+16` | `schedule_city_event` | `unsafe extern "C" fn(usize, *const c_char) -> u8` | Same signature as v1/v2, with `node_id`/`city_name` arming and namespaced trigger matching. |
| `+24` | `show_event` | `unsafe extern "C" fn(*const c_char) -> u8` | Same behavior as v2. |
| `+32` | `clear_scheduled_events` | `unsafe extern "C" fn()` | New: clears **all** mods' armed events and stored `active` resume override. No game memory writes, never unwinds. Global reset: prefer relying on automatic campaign-reset clearing rather than calling this routinely from one consumer (it would also clear other consumers' reservations). |

All offsets and total sizes are compile-time asserted in `src/runtime/api.rs` via `offset_of!` and `size_of` assertions.

### 6.2 Recommended consumer handshake (CCU / other mods)

1. **Cache resolution state; do not re-enumerate modules every tick.** Resolve once (lazily on first use on the game thread after mod load). Cache one of `V3(&'static EventsApiV3)` / `V2(&'static EventsApi)` / `V1(&'static EventsApiV1)` / `Unavailable`. If `Unavailable`, do not re-run `K32EnumProcessModules`/`GetProcAddress` and do not log a warning on every call — cache `Unavailable` permanently once mods are loaded (or retry at most on a long timer, e.g. 60 s, with warning logged once per state transition).
2. **Try `hf_events_v3` first:**
   - Call `hf_events_v3()`. If it returns null, fall through to step 3.
   - Before forming `&EventsApiV3`, read `abi_version` (`u32` at byte offset `0`) and `struct_size` (`u32` at byte offset `4`) via raw pointer reads (`ptr::read_unaligned`) after validating at least 8 readable bytes (or non-null pointer from Modloader's own loaded module export — still read raw fields before `&T`).
   - Accept only `abi_version == 3`.
   - Require `struct_size` to cover each field you call:
     - `apply_city_effect`: `struct_size >= 16`
     - `schedule_city_event`: `struct_size >= 24`
     - `show_event`: `struct_size >= 32`
     - `clear_scheduled_events`: `struct_size >= 40`
3. **Fallback to `hf_events_v2`:** resolve `hf_events_v2`; call it and null-check. Use the exact 24-byte three-pointer layout (`apply_city_effect`, `schedule_city_event`, `show_event`). Do not cache `Some` from a null pointer, and do not keep a `&'static EventsApi` to v3 or v2 if its header check failed.
4. **Fallback to `hf_events_v1`:** resolve `hf_events_v1`; call it and null-check. Only `apply_city_effect` and `schedule_city_event` exist in the 16-byte struct; `show_event` calls return `false` (log once, not every frame).
5. Modloader keeps loaded participant DLLs mapped for the process lifetime, so a `&'static` reference cached from a non-null validated export pointer remains valid for the process lifetime.

### 6.3 Function semantics

`apply_city_effect(location, effect)`:

| Effect | Behavior |
|---|---|
| `no_shipworks` / `NO_SHIPWORKS` | Clears `Location.shipworks` (`+0x27d`); if this is `CURRENT_LOCATION`, also destroys `LANDMODE_SHIPWORKS` |
| `no_supplies` / `NO_SUPPLIES` | Clears `Location.supplies` (`+0x27c`); if this is `CURRENT_LOCATION`, also destroys `HOUSE_SUPPLIES` |
| `no_repair` / `NO_REPAIR` | Zeroes `Location.repairCapacity` (`+0x278`) and clears `Location.shipworks` (`+0x27d`); removes `LANDMODE_SHIPWORKS` for the current city |
| `no_refuel` / `NO_REFUEL` | Zeroes both city fuel reserve (`+0x26c`) and granted pump stock (`+0x274`) |

Requires readable **and** writable `Location` span (`0x280` bytes); returns `1` only when the writes succeeded, else `0`.

`schedule_city_event(location, trigger)`: arms one weighted matching event for `(location, node_id, city_name)`. Returns `1` when armed, `0` if `hf_events` is not ready, no staged event matches `trigger`, `location` identity is unreadable, or `trigger` string is invalid/unreadable. An armed event replaces `PENDING_EVENT` on the next landing at that exact city (see §4), and its `continue_native_event` action resumes the native event selected for that landing.

`show_event(event_name)`: opens one staged event immediately via `Dialog_FormStrings` (`0x1400a1c70`, RVA `0xa1c70`), matching `<name>`, `<namespace>.<name>`, or `<pack_id>.<name>`. Returns `1` when shown, `0` when not found or allocation failed. **Caller must check map readiness and absence of a modal dialogue before calling** (`hf_events` does not silently overwrite an open native screen — `map_ready` gate below is used by the dev hotkey; CCU already checks its own `map_ready()` before calling `show_event`).

### 6.4 Runtime action tokens (`Dialog_ExecuteChoiceActions`)

Handled before the original action executor runs: `NO_REFUEL`, `HFE_BANNER=<dialogue key>`, `HFE_CONTINUE_NATIVE_EVENT`, `HFE_CITY_FUEL=<tonnes>`, `HFE_CITY_AMMO=<count>` (`<= i32::MAX`), `HFE_CITY_AMMO_DIV=<divisor>` (divisor validated via `i32::try_from` and `> 0`, arithmetic uses `checked_div`/`checked_sub` — M6 fix), `HFE_CITY_REPAIR_SCALE=<percent>`, `HFE_FLEET_PARTS=<delta>`, and `HFE_AMMO_GIFT=<label>:<count>`. Invalid/out-of-range tokens are logged and skipped without panicking.

---

## 7. Pack `media.res` mounting

Each staged pack with `media.res` has its game-relative script path staged in `PACK_MEDIA_SCRIPTS` and parsed into the live `Media` manager (`0x143a119e8`, `ResourceParser_ParseFile_` at RVA `0x17a620`) the first time a pack city event is selected or `show_event` runs. Parsing after `Init_HGE` avoids the worker-thread race with `MediaClassConstructor`; registered texture descriptors are created lazily on first draw. HGE's first-definition-wins rule keeps vanilla names ahead of pack additions. Texture paths must live under `Modloader/events/<pack>/tex/`, never `Media/Tex/*.png`.

The dev hot-reload path also mounts the reloaded pack's `media.res` once per session (deduped by relative path) if not already mounted by launch scripts.

---

## 8. Dev authoring loop (`hf-events new` + `test_event` hotkey)

### CLI scaffolding

`hf-events new <pack-dir> [--id <pack_id>] [--name <display name>] [--lang en|ru|en,ru]` creates a new pack directory from scratch (`pack.toml`, `events/main.hfd`, `loc/<lang>.toml`) using current v0.12 syntax (`when`, `roll`, `scripted_only` briefing). It **refuses to touch a non-empty directory**. Default language is `en` (single-language packs are first-class).

### Config keys (`Modloader/config/hf_events.toml`)

```toml
enabled = true
test_event = "my_pack.briefing"   # <name>, <namespace>.<name>, or <pack_id>.<name>
# test_hotkey_vk = 120            # optional Win32 VK (default 120 = VK_F9; 0 disables hotkey)
```

- Unknown keys in `hf_events.toml` are ignored (forward compatible). `enabled` defaults to `false` if omitted. Invalid TOML disables the mod with a warning.
- `SomethingInputTask` is hooked **only** when `test_event` is non-empty after trimming. On every frame `dev_tick` performs only an atomic counter increment, a `GetAsyncKeyState(vk)` check (plus a `ProfileListStart[0]` scalar read every 120 frames) — no allocation or file I/O until an actual key-down rising edge.
- The hotkey fires **only when the map is ready** (all `u8` globals page-checked via `VirtualQuery`):
  - `IS_IN_CAMPAIGN` (`0x147fc6fd0`, RVA `0x3fc6fd0`) != `0`
  - `MAP_DIALOGUE` (`0x147fc6fd2`, RVA `0x3fc6fd2`) == `0`
  - `IS_IN_COMBAT` (`0x147fc6fb7`, RVA `0x3fc6fb7`) == `0`
  - `MAP_DETACH` (`0x147fc6fd6`, RVA `0x3fc6fd6`) == `0`
  - `SCENE_LOAD_PENDING` (`0x143a11902`, RVA `0x3a11902`) == `0`
  (Same gate CCU uses before showing its `hf_events` notice; all five symbol addresses verified in Ghidra 1.163.)
- On a key-down edge with a ready map, `reload_and_show_test_event` runs synchronously on the game thread:
  1. Recompiles up to 64 source packs under `Modloader/events/` via `staging::compile_source_pack` (compile errors are logged in full so syntax errors are immediately visible in the Modloader log without restarting the game).
  2. Finds the matching event (`<namespace>.<name>` or `<pack_id>.<name>` preferred over bare `<name>`).
  3. Encodes that pack's dialogue entries for the active `coreLanguage` (falling back to pack primary-locale entries when that language is not declared) via the same `staging::record` encoder, and registers them through `Dialogue_RegisterStringInGlobalTable` inside an `INJECTING` guard that clears `NEEDS_INJECT` so the launch-row injector does not immediately overwrite them.
  4. Mounts that pack's `media.res` if not yet mounted.
  5. Calls `Dialog_FormStrings` on the freshly compiled `root_key` — so newly added labels/nodes are opened immediately, without restarting HighFleet.
  6. If no source pack matches, falls back to launch-staged metadata via `show_event`.

Caveats (documented for authors): dev hot reload updates dialogue strings and opens events, but does not mutate `EVENT_META` (launch-time metadata list for `schedule_city_event` triggers remains the launch set), does not apply hot-reloaded `vanilla-patches.toml` changes on other vanilla rows, and does not re-parse already-mounted `.res` resources (HGE first-definition-wins). Language switches re-run launch `inject()`.

---

## 9. In-game validation checklist

In-game validation is performed by the maintainer (agents must not launch HighFleet). Suggested smoke pass for 0.12.0:

1. Set `enabled = true` with `cruiser_artillery` installed in `Modloader/events/`; confirm log shows workspace staging, `hf_events_v1`/`v2`/`v3` non-null while `init` hooks succeed, and CCU's 1000-shell retaliation and `city_under_bombardment` notice still work.
2. Confirm two packs both appending to `INTERCOM_PETR_1` compose to both added answers in game.
3. Confirm an armed event scheduled in campaign A never fires in a loaded save/campaign B, and only fires on the matching city.
4. Confirm an `on: city_arrival` event rolls on landing and `max_fires` produces a loud warning in the Modloader log.
5. With `test_event` set, press F9 on the map, edit `loc/en.toml` text, press F9 again, and confirm updated text appears without restarting.
6. Toggle Options language and confirm pack rows re-inject on next string lookup.
