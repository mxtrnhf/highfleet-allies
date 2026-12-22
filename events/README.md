# Highfleet-Events (`hf_events`) — Event & Dialogue Pack Extender

Version: **0.12.0** (`hf_events_v0.12.0.dll`) · Target game: **Steam 1.163** · Requires a Highfleet-Modloader build with the **shared Patchy service** (developed against `logdot/Highfleet-Modloader` tag `v4.2.0-preview.1`)

`hf_events` compiles declarative `.hfd` narrative packs into HighFleet's native dialogue table, without editing `Data/Dialogs/*.seria_enc` on disk or embedding a script interpreter. A pack is a plain source folder in `<HighFleet>/Modloader/events/<pack>/`: the Modloader DLL compiles it in memory at launch, merges all valid packs' `vanilla-patches.toml` edits, mounts pack `media.res` art on demand, and lets other Modloader DLLs (such as CCU in [`../ccu/`](../ccu)) open or schedule pack events through a small C ABI. This crate lives in the `highfleet-allies` repository as `events/`.

Start with the **[Authoring manual](docs/authoring.md)** ([current PDF](docs/authoring.pdf)). It is a step-by-step walkthrough built around the real **`cruiser_artillery`** pack rather than toy examples.

## Learn from `cruiser_artillery` (pack version 0.4.2)

In the Steam 1.163 install, `cruiser_artillery` lives at `<HighFleet>/Modloader/events/cruiser_artillery/` (`pack.toml` `version = "0.4.2"`). It adds five events in one bilingual (`en`/`ru`) pack:

| Event | `on:` trigger | Who opens it today | What the player sees |
|---|---|---|---|
| `artillery_briefing` | `scripted_only` | Vanilla patch: `append_answer` on `INTERCOM_PETR_1` adds button `$artillery.ask` ("Pyotr, remind me how to use cruiser artillery.") targeting this event | Pyotr (`say PETR center [shadow]`) replies "Of course, my Duke." (`$artillery.reply`) and stops (`-> stop`). Works without CCU. |
| `city_under_bombardment` | `scripted_only` | CCU calls `show_event("city_under_bombardment")` the first time a non-owner escadra's approach is held at the 20 km boundary of another escadra's active barrage (waits until the map is ready and no native dialogue is open) | Pyotr says "We cannot send the fleet into a city under bombardment." (`$bombardment.hold`), with one button ("Understood, we will wait until the artillery finishes.") that runs `-> exit`. |
| `fuel_depot_fire` | `shelling_retaliation` (`weight: 1`) | CCU calls `schedule_city_event(location, "shelling_retaliation")` after a barrage launches **1000 shells**; `hf_events` rolls 1 of the 3 matching events and fires it on next landing at that city | Custom `card` (`image=event_hfe_fuel_fire`, from `tex/card1.png`), 3 choices: rescue (`roll 80%`, fuel 10000 t or 5000 t + `moral -= 2`), confiscate (`roll 80%`, kindness/fear + fuel or zero city fuel), leave (`city_fuel = 0` + `banner($fuel_fire.no_fuel)`, banner `"NO REFUEL"` / `"НЕТ ЗАПРАВКИ"`). |
| `ruined_docks` | `shelling_retaliation` (`weight: 1`) | Same CCU `shelling_retaliation` dispatch (equal `weight: 1` → 1/3 share) | Custom card (`event_hfe_ruined_docks`, `tex/card2.png`); restore docks (`roll 80%`, `city_repair_scale(50)` vs `moral -= 2` + `no_repair`), scavenge (`fleet_parts += 150` on success vs `no_repair`), or leave (`no_repair`). |
| `ammo_depot_explosion` | `shelling_retaliation` (`weight: 1`) | Same CCU `shelling_retaliation` dispatch | Custom card (`event_hfe_ammo_depot`, `tex/card3.png`); rescue (`city_ammo /= 10` on success vs `city_ammo = 0` on fail), search shells (`ammo_gift("130mm", 50)` etc.), or leave (`city_ammo = 0`). |

The pack directory in the game folder is complete and shipped as source — nothing is pre-built and nothing is copied into `Data/Dialogs`:

