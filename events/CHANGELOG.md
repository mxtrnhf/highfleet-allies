## 0.12.0

Usability, multi-pack composition, runtime state safety, and public API readiness release
(audit findings H1/E6, H2, M4/E8, M6, E1–E8). Existing `hf_events_v1` and `hf_events_v2`
consumers and existing pack syntax keep working.

- **DSL ergonomics (E1):**
  - New choice gates, lowered identically to the same `<ANS>` tokens:
    `when trait.x >= N` (`PRECHECK`), `if trait.x >= N -> @ok else -> @fail` (`CHECK`), and
    `roll P% -> @ok else -> @fail` (`DICE`; `chance` also accepted). Happy path comes first,
    failure comes after `else`. Trait thresholds mean `>=` (at least N), never equality.
  - `require:`, `test:`, `dice:` (and optional `:` on them) and `=` in trait checks remain
    accepted throughout **0.12.x** with `deprecated-syntax` warnings and are scheduled for
    removal in **0.13.0**.
  - Choice `do:` always runs on button click before branching: new `choice-do-after-gate`
    warning when `do:` is written after `if`/`roll`/`test:`/`dice:`. Put click costs before
    the gate and success-only rewards in the target `@label`.
- **Automatic relay synthesis (E2):** two choices targeting the same success key with different
  failure labels no longer fail with `gate-conflict`. The compiler synthesizes a unique
  `HFE_..._RELAY_<k>` pass-through node (`<SCR=CONTINUE|...>` / `<SCR=EXIT>`) and its own
  `<pass>_FAIL` entry. `<target>_FAIL` derivation now also uses the literal `<ANS>` target token
  (`EXIT` for `stop`/`exit` choices).
- **Clearer choice/do attachment diagnostics (E4b):** `choice-without-speaker`,
  `choice-after-jump`, `do-without-node`, and `effects-on-choice-node` now explain flat sibling
  attachment and tell the author exactly where to move the statement/effects (choice `do:` vs
  target `@label`).
- **Two-phase multi-pack staging (`H1`, `E6`):**
  - `compile_source_pack` compiles each pack in isolation so a broken pack never blocks others.
  - `order_packs` applies `pack.toml` `load_after` topological order (ties by `pack.id`, optional
    missing dependencies ignored, cycles warned and broken deterministically). Self and empty
    `load_after` entries warn and are ignored.
  - `compose_workspace` runs cross-pack custom/vanilla key checks and composes all
    `vanilla-patches.toml` once across all accepted packs. Stock `english.seria_enc` and
    `russian.seria_enc` are read at most once per launch instead of once per pack.
  - Cross-pack `append_answer` to the same vanilla key now composes in load order. Cross-pack
    custom-key collisions skip only the colliding packs; a conflicting vanilla key (same slot,
    failed `expect_target`, >3 answers) leaves only that stock row untouched while other patches
    from the same packs still apply. Duplicate `pack.toml` `id` folders are skipped with an error.
