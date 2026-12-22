# Authoring Events with Highfleet-Events (`cruiser_artillery` Walkthrough)

This manual teaches `hf_events` **0.12.0** by walking through a real, working pack: **`cruiser_artillery`**, installed in the Steam 1.163 test install at:

```text
<HighFleet>/Modloader/events/cruiser_artillery/
```

On this machine `<HighFleet>` is `/home/maksim/.local/share/Steam/steamapps/common/HighFleet` (use `$HOME/.local/share/Steam/steamapps/common/HighFleet` in shell commands). `cruiser_artillery` is also the pack CCU (the sibling `ccu/` crate in this `highfleet-allies` repository, which handles cruiser artillery barrages) dispatches through. Reading its five small events teaches every part of the current toolchain: `pack.toml`, `.hfd` graphs, `loc/{en,ru}.toml` localization, `vanilla-patches.toml`, `media.res` card art, external `schedule_city_event` / `show_event` dispatch, and the F9 dev loop.

> **Current documents vs. archived renders**
>
> - **Current:** this file (`docs/authoring.md`) and its freshly rendered **[PDF edition](authoring.pdf)** (`docs/authoring.pdf`), plus the root [`README.md`](../README.md) and [`README.pdf`](../README.pdf), [`hfd-language.md`](hfd-language.md), and [`runtime.md`](runtime.md).
> - **Archived, pre-0.12, unchanged:** [`OUTDATED_authoring.html`](OUTDATED_authoring.html) (`docs/OUTDATED_authoring.html`) and [`OUTDATED_authoring.pdf`](OUTDATED_authoring.pdf) (`docs/OUTDATED_authoring.pdf`). They were renamed with `OUTDATED` in their filenames so their names say they are stale; their content was not edited or regenerated and still shows pre-0.12 `dice:` syntax and obsolete runtime assumptions. Do not author from them.

---

## Contents