```text
<HighFleet>/Modloader/events/cruiser_artillery/
  pack.toml
  vanilla-patches.toml
  media.res
  events/
    artillery.hfd
  loc/
    en.toml                     # windows-1252 table
    ru.toml                     # windows-1251 table
  tex/
    card1.png  card2.png  card3.png
```

External triggers **never self-fire**: without CCU (or another code mod calling `schedule_city_event` / `show_event`), `city_under_bombardment` and the three `shelling_retaliation` events only open via a manual link, `show_event`, or the dev `test_event` hotkey.

<a id="implemented-vs-planned"></a>

## Current Limitations

Read this table before authoring. Each row describes what v0.12.0 **actually does**, verified against `src/` — planned features are not shipped.

| Area | Current limit / exact behavior |
|---|---|
| Game & Modloader version | **Steam 1.163 only** (`version()` accepts only `"Steam 1.163"`). Requires a Modloader build exposing the shared Patchy service (`HfmPatchApiV1`, experimental `highfleet_mod_setup_patchy_v1`; built against tag `v4.2.0-preview.1`). All hooks use `patchy_host::PatchSession` — there is **no local Patchy fallback**, so older pre-Patchy Modloader v4 builds cannot install its hooks. Modloader handles hook-byte overlap/uniqueness; `hf_events` adds no hook-byte equality gates. |
| Disabled by default; config needs restart | `Modloader/config/hf_events.toml` is read **once** during `init()`. If the file is missing, unreadable, invalid TOML, or `enabled` is omitted/`false` (`enabled` defaults to `false`), the runtime does nothing (`hf_events_v*` exports return `NULL`). Changes to `enabled`, `test_event`, or `test_hotkey_vk` **require restarting HighFleet**. Keep only **one** loadable `hf_events_v*.dll` in `Modloader/mods/` (rename older ones to `.dll.bak...`). |
| Locales & code pages (`en`/`ru` only) | `languages` supports only `en` (`windows-1252`) and `ru` (`windows-1251`); anything else is `pack-language-unsupported`. Every language listed in `languages` needs `loc/<lang>.toml` (`loc-missing` error). Primary locale is `en` if declared, else first entry of `languages`. Missing secondary-locale keys fall back to primary text with `loc-fallback` warnings; a key missing from the primary locale is `loc-unresolved` (and missing patch/Tarkhan labels are compile errors). **Undeclared game language:** pack rows fall back to primary text only if encodable (`loc-language-fallback` warning). English/ASCII encodes in cp1251, so `en` fallback works in `ru`; **Cyrillic `ru` cannot encode into `en` cp1252**, so `en` fallback rows are **omitted** (`ru` rows still stage), and `en` vanilla patch rows are **left stock/untouched** (`vanilla-patch-language-skip` warning). Conversely, non-cp1252 characters in a *declared* locale are hard errors (`codepage-unmappable` / `vanilla-patch` error). |
| `city_arrival` is a basic weighted roller | `on: city_arrival` auto-rolls on city landing (pending-event comparison seam, after armed events). It draws **one** event from **all staged** `city_arrival` events with `weight > 0` proportional to `weight` (`weight` defaults to `10`; relative ratio, **not a % chance** — if the pool is non-empty, an arrival event is always drawn on each eligible landing, guarded once per `(location, hourCount_)`). `weight: 0` opts out of auto-roll. It replaces the native `PENDING_EVENT` for that landing; use `continue_native_event` in a choice/node `do:` to resume the saved native city event afterwards. |
| `max_fires` / `cooldown_days` not enforced or saved | Stored as metadata only (`events.json` / `CompiledEventMeta`). Never checked at runtime and never written to `profile.seria`. Setting either emits loud `event-attribute-unimplemented` warnings at `check` and launch. Events can repeat on later landings. |
| No auto-dispatch for `campaign_start` / `intercom` | Accepted as `on:` values, emit `event-trigger-unimplemented` warnings, and **never fire on their own**. Only open via `schedule_city_event`, `show_event`, `append_answer`, or `test_event`. For intercom buttons, use `vanilla-patches.toml` `append_answer` (as `cruiser_artillery` does). |
| External triggers never self-fire | `on: shelling_retaliation` (bare names), `on: custom("foo")` (stored as `custom:foo`), and `on: mymod:foo` emit `event-trigger-external` warnings. They run only when a code mod calls `schedule_city_event(location, trigger)` on the game thread, or when opened manually (`show_event`, `append_answer` if `scripted_only`, `test_event`). A bare `schedule_city_event(..., "foo")` matches `custom:foo` and `<mod>:foo` suffixes as well as exact `foo`. External `schedule_city_event` draws clamp weights to `max(1)`, so **`weight: 0` does NOT exclude an event from external scheduling** (it only opts out of `city_arrival` auto-roll). Re-scheduling the same trigger for the same city replaces the prior armed entry instead of stacking. |
| Transient event state — not a save-persistent quest system | `armed` (scheduled but not yet landed) and `active` (saved native `PENDING_EVENT` resume key) live only in Rust memory. They are cleared on `Profile_Load` (save load), `Profile_ResetForNewGame` (new game, difficulty rebuild, exit-to-hall callers), active profile pointer change (`ProfileListStart[0]`), or explicit `clear_scheduled_events()`. Nothing custom is serialized into `profile.seria`. Only vanilla profile triggers (`flag.X = n` → `<TRG=X\|n>`) persist natively. `flag.X += n` emits `TRG_ADD`, which appears in **no** vanilla row and warns `trigger-add-unverified`. |
| Declarative graph only — no Lua/scripts/expressions | `.hfd` compiles once to static `#KEY` dialogue graphs plus native tags. **No Lua/Python/JS**, no arbitrary native function calls, no variables, local arithmetic, loops, or general expressions. Conditions are trait thresholds (`trait >= N` only: `when` hides button via `PRECHECK_<T>=N`, `if` branches via `CHECK_<T>=N`) and `roll` (`DICE=N`, `1..99%`). Only implemented effects run: the native tags plus the `HFE_*`/`NO_REFUEL` tokens handled by the DLL's `Dialog_ExecuteChoiceActions` hook. `raw("...")` emits an unvalidated token list (only tokens the engine or `hf_events` hook actually understands do anything). |
| Choice, answer, and attachment rules | At most **3 choices** per node (`choice-too-many`); ≤1 `when` and ≤1 branch gate (`if` or `roll`, not both) per choice. **`choice` `do:` always runs on click before branching** (`choice-do-after-gate` warns if written after the gate). On a node with `choice` buttons, node-level `do:` is rejected (`effects-on-choice-node`) for everything except `flag.<name> = <n>` (`<TRG=...>` header tag); move other effects into each choice's `do:` or target `@label`s. End block tails in choices or `->` (`flow-dangling-end`). **Gated terminal target trap:** a `roll`/`if` choice with `-> stop`/`-> exit` as success target lowers to `EXIT` and emits an **unprefixed global `EXIT_FAIL`** row — duplicate/overwritten across events (`check` misses it) and a whole-pack collision across packs. Point `roll`/`if` success at a `@label` and put `-> stop` inside it (ungated `choice $x -> stop` is safe). |
| Native token & speaker constraints | `loyalty(NPC)` is native only for the **14 vanilla loyalty NPCs** (`PETR`, `DAUD`, `FASIL`, `BOY`, `OMAR`, `GOVERNOR`, `AIRBORNE`, `GIRL`, `HISSID`, `HARISHID`, `SCOUT`, `VETERAN`, `KNIGHT`, `PROPHET`); others warn `loyalty-custom-npc` without general NPC support. `say` with an undeclared non-vanilla speaker warns `npc-custom` and draws **no portrait**. `join("Design")` takes stock design names only (`join-empty` if blank; compiler does not verify design existence or custom `.seria` spawns). City effects (`city_fuel`, `city_ammo`, `city_repair_scale`, `no_refuel`, native `NO_REPAIR`) target `CURRENT_LOCATION` and are no-ops when no city is current. |
| Vanilla patches: answer-level only | Only `op = "append_answer"` and `op = "replace_answer"` exist; unknown ops/fields fail TOML parsing (`vanilla-patch` error). Target row must already have `<ANS=...>` buttons. `append_answer` requires `event` to name a unique `scripted_only` event in the same pack and appends `<ANS=label\|root_key>` (total buttons ≤ 3). `replace_answer` needs `slot` (1..=3) and `expect_target` matching **each patched language's own stock row**, changes only the label, and preserves the original target/effects — so destination-less buttons (like `INTERCOM_PETR_1`'s stock answer) cannot be `replace_answer`ed. Patch labels must be plain single-line text (no control chars or `#<>\|{}`). **Absent:** whole-entry replacement, `splice_before`/`splice_after` (`before`/`after` splicing), `CALL`/`RETURN` subroutine stack (`-> external("KEY")` is one-way GOTO). |
| Non-`hf_events` mod interop on vanilla rows | `hf_events` composes its own packs against stock `Data/Dialogs/*.seria_enc` read from disk and publishes modified rows on `Gui_LookupStringByKey`. Another non-`hf_events` mod that rewrites the same key in memory at runtime can overwrite `hf_events` or be overwritten on next re-injection — `hf_events` does not merge with another mod's runtime row edits. Readers that bypass `Gui_LookupStringByKey` (raw hash-map scans) are not guaranteed to see published rows. |
| Tarkhans: host/metadata only | `tarkhans.toml` compiles profile metadata, expected art-name strings, and a `HELLO_<ID>_1` relay (`<SCR=CONTINUE\|root_key>`) to a `scripted_only` event. **Not implemented:** native NPC creation, city pier placement, New Campaign roster seeding, portrait/icon registration, top-left support-bar buttons, or recruitment logic. `preflight` is a host-only file/key check; `say HFE_...` opens scenes in tests, not piers. |
| `CALL`/`RETURN`, splicing, signals, milestone hooks | `CALL`/`RETURN` stack, `splice_before`/`splice_after`, cross-pack signal pub/sub (`docs/incident-signals.md` is a **design proposal only**), post-combat/nuclear/story-milestone auto-hooks, and save-persistent fire counts/cooldowns are **not implemented**. |
| Dev hot-reload (`test_event` / F9) limits | Hot reload recompiles source `.hfd`/`loc` on F9, overwrites that pack's own dialogue rows in the live table for the active language (skipping rows that don't encode in its code page), mounts its `media.res` only if not yet mounted, and opens the freshly compiled `test_event` root. It **does not**:<br>• update `EVENT_META` — `schedule_city_event` trigger matching, `city_arrival` pools/weights, and `show_event` name→root lookup stay the **launch set**;<br>• apply hot-reloaded `vanilla-patches.toml` edits to vanilla rows — e.g. changing `artillery.ask` (the button label on `INTERCOM_PETR_1`) needs a **restart**, while `artillery.reply` inside the pack scene updates on F9;<br>• re-parse an already-mounted `media.res` or redefine existing HGE animations (`first-definition-wins`);<br>• re-read `hf_events.toml` (`test_event`/VK fixed at launch).<br>Pressing the hotkey requires a ready map with no open dialogue/combat/scene load (else ignored with a log warning). Toggling game language re-runs `LoadDialogue` + launch row injection, **restoring launch-staged rows** (press F9 again to re-apply dev edits). |
| Host checks ≠ gameplay validation | `check`, `stage`, `preview`, `build`, and `inspect` do not launch HighFleet or prove cards draw, art renders, or designs spawn. `check` does not verify `card image=` animations or `join(...)` design files exist. `stage` prints decoded, human-readable indented `KEY<TAB>VALUE` lines (without leading `#`), not raw `seria_enc` bytes. In-game validation is handled by the maintainer. |
| OUTDATED pre-rendered HTML/PDF manuals | `docs/OUTDATED_authoring.html` and `docs/OUTDATED_authoring.pdf` are **archived pre-0.12 renders** (renamed with `OUTDATED` in their filenames; content intentionally unchanged). They show old `dice:` syntax and stale runtime assumptions. Use `docs/authoring.md` or the freshly rendered **[current `docs/authoring.pdf`](docs/authoring.pdf)** (and root **[`README.pdf`](README.pdf)**). |