- **Single-language packs and locale fallback (E4):**
  - `en`-only or `ru`-only packs work for `.hfd`, `vanilla-patches.toml`, and `tarkhans.toml`
    (previously hard-errored). Languages other than `en`/`ru` now fail early with
    `pack-language-unsupported` (no code page encoder exists for them).
  - Primary locale is `en` when declared, otherwise the first declared language. Missing
    secondary-locale `$key` and Tarkhan/vanilla-patch labels fall back to primary text with a
    `loc-fallback` warning (`docs/architecture.md`'s documented fallback, now implemented).
    `loc-unresolved` is reserved for keys missing from the primary locale.
  - Undeclared game-language pack rows fall back to primary-locale rows when encodable in that
    table's code page (`loc-language-fallback` warning). Cyrillic `ru` text cannot encode into
    the `en` cp1252 table: such fallback rows are omitted for `en` sessions (declared `ru` rows
    still stage), and vanilla patch labels that do not encode leave that language's stock row
    untouched (`vanilla-patch-language-skip`). Each language's `replace_answer` is checked
    against its own stock row; untouched vanilla rows are never re-registered.
- **Honest triggers and metadata (E3) + custom/namespaced triggers (E7):**
  - `on: city_arrival` now auto-rolls on city landing (after armed external events) via a
    weighted draw among `city_arrival` events with `weight > 0` (`weight: 0` opts out of
    auto-roll), guarded against duplicate draws on the same landing/hour.
  - Loud `event-attribute-unimplemented` warnings on `max_fires` and `cooldown_days` (metadata
    only, not enforced or saved), `event-trigger-unimplemented` on `campaign_start` and
    `intercom` (not auto-dispatched), and `event-trigger-external` on external triggers (only
    dispatched by an external `schedule_city_event` call or `show_event`).
  - External triggers no longer need hardcoding in `compiler.rs`: `on: custom("foo")` (stored
    as `custom:foo`) and namespaced `on: <mod>:<trigger>` (or quoted `"<mod>:<trigger>"`) are
    supported for any mod. `schedule_city_event` matches exact trigger strings or a bare
    trigger call (`"foo"`) against namespaced suffixes (`custom:foo`, `ccu:foo`). Legacy bare
    `shelling_retaliation` and other bare names remain supported for backward compatibility;
    malformed trigger strings fail with `event-trigger-invalid`.
- **Authoring loop support (E5):**
  - New CLI command: `hf-events new <dir> [--id <id>] [--name <name>] [--lang en|ru|en,ru]`
    scaffolds a ready-to-compile pack without touching non-empty directories.
  - `Modloader/config/hf_events.toml` accepts optional `test_event = "<name|ns.name|pack_id.name>"`
    and `test_hotkey_vk = <1..255>` (default `120` = F9; `0` disables). When `test_event` is set
    (and the isolated `SomethingInputTask` hook installs), pressing the hotkey on the strategic
    map with no dialogue open recompiles source packs, refreshes the matching pack's live rows
    via `Dialogue_RegisterStringInGlobalTable`, mounts its `media.res` if needed, and opens the
    freshly compiled root via `Dialog_FormStrings`. Config unknown keys are now tolerated.
- **Runtime separation and state safety (`E8`, `H2`, `M6`, `M4`):**
  - Split `src/runtime.rs` into `src/runtime/` (`memory`, `hooks`, `actions`, `state`, `api`).
  - Armed city events store and verify `(location, node_id at Location+0x78, city_name at
    Location+0xc8)` and `schedule_city_event` requires a readable location identity. `armed`
    and `active` clear on `Profile_Load` and `Profile_ResetForNewGame` detours (installed in
    their own `PatchSession`s), on active `ProfileListStart[0]` pointer change, or on demand.
  - External C strings are read via bounded page-checked reads instead of unbounded
    `CStr::from_ptr`; all scalar writes validate writability; city ammo divide uses
    `i32::try_from(divisor).filter(|&d| d > 0)` and checked arithmetic (no `u32 as i32` wrap).
  - Per workspace policy, removed hook-byte equality gates and rely on shared Patchy conflict
    handling. Optional hooks install in separate `PatchSession`s so a conflict cannot break
    core hooks. All exports, detours, `version`, and `init` catch panics. Failed core `install`
    resets `GAME_BASE` to `0` so `hf_events_v*` return null. Borrowed rows now force
    `max_length >= 0x10` so sub-16-byte records also use pointer mode.
  - `hf_events_v1` (16 bytes) and `hf_events_v2` (24 bytes) exports and layouts are **unchanged**
    (compile-time offset/size assertions added). Added additive `hf_events_v3()` returning
    `*const EventsApiV3` with `abi_version = 3` (`u32` at `+0`), `struct_size = 40` (`u32` at
    `+4` on x86_64), `apply_city_effect` (`+8`), `schedule_city_event` (`+16`), `show_event`
    (`+24`), and `clear_scheduled_events` (`+32`). Consumer handshake and v3→v2→v1 fallback +
    negative-caching guidance documented in `docs/runtime.md` §6.
- **Examples, config, and docs:** updated `examples/corsair_tales` to the new syntax (without
  unenforced `max_fires`/`cooldown_days`), updated `config/hf_events.toml` preset, rewrote
  README's **Implemented vs. Planned** table, and updated `hfd-language.md`, `authoring.md`,
  `architecture.md` (clarifying shipped vs proposed), and `runtime.md`. The separate custom
  pre-0.12 HTML and PDF editions were not regenerated at release time and were later renamed
  `docs/OUTDATED_authoring.html` and `docs/OUTDATED_authoring.pdf` (still show pre-0.12 syntax).
  Only existing tests were run (no new tests added per policy); in-game validation is handled
  by the maintainer.

## 0.11.3

- `city_fuel = <tonnes>` now writes both the city reserve (`Location+0x26c`, used by the fuel
  slider and native `FUEL` action) and the pump stock (`Location+0x274`, drained by docked
  refueling, including `0`).
- Made the `modloader` feature default and updated the city fuel effect docs.
- Only mark pack media mounted after parsing finishes so a failed parse can retry.

## 0.11.2

- Fixed the release build to enable the `modloader` feature (the 0.11.1 DLL was built without
  its `version`, `init`, logger and runtime exports, so Modloader skipped it and the game kept
  showing the native city event).

## 0.11.1

- City-arrival event replacement now runs at the pending-event comparison call
  (`0x1402bc589`) instead of inside `Profile_SelectNextEventName`. Native event selection is
  skipped for already-visited cities, Tarkhan cities, and fixed-event paths, so armed events
  now appear on landing in those cases too.
- Pack `media.res` files are now mounted lazily at first event display through
  `ParseResourceFile_` on the live `Media` manager (`0x143a119e8`), instead of racing the
  `MediaClassConstructor` startup hook on the Modloader worker thread. Pack media scripts are
  staged with game-relative paths.

## 0.11.0

- Added generic campaign-state `.hfd` effects handled by the `Dialog_ExecuteChoiceActions` hook:
  - `city_fuel = <tonnes>` sets `Location.fuel` (`+0x26c`, internal units = tonnes x 1000); zero also clears `Location.fuelGranted` (`+0x274`).
  - `city_ammo = <count>` and `city_ammo /= <divisor>` rewrite every entry in the city's native `Location.items` list through `AddAmmoToLocation`, removing entries that drop to zero.
  - `city_repair_scale(<percent>)` scales `Location.repairCapacity`, every live landing-pad `logic_i1` bonus in `somethingBodyArray_`, and landed player ships' `m_repair_bonus`.
  - `fleet_parts += <n>` adjusts the player fleet's `m_spare_parts` (`Escadra+0x478`).
  - `ammo_gift("<label>", <count>)` grants a random priced ammo record with matching `milimeterage` to the profile (`Profile_AdjustItemCount`).
- `no_refuel` and the `no_refuel` city API effect now zero both the city fuel reserve (`+0x26c`) and granted pump stock (`+0x274`).
- Added `media.res` mounting: at startup each staged pack's `media.res` is parsed after vanilla `Media/media.res` through a `MediaClassConstructor` call-site bridge, so pack textures and animations load with the game's normal resource pipeline and without editing vanilla files or `Media/Tex/*.png`.
- Updated `.hfd` grammar (`/=` operator, new effect forms) and authoring/runtime docs.

## 0.10.2

- Lower `choice … -> stop` and `choice … -> exit` directly to the native `<ANS=…|EXIT>` answer token instead of synthesizing an empty `<SCR=STOP>`/`<SCR=EXIT>` relay node. Terminal answers now close the dialogue cleanly with no blank page to click through.

# 0.10.1

- Export `hf_events_v2` with `show_event(event_name)` so code mods can open a staged `scripted_only` pack event immediately on the live campaign map. The event is found by `<name>`, `<namespace>.<name>`, or `<pack_id>.<name>`, its root dialogue key is built with the game's `CopyString`, and `Dialog_FormStrings` displays it. `hf_events_v1` keeps its original two-field ABI for existing consumers.

# 0.10.0

- Added file-driven city-arrival event dispatch. Packs can declare events with `on: shelling_retaliation`; `hf_events_v1()->schedule_city_event(location, trigger)` arms one weighted-random matching event for the target city. On landing, `hf_events` replaces the event selected by `Profile_SelectNextEventName`, shows the pack event first, and `continue_native_event` resumes the originally selected native city event, if any.
- Added `.hfd` effects `no_refuel`, `banner($loc.key)` and `continue_native_event`. `banner` compiles a localized result label into a pack dialogue row and shows it through the native `Gui_CreateMessagePanel`; `no_refuel` zeroes the current city's native fuel stock (`Location+0x274`) so docked refueling and fuel purchases stop.
- Staged event metadata (`base_key`, `root_key`, `trigger`, `weight`) is now retained by the Modloader runtime instead of being dropped during pack compilation.
- Added `0x1402bc55b` (the `Profile_SelectNextEventName` call site) and `0x1400b1440` (`Dialog_ExecuteChoiceActions` entry) hooks, installed only when staged packs declare events.

## 0.9.0

- Added the native city-denial effects `no_shipworks` and `no_supplies` to the `.hfd` effect language (alongside the existing `no_repair`), lowering to the game's `NO_SHIPWORKS` / `NO_SUPPLIES` action tokens.
- Exported `hf_events_v1()->apply_city_effect(location, effect)` for other code mods. It applies the native city-service denial semantics to a live `Location` on the game thread; the current city's matching landing-hub button is removed too. Available whenever `hf_events.toml` enables the mod, even without event packs.
- Documented the Steam 1.163 native city-denial handlers and the absence of a native refuel-denial action (checked executable and English/Russian dialogue tables).

# Changelog

## 0.8.0

- Packs are now read as source from the game directory. The Modloader DLL
  compiles every `Modloader/events/<pack>/` itself — `pack.toml`, `events/*.hfd`,
  `loc/*.toml`, `vanilla-patches.toml` — against the game's own
  `Data/Dialogs/*.seria_enc`, so a modder edits text files in the game folder
  and restarts. There is no build output in the game directory any more and no
  workspace checkout is needed to change a line.
- A pack that does not compile is reported with all of its diagnostics in the
  Modloader log and skipped; it never contributes a partial row set.
- Added `hf-events stage <pack> --dialogs <Data/Dialogs>`, which runs the same
  staging code the DLL uses and prints the records the game will register.

## 0.7.1

- The runtime no longer hooks `LoadDialogue`. The Modloader loads mods on a
  worker thread, so the startup load could run before the detour was installed
  and no row was ever registered. It now hooks the table itself: every write
  through `Dialogue_RegisterStringInGlobalTable` re-arms the injector, and every
  read through `Gui_LookupStringByKey` publishes the staged rows before the
  original body runs.
- `packs/cruiser_artillery` now appends its answer to `INTERCOM_PETR_1`, so the
  question appears as the second button as soon as the intercom dialogue with
  Pyotr opens.

## 0.7.0

- The Modloader DLL now installs the runtime: both `CALL LoadDialogue` sites
  (`PrepareMainLoop` `0x1401ad95b`, `!ClickFunc` `0x140131b11`) are wrapped,
  and after every load the staged pack rows are registered through
  `Dialogue_RegisterStringInGlobalTable` for the language in `coreLanguage`.
  Packs are read from `Modloader/events/<pack>/build`; `enabled = true` in
  `Modloader/config/hf_events.toml` still gates the whole mod.
- `build --dialogs <Data/Dialogs>` composes a pack's vanilla answer patches
  against the stock tables and writes the finished rows to
  `vanilla/<language>.seria_enc`. Building a pack with `vanilla-patches.toml`
  without `--dialogs` is now an error instead of a silently unapplied patch.
- Vanilla rows whose answers carry no destination (such as `INTERCOM_PETR_2`)
  can now be patched; `replace_answer` still requires a destination to guard.
- Added `packs/cruiser_artillery`, the first pack intended for the runtime: a
  third answer on Pyotr's intercom screen that opens a pack-owned reply.

## 0.6.0

- Modloader startup is opt-in through `Modloader/config/hf_events.toml`.
  Missing, unreadable, or invalid config leaves the mod disabled.

## 0.5.0

- Added read-only Tarkhan preflight for the Modloader input layout: validate
  bilingual greeting rows, reject key collisions, and check the flagship file.
- Added the Windows Modloader entry points behind the `modloader` feature.
  They run preflight only, with no hooks or game-memory writes.

## 0.4.0

- Compile bilingual `tarkhans.toml` definitions for a pier encounter with a
  named flagship design and a pack-owned greeting. Build the `HELLO_<ID>_1`
  relay for both languages and verify it during `inspect`.
- Added Kazimir and a Custom Tarkhan authoring chapter. No native NPC
  registration, asset mounting, or save changes are implemented.

## 0.3.0

- Compile bilingual `vanilla-patches.toml` edits: change an existing answer label
  without changing its destination or effects, or add an answer that opens a
  pack-owned `scripted_only` scene.
- `preview` checks the combined edits against both vanilla language tables.
  It rejects conflicts, branch drift, and nodes that would exceed three answers.
- Added Pyotr’s ramming confrontation as the reference pack. Preview and build
  do not install changes in game.

## 0.2.0

- `build` records the declared languages in `events.json`. Use `inspect <build-dir>`
  to check that every fragment can be staged, every event root exists, and the
  dialogue keys match across languages. Rebuild older output before inspection.

## 0.1.0

- Initial host-side narrative compiler and dialogue table tools.