- [Current Limitations](#current-limitations) — read before assuming a feature exists
- [1. What `cruiser_artillery` adds (and who fires it)](#1-what-cruiser_artillery-adds-and-who-fires-it)
- [2. Pack layout, `pack.toml`, and installation](#2-pack-layout-packtoml-and-installation)
- [3. Localization workflow and code pages](#3-localization-workflow-and-code-pages)
- [4. Walkthrough: Pyotr's briefing and the hold notice](#4-walkthrough-pyotrs-briefing-and-the-hold-notice)
- [5. Walkthrough: retaliation cards, gates, effects, and art](#5-walkthrough-retaliation-cards-gates-effects-and-art)
- [6. CLI tools and the dev hotkey loop](#6-cli-tools-and-the-dev-hotkey-loop)
- [7. Diagnostic Codes](#7-diagnostic-codes)
- [8. Event triggers](#8-event-triggers)
- [9. Edit a vanilla event](#9-edit-a-vanilla-event)
- [10. Author a custom Tarkhan](#10-author-a-custom-tarkhan)

---

## Current Limitations

Everything below is verified against the v0.12.0 source tree (`src/`). If a row says "not implemented", no `.hfd` spelling or TOML key will turn it on.

| Area | Limit / exact v0.12.0 behavior |
|---|---|
| Game & Modloader requirement | **Steam 1.163 only**: `version()` in `src/modloader.rs` returns `true` only for `"Steam 1.163"`. Requires a Highfleet-Modloader build providing the **shared Patchy service** (`HfmPatchApiV1` passed via `highfleet_mod_setup_patchy_v1`; `Cargo.toml` pins `highfleet-mod-api` and `highfleet-patchy-client` to tag `v4.2.0-preview.1`). All hooks and patches use `patchy_host::PatchSession`; per the Modloader SDK README, there is **no local Patchy fallback**. Pre-Patchy Modloader v4 builds (e.g. older 4.0/4.1 loaders without the Patchy service) cannot run `hf_events` hooks. Patch overlap/byte-conflict arbitration belongs to Modloader's Patchy host (`hf_events` has no hook-byte equality checks of its own). |
| Off by default; restart for config | `Modloader/config/hf_events.toml` is read once in `init()`. Missing file, invalid TOML, or omitted/`false` `enabled` (`#[serde(default)]`, so default is `false`) disables the runtime completely (no hooks installed; all `hf_events_v*` exports return `NULL`). **`enabled`, `test_event`, and `test_hotkey_vk` changes require restarting HighFleet.** Unknown TOML keys are ignored. `test_hotkey_vk` must be `0..=255` (values above 255 warn and fall back to 120 = F9). Only one `hf_events_v*.dll` should be active (not `.bak`) in `Modloader/mods/`. |
| Only `en` and `ru` code pages | `pack.toml` `languages` accepts only `en` (`windows-1252`) and `ru` (`windows-1251`); any other value fails with `pack-language-unsupported` (and duplicates fail with `pack-language-duplicate`). Game language itself is only Russian (`coreLanguage = 1`) or English (`2`); there is no German/French table to fall back to. A `loc/de.toml` file on disk is ignored (`loc-extra` warning) unless listed, and listing `de` in `languages` is an error. |
| Primary-locale fallback & missing keys | Primary locale = `en` when declared in `languages`, otherwise `languages[0]`. A key missing in a **secondary declared** locale falls back to primary text with `loc-fallback` warnings (for `.hfd` `$refs`, `vanilla-patches.toml` labels, and `tarkhans.toml` name/description). A `$key` missing from the **primary** locale is a `loc-unresolved` error; a missing `vanilla-patches.toml` or `tarkhans.toml` label is a compile error; missing `loc/<declared>.toml` is `loc-missing`. Declared-locale text that cannot encode in that language's code page is a hard error (`codepage-unmappable` in prose, `vanilla-patch` for patch labels). |
| Undeclared game-language fallback & cp1252/cp1251 asymmetry | If a pack declares only `en` (or only `ru`), `hf_events` tries to stage primary-locale pack rows for the undeclared game language too (`loc-language-fallback` warning at compile time). They stage **only if every row encodes** in that game table's code page: `staging::record` encodes each row losslessly, and on failure `compose_workspace` drops **all fallback rows for that undeclared language** with a launch/staging warning (declared-language rows still stage). **Cyrillic `ru` text cannot encode into `en` cp1252**, so an `ru`-only pack's scenes do **not** appear in English games (and its vanilla patches leave `en` stock rows untouched with `vanilla-patch-language-skip`). The reverse (`en` primary → `ru` game) works for ASCII/English text because `windows-1251` includes ASCII. Fix either case by declaring both `en` and `ru` and supplying real translations. |
| `city_arrival` is a basic weighted roller | The runtime's only built-in auto-dispatch is `on: city_arrival`, via a hook at the `PENDING_EVENT == "EVENT_DISASTER"` comparison (`0x1402bc589` in `Screen_UpdateLevelSeria`, after native city-event selection and after armed external events). It draws **one** event from all staged `city_arrival` events with `weight > 0` proportional to `weight` (default `10`). `weight` is a **relative ratio, not a percentage**: if the `weight > 0` pool is non-empty, **some** `city_arrival` event is always chosen on an eligible landing (guarded once per `(location, hourCount_)` so one landing cannot draw twice). `weight: 0` opts that event out of auto-roll. |
| `max_fires` / `cooldown_days` are metadata only | Non-negative integers stored in `events.json` and `CompiledEventMeta` only. **Never enforced at runtime and never saved to `profile.seria`.** Emit `event-attribute-unimplemented` warnings at `check` and at game launch. Without external state tracking, an event can fire repeatedly on successive landings. |
| `campaign_start` and `intercom` never auto-fire | `on: campaign_start` and `on: intercom` compile with loud `event-trigger-unimplemented` warnings and have **no built-in dispatcher**. They open only if a code mod explicitly schedules them via `schedule_city_event` or opens them via `show_event`, or via `append_answer` (use `append_answer` on `INTERCOM_PETR_1` etc. for intercom buttons). |
| External triggers never self-fire; `weight: 0` caveat | Bare names (`shelling_retaliation`), `custom("name")` (stored as `custom:name`), and `<mod>:name` are **external triggers**. They emit `event-trigger-external` warnings and run **only** when another mod calls `schedule_city_event(location, trigger)` on the game thread (or when someone opens the event by name via `show_event` / dev hotkey). They never fire just because their `on:` name is written in a pack. Also: `schedule_city_event` candidate weights use `weight.max(1)`, so **`weight: 0` does NOT exclude an event from external `schedule_city_event` draws** (unlike `city_arrival` auto-roll). |
| Transient armed/active state, not saved quests | Scheduled (`armed`) city events and the active native-event resume override (`active`) are in-memory Rust `Mutex` state only. All of it is cleared at entry of `Profile_Load` (save load), at entry of `Profile_ResetForNewGame` (new campaign, difficulty rebuild, exit-to-hall callers), when active profile pointer `ProfileListStart[0]` changes to a different non-null pointer, or when `clear_scheduled_events()` is called. Nothing is serialized into `profile.seria`. Do not use `schedule_city_event` for "fires 5 days later" or cross-save quest stages; use native profile triggers (`flag.X = n` → `<TRG=X\|n>`) for persistent flags. `flag.X += n` (`TRG_ADD`) warns `trigger-add-unverified` because no vanilla row uses `TRG_ADD`. |
| No Lua, scripts, variables, or general expressions | `.hfd` is a compile-time graph language, not a scripting VM. There is **no embedded Lua/Python/JS**, no arbitrary native function calls, no local/global variables, no arithmetic expressions, and no loops. Conditions are trait `>= N` checks (`when`, `if`) and `roll` (`DICE`, `1..=99%`) plus native profile trigger headers (`<TRG=...>` via `flag.X = n` sets triggers, it does not branch on them in `.hfd`!). Read that last clause carefully: **`.hfd` cannot branch on `flag.X` or arbitrary game state** — only `trait.<name>` and `DICE` gates exist. `raw("...")` passes raw action tokens through unvalidated (unknown tokens do nothing). |
| Gate, answer, and attachment rules | ≤ **3** `choice` buttons per node (`choice-too-many`). At most one `when` (`PRECHECK`) and at most one branch gate (`if` **or** `roll`, never both: `parse-choice-dup` / `choice-double-gate`) per choice. `trait` threshold operator is `>=` ("at least N"), not equality. **`choice` `do:` ALWAYS executes on click before branching** (even on failed `roll`/`if`); writing `do:` after a gate emits `choice-do-after-gate` and still runs on every click. On a node with choices, node-level `do:` is an error (`effects-on-choice-node`) except `flag.<name> = <n>` (which emits `<TRG=...>` header tags). Labels are event-local, must contain a screen node (`label-empty`), and block tails must end in choices or `->` (`flow-dangling-end`, with straight-line fall-through into an immediately following `@label` allowed). **Gated terminal target trap:** a `roll`/`if` choice with `-> stop`/`-> exit` as its success target emits `<ANS=...\|EXIT\|...>` plus an **unprefixed global `EXIT_FAIL`** failure row — `check` does **not** catch two events writing conflicting `EXIT_FAIL` values (last registered wins in game; `inspect` rejects the unprefixed/duplicate key), and two packs both emitting `EXIT_FAIL` collide so the later pack is skipped whole. Always point `roll`/`if` success at a `@label` and put `-> stop` inside the label (plain ungated `choice $x -> stop` emits only `<ANS=...\|EXIT>` and is fine). |
| Only implemented actions and native NPCs | `.hfd` supports only the effect forms listed in [§5.7 Effects](#57-effects-do) plus unvalidated `raw(...)`. Native action tokens (`GOLD`, `MORAL`, `NO_REPAIR`, etc.) run in HighFleet itself; `NO_REFUEL` and `HFE_*` tokens run in `hf_events`'s `Dialog_ExecuteChoiceActions` hook and do nothing if `hf_events` is not running. City-targeted effects use `CURRENT_LOCATION` and skip with a log warning when it is `0`. `loyalty(NPC)` works natively only for the 14 vanilla loyalty NPCs (others warn `loyalty-custom-npc`). `say` with a speaker outside the 16 vanilla NPCs (and not a `tarkhans.toml` speaker ID) warns `npc-custom` and renders no portrait. Custom `join("...")` designs: compiler checks only non-empty name (`join-empty`); native `JOIN=` handles stock design names. |
| Vanilla patch scope | `vanilla-patches.toml` allows **only** `append_answer` and `replace_answer` (unknown `op` or extra fields are rejected by `serde(deny_unknown_fields)` → `vanilla-patch` error). The target row must already exist in stock and contain `<ANS=...>` buttons. `append_answer` only targets a unique `scripted_only` event in the same pack, and total buttons after appending cannot exceed 3. `replace_answer` needs `slot` in `1..=3` and `expect_target` matching that language's stock target key, changes only the label, and keeps original destination/effects (so buttons with no destination token, such as `INTERCOM_PETR_1`'s stock answer, cannot be `replace_answer`ed). Patch button labels cannot contain control characters or `#<>\|{}`. **Absent:** whole-entry replacement, `splice_before`/`splice_after` (`before`/`after` splicing), `CALL`/`RETURN` subroutine returns, and arbitrary stock-row field rewriting. `-> external("KEY")` is a one-way jump (`GOTO`), not a call. |
| Non-`hf_events` mods editing the same vanilla rows | `hf_events` reads stock `english.seria_enc` and `russian.seria_enc` from disk (`Data/Dialogs`) at launch, composes its own packs, and registers modified rows on `Gui_LookupStringByKey`. It does **not** compose with another mod's in-memory row edits: a non-`hf_events` DLL that overwrites the same key at runtime can overwrite `hf_events`'s row or be overwritten on the next injection. Also, code that reads the raw hash map directly without calling `Gui_LookupStringByKey` may not trigger `hf_events`'s lazy publish. |
| Tarkhans are host/metadata only | `tarkhans.toml` compiles profile text metadata, `flagship` name, expected portrait/icon animation **names** (strings only), and `HELLO_<ID>_1` → `<SCR=CONTINUE\|root_key>` greeting rows. **Not implemented:** creating native NPC records, placing ships/Tarkhans on city piers, New Campaign roster seeding, registering portrait or icon art into native NPC tables, top-left support-bar buttons, or recruitment mechanics. No character will appear at a pier in 0.12.0. |
| Planned architecture absent | `CALL`/`RETURN` subroutine stack, `splice_before`/`splice_after` splicing, cross-pack **signal pub/sub** (`incident-signals.md` is a design document), post-combat/battle-result/nuclear-escalation auto-hooks, automatic intercom/campaign-start pools, and save-persistent `max_fires`/`cooldown_days` are all **future design only**. `docs/architecture.md` is a roadmap proposal, not a spec of shipped code. |
| Dev hot reload limits (F9 / `test_event`) | Pressing the hotkey recompiles `Modloader/events/*/ ` **source** packs on the game thread (up to 64 folders scanned, per-pack `compile_source_pack` — **without** launch's `order_packs` / `compose_workspace` cross-pack checks or patch composition), overwrites the matching pack's own dialogue rows in the live table for the current language (skipping rows that fail code-page encoding), mounts its `media.res` **only if not already mounted**, and opens the freshly compiled `test_event` root. It **does not**:<br>• refresh `EVENT_META` (`schedule_city_event` candidates/weights, `city_arrival` pool/weights, and `show_event` name lookup stay the launch-time metadata set; `show_event` still resolves the launch `root_key`);<br>• apply hot-reloaded `vanilla-patches.toml` changes to vanilla rows — for `cruiser_artillery`, editing `artillery.ask` (the button label on `INTERCOM_PETR_1`) or `vanilla-patches.toml` does **not** show on F9, while editing `artillery.reply` (shown by the pack's own row) does;<br>• re-parse an already-mounted `media.res` or override already-registered HGE animations/textures (first-definition-wins);<br>• re-read `Modloader/config/hf_events.toml` (so changing `test_event` to test another event requires a restart).<br>Hotkey only fires on a ready map (`IS_IN_CAMPAIGN` set, `MAP_DIALOGUE` clear, `IS_IN_COMBAT` clear, `MAP_DETACH` clear, `SCENE_LOAD_PENDING` clear); otherwise ignored with a log warning. Toggling game language in Options re-runs `LoadDialogue` and launch row injection, **restoring launch-staged rows** over hot-reloaded ones (press F9 again afterwards). |
| Validation & documentation limits | Host commands never launch HighFleet. `check` does not verify `image=event_...` exists in `Media` or `tex/*.png`, and does not resolve `-> external("KEY")` targets. `inspect`/`preflight` check built overlay structure and (for `preflight`) `Objects/Designs/<flagship>.seria` file existence and key collisions only. In-game validation is handled by the maintainer. |

---

## 1. What `cruiser_artillery` adds (and who fires it)

Open the live pack files as you read — all snippets marked "live pack" below are verbatim from `<HighFleet>/Modloader/events/cruiser_artillery/`.

`pack.toml` identifies the pack as version **`0.4.2`** (the pack's own content version — not `hf_events`'s version, which is `0.12.0`) and declares two languages:

```toml
id = "cruiser_artillery"
name = "Cruiser Artillery Briefing"
version = "0.4.2"
description = "Adds a Pyotr intercom answer about cruiser artillery, three random 1000-shell city retaliation events with custom cards, and the city-under-bombardment hold notice."
authors = ["Maksim"]
languages = ["en", "ru"]
```

`events/artillery.hfd` declares `namespace cruiser_artillery` and five events. Every generated dialogue key starts with `HFE_CRUISER_ARTILLERY_` (see [Key allocation](#51-keys-and-event-headers)):

| Event (`name`) | Root key (`root_key`) | `on:` / `weight` | How a player reaches it | Purpose |
|---|---|---|---|---|
| `artillery_briefing` | `HFE_CRUISER_ARTILLERY_ARTILLERY_BRIEFING_1` | `scripted_only` (default weight `10` unused) | Player opens Pyotr's intercom (`INTERCOM_PETR_1`, added to vanilla by `vanilla-patches.toml` `append_answer`) and clicks the new "Pyotr, remind me how to use cruiser artillery." button. Also reachable via `show_event` or F9. | Pyotr's spoken reply ("Of course, my Duke."), then `-> stop`. |
| `city_under_bombardment` | `HFE_CRUISER_ARTILLERY_CITY_UNDER_BOMBARDMENT_1` | `scripted_only` | CCU opens it immediately with `show_event("city_under_bombardment")` when a non-owner escadra is first held at the 20 km boundary of another escadra's barrage (and map is ready). Never auto-rolls. | Pyotr warns that the fleet cannot enter a city under bombardment; one answer button exits. |
| `fuel_depot_fire` | `HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_1` | `shelling_retaliation`, `weight: 1` | CCU calls `schedule_city_event(location, "shelling_retaliation")` once a barrage launches 1000 shells; `hf_events` arms one of the 3 matching events and shows it on next landing at that city. Or F9 / `show_event`. | Fuel depot fire card, rescue/confiscate `roll 80%` branches, or leave (zero city fuel + `NO REFUEL` banner). |
| `ruined_docks` | `HFE_CRUISER_ARTILLERY_RUINED_DOCKS_1` | `shelling_retaliation`, `weight: 1` | Same external `shelling_retaliation` dispatch (1/3 draw share), or F9 / `show_event`. | Ruined docks card; repair/scavenge `roll 80%` branches affecting city repair, morale, spare parts, or `no_repair`. |
| `ammo_depot_explosion` | `HFE_CRUISER_ARTILLERY_AMMO_DEPOT_EXPLOSION_1` | `shelling_retaliation`, `weight: 1` | Same external `shelling_retaliation` dispatch, or F9 / `show_event`. | Ammo depot explosion card; rescue/scavenge `roll 80%` branches affecting city ammo stock or gifting profile shells. |

**Two different verbs matter here** (full details in [§8](#8-event-triggers)):

1. **`schedule_city_event(location, trigger)` = schedule for landing.** It does **not** open a window immediately. `hf_events` picks one matching staged event by weight and **arms** it for that specific city (`location` pointer + `Node.m_id` at `Location+0x78` + city `name` at `Location+0xc8`). When the player next lands in that city, `hf_events` replaces the landing's `PENDING_EVENT` base key with the armed event's `base_key` (`HFE_..._<EVENT>`); native display appends `_1` and opens `<base_key>_1` (`root_key` here).
2. **`show_event(event_name)` = open right now.** Opens an already-staged event immediately on the map via `Dialog_FormStrings`, matching `<name>`, `<namespace>.<name>`, or `<pack_id>.<name>` regardless of its `on:` trigger. Caller must ensure the map is ready and no native modal dialogue is open (CCU checks `map_ready()` first; `hf_events` `show_event` itself trusts the caller).

**Vanilla `PENDING_EVENT` replacement vs. `continue_native_event`:** when a pack event replaces `PENDING_EVENT` on landing, `hf_events` remembers the native base key. After the pack event finishes, the landing normally ends. If a `choice` or node runs `continue_native_event` (`HFE_CONTINUE_NATIVE_EVENT`), `hf_events` restores the saved native key into `PENDING_EVENT` so HighFleet's normal display opens the native city event afterwards. The three `cruiser_artillery` retaliation events deliberately do **not** use `continue_native_event` — their outcome *is* the landing consequence — while `artillery_briefing` is not a landing event at all.

---

## 2. Pack layout, `pack.toml`, and installation

### Directory layout

A pack is a directory directly inside `<HighFleet>/Modloader/events/`. Its root **must** contain `pack.toml` — folders without `pack.toml` are ignored by the runtime scanner.

Live `cruiser_artillery` tree (shipped and compiled in this exact source form):

```text
<HighFleet>/Modloader/events/cruiser_artillery/
  pack.toml
  vanilla-patches.toml          # optional: edits to existing vanilla dialogue rows
  media.res                     # optional: HGE Texture/Animation/Sound definitions
  events/
    artillery.hfd               # one or more .hfd files; subfolders are scanned recursively
  loc/
    en.toml
    ru.toml
  tex/
    card1.png
    card2.png
    card3.png
```

Optional `tarkhans.toml` at the pack root defines Tarkhan profile metadata (see [§10](#10-author-a-custom-tarkhan) — host metadata only in 0.12). `tex/` is a convention for pack PNG atlases referenced by `media.res`, not a magic loader directory: the files load because `media.res` names their path.

**Rules that prevent silent confusion:**

- **Never overwrite `Data/Dialogs/*.seria_enc`, `Media/media.res`, or drop custom PNGs directly into `Media/Tex/`.** `hf_events` merges in memory; stock files stay untouched so Steam file verification and other mods' overlays are not clobbered.
- **The game does NOT read `build/` directories.** The Modloader DLL compiles `Modloader/events/<pack>/` source files directly (`pack.toml`, `events/**/*.hfd`, `loc/<lang>.toml`, `vanilla-patches.toml`, `tarkhans.toml`, `media.res`). `hf-events build` is purely a host tool for diffing `.tsv`, inspecting encrypted fragments, and running `inspect`/`preflight` on scratch folders.
- **Old comments in live `hf_events.toml` may mention `build/`** — they are stale comments from ≤0.10; ignore them.

### `pack.toml` fields

Real file from `cruiser_artillery`:

```toml
id = "cruiser_artillery"
name = "Cruiser Artillery Briefing"
version = "0.4.2"
description = "Adds a Pyotr intercom answer about cruiser artillery, three random 1000-shell city retaliation events with custom cards, and the city-under-bombardment hold notice."
authors = ["Maksim"]
languages = ["en", "ru"]
```

| Field | Required? | Behavior |
|---|---|---|
| `id` | **Yes** (`pack-required` if missing) | ASCII letters, digits, `_`, `-` only (`pack-id` error otherwise). Used in `load_after`, `<pack_id>.<event>` lookup for `show_event`/`test_event`, and the **default `namespace`** if an `.hfd` file omits `namespace`. Must be unique across all installed folders: duplicate `id` folders are **all skipped** with an error at launch. |
| `name` | No (defaults to `id`) | Display name string. |
| `version` | No (defaults to `"0.0.0"`) | Pack's own semantic/content version string. Independent of `hf_events` version. |
| `description` | No (defaults to `""`) | Human-readable summary string. |
| `authors` | No (defaults to `[]`) | Array of strings. |
| `languages` | No (defaults to `["en"]` when empty or omitted) | Only `"en"` and/or `"ru"`. Each entry must have a matching `loc/<lang>.toml` (`loc-missing` error otherwise); extra `.toml` files in `loc/` not listed here warn `loc-extra` and are not loaded. Duplicates → `pack-language-duplicate`; anything else → `pack-language-unsupported`. |
| `load_after` | No (defaults to `[]`) | Array of pack `id`s that should compose **before** this pack when those packs are installed. Missing dependencies are ignored (soft dependency). Self-entries and blank strings warn (`pack-load-after-self`, `pack-load-after-empty`) and are ignored. Cycles warn in the log and are broken deterministically by `pack.id` for remaining cycle members. |

### `load_after` in one paragraph

At launch, Phase 1 compiles each pack **in isolation** (`compile_source_pack`). `order_packs` then runs Kahn's topological sort over `load_after` edges among installed, successfully compiled packs, breaking ties alphabetically by `pack.id`. Phase 2 (`compose_workspace`) processes packs in that order: cross-pack custom-key collisions skip the **later** colliding pack, and `append_answer` buttons from multiple packs on the same vanilla key appear in that load order. (Note a CLI difference: `hf-events preview` sorts by `pack.id` only and ignores `load_after` — see [§9.4](#94-multi-pack-load_after-and-collision-behavior).)

### Installing the DLL and enabling it

1. Put the versioned DLL in `<HighFleet>/Modloader/mods/`:
   `hf_events_v0.12.0.dll`. If upgrading from an older version, rename the previous DLL to a non-`.dll` suffix (e.g. `hf_events_v0.11.3.dll.bak_pre-0.12.0`) so Modloader loads exactly one `hf_events` copy.
2. Install pack source folders in `<HighFleet>/Modloader/events/` (for `cruiser_artillery` and any packs that dispatch to it, such as CCU's companion packs, no further wiring is needed once both are enabled).
3. Create or edit `<HighFleet>/Modloader/config/hf_events.toml`:

   ```toml
   enabled = true
   ```

4. **Restart HighFleet.** The DLL reads config once during `init()`. Set `enabled = false` (or remove `enabled`) and restart to switch it off. Logs go to `<HighFleet>/Modloader/logs/Highfleet_<timestamp>.log` under `[hf_events_v0.12.0]`.

---

## 3. Localization workflow and code pages

### Why logic and words live in different files

In stock HighFleet, text and logic share one string in `english.seria_enc` and `russian.seria_enc`:

```text
#EVENT_ASSAULT_1	...Send troops?<ANS=Send troops.|EVENT_ASSAULT_YES|DICE=50|FORCE=1>
```

Editing a dice roll or branch target means editing two encrypted single-byte-encoded files identically; forget one and English and Russian play different games.

`hf_events` separates them:

- `events/*.hfd` holds the **graph once**: speakers, presentation tags, gates (`roll 80%`), labels, and effects.
- `loc/en.toml` and `loc/ru.toml` hold **only prose**, written in UTF-8 TOML.

At launch (and on F9 dev reload) the compiler walks the graph once per declared language, substitutes `$section.key` from that language's table, emits `#HFE_...` rows, and encodes each table with its Windows code page. Change `roll 80%` to `roll 65%` once in `.hfd` and both `en` and `ru` rows get `DICE=65`.

### TOML keys and `$refs`

In `loc/en.toml` and `loc/ru.toml`, `[table]` headers become the dotted prefix of `$table.key`. From `cruiser_artillery`:

`loc/en.toml` (excerpt):

```toml
[artillery]
ask = "Pyotr, remind me how to use cruiser artillery."
reply = "Of course, my Duke."

[bombardment]
hold = "We cannot send the fleet into a city under bombardment."
reply = "Understood, we will wait until the artillery finishes."
```

`loc/ru.toml` (excerpt):

```toml
[artillery]
ask = "Петр, напомните мне о дальнобойной артиллерии."
reply = "Конечно, князь."

[bombardment]
hold = "Мы не можем отправить флот в город под обстрелом."
reply = "Понял, подождём, пока артиллерия не закончит."
```

`$artillery.reply` reads `reply` under `[artillery]`. Tables can nest (`[fuel_fire.ui]` or `[fuel_fire] [fuel_fire.ui]` gives `fuel_fire.ui.<key>`), because `loc.rs` recursively flattens nested TOML tables with `.` separators. Every leaf value must be a quoted TOML **string** — integers, booleans, or arrays produce `loc-type` errors; flattened-key collisions produce `loc-duplicate`. Keys not referenced by any `.hfd` event, patch, Tarkhan, or `banner(...)` produce a `loc-unused` **warning** (unused translations never block staging). Note that `artillery.ask` *is* counted as used because `vanilla-patches.toml` references `text = "artillery.ask"`.

`banner(...)` is special: it takes **only a localization reference** (`banner($fuel_fire.no_fuel)`, not `banner("...")` — `parse-banner` error otherwise). Because `Gui_CreateMessagePanel` displays a native lookup string rather than a literal inline string, the compiler emits an extra dialogue row per language for that banner label. On `fuel_depot_fire` you can see it in `stage` output:

```text
HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_BANNER_FUEL_FIRE_NO_FUEL	NO REFUEL
...
HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_BANNER_FUEL_FIRE_NO_FUEL	НЕТ ЗАПРАВКИ
```

and the button carries `HFE_BANNER=HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_BANNER_FUEL_FIRE_NO_FUEL`.

### Single-language packs, fallback, and code pages

Supported encodings (`src/seria_enc.rs`):

| `pack.toml` code | Table file | Encoding | Notes |
|---|---|---|---|
| `en` | `english.seria_enc` | `windows-1252` (`cp1252`) | Latin-1 letters plus Western European punctuation (`—`, `’`, `…`, etc.). **No Cyrillic.** |
| `ru` | `russian.seria_enc` | `windows-1251` (`cp1251`) | Full Russian Cyrillic **plus** all ASCII characters (so English text encodes losslessly into `cp1251`). |

Rules to internalize:

1. **One language is enough to ship.** `languages = ["en"]` works for `.hfd`, `vanilla-patches.toml`, and `tarkhans.toml`. Default when `languages` is omitted is `["en"]`.
2. **Primary locale** = `"en"` if `en` is in `languages`, else `languages[0]` (`ru` for an `["ru"]` pack). Declare `en` first (or `languages = ["en", "ru"]`) if you want English to be the fallback text.
3. **Missing secondary key in a declared locale** → primary text is substituted with `loc-fallback` warning. The row still stages in that language using the fallback words.
4. **Missing primary key** → `loc-unresolved` error (nothing to fall back *to*). Pack is skipped at launch and `check` exits 1.
5. **Undeclared game language** → `hf_events` tries to reuse the primary-locale rows in that game language (`loc-language-fallback` warning at compile time), but only if they encode losslessly in that table's code page:
   - `en`-only pack in a Russian game: English/ASCII text fits `cp1251`, so the English rows and English button label are staged into the `ru` table.
   - `ru`-only pack in an English game: Cyrillic does **not** fit `cp1252`. Its scene rows are **omitted from `en`** (with a staging warning in the Modloader log — `check`/`stage` still exit 0 because only `ru` rows stage) and its `vanilla-patches.toml` edits leave stock `en` rows untouched with `vanilla-patch-language-skip` warnings.
   - Verified with a scratch `ru`-only Cyrillic test pack: `check` printed `vanilla-patch-language-skip` and `loc-language-fallback` warnings (`0 error(s), 2 warning(s)`), and `stage` output contained **only** the `ru:` section (pack rows plus Russian-patched `INTERCOM_PETR_1`), with no `en:` records.
6. **Do not rely on fallback for shipping quality localization.** Fallback exists so a single-language mod still loads in the other language (or so an untranslated secondary key isn't fatal). Declare `languages = ["en", "ru"]` and translate both `loc` files for real bilingual packs.

### Text markup and character rules

Inside `$key` TOML values or inline `"..."` strings:

- **Colors:** `{color=#RRGGBB}` (alpha `FF` assumed) or `{color=#AARRGGBB}` are converted to HighFleet decimal ARGB integers: `{color=#C8A165}` → `{color=4291338597}` (`0xFFC8A165`). Malformed hex or missing `}` is a `markup-color` error.
- **Native curly tags pass through:** e.g. `{glossary=Gerat,GLOSS_GERAT}` or `{animation=...}` (see vanilla rows for exact keys).
- **Newlines:** multi-line TOML strings and wrapped `.hfd` strings are collapsed onto one line with single spaces, because `LoadDialogue` strips `\n` bytes *without* inserting spaces.
- **Forbidden in all prose:** `#` (`text-hash` — `#` separates records in `seria_enc`), raw `<` or `>` (`text-angle` — parsed as command tags). Also avoid `|` in choice button text (`choice-illegal-char`, also forbids `>`) because `|` separates `<ANS>` tokens. To write a comparison in prose, write "at least 2" rather than `>=` with `<`/`>` characters (plain `>=` has `>` which is also rejected in prose — write `≥` only if your code page encodes it: `≥` U+2265 is **not** in cp1252 or cp1251! Write "at least 2"). In `.hfd` source itself, `#` anywhere outside a string starts a line comment, so put prose with symbols in `loc/*.toml` instead.
- **Inline strings vs. `$key`:** anywhere a `<text_ref>` is accepted you may write `"literal text"` instead of `$loc.key`. It is emitted verbatim in every language. In a pack with more than one language it emits `inline-text-multilang` warnings — use inline strings only for quick prototypes or language-neutral strings.

---

## 4. Walkthrough: Pyotr's briefing and the hold notice

Both of these events are `scripted_only` (no automatic pool) and open via an external caller or a vanilla button. Together they show `vanilla-patches.toml`, `namespace`, `say`, `choice`, `-> stop`, and `-> exit`.

### 4.1 `artillery_briefing`: adding an answer to Pyotr's intercom

**Step 1 — point a vanilla answer at your event.**

Live `cruiser_artillery/vanilla-patches.toml` (entire file):

```toml
[[patch]]
op = "append_answer"
key = "INTERCOM_PETR_1"
text = "artillery.ask"
event = "artillery_briefing"
```

- `key` is the stock dialogue key to edit (no leading `#`; must be ASCII letters/digits/`_`/`-` and must not start with `HFE_`).
- `text` is a **localization key** (`artillery.ask` → `$artillery.ask` in TOML), not literal English prose — write `text = "artillery.ask"` and put the words in `loc/en.toml` / `loc/ru.toml`. (If you put an English sentence here it looks for that literal key in `loc` and fails unless you happened to define a key with that name.)
- `event` is the `name` of a **`scripted_only` event in this same pack** (`artillery_briefing`). It must be `scripted_only` and unambiguous (no duplicate event name in the pack); the compiler inserts its `root_key` for you. Never hardcode `HFE_...` keys in `vanilla-patches.toml`.

**Step 2 — write the event.**

Live start of `events/artillery.hfd`:

```text
// Cruiser Artillery pack events.

namespace cruiser_artillery

event artillery_briefing {
    on: scripted_only

    say PETR center [shadow] {
        $artillery.reply
    }

    -> stop
}
```

- `on: scripted_only` means the runtime's `city_arrival` roller and `schedule_city_event` pools never draw it on their own (unless someone explicitly schedules/opens it by name). It is also the default when `on:` is omitted.
- `say PETR center [shadow] { $artillery.reply }` is a spoken line with Pyotr's portrait centered and shadowed. `{ ... }` holds one `<text_ref>` (`$key` or `"..."`); it can sit on one line (`say PETR center { $artillery.reply }`) or multiple lines.
- `-> stop` ends the dialogue after this line. On a non-choice node it compiles to `<SCR=STOP>`.

**Step 3 — check and preview what the game registers.**

From the `hf_events/` repository directory:

```sh
cd "$HOME/Development_Highfleet/highfleet-allies/events"
HF_EVENTS=./target/x86_64-unknown-linux-gnu/release/hf-events
cargo build --release --locked --target x86_64-unknown-linux-gnu

DIALOGS="$HOME/.local/share/Steam/steamapps/common/HighFleet/Data/Dialogs"
PACK="$HOME/.local/share/Steam/steamapps/common/HighFleet/Modloader/events/cruiser_artillery"

"$HF_EVENTS" check "$PACK" --vanilla "$DIALOGS/english.seria_enc"
"$HF_EVENTS" preview "$DIALOGS" en "$PACK"
"$HF_EVENTS" preview "$DIALOGS" ru "$PACK"
```

`preview <Data/Dialogs> <en|ru> <pack-dir>...` prints the edited stock rows for that language (with `#` prefix) after composing patches against stock tables:

```text
#INTERCOM_PETR_1	<NPC=PETR><SIDE=0><SHADOW=1>Yes, Grand Duke.<ANS=The repairs are taking too long, Pyotr Ignatyevich.><ANS=Pyotr, remind me how to use cruiser artillery.|HFE_CRUISER_ARTILLERY_ARTILLERY_BRIEFING_1>
```

Russian (`ru`):

```text
#INTERCOM_PETR_1	<NPC=PETR><SIDE=0><SHADOW=1>Слушаю Вас, великий князь.<ANS=Петр Игнатьевич, необходимо чтобы ремонт кораблей продвигался быстрее.><ANS=Петр, напомните мне о дальнобойной артиллерии.|HFE_CRUISER_ARTILLERY_ARTILLERY_BRIEFING_1>
```

Compare with stock (`hf-events decode "$DIALOGS/english.seria_enc" en` shows):

```text
#INTERCOM_PETR_1	<NPC=PETR><SIDE=0><SHADOW=1>Yes, Grand Duke.
<ANS=The repairs are taking too long, Pyotr Ignatyevich.>
```

(Stock `.seria_enc` values contain `\n` before `<ANS=`; `LoadDialogue` strips them, and `vanilla_patch` strips them before composing, so the staged row is one line.)

Notice three things:

1. **Stock text and the stock button are untouched.** The original `<ANS=The repairs are taking too long, Pyotr Ignatyevich.>` has **no `|target`** token — in vanilla intercom logic it falls through to the next dialogue entry. `append_answer` preserves it verbatim and appends `<ANS=...|HFE_CRUISER_ARTILLERY_ARTILLERY_BRIEFING_1>` at the end.
2. **Button labels are plain text only.** Patch labels must be non-empty, single-line, and free of control characters and `#<>|{}` (`vanilla-patch` error). Colors/markup belong in scene text, not `append_answer`/`replace_answer` button labels.
3. **Destination-less stock buttons cannot be `replace_answer`ed.** Because `replace_answer` requires `expect_target` to match an existing `|TARGET` token in that slot, `INTERCOM_PETR_1`'s stock button (no `|TARGET`) cannot pass `expect_target`. Use `append_answer` (as this pack does), or `replace_answer` on buttons that do carry a target (see [§9.2](#92-reword-an-existing-answer-replace_answer)).

**Step 4 — inspect the pack's own compiled rows with `stage`.**

`stage` runs the game's own single-pack staging code (`stage_pack` → `compile_source_pack` + `compose_workspace`) and prints what the DLL will register for `en` and `ru` (25 records per language for `cruiser_artillery` 0.4.2: 24 `HFE_` rows including failure relays and the banner label, plus the composed `INTERCOM_PETR_1`):

```sh
"$HF_EVENTS" stage "$PACK" --dialogs "$DIALOGS"
```

Relevant lines (note: `stage` prints summary headers and two-space-indented `KEY<TAB>VALUE` lines **without** the leading `#`):

```text
pack `cruiser_artillery`
en: 25 record(s)
  HFE_CRUISER_ARTILLERY_ARTILLERY_BRIEFING_1	<NPC=PETR><SIDE=0><SHADOW=1><SCR=STOP>Of course, my Duke.
...
  INTERCOM_PETR_1	<NPC=PETR><SIDE=0><SHADOW=1>Yes, Grand Duke.<ANS=The repairs are taking too long, Pyotr Ignatyevich.><ANS=Pyotr, remind me how to use cruiser artillery.|HFE_CRUISER_ARTILLERY_ARTILLERY_BRIEFING_1>
```

Decode the `say` line tag by tag:

| Tag | Where it came from | Meaning |
|---|---|---|
| `<NPC=PETR>` | `say PETR` | Speaker portrait/actor `PETR`. `narrate` would emit `<EVENT>` instead. |
| `<SIDE=0>` | `center` | Portrait side: `left` → `SIDE=1`, `center` → `SIDE=0`, `right` → `SIDE=-1`. Omit side to emit no `<SIDE>` tag (leave current side unchanged). |
| `<SHADOW=1>` | `[shadow]` | Presentation flag. `shadow` (no `=`) defaults to `1`; `shadow=2` emits `<SHADOW=2>` (same for `fadeaway`). |
| `<SCR=STOP>` | `-> stop` on node | Stop dialogue script when the line is dismissed (with node `do:` effects appended after `STOP`, e.g. `<SCR=STOP\|MORAL=-2>`). |
| `Of course, my Duke.` | `$artillery.reply` | Localized line body (`Конечно, князь.` in `ru`). |

When the player clicks the new `INTERCOM_PETR_1` button, HighFleet jumps to `HFE_CRUISER_ARTILLERY_ARTILLERY_BRIEFING_1`, shows Pyotr saying the line, and stops on dismissal. Because this path is a vanilla dialogue jump to an `HFE_` key staged in the global table, it works **without CCU** (it does require `hf_events` enabled so the pack rows are staged).

### 4.2 `city_under_bombardment`: one-line notice with an explicit exit button

Live snippet from `events/artillery.hfd`:

```text
// Shown by CCU when another escadra tries to enter a city under someone else's barrage.
event city_under_bombardment {
    on: scripted_only

    say PETR left [shadow] {
        $bombardment.hold
    }

    choice $bombardment.reply -> exit
}
```

Compiled rows from `stage`:

```text
HFE_CRUISER_ARTILLERY_CITY_UNDER_BOMBARDMENT_1	<NPC=PETR><SIDE=1><SHADOW=1>We cannot send the fleet into a city under bombardment.<ANS=Understood, we will wait until the artillery finishes.|EXIT>
```

and in `ru`: `<NPC=PETR><SIDE=1><SHADOW=1>Мы не можем отправить флот в город под обстрелом.<ANS=Понял, подождём, пока артиллерия не закончит.|EXIT>`.

Lessons from these three lines:

- **Flat sibling attachment:** `choice` is a sibling below `say`, not nested inside `say { ... }`. It attaches to the `card`/`say`/`narrate` node immediately above it in the same block. Putting `choice` as the first line of a block produces `choice-without-speaker`; putting it after a node's `->` jump produces `choice-after-jump`; putting a bare `->` jump on the same node that already has `choice` buttons produces `jump-with-choices`.
- **Short choice form:** when a choice has no gates or `do:` effects, `choice $bombardment.reply -> exit` (no braces needed; `choice $x { -> exit }` is equivalent).
- **Choice `-> stop` and `-> exit` both close directly:** on a choice, `-> stop` and `-> exit` both emit `EXIT` in `<ANS=label|EXIT>` so HighFleet closes the window without generating a blank continuation page. On a non-choice node they differ: `-> stop` emits `<SCR=STOP>` (native stop) and `-> exit` emits `<SCR=EXIT>` (exit). Full table in [§5.4](#54-flow-labels-and-jump-targets).
- **Who opens it:** CCU's `shelling.rs` sets `ENTRY_HOLD_DIALOGUE_PENDING` when a non-owner escadra's move is first blocked (`entry_hold_blocks`) by another escadra's active barrage at the 20 km hold radius, then calls `hf_events` `show_event("city_under_bombardment")` once `map_ready()` is true (see [§8.3](#83-how-ccu-dispatches-cruiser_artillery-in-practice)).

---

## 5. Walkthrough: retaliation cards, gates, effects, and art

This section uses `fuel_depot_fire` (and its two siblings `ruined_docks` and `ammo_depot_explosion`) to cover `card`, `narrate`, `roll`, `if`, `when`, labels, `do:`, failure relays, deprecated aliases, effects, and `media.res`.

### 5.1 Keys and event headers

File header (optional):

```text
namespace cruiser_artillery
```

- Defaults to `pack.toml` `id` if omitted. Sanitized to uppercase `[A-Z0-9_]` for keys (`cruiser_artillery` → `CRUISER_ARTILLERY`).
- Generated keys follow `HFE_<NAMESPACE>_<EVENT>_<N>`:
  - `<prefix>` = `HFE_<NAMESPACE>_<EVENT>` — this is also `base_key` (what `PENDING_EVENT` holds when a pack city event is selected).
  - `root_key` = the first screen node's key, normally `<prefix>_1` (e.g. `HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_1`).
  - `N` counts source screen nodes (`card`/`say`/`narrate`) in allocation order, starting at 1 (`@label` headers themselves consume no number). Explicit `<SCR=CONTINUE|KEY>` links mean numbering gaps never matter.
- Synthesized entries appended after source nodes (identical across languages except where they reference text keys — actually `_FAIL` and `_RELAY_` entries contain only `<SCR=...>` tags so they are byte-identical in every language):
  - `<target>_FAIL` → `<SCR=CONTINUE|<fail_label_key>>` — looked up by HighFleet when `CHECK_` or `DICE=` fails.
  - `HFE_..._RELAY_<k>` (plus its own `_FAIL`) — synthesized pass-through node when two choices share a success target with different failure labels (see [§5.5](#gates-lowering)); its body is `<SCR=CONTINUE|<target_key>>` (or `<SCR=EXIT>` / `<SCR=STOP>` for terminal targets).
  - `<prefix>_BANNER_<LOC_KEY>` — text row for `banner($loc.key)` (one per distinct banner `$key` per event; value is localized).
  - **Edge case — `EXIT_FAIL` (unprefixed global key):** a **gated** choice (`roll` or `if`) whose success target is `-> stop` or `-> exit` puts literal `EXIT` in `<ANS>` and derives its failure relay key as literal **`EXIT_FAIL`** (not `HFE_...` prefixed!). Avoid this spelling — always point `roll`/`if` success at a `@label` and put `-> stop` on the label's node instead (see warning box below). Plain **ungated** `choice $leave -> stop` emits only `<ANS=...|EXIT>` with no `_FAIL` row and is completely safe.

Event header fields (inside `event name { ... }` at the top):

```text
event some_event {
    on: shelling_retaliation
    weight: 1
    // max_fires: 1        // DO NOT RELY ON: metadata only, warns event-attribute-unimplemented
    // cooldown_days: 10   // DO NOT RELY ON: metadata only, warns event-attribute-unimplemented
```

- `on:` omitted → `scripted_only`.
- `weight:` omitted → `10`. Must be a non-negative integer (`u32`). Meaning depends on trigger:
  - `city_arrival` auto-roll: relative weight among `weight > 0` events; `weight: 0` opts out of auto-roll.
  - External `schedule_city_event` roll: relative weight clamped to `weight.max(1)` (`weight: 0` still participates with weight 1).

### 5.2 `fuel_depot_fire` root card and its three choices

Live snippet from `events/artillery.hfd` (lines 26–50):

```text
// Random retaliation events scheduled by CCU at 1000 launched shells. One is picked with equal
// weight and replaces the city event selected for that landing.
event fuel_depot_fire {
    on: shelling_retaliation
    weight: 1

    card title=$fuel_fire.title image=event_hfe_fuel_fire {
        $fuel_fire.body
    }

    choice $fuel_fire.opt_rescue {
        roll 80% -> @rescue_ok else -> @rescue_fail
    }

    choice $fuel_fire.opt_confiscate {
        roll 80% -> @confiscate_ok else -> @confiscate_fail
    }

    choice $fuel_fire.opt_leave {
        do: {
            city_fuel = 0
            banner($fuel_fire.no_fuel)
        }
        -> stop
    }
```

And the labels below them (live, lines 52–94):

```text
    @rescue_ok {
        narrate {
            $fuel_fire.rescue_ok
        }
        do: { city_fuel = 10000 }
        -> stop
    }

    @rescue_fail {
        narrate {
            $fuel_fire.rescue_fail
        }
        do: {
            city_fuel = 5000
            moral -= 2
        }
        -> stop
    }

    @confiscate_ok {
        narrate {
            $fuel_fire.confiscate_ok
        }
        do: {
            trait.kindness -= 1
            trait.fear += 1
            fuel += 1000
        }
        -> stop
    }

    @confiscate_fail {
        narrate {
            $fuel_fire.confiscate_fail
        }
        do: {
            trait.kindness -= 1
            trait.fear += 1
            city_fuel = 0
        }
        -> stop
    }
}
```

Matching prose from live `loc/en.toml` (with `ru` side by side for two keys so you see how clean localization is):

```toml
[fuel_fire]
title = "FUEL DEPOT FIRE"
opt_rescue = "Send a rescue team to put out the fire."
rescue_ok = "Through the crew's coordinated efforts, the fire is extinguished"
no_fuel = "NO REFUEL"
```

In `loc/ru.toml`, the same section is translated (`title = "ПОЖАР В ТОПЛИВОХРАНИЛИЩЕ"`, `$fuel_fire.no_fuel` is `"НЕТ ЗАПРАВКИ"`, etc.) — and only those TOML values change between languages, while the card art name `event_hfe_fuel_fire` and `roll 80%` are shared. The actual staged Russian card row from `stage` keeps identical tags and animation name:

```text
HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_1	<EVENT_CARD>{font=dinpro_48_black_blured}{color=4292005823}{align=2}ПОЖАР В ТОПЛИВОХРАНИЛИЩЕ@10 {animation=event_hfe_fuel_fire} @30{font=dinpro_25_bold_blured}{shift=40}{align=0}По прибытии вы наблюдаете пламя, вырывающееся из земли и пожирающее стоящие рядом дома. Артиллерия подожгла подземное хранилище метана, и теперь газовый факел будет возвышаться над городом ещё очень долго.<ANS=Отправить команду спасателей и прекратить горение.|HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_2|DICE=80><ANS=Приказать конфисковать топливо из наземных запасов.|HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_4|DICE=80><ANS=У нас нет времени помогать.|EXIT|HFE_CITY_FUEL=0|HFE_BANNER=HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_BANNER_FUEL_FIRE_NO_FUEL>
```

Look at what `stage` produced for `fuel_depot_fire` (actual output):

```text
HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_1	<EVENT_CARD>{font=dinpro_48_black_blured}{color=4292005823}{align=2}FUEL DEPOT FIRE@10 {animation=event_hfe_fuel_fire} @30{font=dinpro_25_bold_blured}{shift=40}{align=0}On arrival you see flames bursting from the ground and devouring the houses nearby. The artillery set the underground methane storage alight, and the gas flare will tower over the city for a long time to come.<ANS=Send a rescue team to put out the fire.|HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_2|DICE=80><ANS=Order the fuel confiscated from the ground stocks.|HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_4|DICE=80><ANS=We have no time to help.|EXIT|HFE_CITY_FUEL=0|HFE_BANNER=HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_BANNER_FUEL_FIRE_NO_FUEL>
HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_2	<EVENT><SCR=STOP|HFE_CITY_FUEL=10000>Through the crew's coordinated efforts, the fire is extinguished.
HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_3	<EVENT><SCR=STOP|HFE_CITY_FUEL=5000|MORAL=-2>A mistake by the rescuers turns the pillar of flame straight onto your people. In the end they manage to overcome the inferno.
HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_4	<EVENT><SCR=STOP|KINDNESS=-1|FEAR=1|FUEL=1000>The landing troops easily take the city's last remaining fuel.
HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_5	<EVENT><SCR=STOP|KINDNESS=-1|FEAR=1|HFE_CITY_FUEL=0>The ground storage tanks were empty.
HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_2_FAIL	<SCR=CONTINUE|HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_3>
HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_4_FAIL	<SCR=CONTINUE|HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_5>
```

Walk through what happened here:

1. **One `card` owns all three buttons.** `card` is node `_1`. Its three `choice` blocks compiled to `<ANS=...>` tags appended to `_1` — there is no `<SCR>` on `_1` because buttons carry the routing.
2. **`roll 80% -> @rescue_ok else -> @rescue_fail`** became `<ANS=Send a rescue team to put out the fire.|HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_2|DICE=80>`. `@rescue_ok`'s `narrate` got key `_2`. On success (`DICE=80` passes) the engine continues to `HFE_..._2`. On failure HighFleet looks up `<target>_FAIL` = `HFE_..._2_FAIL`, which the compiler emitted as `<SCR=CONTINUE|HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_3>` (`@rescue_fail`). You never write `_FAIL` keys yourself.
3. **Labels are local to the event.** `@rescue_ok` and `@rescue_fail` inside `fuel_depot_fire` do not collide with `@rescue_ok` and `@rescue_fail` inside `ammo_depot_explosion` — each event resolves its own label map.
4. **Node-level `do:` on a `narrate` rides inside `<SCR=...>`:** `@rescue_fail` has `narrate` (no choices) with `do: { city_fuel = 5000 moral -= 2 }` and `-> stop`, so it lowers to `<EVENT><SCR=STOP|HFE_CITY_FUEL=5000|MORAL=-2>...`. Effects run in listed order after `STOP`, then the player dismisses the result text.
5. **Choice `do:` rides inside `<ANS=...>` and runs on click:** `opt_leave` has `do: { city_fuel = 0 banner($fuel_fire.no_fuel) }` and `-> stop`, lowering to `<ANS=We have no time to help|EXIT|HFE_CITY_FUEL=0|HFE_BANNER=...>`. Clicking it immediately zeroes city fuel and shows the localized "NO REFUEL" / "НЕТ ЗАПРАВКИ" banner, and `EXIT` closes the dialogue. There is no extra node after it (hence `EXIT`, not a relay).

### 5.3 Nodes and presentation attributes

Every screen the player sees is one of `card`, `say`, or `narrate`.

```text
// Full-screen event card (<EVENT_CARD>)
card title=$fuel_fire.title image=event_hfe_fuel_fire music=Bois {
    $fuel_fire.body
}

// Spoken line with speaker portrait
say PETR left [shadow, salute] {
    $bombardment.hold
}

// Narration line without a speaker (<EVENT>)
narrate [music=Duduk_4_ever] {
    $fuel_fire.rescue_ok
}
```

- **`card`:**
  - `title=` **required** (`parse-card-title` error if omitted) — `$loc.key` or `"..."`.
  - `image=` optional — animation name (`ident` or `"string"`); defaults to `event_noimage` when omitted. Vanilla-style event cards are named `event_<name>`; `cruiser_artillery` uses `event_hfe_fuel_fire`, `event_hfe_ruined_docks`, `event_hfe_ammo_depot` from its `media.res`.
  - `music=` and `sound=` optional (`ident` or `"string"`).
  - Lowers to `<EVENT_CARD>` with HighFleet's title/body font template (`hfd-language.md` §5.4). Body text and choices follow.
- **`say <SPEAKER>`:**
  - Vanilla speakers (16, no warning): `PETR`, `DAUD`, `FASIL`, `BOY`, `HIRE`, `OMAR`, `GOVERNOR`, `AIRBORNE`, `LOCAL`, `HISSID`, `HARISHID`, `GIRL`, `SCOUT`, `VETERAN`, `KNIGHT`, `PROPHET`.
  - A speaker ID declared under `tarkhans.toml` (full `HFE_...` ID, e.g. `HFE_PIER_TARKHAN_KAZIMIR`) is also accepted without `npc-custom` warning — **but** native portrait/NPC rendering is not implemented for it yet, so expect no portrait. Any other name warns `npc-custom` and emits `<NPC=NAME>` anyway.
  - Optional side `left` / `center` / `right` (`<SIDE=1>` / `<SIDE=0>` / `<SIDE=-1>`).
- **`narrate`:** emits `<EVENT>` (narration header, no speaker portrait), accepts optional `[attrs]` after `narrate`, never takes a side.
- **Bracket attributes `[...]` on `say` / `narrate`** (comma-separated; order in source does not matter — tags emit in fixed canonical order, documented in `hfd-language.md` §5.2):

  | Kind | Attributes | Emitted tag(s) |
  |---|---|---|
  | Boolean flags | `salute`, `approve`, `nospeak`, `nobottom`, `background_off` | `<SALUTE>`, `<APPROVE>`, `<NOSPEAK>`, `<NOBOTTOM>`, `<BACKGROUND_OFF>` |
  | Flags with optional int | `shadow` (`shadow=1`) or `shadow=2`; `fadeaway` or `fadeaway=N` | `<SHADOW=N>` (`=1` default), `<FADEAWAY=N>` |
  | Key-value | `bg=` (alias `background=`), `illustration=`, `music=`, `sound=`, `ambient=`, `sprite=` (alias `sprite_add=`) | `<BACKGROUND=...>`, `<ILLUSTRATION=...>`, `<MUSIC=...>`, `<SOUND=...>`, `<AMBIENT=...>`, `<SPRITE_ADD=...>` |

  Note `<SPRITE_ADD=...>` is parsed by the renderer but absent from stock English tables; `CLEAR`, `HIRE`, `HANDSHOW_*` etc. have no bracket syntax (avoid `HIRE` as an attribute — `HIRE` is a speaker name, and arbitrary header tags are not an authoring feature).

### 5.4 Flow, labels, and jump targets

Consecutive screen nodes in the same block **auto-advance** to the next node (`<SCR=CONTINUE|NEXT_KEY>` is emitted explicitly — `hfd` never relies on bare `CONTINUE` key adjacency). A block ends when a node has `choice` buttons (routing through buttons) or an explicit `->` terminator. Every block (the event body itself and each `@label { ... }` body) must end with choices or `->` on its last node — otherwise `flow-dangling-end`.

Rules enforced by the compiler:

- **No screen node after an ended node in the same block run:** within a contiguous run of screen nodes (between event start/previous `@label` and the next `@label` or closing `}`), once a node has `choice` buttons or an explicit `->`, adding another `card`/`say`/`narrate` after it produces `flow-unreachable` ("statement is unreachable after ... start a new `@label` block instead"). `@label { ... }` itself is allowed right after a choice-bearing node — that is the normal pattern in `fuel_depot_fire` (choices at top, `@rescue_ok` etc. below).
- **Fall-through into a label:** if a node immediately before an `@label` has neither `choice` buttons nor `->`, it auto-advances into the label's first screen node with `<SCR=CONTINUE|<label_first_key>>` ("falling through into a label is legal" in compiler). `flow-dangling-end` checks the tail node run of each block (`@label` inner body and the final node run after the last label). Prefer explicit `-> @label` jumps for conditional branches and reserve fall-through for simple straight-line scenes so flow stays obvious.
- **Labels:** `@name { ... }` where `name` is an identifier. Must contain at least one `card`/`say`/`narrate` (`label-empty` — you cannot make a pure-effects alias label; jump to a real node). Duplicate `@name` in one event → `label-duplicate`. Nested `@label` inside another `@label` → `parse-nested-label`.
- **`-> @label` and `-> label` are identical** (`@` optional in jump targets; `else -> @fail` and `else -> fail` both work, `@` conventional). Unknown label in `-> @label` → `target-unknown-label`; unknown label in `else ->` → `gate-unknown-label`.
- **Jumps without nodes / duplicates:** `->` as the first statement of a block → `jump-without-node`; `->` combined with `choice` on the same node → `jump-with-choices`; two `->` terminators on one node → `jump-duplicate`.

Target lowering (from `hfd-language.md` §4, verified in `stage`):

| Target | On a node (`<SCR=...>`) | On a choice (`<ANS=label\|...>`) |
|---|---|---|
| `-> @label` | `CONTINUE\|<label_key>` | `<label_key>` (plus any choice `do:` tokens after it) |
| `-> stop` | `STOP` | `EXIT` (closes immediately, no relay page) |
| `-> exit` | `EXIT` | `EXIT` (closes immediately) |
| `-> external("SOME_KEY")` | `CONTINUE\|SOME_KEY` | `SOME_KEY` |

`-> external("SOME_KEY")` jumps to **any raw dialogue key** (`HFE_...` from another event in your pack, or a stock key like `INTERCOM_PETR_1` or `TUTORIAL_RAM_1`). `external` means "outside this event's label map", not necessarily outside your pack. Important caveats:

- It is a **one-way GOTO**: when the destination ends in `-> stop`/`EXIT`, the dialogue closes — there is **no `RETURN` stack**.
- The compiler and `inspect` **do not check** that the `external("...")` key exists or is spelled right. If you jump to another event in your own pack, prefer copying its exact `root_key` (check `stage` or `build` TSV) and verify it appears in both languages' staged rows.

<a id="gates-lowering"></a>

### 5.5 How gates lower: `when`, `if`, `roll`, `_FAIL`, and relay synthesis

Use these three forms (all verified against the compiler):

```text
// 1. Visibility gate: hides the button unless trait.kindness >= 1 (PRECHECK_KINDNESS=1).
choice $fuel_fire.opt_confiscate {
    when trait.kindness >= 1
    -> @confiscate_ok
}

// 2. Roll gate: always shows button, 80% chance to @rescue_ok, 20% to <target>_FAIL -> @rescue_fail.
choice $fuel_fire.opt_rescue {
    roll 80% -> @rescue_ok else -> @rescue_fail
}

// 3. Trait branch gate: button always shows; trait.force >= 2 branches to @ok, else <target>_FAIL -> @fail.
choice $fuel_fire.opt_confiscate {
    if trait.force >= 2 -> @confiscate_ok else -> @confiscate_fail
}
```

You can combine `when` with **one** branch gate (`if` or `roll`):

```text
choice $fuel_fire.opt_rescue {
    when trait.kindness >= 1
    do: { fuel -= 500 }
    roll 80% -> @rescue_ok else -> @rescue_fail
}
```

(The three snippets above — `when`+`->`, `if`, and `when`+`do`+`roll` — were compiled with `hf-events check` during doc verification; 0 errors.)

Gate rules:

- **Trait names:** `fear`, `romani`, `gerat`, `faith`, `right` (alias `order`), `force`, `wealth`, `kindness` (`parse-trait` error otherwise). Optional `trait.` prefix is accepted (`force >= 2` and `trait.force >= 2` both parse, always write `trait.` for clarity).
- **`>=` means "at least N":** `when trait.wealth >= 2` emits `PRECHECK_WEALTH=2`; `if trait.force >= 2` emits `CHECK_FORCE=2`. HighFleet's native `PRECHECK_*`/`CHECK_*` handlers test `trait >= n` — **never equality**, and there are `<`, `==`, or `!=` operators in `.hfd` (`<` isn't even lexed as an operator). For "less than N" logic you must invert your branch layout or use two ordered thresholds — and since `when` only supports `>=`, a button that appears when `wealth < 2` cannot be expressed with `when` alone.
- **`when` hides, `if`/`roll` reroute on failure:**
  - `when` → `PRECHECK_<TRAIT>=N` token: button is **not drawn** when trait `< N`. Uses plain `-> target` (no `else`), because hidden buttons cannot be clicked.
  - `if` → `CHECK_<TRAIT>=N` token: button **is drawn**; on click engine tests `trait >= N` and continues to `<target>` or `<target>_FAIL`.
  - `roll P%` (`chance P%` is a non-deprecated synonym) → `DICE=P` token: `P` must be `1..=99` (`parse-dice-range` error outside that range; `%` sign optional to parser, always write `%` for readability). Button is always drawn; failure goes to `<target>_FAIL`.
  - Both `if` and `roll` require `-> @ok else -> @fail` (`parse-if-else` / `parse-roll-else` if `else ->` missing). `else ->` must name a **label** in the same event (`gate-unknown-label` otherwise) — write `@fail`, not `stop`. Do not add a trailing `->` after an `if`/`roll` clause (`parse-choice-dup-target`).
- **At most one branch gate per choice:** `if` + `roll` on the same choice is rejected (`parse-choice-dup` in parser when two branch clauses repeat the same slot, `choice-double-gate` in compiler when both `check` and `dice` are present — both are compile errors). Duplicate `when` also errors (`parse-choice-dup`).
- **Order of tokens in `<ANS>`:** `<ANS=LABEL|TARGET|PRECHECK_...|CHECK_...|DICE=...|EFFECTS...>` — precheck first, branch gate next, then choice `do:` effects in source order.

**Automatic relay synthesis (no `gate-conflict`):** HighFleet derives the failure key from the literal `<ANS>` target token (`<target>_FAIL`). If two choices point to the **same** success target but different failure labels, pointing both directly at `<target>` would make them share one `<target>_FAIL`. Instead of erroring (`gate-conflict` was removed in 0.12), the compiler rewrites later conflicting choices to a synthesized pass-through key `HFE_..._RELAY_<k>`:

- `HFE_..._RELAY_<k>` → `<SCR=CONTINUE|<original_success_key>>` (or `<SCR=EXIT>` / `<SCR=STOP>` for terminal targets — note if target is `EXIT`, failure relays derive from `EXIT_FAIL`),
- `HFE_..._RELAY_<k>_FAIL` → `<SCR=CONTINUE|<that_choice_fail_label_key>>`.

For example, adding a second `if` choice that also succeeds to `@rescue_ok` with a different failure label produced this in our scratch verification:

```text
<ANS=Send engineers.|HFE_DOC_A_FUEL_TWEAK_RELAY_1|CHECK_FORCE=2>
...
#HFE_DOC_A_FUEL_TWEAK_RELAY_1	<SCR=CONTINUE|HFE_DOC_A_FUEL_TWEAK_2>
#HFE_DOC_A_FUEL_TWEAK_RELAY_1_FAIL	<SCR=CONTINUE|HFE_DOC_A_FUEL_TWEAK_4>
```

So both buttons land on the same success node `_2` and each still reaches its own failure node. You never manage `_FAIL` or `_RELAY_` keys by hand.

**Verified pitfall: do NOT write `roll`/`if` with `-> stop` or `-> exit` as the success target.**

```text
// AVOID THIS: gated terminal success target lowers to <ANS=...|EXIT|DICE=...> + global key "EXIT_FAIL".
choice "Try" {
    roll 50% -> stop else -> @fail
}
```

That applies to both `roll` and `if` when the success target after `->` is `stop` or `exit` (`roll ... -> exit`, `if ... -> stop`). We tested this against the compiler:
- `<ANS>` target token is literal `EXIT`, so the compiler emits a row literally named **`EXIT_FAIL`** (`EXIT_FAIL	<SCR=CONTINUE|...>`) with **no `HFE_` namespace prefix**.
- Two events in the **same pack** doing this with different failure labels both emit an `EXIT_FAIL` row: **`check` reports `0 error(s)`**, `stage` outputs both `EXIT_FAIL` records (last registered wins for **both** events in game because `Dialogue_RegisterStringInGlobalTable` overwrites in place), and `inspect` **rejects the build** (`invalid compiled dialogue record` — duplicate/unprefixed key).
- Two **different packs** emitting `EXIT_FAIL` collide in `compose_workspace` `seen_custom` checks → the later pack is **skipped whole** at launch.

**Correct pattern — gate to a `@label`, put `-> stop` inside the label:**

```text
choice "Try" {
    roll 50% -> @succeeded else -> @failed
}

@succeeded {
    narrate { $result.ok }
    -> stop
}

@failed {
    narrate { $result.fail }
    -> stop
}
```

Here `<ANS>` targets `HFE_<NS>_<EVENT>_2` (a real `HFE_`-prefixed key) and the failure relay is `HFE_<NS>_<EVENT>_2_FAIL` — fully namespaced, collision-free, and `inspect`-clean. Ungated `choice $leave -> stop` / `-> exit` (no `roll`/`if`) needs no label and is fine.
### 5.6 Choice `do:` vs. node `do:` (the #1 trap to avoid)

**`do:` on a `choice` ALWAYS runs on button click — before `if` or `roll` branching, regardless of pass or fail.** It is never a success-only reward block.

```text
choice $fuel_fire.opt_rescue {
    do: { fuel -= 500 }
    roll 80% -> @rescue_ok else -> @rescue_fail
}
```

Here `fuel -= 500` (`FUEL=-500`) runs on **every** click of "Send a rescue team" — the fleet pays 500 fuel even when the 80% roll fails. That is exactly right for an up-front cost. It would be **wrong** if `fuel -= 500` were meant as a reward or penalty that only applies on failure.

Placement inside the choice block does **not** change execution order at runtime (`<ANS>` always executes its action tokens before branching):

- Write `do:` **before** the gate so the source reads clearly and triggers **no** warning.
- Writing `do:` **after** `if`/`roll` compiles and **still runs on every click**, but emits the `choice-do-after-gate` warning so you notice you may have meant success-only behavior.
- Put **success-only rewards/effects** in the target `@ok { ... }` label's `narrate`/`say` `do:` block (like `@rescue_ok { narrate { ... } do: { city_fuel = 10000 } -> stop }`), and failure-only effects in `@fail`'s node `do:` block.

Rules for attaching `do:`, `choice`, and `->`:

| Where you write it | Attaches to | What happens |
|---|---|---|
| `choice ... { do: { ... } ... }` | Inside that choice | Emits `<ANS>` action tokens; runs on click before gate branching. |
| `do: { ... }` directly below `say`/`narrate`/`card` (same block, before any `choice` on that node) | Node above it | Allowed on nodes **without** `choice` buttons. Emits `<SCR=STOP\|EFFECT...>` / `<SCR=CONTINUE\|KEY\|EFFECT...>`. |
| Node-level `do:` on a node that also has `choice` buttons | — | **`effects-on-choice-node` error** (engine would drop `<SCR>` effects next to `<ANS>`). Only `flag.NAME = n` is allowed there because it emits `<TRG=NAME\|n>` header tags, not `<SCR>` tokens. Move other effects into each choice's `do:` or into target `@label`s. |
| Node-level `do:` below a node that already has `choice` buttons | Same node | Also `effects-on-choice-node` if non-`flag` effects are added — `compiler` collects `node.effects` regardless of order relative to `choice`. Write choice effects *inside* `choice { ... }`. |
| `do:` with no `card`/`say`/`narrate` above it in this block | — | **`do-without-node` error** (e.g. first line of event or first line after `@label {`). |

`do:` (with colon) is canonical; `do { ... }` without colon also parses. Inside `{ ... }` blocks and attribute lists, `;` and `,` separators are optional (`do: { city_fuel = 5000 moral -= 2 }` and two-per-line with newlines both parse). Comments are `// ...` or `# ...` to end of line.

### 5.7 Effects (`do:`)

All implemented `.hfd` effect forms and their exact compiled tokens (checked against `src/parser.rs`, `src/compiler.rs`, and `src/runtime/actions.rs`):

| `.hfd` effect | Emitted token | Meaning / constraints |
|---|---|---|
| `gold += 1000` / `gold -= 500` | `GOLD=1000` / `GOLD=-500` | Add/subtract fleet cash (`i32` signed delta). |
| `moral += 2` / `moral -= 1` | `MORAL=2` / `MORAL=-1` | Fleet morale (`morale` also accepted). Used in `fuel_depot_fire` `@rescue_fail` and `ruined_docks` `@restore_fail`. |
| `crew -= 10` | `CREW=-10` | Crew casualties (`-`) or additions (`+`). |
| `fuel += 5000` / `fuel -= 500` / `fuel all` | `FUEL=5000` / `FUEL=-500` / `FUEL=ALL` | Fleet fuel change or fill tanks (`fuel all` native `FUEL=ALL`). Used in `@confiscate_ok` (`fuel += 1000`). |
| `intel += 3` | `INTEL=3` | Add/subtract intel points. |
| `nomove(48)` or `nomove=48` | `NOMOVE=48` | Ground fleet for N hours. |
| `wound(24)` or `wound=24` or `wound` | `WOUND=24` | Wound duration hours (`wound` alone defaults to `24`). |
| `no_repair`, `no_rest`, `no_shipworks`, `no_supplies`, `treason_high` | `NO_REPAIR`, `NO_REST`, `NO_SHIPWORKS`, `NO_SUPPLIES`, `TREASON_HIGH` | Native action tokens handled by HighFleet's `Dialog_ExecuteChoiceActions` (`mainDialogWithChoices`). `no_repair` denies ship repair (shows native `NO_REPAIR` result banner; zeroes repair capacity/clears shipworks). `no_shipworks` / `no_supplies` hide and clear that service for the city. |
| `no_refuel` | `NO_REFUEL` | **`hf_events` hook token** (not stock vanilla): zeroes `CURRENT_LOCATION` fuel reserve (`Location+0x26c`) and pump stock (`+0x274`) without needing a banner. |
| `city_fuel = 10000` | `HFE_CITY_FUEL=10000` | **`hf_events` hook token**: sets city fuel reserve and pump stock to `<tonnes>` (non-negative `u32` in `.hfd`; converted to internal tonnes×1000 float units). `city_fuel = 0` clears both (`fuel_depot_fire` `opt_leave`, `@confiscate_fail`). |
| `city_ammo = 0` / `city_ammo = 500` | `HFE_CITY_AMMO=<n>` | **`hf_events` hook token**: sets every existing city shop ammo stack count to `n` via `AddAmmoToLocation` (`0` removes all stacks). Non-negative `u32` at parse; runtime applies only for values `<= i32::MAX` (larger logs warning and skips). Does not add brand-new ammo types not already in the shop — use `ammo_gift` for player stock. |
| `city_ammo /= 10` | `HFE_CITY_AMMO_DIV=10` | **`hf_events` hook token**: floor-divides every existing city shop ammo stack count by divisor (`divisor` must be positive: `parse-divide` if `0` at parse, runtime requires `1..=i32::MAX`). `ammo_depot_explosion` `@rescue_ok` uses `/= 10` (city keeps ~10% of each stack). |
| `city_repair_scale(50)` | `HFE_CITY_REPAIR_SCALE=50` | **`hf_events` hook token**: scales city repair capacity (`Location+0x278`), live landing-pad repair bonuses, and landed player ships' repair bonus by `<percent>` (non-negative `u32`). Used in `ruined_docks` `@restore_ok` (`50` = 50%). |
| `fleet_parts += 150` / `fleet_parts -= 20` | `HFE_FLEET_PARTS=150` / `HFE_FLEET_PARTS=-20` | **`hf_events` hook token**: adds/subtracts player fleet spare parts (`Escadra+0x478`, signed delta). Used in `ruined_docks` `@scavenge_ok`. |
| `ammo_gift("130mm", 50)` | `HFE_AMMO_GIFT=130mm:50` | **`hf_events` hook token**: adds `<count>` (non-negative `u32`) shells of a random priced ammo record matching the caliber label to the **player profile** (not city shop). Label must match `[A-Za-z0-9_.-]+` (`parse-ammo-label` otherwise). Used in `ammo_depot_explosion` `@scavenge_ok` with three calls in one `do:` block (all three tokens emit and execute in order). |
| `banner($loc.key)` | `HFE_BANNER=<generated_key>` | **`hf_events` hook token**: looks up the generated localized banner row via `Gui_LookupStringByKey` and shows it in native `Gui_CreateMessagePanel` (the big result banner panel). Takes `$loc.key` only (`parse-banner`). |
| `continue_native_event` | `HFE_CONTINUE_NATIVE_EVENT` | **`hf_events` hook token**: restores the native `PENDING_EVENT` key saved when a pack city event replaced it, so the native city event for that landing plays after this pack event ends. |
| `trait.faith += 1` / `trait.kindness -= 1` | `FAITH=1` / `KINDNESS=-1` | Personality trait delta (all 9 trait names accepted; `trait.force`, `trait.wealth`, etc.). |
| `medal.gerat -= 1` | `LEVEL_GERAT=-1` | Personality medal/level delta (`LEVEL_<TRAIT>`). |
| `loyalty(FASIL) += 1` | `FASIL=1` | Tarkhan loyalty (`3` = one star). Native only for the **14 vanilla loyalty NPCs** (`PETR`, `DAUD`, `FASIL`, `BOY`, `OMAR`, `GOVERNOR`, `AIRBORNE`, `GIRL`, `HISSID`, `HARISHID`, `SCOUT`, `VETERAN`, `KNIGHT`, `PROPHET` — not `HIRE` or `LOCAL`); others warn `loyalty-custom-npc`. |
| `join("Intrepid")` or `join("Nomad", DAUD)` | `JOIN=Intrepid` / `JOIN=Nomad,DAUD` | Add a stock ship design (and optionally assign an NPC to it) to the fleet. Empty design → `join-empty` error; design name format/existence is not statically checked. |
| `leave(DAUD)` | `LEAVE=DAUD` | Dismiss an NPC from the fleet. |
| `flag.MY_FLAG = 1` | `<TRG=MY_FLAG\|1>` (node header) or `TRG=MY_FLAG\|1` (`<ANS>` token) | Set a named **profile trigger** (`i32` value). Stored in `profile.seria` by vanilla HighFleet — this is the native way to remember campaign state. |
| `flag.MY_COUNTER += 1` | `TRG_ADD=MY_COUNTER\|1` | Increment a profile trigger — **unverified**: warns `trigger-add-unverified` because `TRG_ADD` appears in no vanilla table row (only a decompiler docstring). Prefer reading state in a code mod or setting explicit values with `=`. Also not allowed on choice nodes (see `effects-on-choice-node` above). |
| `raw("TOKEN1\|TOKEN2")` | `TOKEN1\|TOKEN2` (verbatim) | Escape hatch emitting raw `\|`-separated action tokens inside `<SCR>` or `<ANS>`. Unvalidated — if the engine or `hf_events` hook does not recognize a token, it is ignored. |

### 5.8 What the three artillery events do differently

`ruined_docks` and `ammo_depot_explosion` reuse the exact same grammar shapes as `fuel_depot_fire`, varying only presentation and effects:

- **`ruined_docks`** (`on: shelling_retaliation`, `weight: 1`, `card image=event_hfe_ruined_docks`):
  - `opt_restore` → `roll 80% -> @restore_ok else -> @restore_fail`: success runs `do: { city_repair_scale(50) }` (partial repair capacity, 50%); failure runs `moral -= 2` and `no_repair` together on one `narrate` node (`<SCR=STOP|MORAL=-2|NO_REPAIR>`).
  - `opt_scavenge` → `roll 80% -> @scavenge_ok else -> @scavenge_fail`: success pays `trait.kindness -= 1`, `trait.fear += 1`, `fleet_parts += 150`; failure pays `kindness`/`fear` and `no_repair`.
  - `opt_leave` → `do: { no_repair }` then `-> stop` → `<ANS=...|EXIT|NO_REPAIR>` (native `NO_REPAIR` runs on click and closes).
- **`ammo_depot_explosion`** (`on: shelling_retaliation`, `weight: 1`, `card image=event_hfe_ammo_depot`):
  - `opt_rescue` → `roll 80%`: success `city_ammo /= 10` (shop stock drops to 10%, some saved), failure `city_ammo = 0` (secondary detonation wipes shop ammo).
  - `opt_scavenge` → `roll 80%`: success gives `trait.kindness -= 1`, `trait.fear += 1` and three `ammo_gift(...)` lines (`"130mm", 50`, `"180mm", 5`, `"100mm", 100`) — all three compile in order into `<SCR=STOP|KINDNESS=-1|FEAR=1|HFE_AMMO_GIFT=130mm:50|HFE_AMMO_GIFT=180mm:5|HFE_AMMO_GIFT=100mm:100>`; failure zeroes shop ammo and applies `kindness`/`fear` cost.
  - `opt_leave` → `do: { city_ammo = 0 }` then `-> stop`.

Notice `fuel_depot_fire` and `ammo_depot_explosion` both use `opt_leave` with `city_* = 0` without a `banner`, while `fuel_depot_fire` adds `banner($fuel_fire.no_fuel)` so the player gets an explicit on-screen "NO REFUEL" / "НЕТ ЗАПРАВКИ" notice. `no_repair` shows HighFleet's own native banner automatically.

### 5.9 Deprecated 0.12.x aliases (removal in 0.13.0)

These old spellings still compile in **0.12.x** but emit `deprecated-syntax` warnings, and are scheduled for **removal in 0.13.0**. Write the right-hand column in all new packs (and migrate existing packs now — `cruiser_artillery` 0.4.2 uses the new forms):

| Deprecated 0.12.x spelling | Replacement in current syntax | Notes |
|---|---|---|
| `require: trait.x >= N` or `require trait.x >= N` | `when trait.x >= N` | Both emit `PRECHECK_<T>=N` (hide button below N). |
| `test: trait.x >= N on_fail -> @fail` (also optional `:`) | `if trait.x >= N -> @ok else -> @fail` | Old `test:` had an implicit/bare branch target and `on_fail`; new `if` makes success and failure explicit with `->` arrows. |
| `dice: 80% on_fail -> @fail` (or `dice 80 on_fail -> @fail`) | `roll 80% -> @ok else -> @fail` | Old `dice:` used `on_fail`; new `roll` uses `else ->`. `chance` remains a valid non-deprecated synonym of `roll`. |
| `trait.force = 2` (or `when force = 2`) | `trait.force >= 2` | `=` is still interpreted as `>=` (HighFleet `CHECK_`/`PRECHECK_` semantics), **not equality** — warning tells you this. |
| `:` after `when`/`if`/`roll` (e.g. `if:`) | Omit optional `:` | Colon is accepted on `when`, `if`, `roll`, `do` for compatibility; only the legacy keywords/operators above trigger `deprecated-syntax` warnings, and colon itself is optional grammar. Keep `do:` because it reads clearly as a label. |

Check your packs with `hf-events check` and treat every `deprecated-syntax` warning as a to-do before `0.13.0`.

### 5.10 Custom card art and `media.res`

HighFleet's `Media` system loads HGE resource scripts (`.res`) defining `Texture` and `Animation` (and `Sound`) blocks. `hf_events` mounts a staged pack's `media.res` into the live `Media` manager **lazily, on the game thread, the first time a pack city event is selected or `show_event` runs** (and on F9 if that pack's script was not already mounted). That runs after `Init_HGE`, avoiding startup worker-thread races.

Live `cruiser_artillery/media.res` (entire file):

```text
Texture HFE_CRUISER_ARTILLERY_CARD1_TEX
{
 filename = Modloader/events/cruiser_artillery/tex/card1.png
 resgroup = 0
}

Texture HFE_CRUISER_ARTILLERY_CARD2_TEX
{
 filename = Modloader/events/cruiser_artillery/tex/card2.png
 resgroup = 0
}

Texture HFE_CRUISER_ARTILLERY_CARD3_TEX
{
 filename = Modloader/events/cruiser_artillery/tex/card3.png
 resgroup = 0
}

Animation event_hfe_fuel_fire
{
 texture = HFE_CRUISER_ARTILLERY_CARD1_TEX
 rect = 0,0,600,400
 hotspot = 300,200
 zorder = 0.000000
 resgroup = 0
 frames = 1
}

Animation event_hfe_ruined_docks
{
 texture = HFE_CRUISER_ARTILLERY_CARD2_TEX
 rect = 0,0,600,400
 hotspot = 300,200
 zorder = 0.000000
 resgroup = 0
 frames = 1
}

Animation event_hfe_ammo_depot
{
 texture = HFE_CRUISER_ARTILLERY_CARD3_TEX
 rect = 0,0,600,400
 hotspot = 300,200
 zorder = 0.000000
 resgroup = 0
 frames = 1
}
```

And `artillery.hfd` references those animation names directly:

```text
card title=$fuel_fire.title image=event_hfe_fuel_fire { $fuel_fire.body }
card title=$ruined_docks.title image=event_hfe_ruined_docks { $ruined_docks.body }
card title=$ammo_depot.title image=event_hfe_ammo_depot { $ammo_depot.body }
```

Rules for pack art:

1. **Put PNG atlases inside your pack, never in `Media/Tex/` root.** At startup HighFleet's `Texture_LoadAllFromFolder` (`0x140170e30`) scans `Media/Tex/*.png` non-recursively, strips `.png` and its last character, and indexes by `atoi(last_char) - 1` — a non-digit filename ending produces index `-1` collisions. Keep textures at `Modloader/events/<pack>/tex/<name>.png` and reference them with game-relative **forward-slash** paths (`filename = Modloader/events/<pack>/tex/card1.png`). `hf_events` stages pack media script paths as game-relative paths with forward slashes.
2. **Use unique `Texture` and `Animation` names with a pack prefix.** `cruiser_artillery` prefixes textures `HFE_CRUISER_ARTILLERY_...` and animations `event_hfe_...`. HGE follows **first-definition-wins**: vanilla `Media/media.res` loads first, so redefining a vanilla animation name in a pack script is ignored (and likewise your animation cannot override vanilla by reusing its name). Renaming an animation in your pack also requires a restart (already-mounted `media.res` scripts are not re-parsed on F9).
3. **Rectangles and hotspots:** `rect = x,y,w,h` selects the sprite region inside `tex/card1.png`; `hotspot = w/2,h/2` centers it (`300,200` for a `600x400` card rect, matching vanilla `event_*` proportions). `frames = 1` for a static card image (`zorder = 0.000000`, `resgroup = 0`).
4. **Event card animation naming:** `image=` on `card` passes its string into `{animation=...}` in the `<EVENT_CARD>` template. Vanilla card images are named `event_<name>` (like `event_daavat`) — follow that convention (e.g. `event_my_pack_<scene>`). `check` does **not** verify the animation exists or that the PNG file is on disk, and `inspect` does not render art — verify in game (or F9 preview).
5. **Full-screen backgrounds and music/sound:** a background `Animation bg_my_pack { ... }` (`1920x1080`) can be referenced as `bg=bg_my_pack` in `say`/`narrate` brackets (`[bg=bg_my_pack]`). For audio, `sound="Media\\Snd\\custom\\bell.wav"` (escaped backslashes in `.hfd`/TOML string as required by syntax) can play a `.wav` by relative path, or define `Sound <name> { filename = ... resgroup = 3 }` in pack `media.res` and reference `music=`/`sound=` by name. Test sound playback in game — host tools do not validate audio paths.

---

## 6. CLI tools and the dev hotkey loop

### Host CLI basics

There is no globally installed `hf-events` command by default. Two equivalent ways to run it:

- This crate lives at `highfleet-allies/events/` and its `.cargo/config.toml` sets `build.target = "x86_64-pc-windows-msvc"` (matching sibling Allies crates). On a Linux host you must pass an explicit **host target** (`--target x86_64-unknown-linux-gnu`) to build or run the host `hf-events` CLI — omitting `--target` selects the Windows MSVC target. On Windows, plain `cargo build --release --locked` builds a native `hf-events.exe` in `target/release/`.
- From `highfleet-allies/events/` after `cargo build --release --locked --target x86_64-unknown-linux-gnu`, call `./target/x86_64-unknown-linux-gnu/release/hf-events ...` (fastest once built; builds only the host Linux CLI, never the Windows DLL).
- Or run via cargo with an explicit target separator: `cargo run --release --locked --target x86_64-unknown-linux-gnu -- <subcommand> ...` (note the `--` before `<subcommand>`).
- (On Windows or with `RUSTFLAGS` host config you can also `cargo install --path . --locked` to put `hf-events` in `~/.cargo/bin`; verify with `cargo install --path . --locked --target x86_64-unknown-linux-gnu` on Linux so cargo does not install a Windows binary under Wine.)

The Windows game DLL does **not** invoke this CLI — it links the same library crate (`src/lib.rs`, `staging.rs`, `compiler.rs`) inside the game process.

### CLI cheat sheet (verified flags from `src/bin/hf_events.rs`)

Set shared paths once so commands below copy-paste cleanly:

```sh
cd "$HOME/Development_Highfleet/highfleet-allies/events"
HF_EVENTS=./target/x86_64-unknown-linux-gnu/release/hf-events
DIALOGS="$HOME/.local/share/Steam/steamapps/common/HighFleet/Data/Dialogs"
GAME="$HOME/.local/share/Steam/steamapps/common/HighFleet"
PACK="$GAME/Modloader/events/cruiser_artillery"

cargo build --release --locked --target x86_64-unknown-linux-gnu
```

| Command | What it does | Example (copy-pasteable) |
|---|---|---|
| `new <dir> [--id <id>] [--name <name>] [--lang en\|ru\|en,ru]` | Scaffolds a fresh v0.12-syntax source pack (`pack.toml` with `version = "0.1.0"`, commented `load_after`, `events/main.hfd` with `city_arrival` + `briefing` events, `loc/<lang>.toml`). Default `--id` is directory basename, default `--name` is `id`, default `--lang` is `en`. **Refuses to overwrite a non-empty directory.** | `"$HF_EVENTS" new /tmp/opencode/my_artillery_pack --id my_artillery_pack --name "Artillery Follow-up" --lang en,ru` |
| `check <pack> [--vanilla <file.seria_enc>] [--dialogs <dir>]` | Compiles pack in memory, prints every diagnostic to stderr (`warning[code]: ...` / `error[code]: ...`), summary `0 error(s), N warning(s)`, and `pack '<id>': X event(s), Y dialogue node(s), Z language(s)` on stdout. Exits `0` on warnings-only, `1` on any error. `--vanilla` checks generated keys against that single table (`english.seria_enc` → `en` decode, filename `russian.seria_enc` → `ru`, anything else assumed `en`). | `"$HF_EVENTS" check "$PACK" --vanilla "$DIALOGS/english.seria_enc"` |
| `stage <pack> --dialogs <Data/Dialogs>` | Runs the DLL's own single-pack staging pipeline (`compile_source_pack` + `order_packs` + `compose_workspace` over that one pack) and prints `pack '<id>'`, `<lang>: N record(s)` headers, and 2-space-indented decoded `KEY<TAB>VALUE` rows (incl. composed vanilla rows in that language). Requires `--dialogs`. Strict on `stage.errors` (single-pack conflicts, patch errors); does not print warnings to stdout. | `"$HF_EVENTS" stage "$PACK" --dialogs "$DIALOGS"` |
| `preview <Data/Dialogs> <en\|ru> <pack1> [pack2 ...]` | Compiles each pack strictly (`check_pack`), sorts by **`pack.id`**, and runs strict `compose_checked` (fails whole command on **any** vanilla slot/key collision). Prints each modified stock row as `#KEY<TAB>value` for the requested language. Reads both `english.seria_enc` and `russian.seria_enc`. | `"$HF_EVENTS" preview "$DIALOGS" en "$PACK"` |
| `build <pack> [--out <dir>] [--vanilla <file>] [--dialogs <dir>]` | Writes review artifacts to `<pack>/build` (or `--out`): `dialogs/<lang>.seria_enc` and `.tsv` (pack's `HFE_` rows only), `vanilla/<lang>.seria_enc` and `.tsv` (composed vanilla rows — **requires `--dialogs`** if pack has vanilla patches, else `vanilla-patch-dialogs` error), `events.json`, and `README.txt`. Strict like `preview` on patches. Never point `--out` at `Data/Dialogs`. | `"$HF_EVENTS" build "$PACK" --out /tmp/opencode/ca_build --dialogs "$DIALOGS"` |
| `inspect <build-dir>` | Validates a **built** `build/` directory (`events.json` + encrypted `dialogs/*.seria_enc` fragments and `vanilla/*.seria_enc`): framing, duplicate keys, `HFE_` key format, declared `root_key` and Tarkhan greeting keys present, EN/RU key sets equal (for non-empty sets). Prints `<pack>: <lang>: N dialogue record(s)` and patched counts. Does **not** resolve `external("...")` targets or check images. | `"$HF_EVENTS" inspect /tmp/opencode/ca_build` |
| `decode <file.seria_enc> <en\|ru> [--out <file.tsv>]` | Decrypts a stock or built `.seria_enc` and prints/writes `#KEY<TAB>value` TSV. Note stock values can span lines (newlines before `<ANS>`). | `"$HF_EVENTS" decode "$DIALOGS/english.seria_enc" en --out /tmp/opencode/stock_en.tsv` |
| `keys <file.seria_enc> <en\|ru>` | Lists all `#KEY` names in a table, one per line (handy for checking whether an `external("...")` stock key exists: `"$HF_EVENTS" keys ... \| grep ...`). | `"$HF_EVENTS" keys "$DIALOGS/english.seria_enc" en` |
| `preflight <game-dir>` | Host-only validator for **built** Tarkhan packs: scans `<game-dir>/Modloader/events/<pack>/build/events.json` (only `build/` subfolders with `events.json`), loads overlays, checks rows don't collide with stock `en`/`ru` or other Tarkhan packs, and checks `Objects/Designs/<flagship>.seria` exists with exact case. | See [§10.2](#102-checking-a-tarkhan-pack-on-the-host) for a safe scratch-dir invocation. |

About `events.json` (produced by `build`): lists `pack`, `languages`, `vanilla_patches`, `tarkhans` (if any), and `events` entries with `namespace`, `name`, `base_key`, `root_key`, `trigger`, `weight`, `max_fires`, `cooldown_days`, and `node_count` (`source screen nodes + _FAIL relays + pass relays` — banner label rows are separate dialogue entries, not counted in `node_count`).

### Dev loop without game restart: `enabled = true` + `test_event` + F9

Once the DLL is installed and your pack source sits in `<HighFleet>/Modloader/events/<pack>/`, you can iterate on `.hfd` and `loc` prose in seconds:

1. Edit `<HighFleet>/Modloader/config/hf_events.toml` (before launching):

   ```toml
   enabled = true
   test_event = "cruiser_artillery.fuel_depot_fire"
   # test_hotkey_vk = 120    # optional Win32 VK code; default 120 = F9; 0 disables hotkey
   ```

   `test_event` accepts three name forms:
   - `<pack_id>.<name>` or `<namespace>.<name>` — e.g. `"cruiser_artillery.fuel_depot_fire"` (dotted names are matched first, recommended to avoid collisions),
   - bare `<name>` — e.g. `"fuel_depot_fire"` (matches the first pack in sorted scan order containing that event name — prefer dotted when multiple packs could share a name).

   The matching works **regardless of `on:` trigger**: `fuel_depot_fire` has `on: shelling_retaliation`, yet F9 opens it directly without scheduling or a barrage. Use `"cruiser_artillery.artillery_briefing"` or `"cruiser_artillery.city_under_bombardment"` just the same (changing which `test_event` is configured requires a game restart because `hf_events.toml` is read at launch).

2. **Launch HighFleet once** (config changes — including adding `test_event` or changing `test_hotkey_vk` — only take effect on a fresh launch). The Modloader log should contain:
   ```text
   hf_events: dev test_event `cruiser_artillery.fuel_depot_fire` ready; press VK 120 (default F9) on the campaign map with no dialogue open to hot-reload its pack and show it
   ```
   (If the `SomethingInputTask` input hook session fails to install due to an external conflict, optional hooks warn and core pack staging still works; `SomethingInputTask` is only hooked when `test_event` is non-empty.)

3. On the **strategic campaign map with no dialogue open**, press **F9**. What happens on that key-down edge (`reload_and_show_test_event` in `src/runtime/state.rs`):
   - Recompiles source packs from `Modloader/events/` on the spot (compile errors from a broken pack are logged in full to the Modloader log and that pack is skipped; other packs still compile).
   - Picks the event matching `test_event` (dotted `<namespace>.<name>` / `<pack_id>.<name>` preferred over bare `<name>`).
   - Encodes **that pack's own dialogue entries** (`entries_by_language`) for the active `coreLanguage` — falling back to the pack's primary-locale entries if the active language is not declared — and registers them via `Dialogue_RegisterStringInGlobalTable` inside an `INJECTING` guard (so launch row re-injection does not immediately overwrite them). Rows that fail code-page encoding (e.g. Cyrillic while playing in `en`) are skipped with a count warning.
   - Mounts that pack's `media.res` if not already mounted in this session.
   - Calls `Dialog_FormStrings` on the **freshly compiled `event.root_key`** — so newly added nodes, changed labels, and changed branch targets at those keys open immediately.
   - If `test_event` is not found in any compiling source pack, it logs a warning and falls back to launch-staged `show_event` metadata.

4. Edit `.hfd` or `loc/en.toml` (or `loc/ru.toml` for the active game language) and press **F9** again. Prose changes, gate percentage changes, added labels, and new outcome screens appear without restarting HighFleet.

5. **Know the hot-reload boundaries before trusting what you see on F9** (full list also in [Current Limitations](#current-limitations)):

   | Change you make | Reflected by F9? | Why / what to do |
   |---|---|---|
   | Edit pack prose in `loc/en.toml` for a scene line (`$fuel_fire.body`, `$artillery.reply`) | **Yes** | Pack `HFE_...` dialogue rows are re-encoded and overwritten in place in the live table. |
   | Edit `.hfd` `roll`, `if`, `when`, labels, choices, `do:` effects inside pack events | **Yes** (for the opened event graph) | Freshly compiled `root_key` and its keys are registered and opened. |
   | Edit `artillery.ask` (button text of `append_answer` on `INTERCOM_PETR_1`), `vanilla-patches.toml`, or `tarkhans.toml` | **No** | F9 registers only `entries_by_language` (pack's own `HFE_` rows + banner label rows), **not** composed vanilla patch rows, and does not rebuild Tarkhan greeting staging beyond what's in `entries` (vanilla `INTERCOM_PETR_1` row is only patched at launch composition). Restart HighFleet. |
   | Add a new event, rename an event, change `weight:` or `on:` trigger, then trigger it via CCU / `city_arrival` / `schedule_city_event` | **No** | `EVENT_META` is a `OnceLock<Vec<CompiledEventMeta>>` set once at launch. `schedule_city_event`, `city_arrival` auto-roll, and `show_event` name lookup all read `EVENT_META` from launch. F9 only updates dialogue strings and directly opens `test_event`. Restart to test new trigger metadata. |
   | Edit `pack.toml` (`id`, `languages`, `load_after`) or cross-pack collisions / multi-pack order | **No** | F9 calls `compile_source_pack` per folder without `order_packs`/`compose_workspace` and reads launch `pack.toml` metadata for `EVENT_META`. Always verify final multi-pack behavior after a clean restart. |
   | Edit `media.res`, rename an `Animation`, or change an already-drawn texture/animation definition | **No** | Each `media.res` script path is parsed at most once per session (`MEDIA_MOUNTED` for launch scripts, `EXTRA_MEDIA_MOUNTED` set for dev-added scripts), and HGE is first-definition-wins. Restart HighFleet after changing art definitions. (A brand-new pack's never-mounted `media.res` will mount on its first F9 press.) |
   | Edit `Modloader/config/hf_events.toml` (`enabled`, `test_event`, `test_hotkey_vk`) | **No** | Config is stored in `DevConfig` at `init()`; F9 never re-reads it. Restart HighFleet. |
   | Switch game language in Options after pressing F9 | Launch rows restored | Language toggle clears the dialogue table (`LoadDialogue`) and `hf_events` re-registers launch `STAGED` rows on next lookup. Press F9 again after switching language to re-apply dev changes for that language. |

**City-effect caveat while testing on the map:** when you preview `fuel_depot_fire` from the strategic map with F9 (not landed at a city), `CURRENT_LOCATION` is not an active landed city (`0`), so `city_fuel`, `city_ammo`, and `city_repair_scale` safely do nothing (`no_refuel` logs a warning). Meanwhile `banner(...)`, `moral`, `fuel`, `trait.*`, and `ammo_gift(...)` **do execute on your live profile/fleet**. Test on a non-ironman scratch campaign save, not your main campaign.

To check trigger scheduling itself (`schedule_city_event` → landing replacement), test in campaign with CCU (or a small code-mod test call) after a restart — F9 alone never arms scheduled city events.

---

## 7. Diagnostic Codes

`check` prints diagnostics to stderr as `<path>:<line>: warning[code]: message` (or `error[code]` / plain file-level form) and exits `1` if any error-severity diagnostic exists. Warnings never fail `check`. The game DLL logs the same `compile_source_pack` warnings and errors through `log::warn!` / `log::error!` at launch; a pack with any error is skipped whole.

| Code | Severity | Cause / fix |
|---|---|---|
| `pack-read`, `pack-toml`, `pack-table` | error | `pack.toml` missing/unreadable, invalid TOML, or root is not a TOML table. |
| `pack-required`, `pack-type`, `pack-id` | error | Missing `id`; field has wrong TOML type (e.g. `authors` not an array of strings); `id` contains characters outside ASCII letters/digits/`_`/`-`. |
| `pack-language-unsupported`, `pack-language-duplicate` | error | `languages` lists anything other than `en`/`ru`, or lists the same language twice. |
| `loc-missing` | error | `languages` lists a language with no `loc/<lang>.toml` on disk. |
| `loc-read`, `loc-toml`, `loc-table` | error | `loc/<lang>.toml` unreadable (`loc-read`), invalid TOML syntax (`loc-toml`), or root is not a TOML table (`loc-table`). |
| `loc-type`, `loc-duplicate` | error | A `loc` value is neither a string nor a sub-table (e.g. integer `x = 5` or array — prose values must be quoted strings: `loc-type`), or two TOML paths flatten to the same dotted key (e.g. `[a] b.c = "x"` and `[a.b] c = "y"`): `loc-duplicate`. |
| `pack-events-missing` | warning | Pack has no `events/` directory (valid only for pure metadata/patch packs — note `vanilla-patches` `append_answer` needs a `scripted_only` event, while `replace_answer` alone can ship without events). |
| `loc-extra` | warning | A `loc/<stem>.toml` file exists whose `<stem>` is not listed in `pack.toml` `languages` (not loaded!). Add it to `languages` or remove the file. |
| `event-duplicate` | error | Two events share the same `namespace` and `name` (including namespace collisions across `.hfd` files in the same pack). |
| `event-empty` | error | Event contains no screen nodes (`card`/`say`/`narrate`) anywhere in its body (including inside labels), so no `root_key` exists. |
| `label-empty`, `label-duplicate` | error | `@label { ... }` has no `card`/`say`/`narrate` inside it, or two labels in one event share a name. |
| `parse-nested-label` | error | `@label` declared inside another `@label` block instead of at event level. |
| `choice-too-many` | error | More than 3 `choice` buttons attached to one screen node. |
| `choice-without-speaker` | error | `choice` has no `card`/`say`/`narrate` above it in the same block to attach to. |
| `choice-after-jump` | error | `choice` placed after the node's explicit `->` terminator (move choices above `->` or to a new `@label`). |
| `choice-illegal-char` | error | Choice button text contains `\|` or `>` (breaks `<ANS>` parsing). |
| `parse-choice` / `parse-choice-dup` | error | Malformed `choice` syntax, or duplicate clause of the same kind (`when` twice, or two `if`/`roll` branch clauses). |
| `choice-double-gate` | error | One choice carries both a trait branch gate (`if`/`test:`) and a roll gate (`roll`/`dice:`). |
| `parse-choice-dup-target` | error | Trailing `-> target` written after `if`/`roll` already supplied both `-> @ok` and `else -> @fail` targets. |
| `parse-if-else`, `parse-roll-else` | error | `if` or `roll` missing `else -> @label` after its success `-> target`. |
| `parse-check-fail`, `parse-dice-fail` | error | Legacy `test:` missing `on_fail -> @label` or legacy `dice:` missing `on_fail -> @label`. |
| `parse-dice-range` | error | `roll`/`dice` percentage is not an integer in `1..=99`. |
| `gate-unknown-label` | error | `else ->` (or legacy `on_fail ->`) names a label not declared in this event. |
| `target-unknown-label` | error | `-> @label` names a label not declared in this event. (`-> external("KEY")` is **not** checked by this code.) |
| `flow-dangling-end` | error | The final screen node of a block has no `choice` buttons and no explicit `->` terminator (`-> stop`, `-> exit`, `-> @label`, `-> external(...)`). |
| `flow-unreachable` | error | A statement (screen node, label, etc.) follows a node in the same block that already ended in `choice` buttons or `->`. |
| `do-without-node` | error | Block-level `do:` appears before any `card`/`say`/`narrate` in its block (put it below a node, or inside `choice { do: ... }`). |
| `jump-without-node` | error | Block-level `->` appears before any screen node in its block. |
| `jump-with-choices` | error | Bare `->` jump written on a node that also has `choice` buttons (move routing into the choices). |
| `jump-duplicate` | error | Two `->` terminators written on the same node. |
| `effects-on-choice-node` | error | Node-level `do:` has effects other than `flag.<name> = <n>` on a node with `choice` buttons (engine would drop them). Move to choice `do:` or target `@label`. |
| `do:` placement warning (`choice-do-after-gate`) | warning | `do:` written after `if`/`roll`/`test:`/`dice:` inside a choice — it **still runs on every click**, before branching. Move `do:` above the gate for clarity, or move success-only effects into `@ok`'s label block. |
| `deprecated-syntax` | warning | `require:`, `test:`, `dice:`, or `=` trait operator used — still compiles in 0.12.x, **removed in 0.13.0**. Migrate to `when`, `if ... else`, `roll ... else`, `>=`. |
| `parse-*` (other) / `lex-*` | error | Syntax or lexer error: `lex-unterminated` (unclosed string/comment), `lex-escape` (invalid `\` escape — only `\"`, `\\`, `\n`, `\t` valid), `lex-int` (integer out of `i32` range), `lex-char`/`lex-label`/`lex-loc`/`lex-minus`, `parse-expect`, `parse-ident`, `parse-string`, `parse-int`, `parse-negative` (negative where non-negative `u32` required), `parse-target`, `parse-trait` (unknown trait name or invalid operator — note `=` warns `deprecated-syntax`, `<` fails earlier with `lex-char`), `parse-assignment`, `parse-delta`, `parse-divide` (`city_ammo /= 0`), `parse-effect`, `parse-banner` (`banner` arg not `$loc.key`), `parse-ammo-label` (`ammo_gift` label bad chars), `parse-card-attr`, `parse-card-title` (missing `title=`), `parse-attr`, `parse-text`, `parse-value`, `parse-trigger` (`custom("...")` empty/contains `:`/whitespace), `parse-dup-field` (duplicate attribute like two `title=` on `card`), `parse-namespace-dup` (two `namespace` headers in one file), `parse-top` / `parse-item` (unexpected token at top/block level). |
| `text-hash` | error | `#` in dialogue prose (splits the `seria_enc` table). |
| `text-angle` | error | Raw `<` or `>` in dialogue prose (parsed as native tags). Use words ("at least"). |
| `markup-color` | error | Bad `{color=#...}` hex length/digits or unclosed `}`. |
| `codepage-unmappable` | error | Character in declared-language prose cannot encode in that language's code page (`windows-1252` for `en`, `windows-1251` for `ru` — e.g. Cyrillic in `en`, CJK or `≥` in either). |
| `loc-unresolved` | error | `$key` is missing from the **primary** locale file (`loc/en.toml` when `en` declared, else `loc/<first>.toml`). |
| `loc-fallback` | warning | `$key` (or `vanilla-patches`/`tarkhans` text) missing in a **secondary declared** locale — primary locale text used instead. |
| `loc-language-fallback` | warning | Pack does not declare `en` (or `ru`): rows for that undeclared game language will be staged from primary locale **only if codepage-encodable**, otherwise omitted at staging. |
| `vanilla-patch-language-skip` | warning | A `vanilla-patches.toml` label's fallback text for an **undeclared** language cannot encode in that code page — that language's stock vanilla rows are left untouched. |
| `loc-unused` | warning | Key in `loc/<lang>.toml` is never referenced by `.hfd`, `vanilla-patches.toml`, `tarkhans.toml`, or `banner(...)`. Harmless; remove or use it. |
| `inline-text-multilang` | warning | Inline `"literal"` text used in a pack declaring more than one language — literal appears untranslated in all languages. Move to `loc/$key` or silence intentionally. |
| `npc-custom` | warning | `say <NPC>` speaker is neither one of the 16 vanilla NPCs nor a speaker ID declared in `tarkhans.toml`. Compiles to `<NPC=...>` anyway, but no native portrait exists for it. |
| `loyalty-custom-npc` | warning | `loyalty(X)` for an NPC outside the 14 vanilla loyalty NPCs — not native general loyalty. |
| `join-empty` | error | `join("")` empty ship design name. |
| `trigger-add-unverified` | warning | `flag.X += n` emits `TRG_ADD=X\|n`, which appears in no vanilla dialogue row and is unverified in game. Prefer `flag.X = n` (`<TRG=X\|n>`) or test explicitly. |
| `vanilla-patch` | error | Invalid `vanilla-patches.toml`: TOML error, unknown `op` or field, bad `key` (`HFE_` or invalid chars) or `slot` (not 1..=3) or `expect_target`, non-`scripted_only`/ambiguous/missing `event` in `append_answer`, missing/invalid/unencodable button label in a declared language, `HFE_` target row missing from stock or lacking `<ANS>`, or patch composition failure in strict `build` (slot conflict, failed `expect_target`, >3 answers). |
| `key-collision` | error | Host `check --vanilla <file>` / `build --vanilla <file>` found a generated pack key already present in that vanilla `.seria_enc` table. Change `namespace` or `pack.toml` `id`. (Game launch checks against both `en` and `ru` stock tables plus other packs, logging cross-pack collision errors and skipping the later colliding pack whole.) |
| `vanilla-read` / `vanilla-patch-dialogs` / `build-*` | error | Host CLI file I/O or build composition failure: `--vanilla` table unreadable (`vanilla-read`), pack with vanilla patches built without `--dialogs` (`vanilla-patch-dialogs`), or output directory write failure (`build-dir`, `build-write`, `build-language`, `build-lossy`). |
| `tarkhan` | error | `tarkhans.toml` parse/validation error (bad local ID, bad `flagship` string format, missing `scripted_only` greeting event, invalid profile text in a declared locale, generated `HFE_...` ID over 48 bytes). |
| `event-trigger-invalid` | error | Malformed trigger string: e.g. quoted or namespaced `"ns:name"` with invalid namespace (must match `[A-Za-z_][A-Za-z0-9_-]*`) or `name` with whitespace/`:`/non-ASCII, or bare `on:` token that is not a valid identifier. (Note `custom("x")` rejects bad names earlier with `parse-trigger`.) |
| `event-trigger-unimplemented` | warning | `on: campaign_start` or `on: intercom` — accepted but **never auto-dispatched** by `hf_events` in 0.12.0. |
| `event-trigger-external` | warning | Bare external name (`shelling_retaliation`, any other bare identifier), `custom("...")`, or `<mod>:<name>` — **never self-fires**; runs only via external `schedule_city_event` or manual `show_event`/hotkey. Expected on `cruiser_artillery`'s three `shelling_retaliation` events. |
| `event-attribute-unimplemented` | warning | `max_fires:` or `cooldown_days:` set — stored as metadata only, **not enforced or saved**. |
| `pack-load-after-self` / `pack-load-after-empty` | warning | `load_after` contains this pack's own `id` or an empty/whitespace-only string — entry ignored. (Missing dependencies on other packs are silently ignored by design; `load_after` cycles warn in the runtime log and are broken by `pack.id`.) |

At game launch, cross-pack/workspace failures are reported in the Modloader log as structured messages rather than per-line compiler codes (see [§9.4](#94-multi-pack-load_after-and-collision-behavior)).

---

## 8. Event triggers

`hf_events` — **not** vanilla HighFleet — reads pack trigger metadata. Vanilla HighFleet never reads `events.json`; the runtime DLL stores `CompiledEventMeta` in its launch-time `EVENT_META` list and hooks dialogue lookup and the city landing seam.

There are **four ways** a pack event opens in game today (with `enabled = true` and a valid launch):

1. Automatic `on: city_arrival` weighted roll on city landing.
2. External code-mod dispatch via `schedule_city_event(location, trigger)` (arms for a specific city's next landing).
3. Immediate code-mod call `show_event(event_name)` (opens immediately on map — CCU's hold notice uses this).
4. Direct dialogue links: a `vanilla-patches.toml` `append_answer` button (`scripted_only` events only), a `-> external("KEY")` jump from a staged scene to a staged `root_key`, a Tarkhan `HELLO_<ID>_1` greeting relay key (if something opens that key), or the dev `test_event` F9 hotkey.

`when`, `if`, and `roll` only affect **choices inside an already-open screen**; they never decide whether a scene starts.

### 8.1 Choosing an `on:` value

Set `on:` in the event header alongside optional `weight:`:

| `on:` value | Stored `trigger` string | Auto-fires today? | Exact behavior |
|---|---|---|---|
| `scripted_only` or omitted | `scripted_only` | **No (by design)** | Default. Never enters `city_arrival` or `schedule_city_event` pools. Opened by `show_event` (by `<name>` / `<ns>.<name>` / `<pack_id>.<name>`), `append_answer` target, `-> external("<root_key>")` jump, Tarkhan greeting key, or `test_event` hotkey. No warning. |
| `city_arrival` | `city_arrival` | **Yes** | On city landing (if no armed external event matched), one event is drawn proportionally among all staged `city_arrival` events with `weight > 0`. `weight` default `10`, `weight: 0` opts out of auto-roll. |
| `campaign_start` | `campaign_start` | **No** | Emits `event-trigger-unimplemented` warning. Can still be opened via `schedule_city_event(location, "campaign_start")`, `show_event("...")`, or `test_event`. |
| `intercom` | `intercom` | **No** | Same `event-trigger-unimplemented` warning. To add an intercom button, use `vanilla-patches.toml` `append_answer` on the relevant `INTERCOM_*` key pointing at a `scripted_only` event. |
| `custom("my_trigger")` | `custom:my_trigger` | **Only via external call** | Stored as `custom:my_trigger`. Matched by `schedule_city_event(location, "custom:my_trigger")` **or** `schedule_city_event(location, "my_trigger")`. Emits `event-trigger-external` warning. Inside `custom("...")`, name must be non-empty ASCII graphic characters (no whitespace, no `:`) — `parse-trigger` error otherwise. |
| `mymod:my_trigger` (or quoted `"mymod:my_trigger"` / `"ns:trigger"`) | `mymod:my_trigger` | **Only via external call** | Namespaced external trigger owned by any code mod. Namespace must match `[A-Za-z_][A-Za-z0-9_-]*`, name after `:` must be non-empty ASCII graphic without `:` (`event-trigger-invalid` otherwise). Matched by `schedule_city_event` with exact `"mymod:my_trigger"` **or** bare `"my_trigger"`. Emits `event-trigger-external` warning. |
| Bare identifier (`shelling_retaliation`, `any_other_name`) | bare name (`shelling_retaliation`) | **Only via external call** | Legacy/bare external trigger spelling. `shelling_retaliation` is CCU's live trigger — `cruiser_artillery` uses it on all three retaliation events. Matched by exact string in `schedule_city_event` (and because `custom:shelling_retaliation` / `ccu:shelling_retaliation` also suffix-match bare `"shelling_retaliation"`, bare spelling interoperates with namespaced spellings when called with bare `"shelling_retaliation"` — note exact-only when caller passes `"ccu:shelling_retaliation"` against bare `shelling_retaliation`: `"ccu:shelling_retaliation" != "shelling_retaliation"`). Emits `event-trigger-external` warning. |

**Exact trigger matching rule** (`trigger_matches` in `src/runtime/state.rs`):

1. Exact string equality `event.trigger == requested` always matches.
2. If `requested` (what the code mod passed) contains **no `:`** and `event.trigger` is `prefix:bare` (anything with a colon, e.g. `custom:foo` or `ccu:foo`), it also matches when `bare == requested`.

Consequence for CCU's bare `"shelling_retaliation"` call:
- `on: shelling_retaliation` → `event.trigger = "shelling_retaliation"` → **exact match**.
- `on: custom("shelling_retaliation")` → `event.trigger = "custom:shelling_retaliation"` → **bare suffix match** (`bare = "shelling_retaliation"`).
- `on: ccu:shelling_retaliation` → `event.trigger = "ccu:shelling_retaliation"` → **bare suffix match**.

So all three spellings respond to CCU's existing `schedule_city_event(location, "shelling_retaliation")` call. `cruiser_artillery` keeps `on: shelling_retaliation` (legacy bare spelling, still fully supported in 0.12.x with just the intentional `event-trigger-external` warning); new packs integrating with a specific mod can prefer `on: <mod>:<name>` or `on: custom("<name>")` to avoid accidental bare-name collisions with another mod using the same word.

**Trigger strings vs. locale strings:** trigger names are machine identifiers (ASCII, ≤ 128 bytes including NUL bound at C ABI read — `MAX_TRIGGER_BYTES = 128` with `read_cstr_bounded(..., 129)`, trimmed, all ASCII graphic characters, non-empty after trim); never put spaces or localized words in them.

### 8.2 Landing priority, `city_arrival` pool, and native city events

On a city landing, `Screen_UpdateLevelSeria` selects (or skips selecting) a native pending city event and then compares `PENDING_EVENT` against `"EVENT_DISASTER"` at `0x1402bc589`. `hf_events` hooks that comparison call so it runs **even when native selection was skipped** (already-visited cities, Tarkhan cities, fixed-event paths). `try_select_pack_arrival` runs in this order:

1. **Armed external event match:** looks in `armed` for an entry whose `location` pointer equals `CURRENT_LOCATION` **and** `node_id` equals `*(Location+0x78)` **and** `city_name` equals the `EscadraString` at `Location+0xc8`. First match is **removed** from `armed` (so it cannot fire twice from the same landing pass) and written into `PENDING_EVENT` (its `base_key`, while the prior `PENDING_EVENT` string is saved in `active.native_base`). Pack media is mounted. If the string write failed, the entry is pushed back onto `armed` and native event stays.
2. **`city_arrival` weighted pool (only if no armed entry matched):**
   - Collect all `EVENT_META` events with `trigger == "city_arrival"` and `weight > 0`. Requires verified `Location` identity (`node_id`, `city_name` readable). If pool is empty, returns without touching `PENDING_EVENT` — vanilla event proceeds normally.
   - If pool is non-empty: draws one event via `random_u64() % total_weight` weighted selection and checks the anti-duplicate guard `last_auto_roll != Some((location, hourCount_bits))`. If this exact city already auto-rolled at this exact campaign hour clock value, skips (leaves native `PENDING_EVENT` as is); otherwise records `(location, hour_bits)`, swaps `PENDING_EVENT` to the chosen `base_key` (saving native base into `active.native_base`), and mounts pack media.
   - Consequence: there is **no built-in "chance of no event" parameter**. A non-empty `city_arrival` pool always supplies an event on eligible landings (once per landing/hour). Keep the pool small and intentional, or leave all events `scripted_only`/external if you only want events at specific story moments.

**What replaces what:** vanilla HighFleet still runs its own city-event eligibility/selection logic before this seam. `hf_events` replaces the chosen `PENDING_EVENT` *after* that selection step. Your `when`/`if`/`roll` gates do not prevent an event from being selected on landing — they only shape choices once the scene is open. If you want native city events to continue playing alongside pack content on the same landing, end at least one terminal path in your pack event with `continue_native_event` (in a choice `do:` or an outcome node's `do:`) rather than only `-> stop`/`exit`. Note `continue_native_event` restores `active.native_base` when the token executes; it does not chain automatically unless used — and only the latest `active.native_base` is stored per runtime state.

**Scheduling semantics of `schedule_city_event(location, trigger)`** (`src/runtime/state.rs` and `docs/runtime.md` §4/§6):

- Must be called on the **game thread** with a live `Location*` and a NUL-terminated UTF-8/ASCII trigger C string. `hf_events` validates readability/writability of memory pages and string bounds.
- Returns `1` (non-zero) when armed, `0` when `hf_events` is disabled/not ready (`game_base == 0`), no staged event matches `trigger`, `location` identity unreadable, or `trigger` string invalid.
- Candidates = all `EVENT_META` events whose `trigger` matches (exact or bare-suffix rule above). Draws **one** candidate by weight (`weight.max(1)` — so `weight: 0` does not opt out here) at scheduling time, and arms **that specific event** for the city. (So the random choice among `fuel_depot_fire` / `ruined_docks` / `ammo_depot_explosion` happens when CCU calls `schedule_city_event`, not when the player later lands.)
- Re-scheduling the same `trigger` for the same city removes prior armed entries for that city+trigger (matching `location`+`node_id` or same `node_id`+`city_name` and same `trigger` string) before pushing the new one — so two overlapping barrages calling `schedule_city_event(loc, "shelling_retaliation")` before landing do **not** stack two queued events for the same trigger on the same city; the later arm replaces the earlier one.
- Entries for **different** triggers on the same city **can** both be armed — whichever lands first consumes its matching entry first (queue scan order).

**Save/load safety:** `armed` and `active` are cleared on `Profile_Load`, `Profile_ResetForNewGame` (new game, difficulty change, exit to hall), active profile pointer change (`ProfileListStart[0]`), or `hf_events_v3()->clear_scheduled_events()`. An armed retaliation scheduled before loading a save can **never** follow you into another campaign or fire at a reallocated `Location*` with a different city identity — and conversely, **saving and reloading a game before landing in the shelled city discards the pending retaliation** (CCU or your mod must re-arm it after load if you want it to survive saves; `hf_events` does not persist armed events in `profile.seria`).

### 8.3 How CCU dispatches `cruiser_artillery` in practice

Verified against CCU sources in this repository (`ccu/src/shelling.rs` and `ccu/src/hf_events.rs` relative to `highfleet-allies/` root, i.e. `../ccu/` next to `events/`):

#### 8.3.1 How CCU resolves the `hf_events` API

CCU does not link `hf_events` at compile time. In `ccu/src/hf_events.rs` it lazily looks up exported function tables from the loaded `hf_events` DLL on the game thread (after Modloader has serially initialized mods):

1. Tries `hf_events_v3` first: reads `abi_version` (`u32` at `+0`) and `struct_size` (`u32` at `+4`) via raw pointer reads before dereferencing; accepts only `abi_version == 3` and `struct_size` covering the fields it calls (`>= 24` for `schedule_city_event`, `>= 32` for `show_event`).
2. Falls back to `hf_events_v2` (24-byte table: `apply_city_effect` at `+0`, `schedule_city_event` at `+8`, `show_event` at `+16`).
3. Falls back to `hf_events_v1` (16-byte table: `apply_city_effect`, `schedule_city_event` — **no `show_event`**).
4. Caches the resolved client in memory (and caches "unavailable" so it doesn't re-enumerate modules or spam warnings every tick). Logs a warning once if only `v1` is present (`show_event` unavailable).

All three table layouts are unchanged ABI contracts of `hf_events` 0.12.0 (`hf_events_v3` is additive, 40 bytes with `abi_version = 3`, `struct_size = 40`, and `clear_scheduled_events` at `+32`). Full ABI details and consumer checklist are in [`runtime.md` §6](runtime.md#6-code-mod-api-city-effects-and-scheduled-pack-events).

If `hf_events` is disabled (`enabled = false` in `hf_events.toml`, or `init()` failed) or only `hf_events_v1` is exported, CCU's `schedule_city_event` calls fail/return false (logged) and `city_under_bombardment` via `show_event` is skipped with a CCU log warning. CCU's own barrage firing, map movement holds, and sounds do not depend on `hf_events` — only the file-driven event popups do.

#### 8.3.2 The 1000-shell `schedule_city_event` retaliation path

Constants in CCU `ccu/src/shelling.rs`:

- `CITY_EVENT_ROUNDS: u32 = 1000` ("At this many launched shells the target city retaliates with a denial event on arrival").
- `CITY_EVENT_TRIGGER: &CStr = c"shelling_retaliation"`.

Runtime flow (all on the game thread):

1. As a barrage advances, CCU records newly launched rounds and updates `barrage.spent_rounds = launched`. It checks `!barrage.city_event_triggered && barrage.spent_rounds >= CITY_EVENT_ROUNDS`. On first crossing 1000 launched rounds it sets `city_event_triggered = true` (so **one** barrage schedules at most one retaliation trigger even if it keeps firing past 1000 rounds) and calls `trigger_city_event(barrage.city)`.
2. `trigger_city_event(city)` finds the live `Location*` matching the target city's map coordinates (`city_location(city)` scans live locations) and calls `crate::hf_events::schedule_city_event(location, CITY_EVENT_TRIGGER)` → C ABI `schedule_city_event(location, "shelling_retaliation")`. It logs `CCU: city retaliation at ... after 1000 launched shells: scheduled` or `not scheduled`.
3. Inside `hf_events`, `schedule_city_event_inner` collects all staged `EVENT_META` events matching `"shelling_retaliation"`. With `cruiser_artillery` 0.4.2 installed cleanly, those are exactly `fuel_depot_fire`, `ruined_docks`, and `ammo_depot_explosion`, each `weight: 1` → total weight 3 → **equal 1/3 chance each** at scheduling time.
4. `hf_events` stores the chosen event's `base_key` (`HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE` etc.) in `armed` bound to `(location, node_id, city_name)` and logs `scheduled 'cruiser_artillery.<name>' ... on trigger 'shelling_retaliation'`. **No dialogue opens yet.** The barrage keeps running (or finishes); shells already in flight still land.
5. When the player next lands in **that exact city**, `try_select_pack_arrival` consumes the armed entry, writes its `base_key` to `PENDING_EVENT` (saving native `PENDING_EVENT` into `active.native_base`), and mounts `cruiser_artillery`'s `media.res` (so `event_hfe_fuel_fire` etc. resolve on draw).
6. HighFleet's normal pending-event display opens `<base_key>_1` — the `card` row (`HFE_CRUISER_ARTILLERY_FUEL_DEPOT_FIRE_1`). The player makes a choice, hits an outcome node (`@rescue_ok`, etc.), and `-> stop` ends the pack scene. Because `cruiser_artillery` does not use `continue_native_event`, the landing does not resume the previously saved native city event afterwards.
7. If the player saves and reloads before landing, `Profile_Load` clears `armed` — the un-fired retaliation is gone until CCU (or another trigger) arms a new one.

#### 8.3.3 The city-under-bombardment hold notice via `show_event`

- CCU holds non-owner player escadras whose destination lies inside the 20 km `ENTRY_HOLD_RADIUS_KM` zone of a city under another escadra's active barrage (with a 0.5 km inward-progress margin for near-tangential fly-bys). Hold speed zeroing runs in `UpdateStrategicFleet` (`ESCADRA_RECALCULATE_STATS` recalc call bridge) so time compression cannot push a held fleet past the boundary.
- When an escadra becomes blocked (`entry_hold_blocks`) and was **not** previously in `holds.held` (`holds.held.insert(identity, ()).is_none()`), CCU sets `ENTRY_HOLD_DIALOGUE_PENDING = true` and logs `holding escadra ... at 20 km: city under another escadra's barrage`. A fleet already in `held` does not repeatedly set the flag on every frame of the same approach.
- CCU's map/GUI tick runs `show_entry_hold_dialogue()`:
  - If `ENTRY_HOLD_DIALOGUE_PENDING` is set **and** CCU's `map_ready()` is true, it atomically swaps the flag back to `false` and calls `crate::hf_events::show_event(c"city_under_bombardment")` (wrapped in `catch_unwind`).
  - If `map_ready()` is false (native modal dialogue open, combat, scene transition, etc.), the flag **stays `true`** so the notice is shown as soon as the map is free — CCU never overwrites an open native screen.
- `hf_events` `show_event("city_under_bombardment")` finds the staged event in `EVENT_META` with `name == "city_under_bombardment"` (matches bare `<name>`, `<namespace>.<name>` or `<pack_id>.<name>`), mounts pack media, allocates a native string key (`CopyString`), and calls `Dialog_FormStrings(root_key, true, true)` immediately — no city landing, no `schedule_city_event` arming, and works even if the event's `on:` were something else because `show_event` ignores `trigger`.
- The player reads Pyotr's line (`$bombardment.hold`) and clicks `$bombardment.reply` (`-> exit` → `<ANS=...|EXIT>`), closing the dialogue. Right-clicking away from the hold zone releases the fleet and its map speed returns when all barrages on that city end (CCU-side behavior, independent of the popup).

### 8.4 Manual reachability: `scripted_only` and cross-event links

A `scripted_only` event with no incoming `append_answer`, `external(...)`, `show_event` caller, or `test_event` is **valid but unreachable in normal play**. That is intentional for manual scenes — `check` does not warn about unlinked `scripted_only` events.

If you want a second scene inside your pack reached only when the player clicks a button (rather than from vanilla or CCU), you can either:

- **Same event, local label (simplest when only used once):** end the choice with `-> @details` and write `@details { ... }` in the same event — fully label-checked by `check` (`target-unknown-label`).
- **Separate `scripted_only` event (best for entry points shared by several scenes or `show_event`):** jump via `external("<root_key>")`, or use `show_event` from a code mod.

Example you can append to an artillery pack (verified to compile; `say` + `-> external("INTERCOM_PETR_1")` returns to Pyotr's vanilla intercom screen via a one-way GOTO):

```text
event artillery_return_to_intercom {
    on: scripted_only

    say PETR center [shadow] { $artillery.reply }
    -> external("INTERCOM_PETR_1")
}
```

That compiles to `<NPC=PETR><SIDE=0><SHADOW=1><SCR=CONTINUE|INTERCOM_PETR_1>Of course, my Duke.` — when the line advances it opens `INTERCOM_PETR_1` (which includes all patches other packs composed onto it). To jump to another `scripted_only` event in your pack via `-> external(...)` instead of `append_answer` (remember `append_answer` is only for editing *stock* vanilla rows; `vanilla_patch.rs` rejects `key` starting with `HFE_` and requires stock row lookup), find the target event's `root_key` from `stage` output or `build/events.json` (e.g. `HFE_MY_PACK_FOLLOWUP_1`) and write `choice $my.opt_next -> external("HFE_MY_PACK_FOLLOWUP_1")`. Remember:

- It is a **jump, not a call** — the target's `-> stop` closes the dialogue; it does not come back to your first scene unless the target explicitly jumps back.
- `check` and `inspect` do **not** verify `external("HFE_...")` targets exist — a typo passes `check` and fails in game (dialogue opens missing key or misbehaves). Always confirm the exact `root_key` in `stage` output and test in game.
- `-> external(...)` works on `choice` targets (`-> external("KEY")` inside choice block or short form) and on node-level `-> external("KEY")` after `say`/`narrate`/`card`.

---

## 9. Edit a vanilla event

`vanilla-patches.toml` lets a pack modify existing stock dialogue rows at launch without touching `Data/Dialogs/*.seria_enc` on disk. `cruiser_artillery` uses `append_answer`; both `append_answer` and `replace_answer` compose against stock `english.seria_enc` and `russian.seria_enc` and are registered into the live dialogue table on string lookup.

### 9.1 `append_answer` in detail

Syntax (live `cruiser_artillery` example):

```toml
[[patch]]
op = "append_answer"
key = "INTERCOM_PETR_1"
text = "artillery.ask"
event = "artillery_briefing"
```

Rules (`src/vanilla_patch.rs`):

- **Unknown fields are an error:** `vanilla-patches.toml` structs use `#[serde(deny_unknown_fields)]`. Adding `before = ...`, `priority = ...`, or misspelling `event` fails TOML deserialization (`vanilla-patch` error, pack skipped). Only the fields documented here exist.
- `key`: stock dialogue key (`[A-Za-z0-9_-]+`, non-empty, must **not** start with `HFE_` — `append_answer` is for vanilla rows, use `-> external` for pack-to-pack links). Row must exist in stock table and must already contain at least one `<ANS=...>` (`target must already be a vanilla choice node` if not).
- `text`: a localization key string looked up directly in the flattened `Locale` map (`locale.get(text)`). Because `loc.rs` recursively flattens TOML tables with `.` separators, `text = "artillery.ask"` matches `[artillery]` `ask = "..."` (top-level `artillery.ask = "..."` works too — in TOML bare dotted keys also create nested tables; avoid mixing `[artillery]` tables with top-level dotted keys that would collide, which raises `loc-duplicate`). Missing from primary locale → error `missing '<text>' in loc/<primary>.toml` (`vanilla-patch`). Present in primary but missing in a declared secondary locale → falls back to primary label with `loc-fallback` warning; for an undeclared language → uses primary label only if codepage-encodable (otherwise `vanilla-patch-language-skip` and that language's row is untouched).
- Label shape check: non-empty after trimming, no control characters, none of `#<>|{}` (`<` and `>` would break `<ANS>` tags, `|` would inject extra `<ANS>` tokens, `{`/`}` could inject markup). In a **declared** language violating shape or code page → hard `vanilla-patch` error (`invalid answer label`).
- `event`: name of a unique `scripted_only` event in the same pack. The compiler resolves `entry.root_key` and emits `Edit::AppendAnswer { target }`. Non-`scripted_only` target (e.g. pointing `event = "fuel_depot_fire"` directly in `vanilla-patches.toml`) → `vanilla-patch` error `` `<event>` must name a scripted_only event in this pack ``. If you want a vanilla button to open a `shelling_retaliation` event's scene, make a small `scripted_only` wrapper or a `scripted_only` scene — or jump to its `root_key` with `external(...)` from an event you already linked.
- **Answer capacity:** the stock row must already be a choice node (`<ANS=...>` present). Total `<ANS>` tags after adding all `append_answer` buttons across packs cannot exceed **3** (`MAX_CHOICES = 3`). Stock rows with 1 button (like `INTERCOM_PETR_1`) fit up to 2 appended buttons from packs combined; stock rows with 2 buttons (like `TUTORIAL_RAM_1`) fit at most 1 appended button total. Vanilla HighFleet never has more than 3 buttons in a row.
- **Ordering within one pack:** multiple `[[patch]]` entries appending to the same `key` in one pack emit their `<ANS>` buttons in file order, after any `replace_answer` label edits and after all pre-existing stock `<ANS>` buttons.
- **What `append_answer` compiles to:** `<ANS={label}|{target_root_key}>` appended to the end of the stripped stock row value. Original buttons (including those with `DICE=`/`CHECK_`/`FORCE=` tokens on other keys) keep all their original tokens — only labels on `replace_answer` slots are touched.

### 9.2 Reword an existing answer (`replace_answer`)

`cruiser_artillery` only appends, so here is a verified `replace_answer` example against stock `TUTORIAL_RAM_1`. In stock 1.163 both `en` and `ru` `TUTORIAL_RAM_1` have slot 1 pointing to `TUTORIAL_RAM_YES` (`<ANS=Those rumors...|TUTORIAL_RAM_YES>` in `en`, `<ANS=Эти слухи...|TUTORIAL_RAM_YES>` in `ru`).

Put this in a test pack's `vanilla-patches.toml`:

```toml
[[patch]]
op = "replace_answer"
key = "TUTORIAL_RAM_1"
slot = 1
expect_target = "TUTORIAL_RAM_YES"
text = "ramming.deny"
```

And in `loc/en.toml` / `loc/ru.toml`:

```toml
[ramming]
deny = "We deny everything, General."
```

```toml
[ramming]
deny = "Мы всё отрицаем, генерал."
```

Verified result from `hf-events preview "$DIALOGS" en <pack>` (run against this exact patch during doc checks):

```text
#TUTORIAL_RAM_1	<NPC=PETR><SIDE=-1>There are rumors, Grand Duke... they say you ordered one of our vessels to ram an enemy ship. The vessel’s entire crew perished as a result.<ANS=We deny everything, General.|TUTORIAL_RAM_YES><ANS=What of it? Those brave men and women will be posthumously promoted and celebrated as heroes of the Empire.|TUTORIAL_RAM_NO_1>
```

Only the label inside slot 1 changed — `|TUTORIAL_RAM_YES` (and any effects/tokens on other buttons) are byte-identical.

Rules for `replace_answer`:

- `slot` is **1-based** and must be `1..=3` (`invalid answer slot or target` → `vanilla-patch` error if `0` or `> 3`, or `expect_target` is not a valid `[A-Za-z0-9_-]+` key). `expect_target` must also be non-empty and match `valid_key` (ASCII alphanumeric, `_`, `-` only — so destinations with special characters aren't supported; stock targets are uppercase keys).
- `expect_target` is checked against **each language's own stock row** (`en` patches checked against `english.seria_enc` row's `slot`-th `<ANS>` target, `ru` patches against `russian.seria_enc`). If slot `slot` does not exist or its first token after `|` is not `expect_target` (note: a button with **no** `|` has `target = None` and never matches), that language's composition fails with `` answer <slot> in `<lang>` no longer points to `<expect_target>` ``. Always decode both stock tables (`hf-events decode ... en` / `ru`) and confirm the target is identical in both languages before writing a bilingual `replace_answer`.
- Only the label text span inside `<ANS=...>` is replaced — never `slot` reordering, never target changes, never adding effects to stock buttons. If you need a button to run pack effects or open a pack scene, `append_answer` a new button (or use `replace_answer` to rename an existing button while keeping its native behavior).
- `replace_answer` does **not** require an `event` field (`event` belongs to `append_answer`; passing `event` on `replace_answer` is an unknown field and fails `vanilla-patch`).

### 9.3 Previewing multi-pack patches safely

`preview` is strict and convenient for checking whether a set of packs composes cleanly together (for example `cruiser_artillery` plus another Pyotr intercom pack):

```sh
cd "$HOME/Development_Highfleet/highfleet-allies/events"
HF_EVENTS=./target/x86_64-unknown-linux-gnu/release/hf-events
DIALOGS="$HOME/.local/share/Steam/steamapps/common/HighFleet/Data/Dialogs"
PACK="$HOME/.local/share/Steam/steamapps/common/HighFleet/Modloader/events/cruiser_artillery"

"$HF_EVENTS" preview "$DIALOGS" en "$PACK"
"$HF_EVENTS" preview "$DIALOGS" ru "$PACK"
```

(Pass more pack directories after `"$PACK"` to compose several together: `"$HF_EVENTS" preview "$DIALOGS" en pack_a pack_b`.) Two important differences between `preview` and what happens inside HighFleet:

1. **`preview` sorts packs by `pack.id` only** (`packs.sort_by(|a, b| a.pack_id.cmp(&b.pack_id))`) — it ignores `load_after`.
2. **`preview` and `build` use strict `compose_checked`:** any conflicting vanilla key (same slot replaced twice, failed `expect_target` in either language, `append_answer` pushing a key over 3 buttons) returns an `Err` for the whole `compose_checked` call and the command **exits 1 without printing rows**.

In game launch, `modloader.rs` instead uses `compose_workspace` (`compose_isolated`) in `load_after` order — see [§9.4](#94-multi-pack-load_after-and-collision-behavior). So a vanilla-key conflict can be non-fatal to other patches in game while `preview` (whole-batch strict) reports an error for the batch — check the error message's key name either way: that specific key is never composed with conflicting patches.

### 9.4 Multi-pack `load_after` and collision behavior

At game launch (`src/modloader.rs` + `src/staging.rs`):

**Phase 1 — per-pack isolation (`compile_source_pack`):**
- Enumerates immediate subdirectories of `Modloader/events/` that contain a `pack.toml` file (sorted by folder path). A folder without `pack.toml` is ignored.
- Each pack compiles independently against its own `pack.toml` and `loc/` files. If pack B has a syntax error in `artillery.hfd`, pack B is logged via `log::error!` with all its diagnostics and contributes **no** rows, **no** events to `EVENT_META`, and **no** vanilla patches and **no** media scripts. Pack A (`cruiser_artillery`) still stages normally. Never partially staged.

**Ordering (`order_packs`):**
- Runs Kahn's topological sort on `load_after` dependencies among installed phase-1 packs (only non-self, non-empty, installed dependency IDs count). Ready queue is a `BTreeSet<(pack_id, index)>`, so ties break by `pack.id` alphabetically.
- Missing `load_after` targets are ignored (`if !providers.is_empty()` guard in `order_packs`), so you can declare `load_after = ["optional_other_pack"]` without breaking when it is absent.
- Cycles: after Kahn's loop, remaining un-emitted packs are sorted by `(pack_id, index)`, a single warning is pushed naming the cycle pack IDs (`` `load_after` dependency cycle involving ...; breaking the cycle by pack id order for those packs ``), and remaining packs are appended in `pack.id` order.

**Phase 2 — workspace composition (`compose_workspace`):**

1. Reads stock `english.seria_enc` and `russian.seria_enc` from `Data/Dialogs` **at most once each** per call (not once per pack). If either stock file fails to read/decode, `stage.errors` records an error (logged with `log::error!` at launch; `stage_pack` fails `hf-events stage`); `hf_events` still stages custom pack rows at launch (without stock-key collision checks against the unreadable table) and skips **all** `vanilla-patches.toml` patches (gated by `en_read_ok && ru_read_ok`). Keep stock `Data/Dialogs` intact.
2. **Duplicate `pack.id`:** `compose_workspace` counts `pack_id` across all packs that **passed Phase 1 compilation**. If two or more cleanly compiled folders declare the same `pack.toml` `id`, **all** packs with that `id` are skipped with a `pack id ... is declared by ... different pack folders; skipping all packs with this id` error. (A duplicate folder that already failed Phase 1 never reached Phase 2 — do not rely on that; give every pack a unique `id`.)
3. **Custom key collisions (pack skipped whole):**
   - Collects all generated dialogue keys across all declared languages in `entries_by_language` (this includes `HFE_...` node keys, `HFE_..._FAIL` keys, `HFE_..._RELAY_...` keys, `..._BANNER_...` keys, and `HELLO_HFE_..._1` Tarkhan greeting keys — **plus** any unprefixed key such as `EXIT_FAIL` emitted by a gated terminal choice; see [§5.5](#gates-lowering)).
   - Checks each against stock `en` and stock `ru` key sets **and** against custom keys of previously accepted packs (`seen_custom`). Keys are generated from `namespace` + event name (`HFE_<NAMESPACE>_<EVENT>_...`), so two packs with distinct `pack.toml` `id` that **manually set the same `namespace` in `.hfd`** and share an event name **will collide**.
   - If a pack has any collision, it is **skipped whole** (logged error naming up to 8 colliding keys plus `... (N total)` count): its custom rows, its events, its vanilla patches, and its `media.res` (`accepted_roots`) are all excluded. Earlier accepted packs and other non-colliding packs are unaffected.
   - Note: collision detection runs per pack over the `BTreeSet` of its own keys (`seen_custom` tracks keys already accepted from *other* packs), so **two packs** emitting the same unprefixed `EXIT_FAIL` cause the later pack to be skipped whole — while **within one pack** duplicate `EXIT_FAIL` rows are deduplicated in `pack_keys` and both written to `pack_rows`, silently overwriting each other on registration. Avoid `EXIT_FAIL` entirely by never using `roll`/`if` with `-> stop`/`-> exit` success targets.
4. **Fallback rows for undeclared language:** for each accepted pack not declaring both `en` and `ru`, primary-locale entries are encoded for the other game language (`loc-language-fallback` warning was already emitted at compile). If encoding fails (Cyrillic → `cp1252`), only the fallback for that undeclared language is dropped with a `stage.warnings` message (logged by `modloader.rs`); declared-language rows still stage.
5. **Custom `HFE_` key overwrite vs. stock:** because collisions against stock were checked in step 3, accepted packs' own keys do not overwrite stock keys at registration. Two non-colliding packs simply contribute disjoint keys.
6. **Vanilla patches composed once (`compose_isolated`):**
   - Only runs when both stock tables read cleanly **and** at least one accepted pack has patches. Groups patches by vanilla `key`, processing keys in sorted `BTreeMap` order; patches within a key group follow the `accepted` (i.e. `load_after` then `pack.id`) order of packs (and file order of `[[patch]]` entries within each pack).
   - Per language independently, collects patches whose `labels` map contains that language key. `compile_patches` builds `labels` separately for `"en"` and `"ru"` via direct-locale → primary-locale lookup plus per-code-page encoding checks. So a single-language `en` pack whose button label is ASCII gets both an `"en"` label and a `"ru"` label (the English text, which encodes in `cp1251`) and therefore patches **both** `en` and `ru` stock rows; an `ru`-only pack with Cyrillic text gets only an `"ru"` label (plus `vanilla-patch-language-skip` for `en`) so only `ru` rows are patched.
   - **What composes vs. what conflicts on one vanilla key** (`compose_key` → `apply_language` per language):
     - Multiple `append_answer` from different packs on the same key **compose** in load order (buttons appended one after another after stock buttons), as long as total `<ANS>` count per language stays `<= 3`.
     - `append_answer` from pack B + `replace_answer` slot N from pack A on the same key **compose** (labels replaced in slot N; appends placed after all original slots).
     - Two `replace_answer` on **different** slots (e.g. slot 1 from pack A, slot 2 from pack B) on the same key **compose** in either `load_after` order (slot map is keyed by slot number and replaced in reverse order so string ranges stay valid).
     - Two `replace_answer` on the **same** slot from two packs **conflict** (`` answer <slot> in `<lang>` edited by both <packA> and <packB> ``).
     - `expect_target` mismatch against that language's own stock row, non-choice target row, or total `<ANS>` count `> 3` in either `en` or `ru` → **that vanilla key conflicts**.
     - **Isolation boundary on conflict (`compose_isolated`):** when `compose_key` returns `Err` for a key, `hf_events` pushes a workspace error `` vanilla patch conflict on `<key>`: <reason>; leaving stock `<key>` rows untouched `` (logged via `log::error!` by `modloader.rs`) and **skips that vanilla key in BOTH `en` and `ru`** (so `en` and `ru` never diverge on whether a key's patch group applied — even if only `ru` exceeded 3 answers, `en` is left stock too). **All other vanilla keys from the exact same packs still compose and stage.**
   - **Only modified keys are published:** `ComposedVanilla` records `en_keys` (non-empty only if `en` patches existed and key succeeded) and `ru_keys` separately, and `compose_workspace` pushes patched values only into `stage.rows["en"]` for `en_keys` and `stage.rows["ru"]` for `ru_keys`. Untouched stock rows are never re-registered by `hf_events` over another mod's runtime edits. (Note: a conflict on `key` skips `key` in both languages — so both are "untouched".)

7. **`media.res` staging:** `accepted_roots` (packs that survived compile and custom-key collision checks — note a pack with a vanilla patch conflict on one key still stages its other content, including `media.res` and its own `HFE_` rows) have their `media.res` path converted to game-relative forward-slash form and added to `media_scripts` for lazy mounting on first pack event display or `show_event`.

8. **At runtime, rows are published via `Gui_LookupStringByKey`:** `hf_events` hooks `Dialogue_RegisterStringInGlobalTable` (`0x140225240`) and `Gui_LookupStringByKey` (`0x1401ae090`) rather than hooking `LoadDialogue` alone — because `LoadDialogue` runs at startup (possibly before a mod's `init()` finishes) and again on Options language toggles, clearing the global hash map. When `NEEDS_INJECT` is set (or on language reload), `hf_events` registers staged `KEY\tVALUE` records for the active `coreLanguage` using borrowed pointer-mode `EscadraString`s (`max_length >= 0x10`) — `Dialogue_RegisterStringInGlobalTable` copies/assigns into its own table cells and never owns or frees our buffers. Untouched vanilla rows are never re-registered. Details and address table in [`runtime.md` §1–§3](runtime.md#1-the-dialogue-table-target).

**Other mods outside `hf_events`:** `load_after` orders packs *inside `hf_events`*; it cannot order other Modloader DLLs that write dialogue keys directly via their own hooks. Keep `load_after` for coordinating two `hf_events` source packs (e.g., two packs appending answers to `INTERCOM_PETR_1` where you want `cruiser_artillery`'s button before a follow-up pack's button: put `load_after = ["cruiser_artillery"]` in the follow-up pack's `pack.toml`).

---

## 10. Author a custom Tarkhan

> **Reality check for 0.12.0 — host metadata and greeting keys ONLY.**
>
> `tarkhans.toml` compiles **profile metadata and greeting dialogue rows**. It **does not** create a character in HighFleet: there is **no native NPC record creation, no city pier placement, no New Campaign roster insertion, no portrait/icon registration in native NPC tables, no top-left Tarkhan support button, and no recruitment logic**. Copying `examples/pier_tarkhan/` will never put Kazimir's ship on a city pier in 0.12.0.
>
> What you *can* do with it today: compile and validate the profile/greeting schema on the host (`build`, `inspect`, `preflight`), have `HELLO_<ID>_1` rows present in the dialogue table, and open/rehearse the greeting scene itself with `show_event("<greeting_event>")` or the F9 `test_event` hotkey (dialogue and card text only — custom portraits still do not render because native NPC portrait registration is absent).

### 10.1 `tarkhans.toml` schema and generated IDs

Live example from the repository (`examples/pier_tarkhan/tarkhans.toml`):

```toml
[tarkhan.kazimir]
name = "kazimir.name"
description = "kazimir.description"
flagship = "Nomad"
greeting = "meet_kazimir"
```

Optional file at pack root (`src/tarkhan.rs` uses `#[serde(deny_unknown_fields)]` on both `[tarkhan]` map and each profile — only these four keys are accepted):

| Field | Format & rules |
|---|---|
| Local table key (`kazimir` above) | Lowercase ASCII letters `a-z`, digits `0-9`, or `_` only (`1` or `a-z_` rule: code checks every byte `is_ascii_lowercase() \|\| is_ascii_digit() \|\| == '_'` and non-empty). Used to derive the full ID. |
| `name` | Localization key (e.g. `"kazimir.name"` in `loc/*.toml`). Checked for **each declared language** in `pack.locales`: direct `loc/<lang>.toml` value, else primary-locale fallback (`loc-fallback` warning when `lang != primary` and direct is `None`). Must exist (else `tarkhan` compile error `missing ...`), be non-blank, have no control characters and none of `#<>\|{}`, and encode losslessly in that declared language's code page (`valid_profile_text` → else `tarkhan` error `invalid or non-encodable plain text`). |
| `description` | Same localization rules as `name`. |
| `flagship` | Stock design display/file name string such as `"Nomad"` or `"Intrepid"` — **design name, not a path and not `Nomad.seria`**. Compile check (`valid_flagship`): non-empty, already trimmed (no leading/trailing whitespace), only ASCII alphanumeric, space, `_`, `-`. Compiler does **not** check that `Objects/Designs/<flagship>.seria` exists (`preflight` checks that on host). |
| `greeting` | `name` of a **unique `scripted_only` event in this same pack**. Must exist and be `scripted_only` (else `tarkhan` error). Its `root_key` becomes the target of `HELLO_<ID>_1`. |

Generated identifiers (for `pack.toml` `id = "pier_tarkhan"` and `[tarkhan.kazimir]`):

- `id` = `format!("HFE_{}_{}", sanitize_key_part(pack_id), sanitize_key_part(local_key))` → `HFE_PIER_TARKHAN_KAZIMIR`.
  - Must pass `is_tarkhan_id`: starts with `HFE_`, total length `<= 48` bytes, remainder only uppercase `A-Z`, digits `0-9`, `_` (`sanitize_key_part` uppercases ASCII and maps non-alphanumeric to `_` — keep `id` ASCII letters/digits/`_` so nothing surprises you). Too long or bad chars → `tarkhan` error.
- `greeting_key` = `HELLO_<ID>_1` → `HELLO_HFE_PIER_TARKHAN_KAZIMIR_1`. (Note this key starts with `HELLO_`, not `HFE_` — the compiler adds it to `entries` as a relay row so stock-style greeting lookup finds it.)
- `greeting_value` = `<SCR=CONTINUE|<greeting_root_key>>` → `<SCR=CONTINUE|HFE_PIER_TARKHAN_MEET_KAZIMIR_1>` (exact greeting root key depends on node numbering of that event — `meet_kazimir`'s first node key).
- Expected art names (stored as strings in `events.json` `tarkhans` metadata only — **no art is registered by them**):
  - `portrait_c` = `<ID>_C` → `HFE_PIER_TARKHAN_KAZIMIR_C`
  - `portrait_s` = `<ID>_S` → `HFE_PIER_TARKHAN_KAZIMIR_S`
  - `icon` = `icon_<id_lowercase>` → `icon_hfe_pier_tarkhan_kazimir`

In your `scripted_only` greeting event you can use `say` with the generated speaker ID — verbatim `examples/pier_tarkhan/events/greeting.hfd`:

```text
event meet_kazimir {
    on: scripted_only

    say HFE_PIER_TARKHAN_KAZIMIR left {
        $kazimir.greeting
    }

    -> stop
}
```

- `tarkhan.rs` registers `HFE_PIER_TARKHAN_KAZIMIR` in `Definitions` (`has_speaker`), so `compiler.rs` does **not** emit `npc-custom` for it — the compiled row starts `<NPC=HFE_PIER_TARKHAN_KAZIMIR><SIDE=1>...`.
- **But** HighFleet's renderer looks up portrait animations in native NPC/portrait tables that do not know this ID — expect **no portrait** until native NPC registration is implemented in a future version. The greeting relay `HELLO_HFE_PIER_TARKHAN_KAZIMIR_1` (`<SCR=CONTINUE|HFE_PIER_TARKHAN_MEET_KAZIMIR_1>`) is pushed into every **declared** language's entry list (`entries` before undeclared-language fallback runs in `compose_workspace`), so undeclared-language fallback of `HELLO_...` keys follows the same language-fallback staging as other pack entries.

### 10.2 Checking a Tarkhan pack on the host

From `hf_events/`, you can run `build` and `inspect` straight on the repo example without touching the game folder (pass `--out /tmp/...` so you don't write `examples/pier_tarkhan/build/` into the repo working tree):

```sh
cd "$HOME/Development_Highfleet/highfleet-allies/events"
HF_EVENTS=./target/x86_64-unknown-linux-gnu/release/hf-events
cargo build --release --locked --target x86_64-unknown-linux-gnu
GAME="$HOME/.local/share/Steam/steamapps/common/HighFleet"

"$HF_EVENTS" build examples/pier_tarkhan \
    --out /tmp/opencode/pier_tarkhan_build \
    --dialogs "$GAME/Data/Dialogs"
"$HF_EVENTS" inspect /tmp/opencode/pier_tarkhan_build
```

Verified output from this run:

```text
built pack `pier_tarkhan`: 1 event(s), 1 dialogue node(s) -> /tmp/opencode/pier_tarkhan_build
  en: 2 dialogue entries
  ru: 2 dialogue entries
pier_tarkhan: en: 2 dialogue records
pier_tarkhan: ru: 2 dialogue records
```

Two records per language = one greeting scene node (`HFE_PIER_TARKHAN_MEET_KAZIMIR_1`) plus the `HELLO_HFE_PIER_TARKHAN_KAZIMIR_1` relay row. In `dialogs/en.tsv` and `dialogs/ru.tsv` you will find `HELLO_HFE_PIER_TARKHAN_KAZIMIR_1	<SCR=CONTINUE|HFE_PIER_TARKHAN_MEET_KAZIMIR_1>`.

To rehearse `preflight <game-dir>` without installing anything into the real game folder, build into a **scratch** directory tree that mimics `<game>/Modloader/events/<pack>/build` and symlink the read-only stock `Data/Dialogs` and `Objects/Designs` directories:

```sh
cd "$HOME/Development_Highfleet/highfleet-allies/events"
HF_EVENTS=./target/x86_64-unknown-linux-gnu/release/hf-events
cargo build --release --locked --target x86_64-unknown-linux-gnu
GAME="$HOME/.local/share/Steam/steamapps/common/HighFleet"
STAGE="$(mktemp -d /tmp/opencode/pier_preflight.XXXXXX)"
mkdir -p "$STAGE/Data" "$STAGE/Objects" "$STAGE/Modloader/events/pier_tarkhan"
ln -s "$GAME/Data/Dialogs" "$STAGE/Data/Dialogs"
ln -s "$GAME/Objects/Designs" "$STAGE/Objects/Designs"

"$HF_EVENTS" build examples/pier_tarkhan \
    --out "$STAGE/Modloader/events/pier_tarkhan/build" \
    --dialogs "$GAME/Data/Dialogs"
"$HF_EVENTS" preflight "$STAGE"
```

Verified tail of that run (with `$STAGE` expanded to its `/tmp/opencode/...` directory):

```text
pier_tarkhan: HFE_PIER_TARKHAN_KAZIMIR / Nomad / HELLO_HFE_PIER_TARKHAN_KAZIMIR_1
1 Tarkhan candidate(s); no game files changed
```

`preflight` (`src/tarkhan_preflight.rs`):

- Looks **only** under `<game-dir>/Modloader/events/<pack>/build/events.json` (built overlays — this `build/` path convention belongs to `preflight` only, **not** to the game DLL which reads source packs directly).
- Re-validates each build via `overlay::load_overlay` (including `tarkhan.validate_metadata()` and checking that `greeting_root` belongs to a `scripted_only` event in `events.json` and greeting keys match `<SCR=CONTINUE|greeting_root>`).
- Checks all pack rows (both `en` and `ru` records) do not collide with stock `english.seria_enc` / `russian.seria_enc` keys or rows of another built Tarkhan pack.
- Checks `<game-dir>/Objects/Designs/<flagship>.seria` exists and is a regular file (exact case on Linux hosts).
- Prints `<pack>: <HFE_ID> / <flagship> / <HELLO_KEY>` per candidate and `N Tarkhan candidate(s); no game files changed`.

It does **not** prove the ship design loads natively, does not spawn a ship, and does not register an NPC.

### 10.3 What happens in game with a Tarkhan pack installed today

With the source pack in `<HighFleet>/Modloader/events/<pack>/` (with `tarkhans.toml` at its root) and `enabled = true` in `Modloader/config/hf_events.toml`:

- At launch the DLL compiles source `.hfd` + `loc` + `tarkhans.toml`, stages the `scripted_only` greeting event's `HFE_...` rows **and** the `HELLO_<ID>_1` relay rows into `STAGED`, and publishes them to the dialogue table on lookup.
- Nothing inserts an NPC into the campaign: you will not find the Tarkhan on any pier, and clicking existing piers never opens `HELLO_<ID>_1` unless something explicitly opens that dialogue key.
- You can rehearse the greeting scene via `show_event("<greeting_name>")` from a code mod, or `test_event = "<pack_id>.<greeting_name>"` + F9 on the map. That tests the scene's text and branching (and pack `media.res` mounting if the event uses `card`), **not** NPC spawning, pier ships, portraits, support buttons, or recruitment.
- Native NPC record creation, city placement, New Campaign seeding, portrait/icon table registration, top-left support-bar integration, and Tarkhan loyalty/portrait wiring for custom IDs remain **planned** (see [`architecture.md`](architecture.md) and [Current Limitations](#current-limitations)).

Let's quickly check `src/loc.rs` to be 100% sure `locale.get("artillery.ask")` flattens `[artillery]` sections or expects dotted keys in TOML! `en.toml` uses `[artillery]` with `ask = ...` and `text = "artillery.ask"` worked in `preview` — so `loc.rs` flattens TOML tables with `.` separator. Let's verify `src/loc.rs` quickly to describe nested tables accurately.