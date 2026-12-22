# Architecture Proposal: `hf_events` (`#6k7n`)

> **Status note (v0.12):** this is the original four-layer **design proposal**, retained for rationale and future phases. Several sections below describe sketches or future hooks rather than current runtime code. For what is implemented today versus planned, treat [`../README.md` Implemented vs. Planned](../README.md#implemented-vs-planned), [`hfd-language.md`](hfd-language.md), and [`runtime.md`](runtime.md) as authoritative.


## 1. Reframing the Problem (Why "Scripting Language First" Is a Trap)

Issue `#6k7n` is titled *"Scripting Language/Event Extender for Highfleet"*. Stepping back as an architect, we must separate **accidental friction** from **essential complexity**:

### Why *not* start by embedding Lua / Python / JS?
1. **The Inner-Platform Trap:** HighFleet's dialogue/event UI is tightly coupled to its tag-driven state machine (`variousHUDDisplays?`, `mainDialogWithChoices`, `Dialog_ExecuteChoiceActions`). Embedding Lua first forces modders to write imperative glue against fragile borrowed native pointers (`Profile*`, `Creature*`, `Escadra*`), risking UB/crashes across native boundaries and violating workspace FFI safety rules.
2. **90% of modder use-cases are declarative, not algorithmic:**
   - *"Add a new Tarkhan with custom portraits, custom flagship, recruitment event, and top-left support ability."*
   - *"Add 15 new random or conditional city/intercom/post-battle events with custom event cards and rewards."*
   - *"Add a new branch or choice to `PETR_DAUD_1` or `ENDWAR_BRIEFING_0` without breaking other mods that also touch `PETR_DAUD_1`, and return to the vanilla scene afterward."*
3. **Where vanilla actually breaks:**
   - **Zero Composition:** Single `seria_enc` + single `media.res` means last-mod-wins file clobbering.
   - **No Subroutine Return (`CALL`/`RETURN`) or Non-Destructive Splicing:** Only `GOTO` (`CONTINUE|KEY`) and destructive key overwriting.
   - **Six C++ `memcmp` Gatekeepers:** Blocking custom Tarkhan cast registration, top-left Tarkhan bar icons, `<NPC>=delta` loyalty mutations, and declarative event preconditions.
   - **Hostile Raw Syntax:** `cp1252`/`cp1251` encodings, decimal ARGB colors (`4292005823`), manual `KEY_1..KEY_N` numbering, zero validation.

### Architectural Principle
> **Make 90% of mods purely declarative, composable, and statically validated; compile narrative flows down to an extended native tag VM; and treat imperative scripting (if ever needed) as a sandboxed Phase-3 leaf action, never the foundation.**

---

## 2. The Four-Layer Architecture

```text
┌───────────────────────────────────────────────────────────────────────────┐
│ Pack Folders: Modloader/events/<pack_id>/                                 │
│   pack.toml  |  tarkhans/*.toml  |  events/*.hfd  |  loc/*.toml  |  tex/  │
└─────────────────────────────────────┬─────────────────────────────────────┘
                                      │ Startup Load + Static Validator
                                      ▼
┌───────────────────────────────────────────────────────────────────────────┐
│ LAYER 4: Narrative Compiler (.hfd -> Namespaced Keys + Extended Tags)     │
│   - Named nodes & auto-numbering, hex colors (#FFE0A0 -> u32), i18n       │
│   - Static link/asset/NPC/type checker (logs errors at boot, never panics)│
└─────────────────────────────────────┬─────────────────────────────────────┘
                                      │
                                      ▼
┌───────────────────────────────────────────────────────────────────────────┐
│ LAYER 3: Declarative Tarkhan, Event & on_action Registry                  │
│   - Tarkhan specs (NPC fields, ship, placement, support button & effect)  │
│   - Event rules (trigger hook, weight, cooldown, max_fires, predicates)   │
└─────────────────────────────────────┬─────────────────────────────────────┘
                                      │
                                      ▼
┌───────────────────────────────────────────────────────────────────────────┐
│ LAYER 2: Non-Destructive Splicer & Call-Stack VM                          │
│   - Choice injection (append <ANS=...> onto vanilla keys when predicate)  │
│   - Priority-ordered before/after intercepts with @RESUME / CALL / RETURN │
└─────────────────────────────────────┬─────────────────────────────────────┘
                                      │
                                      ▼
┌───────────────────────────────────────────────────────────────────────────┐
│ LAYER 1: Native 1.163 Runtime Overlay (Zero Vanilla Disk Edits)           │
│   - (shipped) Lazy ParseResourceFile_ on Media manager for .res        │
│   - (shipped) Detour RegisterString + LookupString for injection     │
│   - (planned) Profile NPC/Tarkhan bar hooks (NOT implemented)         │
└───────────────────────────────────────────────────────────────────────────┘
```

---

## 3. Deep Dive by Layer

### Layer 1: Virtual Pack & `.res` Overlay (Zero Disk Clobbering)

Each mod ships an isolated folder:
```text
Modloader/events/corsair_tales/
  pack.toml              # id = "corsair_tales", version, load_after = [...]
  media.res              # Texture & Animation definitions pointing toModloader/events/corsair_tales/tex/*.png
  tex/
    kazimir_atlas.png    # Never inside Media/Tex/ root!
  snd/
    kazimir_theme.ogg
  tarkhans/
    kazimir.toml
  events/
    chapel.hfd
  loc/
    en.toml              # UTF-8!
    ru.toml              # UTF-8! Optional if only en declared; per-key primary-locale fallback with warning
```

1. **Runtime `.res` Mounting — shipped behavior differs from this sketch:** pack `media.res` scripts are parsed lazily through `ResourceParser_ParseFile_` on the live `Media` manager on the first pack event display (avoiding the Modloader worker-thread race with `MediaClassConstructor`). HGE first-definition-wins keeps vanilla sprites safe. The earlier `MediaClassConstructor` hook sketch below is superseded (see [`runtime.md` §7](runtime.md#7-pack-mediares-mounting)):
   - Modloader loads DLLs via `bass.dll` before `WinMain` -> `Init_HGE` (`0x1401ad080`).
   - Wrapping the `ParseResourceFile_(mediaClass, 0, "Media/media.res")` call inside `MediaClassConstructor` allows `hf_events` to call `ParseResourceFile_` for every pack's `media.res` **before** the `mediaClass[2]` instantiation loop and OpenMP texture loader (`0x140170a20`) run.
   - **Additive vs. Override Ordering:** Because HGE enforces *first-definition-wins* (`0x14017a962`), normal packs parse *after* `"Media/media.res"` (protecting vanilla UI sprites from accidental name collisions), while packs declaring `override_vanilla_art = true` parse specific override `.res` files *before* `"Media/media.res"`.
   - **Safety:** Keeping PNGs in `Modloader/events/<pack>/tex/` completely avoids `Texture_LoadAllFromFolder` (`0x140170e30`), which only scans `Media/Tex/*.png` and assumes a trailing digit `1..9`.
2. **Runtime Localization & Dialogue Overlay — shipped mechanism (see `runtime.md` §3):**
   - Packs are compiled at launch from UTF-8 sources into `cp1252` (`en`) and `cp1251` (`ru`) `KEY\tVALUE` records (unencodable characters fail validation with `codepage-unmappable` / `build-lossy` rather than being silently transliterated; missing secondary keys fall back to the primary locale with `loc-fallback`).
   - Instead of detouring `LoadDialogue` (which can run before a Modloader worker thread finishes `init`), the runtime detours `Dialogue_RegisterStringInGlobalTable` (`0x140225240`, arms `NEEDS_INJECT` on any table write) and `Gui_LookupStringByKey` (`0x1401ae090`, registers staged rows before the lookup runs).
   - Survives live language switching in Options because the table write re-arms injection on the next lookup.

---

### Layer 2: Non-Destructive Vanilla Event Reuse & Splicing

**Implemented (host and runtime):** answer-label replacement (`replace_answer`) and answer appending (`append_answer`) on existing vanilla choice nodes. `preview` and `build` compose packs strictly on host; at game launch `compose_workspace` composes `vanilla-patches.toml` once across all accepted packs and registers the resulting rows into the live table on the next string lookup. Unlike whole-entry replacement, an answer-label edit preserves the original destination and effects. Single-language packs are supported via primary-locale label fallback (skipping a language's row only if the fallback label cannot encode in its code page). See the [authoring walkthrough](authoring.md#9-edit-a-vanilla-event).

The broader plan adds the following primitives. Runtime behavior described below is proposed:

1. **`inject_choice` (Non-Destructive Answer Appending):**
   - Multiple mods can attach conditional `<ANS=...>` choices to any vanilla node (e.g., `PETR_ANYTIME_1`, `EVENT_CARAVAN_01`, `HELLO_OMAR_1`).
   - Evaluated dynamically when `mainDialogWithChoices` reads the current key's string from `0x143a1c3a0` (or via `Gui_LookupStringByKey` context): eligible choices are appended cleanly without mutating other mods' choices.
2. **`splice_before` / `splice_after` (Middleware Chain):**
   - Mods register `(target_key, priority, when_predicate, entry_node)`.
   - When the engine enters `target_key`, `hf_events` builds an ordered interceptor pipeline `[ModA, ModB, Vanilla(target_key)]`. When `ModA` finishes with `-> resume`, control passes automatically to `ModB`, and then to untouched `Vanilla(target_key)`!
3. **`CALL|<KEY>` and `RETURN` (Subroutine Reuse):**
   - Vanilla `<SCR=CONTINUE|KEY>` is a one-way `GOTO`.
   - `hf_events` maintains a lightweight `call_stack: Vec<String>` (persisted in `Profile->strigger` or a serialized trigger key if saved mid-dialog, cleared on `DialogState_Reset` `0x1400a2fb0`).
   - Any custom event can `CALL` a reusable vanilla sub-flow (or shared mod library sub-flow, e.g., bargaining, speech check, reinforcement arrival) and `RETURN` right back to its own next node!
4. **Parameterized Templates (`macro` / `include`):**
   - Reusable event archetypes (e.g., merchant encounter, ambush, Tarkhan argument, shrine) defined once and instantiated with different NPCs, ships, illustrations, and reward tables.

---

### Layer 3: Unhardcoding Tarkhans, Events & Save Persistence

#### A. Custom Tarkhans (3 Surgical Hooks)
**Implemented on the host:** top-level `tarkhans.toml`, bilingual profile text, a single named vanilla flagship, and a generated `HELLO_<ID>_1` relay to a pack-owned `scripted_only` greeting. See [Kazimir at the pier](authoring.md#10-author-a-custom-tarkhan) for the working format.

The following is a **future schema sketch**, not accepted by the current compiler. Custom `.seria` designs are outside the first runtime slice:
```toml
[tarkhan.kazimir]
fullname = { en = "Kazimir Volkov", ru = "Казимир Волков" }
description_key = "HELLO_DESCRIPTION_0_2"
portrait_right = "KAZIMIR_C"        # Auto-default: <ID>_C
portrait_left = "KAZIMIR_S"         # Auto-default: <ID>_S
icon = "icon_kazimir"               # Auto-default: icon_<id_lower>
starting_loyalty = 3                # 1 star
attitudes = { fear = -1, romani = 2, gerat = 0, faith = 0, right = 1, force = 2, wealth = -1, kindness = 0 }

[tarkhan.kazimir.placement]
mode = "city_tarkhan"               # "starting_fleet" | "city_tarkhan" | "scripted_only"
ships = ["Kormoran", "MyCustomCruiser"]  # Supports custom .seria ships (shared pattern with hf_hee)

[tarkhan.kazimir.support]
action = "ASK_CUSTOM_ARTILLERY"     # Or vanilla ASK_REPAIR / ASK_REINFORCE / ASK_INTEL / ASK_MORAL / ASK_MONEY / ASK_HIDDEN
star_cost = 1
cooldown_hours = 72
dialog_entry = "corsair_tales:kazimir_support_1"
```

**How the 3 C++ bottlenecks are lifted:**
1. **Profile Init & Save Load Reconciliation (`saveEventsToProfile?` `0x1402a37c0` + `Profile::Load`):**
   - On New Campaign only, check whether `GetNpcFromProfile(profile, "KAZIMIR")` exists; if absent, the proposed runtime would allocate via native `NPC_ConstructRecord` (`0x14028b960`) and populate fields. Loading an existing save must not seed new Tarkhans or event roots.
   - **Save safety:** `Profile->npcs` (`m_npcs`) is serialized natively by `Npc_RegisterProperties` (`0x14023fbd0`). Whether a saved character can safely outlive its pack, art, and greeting is untested; don't advertise safe removal yet.
2. **Top-Left Tarkhan Bar (`TarkhanGUIDispatchOperator` `0x140275850`):**
   - Hook right at `0x140277082` (after vanilla populates `local_260` with the 12 hardcoded NPCs, right before `VectorSize40(&local_260)` computes icon layout): iterate registered custom Tarkhans (or all `Profile->npcs` with a registered support action) where `validateNpc_(profile, id)` and `floor(m_loyalty / 3) > 0`, and push `(npc_ptr, action_string)` onto `local_260`. Vanilla's generic loop then draws `icon_kazimir`, stars, and tooltip automatically!
3. **Generalized `<SCR>` Actions (`Dialog_ExecuteChoiceActions` `0x1400b1440`):**
   - Intercept custom/generalized action tokens before or after `Dialog_ExecuteChoiceActions`:
     - `<NPC_ID>=<delta>` -> look up *any* `NPC` in `Profile->npcs` via `GetNpcFromProfile` and adjust `m_loyalty` (`+0x48`), showing attitude feedback!
     - `<NPC_ID>_ANYTIME=<n>` -> generic trigger write!
     - `ASK_CUSTOM_*` -> deduct loyalty stars, set cooldown trigger, jump to `dialog_entry` or run effect!

#### B. Declarative Event Pool & `on_action` Hooks
Instead of hardcoding C++ checks inside `variousEvents_` (`0x1400b9030`), `hf_events` hooks the event picker (`0x1400bb430` / `0x1400b8d80`) and introduces explicit **Event Triggers (`on_actions`)**:

| Trigger Hook | Native Anchor (`1.163`) | When It Fires |
|---|---|---|
| `on_city_arrival` | `0x1400bb430` (city landing event check) | Weighted random draw + scheduled queue on city docking |
| `on_campaign_start` | Post-`Prologue_SpawnEventGroups` `0x1402a7f60` | New campaign worldgen setup |
| `on_intercom` | `INTERCOM_*` radio/bridge check | Periodic fleet-in-flight / docked officer chatter |
| `on_tarkhan_greet` | `HELLO_<ID>_1` via `splice_before` | Meeting a Tarkhan on the pier |
| `on_post_combat` *(Phase 2)* | `combatEvents` `0x14029a7d0` | After tactical battle victory/retreat/flagship loss |
| `on_nuclear_escalation` *(Phase 2)* | `0x140214c40` / `0x140261a20` | First nuke used or Khiva endgame transition |

**Zero-Hack Save Persistence:**
- Every custom flag (`flag.<pack>.<name>`), event fire count (`evt.<pack>.<id>.count`), and event cooldown (`evt.<pack>.<id>.next_day`) is stored directly in `Profile->trigger` (`+0x3f0`) and `Profile->events` (`+0x4b0`) via `CreateTriggerVal` (`0x14005c0b0`).
- HighFleet already serializes both `HashMap<EscadraName, float>` tables into `profile.seria` automatically!

---

### Layer 4: What Should the "Language" Look Like? (3 Concrete Design Options)

We should explicitly choose between three representations for authoring events and conditions:

#### Option 1: Structured Data Only (TOML / JSON) + Expression Mini-Language *(Lowest implementation cost, slightly verbose for long dialogues)*
- Events, nodes, and Tarkhans live in `.toml` files; conditions use a small safe expression parser (`trait.faith >= 2 && npc.FASIL.joined && gold >= 5000 && !end_war`).
- Pros: Zero custom block-parser maintenance (`serde` + `toml` + ~300-line Pratt expression evaluator); instant schema tooling.
- Cons: Writing 40-line branching conversations in TOML arrays-of-tables gets noisy compared to a dialogue script.

#### Option 2: `.hfd` — Dedicated Ink-Inspired Narrative DSL + TOML Manifests *(Chosen; shipped as the `hf-events` compiler)*
- Manifests and prose use clean `.toml`, while dialogue/event flows use a tiny, purpose-built `.hfd` narrative script (a hand-written recursive-descent parser in `src/lexer.rs` + `src/parser.rs`, zero external VM dependencies). The exact grammar is in [`hfd-language.md`](hfd-language.md); a task-oriented guide is in [`authoring.md`](authoring.md).
  ```text
  namespace corsair_tales

  event chapel_ruins {
      on: city_arrival
      weight: 15
      // max_fires / cooldown_days are NOT enforced by the current runtime

      card title=$chapel.title image=event_corsair_chapel {
          $chapel.intro
      }

      say FASIL left {
          $chapel.fasil_plea
      }

      choice $chapel.opt_rebuild {
          do: { nomove(48); trait.faith += 1; flag.chapel_saved = 1 }  // runs on click
          roll 75% -> @success else -> @collapse
      }

      choice $chapel.opt_ignore {
          do: { moral -= 1 }
          -> exit
      }

      @success {
          say FASIL left [approve] { $chapel.fasil_thanks }
          -> stop
      }

      @collapse {
          say PETR right { $chapel.collapse_report }
          do: { crew -= 12 }
          -> stop
      }
  }
  ```
- Notice `$chapel.title`! Separating prose keys (`loc/en.toml`, `loc/ru.toml`) *optionally* from inline text means single-language modders can write inline UTF-8 strings (`"My Prince..."`), while multi-language teams (EN + RU!) use `$key` references without duplicating logic across `english.seria_enc` and `russian.seria_enc`! (Think about Hara Vera: every single `<SCR=...>` bug fix in Hara Vera had to be manually copy-pasted between `english.seria_enc` and `russian.seria_enc`, causing `892` EN vs `885` RU drift!)
- **Shipped vs. not in the shipped subset:** `when trait.<t> >= <n>` is shipped as a choice visibility clause (only `PRECHECK_<TRAIT>=n` lowering, no general expression grammar), and `city_arrival` uses basic weighted rolling. General expression predicates (`gold >= 5000 && !end_war`), `when:` node/event predicate lines, `show_when:`, `schedule(...)`, and enforced `max_fires`/`cooldown_days` are **not** in the shipped subset. Conditions lower only to `PRECHECK_*` / `CHECK_*` / `DICE`; the compiler rejects anything it cannot lower rather than emitting a tag the engine ignores.

#### Option 3: Embedded General-Purpose Scripting (`mlua` / `rhai`)
- **Recommendation:** Do **not** use Lua/Rhai for dialogue flow or declarative definitions. Keep `rhai` (pure Rust, `no_std`-friendly, zero C FFI build headaches under `cargo xwin`, bounded instruction count so scripts can never infinite-loop the game thread!) in reserve **only for Phase 3 custom world-mutation callbacks** if declarative effect primitives ever prove insufficient.

---

## 4. Proposed Phased Delivery Plan

1. **Phase 1 — Foundation Overlay, `.hfd` Compiler & Diagnostics (MVP Mod DLL):**
   - **Shipped:** `.hfd` compiler with `new` / `check` / `build` / `stage` / `preview` / `decode` / `keys` / `inspect`; `loc/{en,ru}.toml` binding with primary-locale fallback and code-page validation; namespaced `#KEY` emission and relay synthesis; `seria_enc` encode/decode; `events.json` metadata; diagnostics in [`authoring.md` §7](authoring.md).
   - **Shipped in the runtime DLL:** `Modloader/events/<pack>/` source-pack loader (`pack.toml` with `load_after`); lazy `.res` mounting at first pack event display; `Dialogue_RegisterStringInGlobalTable` + `Gui_LookupStringByKey` detours with borrowed `"KEY\tVALUE"` strings ([`runtime.md`](runtime.md)); basic `city_arrival` weighted rolling and external `schedule_city_event` armed events with `(location, node_id, city_name)` guards and campaign-reset clearing; dev `test_event` hotkey + hot reload (default F9) in place of an F5 binding; load-time logging of pack diagnostics and warnings.
   - **Still remaining (runtime):** early sound/`.res` mounting for non-event contexts, native Tarkhan NPC registration, `max_fires`/`cooldown_days` save-persistent enforcement, `campaign_start`/`intercom` auto-dispatch.
2. **Phase 2 — Unhardcoded Tarkhans & Composable Event Engine:**
   - Declarative `tarkhans/*.toml` -> `Profile->npcs` injection (`0x14028b960`), `TarkhanGUIDispatchOperator` (`0x140275850`) hook, generalized `<NPC>=delta` & custom `ASK_*` actions in `Dialog_ExecuteChoiceActions`.
   - Declarative `on_city_arrival` / `on_campaign_start` event pool + predicate evaluator + `Profile->trigger`/`events` persistence.
   - Non-destructive `inject_choice`, `splice_before`/`resume`, and `CALL`/`RETURN` stack.
3. **Phase 3 — Converter CLI & World Effect Primitives:**
   - Standalone CLI converter (`hf_events_cli`) that can also decompile/diff legacy `seria_enc` mods (like Hara Vera!) into clean packs.
   - Rich world-effect primitives: `spawn_ship` (custom `.seria` aware!), `spawn_escadra`, `give_cargo_part`, `add_intel_mark`, `set_city_state`.

---

## 5. Decisions (2026-11-26)

1. **Authoring surface:** Build the `.hfd` narrative compiler + `loc/{en,ru}.toml` split from Phase 1. Inline strings remain allowed for single-language prototypes, but the canonical multi-language form is one logic graph plus per-language prose tables.
2. **Custom `.seria` ships:** Deferred. Phase 1–2 Tarkhan flagships and `JOIN=` rewards use vanilla design names only. No shared loader crate with `hf_hee` is built until custom-ship spawning is actually needed; at that point the decision is to reuse `hf_hee`'s proven private-design loader pattern rather than invent a second one.
3. **Existing saves:** New Campaign only. Packs inject Tarkhans and event roots during profile creation, never by mutating an existing `profile.seria` on load. This matches `hf_hee`'s policy of not regenerating ship pools mid-campaign and keeps save behavior predictable.

---

## 6. What the Narrative Compiler Is (and Is Not)

The compiler is a **translator from an authoring format into the game's existing dialogue format**, not a new runtime.

```text
pack.hfd + loc/en.toml + loc/ru.toml
        │  parse -> resolve labels -> validate -> lower
        ▼
namespaced #KEY<TAB>tagged string entries  +  runtime metadata
        │  registered after LoadDialogue
        ▼
vanilla mainDialogWithChoices / variousHUDDisplays / Dialog_ExecuteChoiceActions
```

What changes compared with hand-written `seria_enc`:

- **One logic graph, N languages.** Labels, branches, and effects exist once. Only prose lives in `loc/*.toml`, so a branch fix cannot land in `english` and be forgotten in `russian`.
- **Stable, namespaced keys.** `event chapel_ruins` in pack `corsair_tales` becomes `HFE_CORSAIR_TALES_CHAPEL_RUINS_1..n`; no manual `KEY_1..KEY_N` numbering and no collision with vanilla or another pack.
- **Labels instead of offsets.** `-> @collapse` compiles to an explicit `<SCR=CONTINUE|HFE_CORSAIR_TALES_CHAPEL_RUINS_7>`; bare fallthrough compiles to the next generated key, but still as `CONTINUE|<key>` so numbering gaps are harmless.
- **Tags stay native.** `say`, `choice`, `do`, and presentation attributes lower to `<SCR=...>`, `<ANS=...>`, `<NPC=...>`, `<EVENT_CARD>`, and the other tags the engine already parses. The compiler does not interpret dialogue at runtime.
- **Predicates are checked before they reach the engine.** `when`/`if`/`roll` (and 0.12.x deprecated aliases `require:`/`test:`/`dice:`) lower to `PRECHECK_*`/`CHECK_*`/`DICE`, with generated `_FAIL` relays and synthesized pass-through relays on conflicting success targets; anything else is rejected rather than emitted.
- **Validation happens at build time.** Unknown labels, duplicate events and labels, missing `$loc` keys, characters not encodable in `cp1252`/`cp1251`, vanilla key collisions, more than three answers, and effect lists the engine would drop are reported before a campaign starts.
- **Composition is explicit.** Answer edits (`replace_answer`/`append_answer`) are emitted separately from standalone nodes and composed at launch by `compose_workspace`. `inject_choice` with predicates, `splice_before`/`splice_after`, and `CALL`/`RETURN` subroutines remain designed-only, not implemented.

What it is **not**: not Lua, not an interpreter, not a save-format change, and not a replacement for the native dialogue state machine. If a feature cannot be expressed by lowering to native tags plus `hf_events` metadata, it is out of scope until a concrete need justifies a new primitive.
