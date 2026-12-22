# The `.hfd` Narrative Language

Reference for the file format the `hf-events` compiler reads (v0.12). For a task-oriented walkthrough, read [`authoring.md`](authoring.md) first, and see the [README Implemented vs. Planned table](../README.md#implemented-vs-planned) for what actually fires in-game.

---

## 1. Contract

`.hfd` is a **source language that lowers to HighFleet's existing dialogue format**. It is not a runtime, not a VM, and not a save-format change. Every construct must compile to `#KEY<TAB>tagged text` entries that the vanilla engine already understands (plus `HFE_*` action tokens handled by the optional `hf_events` runtime hook).

```text
event graph (one copy)  +  loc/<lang>.toml  (en and/or ru)
        │  lex → parse → allocate keys → validate → lower → encode
        ▼
#HFE_<NS>_<EVENT>_<n><TAB><NPC=…><SCR=…>text      (per declared/fallback language)
```

Consequences that shape the language:

- **One graph, N locales.** Branches, gates, and effects exist once. Prose lives in `loc/<lang>.toml` with primary-locale fallback for missing secondary keys.
- **Everything is a dialogue node.** A node is one screen: one line, one card, or one narration block, optionally with up to three answer buttons.
- **No general expressions.** There is no arithmetic, no local variables, and no conditionals beyond the engine's `PRECHECK_*` / `CHECK_*` / `DICE` primitives. Anything the engine cannot evaluate is rejected at build time rather than silently ignored.
- **Keys are generated, never authored.** You write `@label`; the compiler writes `HFE_…_7`.

---

## 2. Lexical Rules

| Element | Rule |
|---|---|
| Whitespace | Spaces, tabs, CR, LF. Insignificant. |
| Comments | `// …` or `# …` to end of line. |
| Identifier | `[A-Za-z_][A-Za-z0-9_-]*`, plus `.` inside a word (`trait.force`, `flag.MY_FLAG`). |
| Localization ref | `$` followed by identifier characters and `.` — e.g. `$chapel.title`. |
| Label | `@` followed by identifier characters — e.g. `@collapse`. |
| String | `"…"`, may span lines. Escapes: `\"`, `\\`, `\n`, `\t`. Any other escape is an error. |
| Integer | Optional `-`, then ASCII digits. Must fit `i32`. |
| Punctuation | `{ } [ ] ( ) : ; , = >= += -= /= -> %` |
| `#` in prose | Impossible in `.hfd`: `#` starts a comment. Prose lives in TOML. |

A `#` inside a string literal is still rejected later by `text-hash`, because the game splits dialogue tables on every `#` byte.

---

## 3. Grammar

```text
file        = [ namespace ] { event }
namespace   = "namespace" ident

event       = "event" ident "{" { event_attr } { item } "}"
event_attr  = "on" ":" trigger_spec
            | "weight" ":" nonneg_int
            | "max_fires" ":" nonneg_int        (* metadata only; NOT enforced — warns *)
            | "cooldown_days" ":" nonneg_int    (* metadata only; NOT enforced — warns *)

trigger_spec = "scripted_only" | "city_arrival" | "campaign_start" | "intercom"
             | bare_external_ident
             | namespace_ident ":" name
             | string
             | "custom" "(" string ")"            (* normalized to "custom:<name>" *)

item        = card | say | narrate | choice | do_block | jump | label

card        = "card" { card_attr } "{" text_ref "}"
card_attr   = "title" "=" text_ref
            | ( "image" | "music" | "sound" ) "=" value

say         = "say" ident [ side ] [ attrs ] "{" text_ref "}"
narrate     = "narrate" [ attrs ] "{" text_ref "}"
side        = "left" | "center" | "right"

attrs       = "[" { attr [ "," ] } "]"
attr        = "salute" | "approve" | "nospeak" | "nobottom" | "background_off"
            | "shadow" [ "=" int ] | "fadeaway" [ "=" int ]
            | ( "bg" | "background" ) "=" value
            | "illustration" "=" value
            | "music" "=" value | "sound" "=" value | "ambient" "=" value
            | ( "sprite" | "sprite_add" ) "=" value

choice      = "choice" text_ref
              ( [ "{" ] { choice_clause } [ "}" ] "->" target [ ";" ]
              | [ "{" ] { choice_clause } ( if_clause | roll_clause ) { post_gate_clause } [ "}" ] [ ";" ] )

choice_clause
            = when_clause | if_clause | roll_clause | "do" [":"] effect_block
            | deprecated_clause                    (* 0.12.x only: require / test / dice *)

when_clause = ( "when" | "require" ) [ ":" ] trait_check
if_clause   = "if" [ ":" ] trait_check "->" target "else" "->" label [ ";" ]
roll_clause = ( "roll" | "chance" ) [ ":" ] pct_int [ "%" ] "->" target "else" "->" label [ ";" ]
post_gate_clause = when_clause | "do" [":"] effect_block

(* Deprecated 0.12.x aliases — warn and remove in 0.13.0: *)
deprecated_clause
            = "require" [":"] trait_check
            | "test" [":"] trait_check "on_fail" "->" label
            | "dice" [":"] pct_int [ "%" ] "on_fail" "->" label

trait_check = [ "trait." ] trait_name ( ">=" | deprecated "=" ) int
trait_name  = "fear" | "romani" | "gerat" | "faith" | "right" | "order"
            | "force" | "wealth" | "kindness"

do_block    = "do" [":"] effect_block
jump        = "->" target [ ";" ]
label       = "@" ident "{" { item } "}"

target      = [ "@" ] ident | "stop" | "exit" | "external" "(" value ")"
label_ref   = [ "@" ] ident     (* `else ->` and `on_fail ->` name a label in the same event *)

effect_block = "{" { effect [ ";" | "," ] } "}"
effect      = "gold"    delta | "moral" | "morale" delta | "crew" delta
            | "fuel" ( delta | "all" ) | "intel" delta
            | "nomove" ( "(" int ")" | "=" int )
            | "wound"  ( "(" int ")" | "=" int )
            | "no_refuel" | "no_repair" | "no_rest" | "no_shipworks" | "no_supplies"
            | "treason_high" | "continue_native_event"
            | "city_fuel" "=" int
            | "city_ammo" ( "=" int | "/=" int )
            | "city_repair_scale" "(" int ")"
            | "fleet_parts" delta
            | "ammo_gift" "(" string "," int ")"
            | "banner" "(" loc_ref ")"
            | "trait." trait_name delta
            | "medal." trait_name delta
            | "loyalty" "(" ident ")" delta
            | "join" "(" value [ "," ident ] ")"
            | "leave" "(" ident ")"
            | "flag." ident ( "=" int | delta )
            | "raw" "(" string ")"
delta       = "+=" int | "-=" int
text_ref    = loc_ref | string
loc_ref     = "$" key
value       = ident | string
```

Notes:

- `weight` defaults to `10` and is a relative draw weight, not a percentage. For `city_arrival` auto-roll, `weight: 0` excludes the event from the automatic pool. For external `schedule_city_event` draws, weights are clamped to at least 1.
- `max_fires` and `cooldown_days` are plain non-negative integers stored in `events.json` metadata, **not enforced by the runtime** and not saved in campaigns; each emits an `event-attribute-unimplemented` warning.
- `-> hired` and `-> @hired` are the same target; the `@` is conventional, not required. `else ->` / `on_fail ->` expects a label (`@fail` or `fail`) defined inside the same event (`gate-unknown-label` otherwise).
- `if` and `roll` supply both the success target and the failure label themselves. A `roll`/`if` clause may be followed inside braces by `when` (hides the button unless met) or `do:` (warns `choice-do-after-gate`), but a second trailing `-> target` is an error (`parse-choice-dup-target`).

---

## 4. Statements

### `card`

Full-screen event card. Lowers to `<EVENT_CARD>` plus the vanilla title/illustration prologue (§5.4). `title=` is mandatory; `image=` defaults to `event_noimage`.

### `say` / `narrate`

One line of dialogue. `say` emits `<NPC=…>` and, if given, `<SIDE=…>`; `narrate` emits `<EVENT>` and no side. Both accept the presentation attributes in §5.2.

### `choice` — flat attachment and gates

`choice`, `do`, and `->` are **flat siblings** of `say`/`narrate`/`card` inside a block. Each `choice` attaches to the **node immediately above it** in the same block; there is no nested `choice` block inside `say`. That implicit attachment is the cause of three common errors, whose messages tell you exactly where to move the statement:

- `choice-without-speaker` — `choice` is the first item in a block (nothing above it to attach to, or it sits after a `@label` opener before the label's first node). Move it directly below the `say`/`narrate`/`card` it belongs to.
- `choice-after-jump` — `choice` follows an explicit `->` on the same node (the `->` already ended the node). Move `choice` above the `->` or onto its own `say`/`narrate` node in a `@label` block.
- `choice-too-many` — more than **3** choices attached to one node (the panel draws three rows).

Gate forms (all produce the same AST and lowering):

```text
// Hides the button unless wealth >= 2 (PRECHECK_WEALTH=2).
choice $fuel_fire.opt_confiscate {
    when trait.wealth >= 2
    -> @confiscate_ok
}

// Always shows the button. moral -= 1 runs on EVERY click of this button.
// On 80% roll -> @confiscate_ok; on failure HighFleet looks up <target>_FAIL -> @confiscate_fail.
choice $fuel_fire.opt_gamble {
    do: { moral -= 1 }
    roll 80% -> @confiscate_ok else -> @confiscate_fail
}

// Trait test branch: CHECK_FORCE=2 -> @impressed, failure -> <target>_FAIL -> @brag_failed.
choice $the_salt_widow.opt_brag {
    if trait.force >= 2 -> @impressed else -> @brag_failed
}
```

**Trait checks mean `>=` (at least N), never equality.** `PRECHECK_<TRAIT>=n` and `CHECK_<TRAIT>=n` test `trait >= n` in HighFleet. Writing `trait.wealth = 1` is still accepted in `0.12.x` with a `deprecated-syntax` warning because `=` looks like equality to most programmers. Write `>=` explicitly.

**`do:` on a choice always runs when the button is clicked — never only on success.** It lowers into `<ANS=...>` action tokens that execute before branching to `<target>` or `<target>_FAIL`. To make ordering obvious and rewards branch-correct:

- Put unconditional click costs/effects **before** the gate (`do: { moral -= 1 }` then `roll ...`).
- Put success-only rewards in the success target's `@label` `do:` (e.g. `@ok { narrate { ... } do: { gold += 100 } -> stop }`).
- Putting `do:` **after** `if`/`roll`/`test:`/`dice:` compiles (it still runs on every click!) but emits a `choice-do-after-gate` warning explaining this trap.

**Deprecation policy (one release cycle):** `require:`, `test:`, `dice:`, and `=` in trait checks emit `deprecated-syntax` warnings throughout `0.12.x` and are scheduled for removal in `0.13.0`. `chance` is accepted as a synonym of `roll`.

### `do`

Attaches effects to the preceding node. A node-level `do` cannot coexist with `choice` buttons on that node (`effects-on-choice-node`): the engine reads `<SCR>` there as a continuation or verb, not as an effect list, so those tokens would be dropped. The diagnostic tells you to move the effects either into each choice's `do: { ... }` block (runs on click) or into the target `@label` (runs only on that branch). Only `flag.<name> = <n>` writes survive on a choice node, because they emit `<TRG=…>` header tags.

### `@label`

Starts a new block. A label must contain at least one `card`/`say`/`narrate` (`label-empty`), and every `-> @label` must resolve within the same event (`target-unknown-label`). Labels are event-local; two events may reuse a label name.

### `->` targets

| Target | Emitted in `<SCR=…>` (non-choice node) | Emitted in `<ANS=…>` (choice) |
|---|---|---|
| `@label` | `CONTINUE\|<label_key>` | `<label_key>` |
| `stop` | `STOP` | `EXIT` (closes directly, no relay node) |
| `exit` | `EXIT` | `EXIT` (closes directly, no relay node) |
| `external("K")` | `CONTINUE\|K` | `K` |

Choice targets of `stop`/`exit` lower directly to `<ANS=…|EXIT>` so they close without an extra blank page. If such a choice has a `roll`/`if` failure gate, `<target>_FAIL` derives from the literal `<ANS>` token (`EXIT`), and failure relays are keyed accordingly.

---

## 5. Lowering

### 5.1 Key allocation and relays

```text
HFE_<NAMESPACE>_<EVENT>_<n>
```

`<NAMESPACE>` and `<EVENT>` are upper-cased, and any non-alphanumeric character becomes `_`. `n` starts at `1` and counts source nodes in order. Synthesized entries are appended after the source nodes (their exact values do not depend on language beyond the keys they point to, so they are identical in every language):

- `<answer_target>_FAIL` — `<SCR=CONTINUE|<fail_label_key>>`, emitted once for each distinct `(success_target, fail_label)` pair used by a gate.
- `HFE_<NAMESPACE>_<EVENT>_RELAY_<k>` — **automatic pass-through synthesis** (no more `gate-conflict`): HighFleet derives `<target>_FAIL` from the button's success target. When two choices jump to the same success target with **different** failure labels, the compiler transparently rewrites the later choice's `<ANS>` target to a fresh pass-through key `…_RELAY_<k>` and emits:
  - `…_RELAY_<k>` → `<SCR=CONTINUE|<original_success_key>>` (or `<SCR=EXIT>` / `<SCR=STOP>` for terminal targets), and
  - `…_RELAY_<k>_FAIL` → `<SCR=CONTINUE|<that_choice_fail_label_key>>`.
  Modders never have to think about `<target>_FAIL` sharing.

Because `CONTINUE|KEY` is always emitted explicitly, gaps in numbering are harmless.

### 5.2 Node header order

`say`:

```text
<NPC=NAME><SIDE=n><BACKGROUND=…><BACKGROUND_OFF><ILLUSTRATION=…><MUSIC=…><SOUND=…>
<AMBIENT=…><SPRITE_ADD=…><SALUTE><APPROVE><NOSPEAK><NOBOTTOM><SHADOW=n><FADEAWAY=n>
[<TRG=NAME|VALUE>…][<SCR=…>]TEXT
```

Only the tags you asked for are emitted. `<SIDE>` values: `left` → `1`, `center` → `0`, `right` → `-1`. `narrate` emits `<EVENT>` in place of `<NPC=…>` and never emits `<SIDE>`.

### 5.3 `<SCR>` composition

```text
<SCR=CONTINUE|NEXT_KEY|EFFECT|EFFECT…>
<SCR=CONTINUE|LABEL_KEY|EFFECT…>
<SCR=STOP|EFFECT…>
<SCR=EXIT|EFFECT…>
```

- A node with choices gets **no** `<SCR>`; the button list carries the routing.
- The last node of a block with no choices and no `->` is `flow-dangling-end`, so a `<SCR>` always names a real destination.
- Node-level effects other than `flag.` writes are appended inside `<SCR>` as extra tokens (`<SCR=STOP|MORAL=-1>`), matching vanilla usage. This only happens on nodes without buttons.
- `flag.` writes become a separate `<TRG=NAME|VALUE>` header tag.

### 5.4 `<EVENT_CARD>` template

```text
<MUSIC=…><SOUND=…><TRG=…><EVENT_CARD>{font=dinpro_48_black_blured}{color=4292005823}{align=2}TITLE@10 {animation=IMAGE} @30{font=dinpro_25_bold_blured}{shift=40}{align=0}<SCR=…>BODY
```

Verified against `#TUTORIAL_UR_5`, `#PETR_DAUD_1`, and `#PETR_DAUD_2`.

### 5.5 `<ANS>` composition

One `<ANS=…>` per choice, each preceded by a newline in the string (stripped by `LoadDialogue` when parsing tags, kept out of staged records):

```text
<ANS=LABEL|TARGET|PRECHECK_<TRAIT>=n|CHECK_<TRAIT>=n|DICE=pct|EFFECT…>
```

`when` → `PRECHECK_…`; `if` → `CHECK_…`; `roll` → `DICE=…` (deprecated `require:`/`test:`/`dice:` map to the same tokens), then the choice's effects in source order. Choice text may not contain `|` or `>` (`choice-illegal-char`).

---

## 6. Invariants and Limits

| Rule | Diagnostic |
|---|---|
| ≤ 3 choices per node | `choice-too-many` (error) |
| `choice` directly below a node in the same block | `choice-without-speaker` (error) |
| No `choice` after a node's `->` jump | `choice-after-jump` (error) |
| No `#` in prose | `text-hash` (error) |
| No raw `<` or `>` in prose | `text-angle` (error) |
| No `\|` or `>` in choice text | `choice-illegal-char` (error) |
| Text encodable in target language code page | `codepage-unmappable` (error) |
| `$key` present in primary locale (secondary missing keys fall back with warning) | `loc-unresolved` (error); `loc-fallback` (warning) |
| Every generated key absent from the vanilla table (`--vanilla` / runtime staging) | `key-collision` / `custom key collision` |
| Every declared language has `loc/<lang>.toml` and `en`/`ru` code page | `loc-missing` / `pack-language-unsupported` (error) |
| Labels unique per event | `label-duplicate` (error) |
| Events unique per namespace | `event-duplicate` (error) |
| Blocks end in choices or `->` | `flow-dangling-end` (error) |
| No statements after a terminal | `flow-unreachable` (error) |
| At most one branch gate (`if`/`roll`) per choice | `parse-choice-dup` / `choice-double-gate` (error) |
| `else`/`on_fail` label exists in the event | `gate-unknown-label` (error) |
| No non-`flag` node-level `do:` on a choice node | `effects-on-choice-node` (error, tells you where to move it) |
| Deprecated `require:`/`test:`/`dice:` or `=` in trait check | `deprecated-syntax` (warning in 0.12.x) |
| `do:` written after a branch gate on a choice | `choice-do-after-gate` (warning — still runs on click!) |
| Unimplemented / non-auto-dispatched trigger or attribute | `event-trigger-unimplemented`, `event-trigger-external`, `event-attribute-unimplemented` (warnings) |

Multi-line strings are joined with a single space. HighFleet strips raw newlines without inserting a space, so authoring a wrapped line as two lines would otherwise glue words together.

---

## 7. Engine Semantics the Language Relies On

See [`re-findings.md` §3.5](re-findings.md) for per-tag vanilla counts and addresses.

### 7.1 `when` hides, `if`/`roll` relay

- `PRECHECK_<TRAIT>=n` — the button is **not drawn** when the trait is below `n`. Emitted by `when`.
- `CHECK_<TRAIT>=n` — the button is always drawn; a failed check sends the engine to `<target>_FAIL`. Emitted by `if`.
- `DICE=pct` — same failure routing via `<target>_FAIL`. Emitted by `roll`.
- Choice effects (`GOLD=`, `MORAL=`, `HFE_*`, etc.) run on click before branching — independent of success or failure.

### 7.2 Portrait side

`SIDE=1` is left and `SIDE=-1` is right: the renderer computes `x = (1 - side) * width`, and `left`/`right` map accordingly.

### 7.3 `TRG` is a header tag

`TRG=NAME|VALUE` appears only as a standalone `<TRG=…>` tag in vanilla, never inside `<SCR=…>`. `TRG_ADD` appears only in a `Dialog_ExecuteChoiceActions` docstring and **in no vanilla table entry**, so `flag.X += n` is emitted with a `trigger-add-unverified` warning and is unverified at runtime.

### 7.4 `CONTINUE|KEY` beats numbering

Bare `CONTINUE` relies on `KEY_n → KEY_{n+1}` numbering. `CONTINUE|KEY` is explicit, so the compiler always emits it and never depends on key adjacency.

### 7.5 Triggers: built-in vs. external

Triggers are stored on `CompiledEventMeta.trigger` (and in `events.json`) and are dispatched by the **Modloader DLL runtime**, not by vanilla HighFleet reading `events.json`:

| `on:` value | Stored `trigger` | Who fires it |
|---|---|---|
| omitted or `scripted_only` | `scripted_only` | Only explicit callers: `show_event`, `append_answer` target, Tarkhan greeting key, dev `test_event`. |
| `city_arrival` | `city_arrival` | Runtime city-arrival seam: weighted draw among `city_arrival` events with `weight > 0` on each landing (after armed external events; `weight: 0` opts out of auto-roll). `max_fires`/`cooldown_days` are NOT enforced. |
| `campaign_start`, `intercom` | same | **Nobody automatically** — warns `event-trigger-unimplemented`. Only fires if an external mod calls `schedule_city_event(location, trigger)` or `show_event`. |
| `custom("foo")` | `custom:foo` | External mods via `schedule_city_event(location, "custom:foo")` **or** `schedule_city_event(location, "foo")`. Never auto-fired (`event-trigger-external` warning). |
| `<mod>:<name>` (or quoted `"mod:name"`) | `<mod>:<name>` | External mods via `schedule_city_event` with `"<mod>:<name>"` or bare `"<name>"`. Never auto-fired. Any mod can define namespaced triggers without patching `hf_events`. |
| bare name (`shelling_retaliation`, any other bare identifier) | bare name | Legacy/external spelling accepted for compatibility. `shelling_retaliation` is CCU's existing trigger. Matched by `schedule_city_event` with the exact bare name; namespaced events above also match it. |

`custom("foo")` trigger names must be non-empty ASCII graphic strings without `:`; namespaced `<ns>:<name>` requires a valid `<ns>` identifier (`[A-Za-z_][A-Za-z0-9_-]*`) and non-empty ASCII graphic `<name>` (`event-trigger-invalid` error otherwise).

---

## 8. What the Language Does Not Model

Emitted as raw tags, or simply unsupported:

- **Renderer tags with no authoring surface:** `CLEAR`, `HIRE`, `CORNER_SPEAK`, `BLUR*`, `RENDER_LAMP_ON/OFF`, `HANDSHOW_*`, `GLOW_GUI`, and map radio tags. Use `raw("TAG=…")` inside an effect block if you need one (unvalidated at compile time).
- **`<SPRITE_ADD=…>`:** emitted for `[sprite=…]`, parsed by `variousHUDDisplays?`, absent from the vanilla English table.
- **Custom NPCs:** a `say` with a non-vanilla speaker warns (`npc-custom`) and emits `<NPC=NAME>` anyway. Until native NPC registration lands, the renderer draws no portrait and loyalty writes to that name are not general NPC loyalty.
- **Custom ship designs in `join(...)`:** only vanilla design names work; custom `.seria` spawning is deferred.
- **General expressions, variables, loops, `CALL`/`RETURN` subroutine stack, and signal pub/sub:** out of scope today. Use `if`/`when` trait checks, `flag.<name>` profile triggers, and `-> external("KEY")` (one-way GOTO).