## Implemented in v0.12.0

What works today (details in [`docs/runtime.md`](docs/runtime.md) and the [manual](docs/authoring.md)):

- **Source-pack compilation at launch:** every folder under `Modloader/events/<pack>/` with a `pack.toml` compiles in isolation; a pack with compile errors is logged with all diagnostics and skipped whole, never partially staged.
- **Multi-pack two-phase composition:** `load_after` topological order (missing deps ignored, cycles broken deterministically by `pack.id` with warning), then cross-pack custom-key collision checks (colliding packs skipped whole) and `vanilla-patches.toml` composition once across accepted packs against stock tables read at most once. At launch, a conflicting vanilla key leaves only that row stock while non-conflicting patches from the same packs still apply.
- **v0.12 choice syntax:** `when trait.x >= N`, `if trait.x >= N -> @ok else -> @fail`, `roll 80% -> @ok else -> @fail` (`chance` synonym), automatic `<target>_FAIL` and `HFE_..._RELAY_<k>` pass-through synthesis (shared success targets with different failure labels compile instead of `gate-conflict`), and explicit `choice-do-after-gate` warnings.
- **0.12.x compatibility aliases (deprecated):** `require:`, `test:`, `dice:`, and `=` in trait checks still compile identically with `deprecated-syntax` warnings; scheduled for **removal in 0.13.0**.
- **Triggers & dispatch:** `scripted_only` (manual), basic `city_arrival` weighted roller, mod-dispatched external triggers, and Tarkhan `HELLO_..._1` greeting relay rows. Landing priority on a city: (1) matching armed `schedule_city_event` entry for exact `(location, node_id, city_name)`, then (2) `city_arrival` pool draw.
- **Effects & city state:** native action tokens plus hook-handled `no_refuel`, `city_fuel`, `city_ammo` (`=` / `/=`), `city_repair_scale(...)`, `fleet_parts`, `ammo_gift(...)`, `banner($loc.key)`, and `continue_native_event`.
- **Media mounting:** pack `media.res` parsed into the live `Media` manager on first pack event display (or F9 mount); textures live under `Modloader/events/<pack>/tex/`. HGE first-definition-wins protects vanilla sprites.
- **Code-mod C ABI:** `hf_events_v1` (16 bytes: `apply_city_effect`, `schedule_city_event`), `hf_events_v2` (24 bytes: + `show_event`), and additive `hf_events_v3` (`abi_version = 3`, `struct_size = 40`, adds `clear_scheduled_events` at `+32`). Consumers must call on the game thread (except `clear_scheduled_events`, which touches only Rust state) and check map readiness before `show_event`. Consumer handshake in [`docs/runtime.md` §6](docs/runtime.md#6-code-mod-api-city-effects-and-scheduled-pack-events).

## Quick start: check `cruiser_artillery` on the host

From the `hf_events/` repo directory (builds the host CLI only — the game does not use pre-built files):

```sh
cd "$HOME/Development_Highfleet/highfleet-allies/events"
# Host CLI on Linux: override .cargo/config.toml's Windows MSVC default with an explicit host target.
cargo build --release --locked --target x86_64-unknown-linux-gnu
HF_EVENTS=./target/x86_64-unknown-linux-gnu/release/hf-events

DIALOGS="$HOME/.local/share/Steam/steamapps/common/HighFleet/Data/Dialogs"
PACK="$HOME/.local/share/Steam/steamapps/common/HighFleet/Modloader/events/cruiser_artillery"

"$HF_EVENTS" check "$PACK" --vanilla "$DIALOGS/english.seria_enc"
"$HF_EVENTS" preview "$DIALOGS" en "$PACK"
"$HF_EVENTS" stage "$PACK" --dialogs "$DIALOGS"
```

Expected on the live `0.4.2` pack: `0 error(s), 3 warning(s)` — the 3 warnings are `event-trigger-external` on `fuel_depot_fire`, `ruined_docks`, and `ammo_depot_explosion`, confirming they fire only via CCU's `schedule_city_event`. `check` exits non-zero only on error-severity diagnostics. `--vanilla` checks generated-key collisions against the one `.seria_enc` file you pass; `stage` and game launch check **both** `english.seria_enc` and `russian.seria_enc` and cross-pack collisions.

## Enable the DLL and the dev F9 loop

1. Install the built DLL as `<HighFleet>/Modloader/mods/hf_events_v0.12.0.dll` (keep older `hf_events_v*.dll` files renamed to `*.dll.bak...` so only one is active).
2. Edit `<HighFleet>/Modloader/config/hf_events.toml`:

   ```toml
   enabled = true
   test_event = "cruiser_artillery.fuel_depot_fire"   # <name>, <namespace>.<name>, or <pack_id>.<name>
   # test_hotkey_vk = 120                            # Win32 VK code, default 120 = F9; 0 disables hotkey
   ```

3. **Restart HighFleet** (config is only read at launch). On the strategic map in campaign with no dialogue open, press **F9**: `hf_events` recompiles `Modloader/events/` sources, registers `cruiser_artillery`'s current rows, and opens `fuel_depot_fire` immediately via `Dialog_FormStrings` — no 1000-shell barrage needed to preview cards and branches. Note that city fuel/ammo/repair effects target `CURRENT_LOCATION` and do nothing when you are not landed in a city, while `banner`, `moral`, trait, and `ammo_gift` effects still touch your profile — test on a scratch save.

To cross-build the Windows DLL from `events/` (requires `cargo-xwin`; `events/.cargo/config.toml` already defaults to `x86_64-pc-windows-msvc`, and passing `--target` explicitly is also fine — keep default features enabled so the `modloader` runtime exports are built):

```sh
cd "$HOME/Development_Highfleet/highfleet-allies/events"
cargo xwin build --release --locked --target x86_64-pc-windows-msvc
# -> target/x86_64-pc-windows-msvc/release/hf_events.dll
# Install as Modloader/mods/hf_events_v0.12.0.dll (bump Cargo.toml/Cargo.lock/CHANGELOG.md and
# versioned DLL name for any user-visible behavior change; rename older DLLs to *.dll.bak...).
```

## Why `.hfd` instead of raw `#KEY` tables or Lua

HighFleet already ships a dialogue/tag VM (`LoadDialogue`, `variousHUDDisplays?`, `mainDialogWithChoices`, `Dialog_ExecuteChoiceActions`). Vanilla dialogue files duplicate branch logic inside `en` and `ru` strings and cannot be composed on disk by multiple mods without clobbering one another. `.hfd` keeps **one logic graph** (`roll 80%`, gates, labels, effects) and binds words per language in `loc/{en,ru}.toml`, then lowers to native `#HFE_...` entries plus `vanilla-patches.toml` answer edits applied in memory at launch. Keeping the surface declarative avoids borrowed-pointer scripting UB while composing across packs.

## Documents

- [`docs/authoring.md`](docs/authoring.md) — **Current authoring manual**: `cruiser_artillery` step-by-step walkthrough, pack layout, localization, `.hfd` reference, effects, art/`media.res`, CLI, dev hot loop, triggers, vanilla patches, Tarkhans, and diagnostics. Also rendered as **[current PDF](docs/authoring.pdf)**.
- **[`README.pdf`](README.pdf)** — Current PDF rendering of this README (generated from `README.md` alongside the manual PDF).
- [`docs/hfd-language.md`](docs/hfd-language.md) — Full `.hfd` grammar, lowering templates (`<SCR>`, `<ANS>`, `<EVENT_CARD>`), key allocation, and invariants.
- [`docs/runtime.md`](docs/runtime.md) — Runtime DLL architecture, hooks, staged-row injection, armed/active lifecycle and reset rules, `hf_events_v1`/`v2`/`v3` C ABI contracts and consumer handshake, `media.res` mounting, and hot reload.
- [`docs/re-findings.md`](docs/re-findings.md) — Steam 1.163 reverse-engineering dossier: cipher, table layout, tag/action execution, addresses.
- [`docs/architecture.md`](docs/architecture.md) and [`docs/incident-signals.md`](docs/incident-signals.md) — **Design proposals for future phases** (four-layer plan, signal pub/sub, `CALL`/`RETURN`, splicing). Not shipped behavior.
- **Archived pre-0.12 editions (do not use as current docs):** [`docs/OUTDATED_authoring.html`](docs/OUTDATED_authoring.html) and [`docs/OUTDATED_authoring.pdf`](docs/OUTDATED_authoring.pdf) — preserved byte-for-byte with `OUTDATED` filenames so nobody confuses them with the current manuals above.
