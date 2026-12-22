# Reverse-Engineering Findings: Dialogue, Events, Tarkhans & `.res` Pipeline (Steam 1.163)

Program: `Highfleet.exe.unpacked.exe v1.163` (image base `0x140000000`, project `HighfleetServer`).
Sources cross-checked: live Ghidra 1.163 disassembly/decompilation, `hf_notes/docs/content.md`, `hf_notes/docs/formats.md`, `hf_notes/docs/structures.md`, `hf_notes/docs/findings/strategy/mercenary-ships.md`, `hf_notes/ref/total-conversion-hara-vera.md`, `hf_mods_unpack/hara_vera_new/`, and `stopnoanime/highfleet-dialog`.

---

## 1. Study of `stopnoanime/highfleet-dialog` & `seria_enc` Format

Repository: `https://github.com/stopnoanime/highfleet-dialog` (mirrored locally in `hf_dialog_src/highfleet-dialog/`, Python equivalent in `hf_dev_tools/hfcrypt.py`).

### Cipher & Wire Format
- **Symmetric XOR stream cipher** matching `LoadDialogue` (`0x1402253a0` at `0x140225634`–`0x140225667`):
  - Initial state `b = 2531011` (`0x269ec3`), step `b += 214013` (`0x343fd`) mod 2³² per byte.
  - Keystream byte: `((b >> 15) ^ b) & 0xff`.
- **Entry syntax** (`LoadDialogue` `0x140225680`–`0x140225750` + `Dialogue_RegisterStringInGlobalTable` `0x140225240`):
  - The decrypted buffer is scanned byte-by-byte: `\n` (`0x0a`) is stripped completely while accumulating, and `#` (`0x23`) flushes the accumulated `#KEY<TAB>value` chunk into `Dialogue_RegisterStringInGlobalTable`.
  - Key/value separation splits on the **first tab** (`DAT_140368ff4` = `"\t"`), not on general whitespace, and inserts into the global `HashMap<EscadraName, EscadraName>` at `0x143a1c3a0` (FNV-1a 64-bit hash, read by `Gui_LookupStringByKey` `0x1401ae090`). See §3.1.1 for the cell layout and the injection recipe.
- **Limitations & Traps in `highfleet-dialog`:**
  1. **CRLF text-mode bug in `dec.cpp` / `enc.cpp`:** `dec.cpp` opens `english.txt` with `std::ios::out` (non-binary) and `enc.cpp` opens `english.txt` with `std::ios::in` (non-binary) on Windows, causing `\r\n` translation mismatches if `\r` appears in the stream. (`hf_dev_tools/hfcrypt.py` correctly uses `"rb"`/`"wb"`.)
  2. **Legacy single-byte codepages:** `english.seria_enc` is **Windows-1252**; `russian.seria_enc` is **Windows-1251** (selected by `coreLanguage` `1` = Russian, `2` = English in `LoadDialogue`). UTF-8 characters (like smart quotes `’` or Cyrillic saved as UTF-8) corrupt immediately into mojibake.
  3. **Whole-file replacement:** `highfleet-dialog` has no concept of keys, diffs, namespaces, or merging.

---

## 2. Study of *Flight to Hara Vera* (`hara_vera_new` 2.0 `2026-08-30` & 2.0.1)

Static diff of `hf_mods_unpack/hara_vera_new/extracted/Data/Dialogs/english.seria_enc` against Steam 1.163 vanilla `english.seria_enc`:

- **Scale of edits:** Vanilla `2,914` `#KEY` entries -> Hara Vera `3,081` entries (**`943` added, `896` modified, `776` removed**).
- **How Hara Vera attaches custom events without C++ hooks:**
  1. **Destructive Vanilla Entry Hijacking (~85 keys):** It rewrites hardcoded C++ entry keys to test a global campaign-mode trigger (`CORSAIR`) at the start of the line and jump out:
     - `PETR_DAUD_1` -> `<SCR=CHECK_TRIGGER|CORSAIR|EVENT_TOWN_CORSAIR_1><BACKGROUND=dinner><EVENT><SCR=CONTINUE|EVENT_DINNER_1>...`
     - `HELLO_BOY_1` -> `<SCR=CHECK_TRIGGER|CORSAIR|HELLO_BOY_CORSAIR_1><SCR=CONTINUE>...`
     - `NUCLEAR_ESCALATION_1` -> `<SCR=CHECK_TRIGGER|CORSAIR|NUCLEAR_ESCALATION_CORSAIR_1>...`
     - `ENDWAR_BRIEFING_0` -> `<SCR=CHECK_TRIGGER|CORSAIR|MONASTERY_CORSAIR_1><RENDER_LAMP_OFF><BLUR=0><BACKGROUND=Black><SCR=CONTINUE|MONASTERY_MARCH_1>`
  2. **Implicit Sequential Chaining:** Over 580 new keys have no explicit incoming `<SCR=CONTINUE|TARGET>` reference because bare `<SCR=CONTINUE>` automatically advances `KEY_n` -> `KEY_{n+1}` (`STATE_INC` in `mainDialogWithChoices` `0x1400a6230`).
  3. **Replacing Random Events in Place:** Because Hara Vera had no DLL hook for `Profile->events`, it could not register new random event roots in the random picker; instead it overwrote existing `EVENT_*` keys or hung new chains off story/city entry points.
  4. **Zero New `<NPC=...>` Identifiers:** Hara Vera reused only the original vanilla NPC identifiers (`PETR`, `FASIL`, `OMAR`, `DAUD`, `KNIGHT`, `HIRE`, `GIRL`, `GOVERNOR`, `PROPHET`, `HARISHID`, `HISSID`, `AIRBORNE`, `SCOUT`, `BOY`) and **overwrote `Static1..8.png` and `Hall1..7.png` in place** to reskin characters, while putting new event illustrations and part icons in `Static10/11.res`, `Hall9..17.res`, and `Media/Tex/FTHV/*.res` via extra `Include` lines in `Media/media.res`.

---

## 3. Native Engine Architecture in Steam 1.163 (Verified in Ghidra)

### 3.1 Language & Dialogue Table (`0x143a1c3a0`)
| Address | Function | Role |
|---|---|---|
| `0x1402253a0` | `LoadDialogue` | Clears hash table `0x143a1c3a0` (`0x140191b90`), opens `Data/Dialogs/{russian,english}.seria_enc` based on `coreLanguage` (`1` or `2`), XOR-decrypts in memory, splits on `#` (ignoring `\n`), calls `Dialogue_RegisterStringInGlobalTable`. Safe to re-run (called live by Options language toggle). |
| `0x140225240` | `Dialogue_RegisterStringInGlobalTable` | Splits `KEY\tVALUE` at the **first tab** and inserts/overwrites `table[KEY] = VALUE` in `0x143a1c3a0`. |
| `0x1401ae090` | `Gui_LookupStringByKey` | FNV-1a 64-bit lookup (`0xcbf29ce484222325`, prime `0x100000001b3`) into `0x143a1c3a0`, **copying** the result into caller's `EscadraName` (never returns a borrowed internal pointer). |

#### 3.1.1 Runtime injection recipe (verified by decompilation, 2026-11-26)

This is the primitive the Phase-2 runtime needs; it avoids touching any vanilla file.

- **The table is an embedded `HashMap` value, not a pointer.** `0x143a1c3a0` is the map object itself; `LoadDialogue` passes its address to the clear routine (`0x140191b90`) and `CopyEscadraName` (`0x1401a1c00`) takes it as `this`. Fields used: `head`, `size`, `bucketCount`, `mask`, `maxLoadFactor`, `buckets`.
- **Cell layout is 0x50 bytes:** 0x10 header (`next`/`prev`), `EscadraName key` at `+0x10`, `EscadraString value` at `+0x30`. `EscadraString` is `{char buf[16]; u64 length; u64 maxLength}` — `maxLength > 0xf` means `buf` holds a heap pointer.
- **The separator is exactly `"\t"`** (`DAT_140368ff4` = `09 00`), not generic whitespace. The split helper `0x1400a39e0` finds the first occurrence, assigns the remainder to the value string, and truncates the source.
- **`Dialogue_RegisterStringInGlobalTable` only *reads* its argument.** It copies the input into a local, then splits; the only write to the caller's string is zeroing the `length` field at `+0x10`. It never frees the caller's buffer. So a borrowed stack struct `{ptr, len, cap}` with `cap >= 0x10` pointing at our own bytes is safe — no game-allocator round trip needed on the input side.
- **Re-registering a key overwrites the value** and keeps the original key cell (`CopyEscadraName` returns the existing cell; the value assign follows unconditionally). That is what makes composition (`before`/`after` patching of a vanilla key) possible without deleting entries.
- **Every `LoadDialogue` wipes all injected keys.** Injection must therefore run after *each* `LoadDialogue` return, not once at startup — the Options language toggle calls it live.
- **`CopyString` (`0x1400056e0`) is `std::string::assign(src, count)`** with the game's allocator and MSVC growth policy (`max(count|0xf, cap*3/2)`). Use it if the runtime ever needs to *own* a key/value rather than borrow one.

### 3.2 Presentation Tags, Choice Flow & `<SCR=...>` Execution
| Address | Function | Size | Role |
|---|---|---|---|
| `0x14022c980` | `variousHUDDisplays?` | `0x4150` | Parses inline `<TAG=val>` markup on a dialogue entry: `NPC`, `CLEAR`, `HIRE`, `SIDE`, `SPRITE_ADD`, `SALUTE`, `EVENT`, `EVENT_CARD`, `SHADOW`, `FADEAWAY`, `NOSPEAK`, `CORNER_SPEAK`, `NOBOTTOM`, `BACKGROUND`, `BACKGROUND_OFF`, `ILLUSTRATION`, `SOUND`, `MUSIC`, `AMBIENT`, `BLUR*`, `RENDER_LAMP_ON/OFF`, `HANDSHOW_*`, `GLOW_GUI`, `APPROVE`, `PRECHECK_<TRAIT>`, `CHECK_<TRAIT>`, map radio tags (`POSITION`, `COURSE`, `SPEED`, `CARGO`, etc.). |
| `0x1400a6230` | `mainDialogWithChoices` | `0x77e4` | Master dialogue state machine: advances `CONTINUE` (`KEY_n -> KEY_{n+1}` or `CONTINUE\|TARGET`), evaluates `<SCR=CHECK_JOINED\|NPC\|KEY>`, `<SCR=CHECK_TRIGGER\|FLAG\|KEY>`, `<SCR=CHECK_STARS\|NPC\|N\|KEY>`, builds `<ANS=text\|NEXT\|effects>` buttons, runs Tarkhan greeting/diplomacy rounds (`HELLO_*`), caravan/tarkhan/hidden-city intel dialogs, and ruined-city orders. |
| `0x1400b1440` | `Dialog_ExecuteChoiceActions` | `0x6aa7` | Executes pipe-separated `<SCR=...>` and `<ANS=...\|effect>` mutations: `GOLD=n`, `MORAL\|n`, `CREW=n`, `FUEL=n` / `EVENT_BURN_FUEL`, `NOMOVE=hours`, `WOUND`, `NO_REST`, `NO_REPAIR`, `TREASON_HIGH`, `JOIN=<design>` / `JOIN=<npc>,<design>`, `LEAVE`, `DEATH`, `SHIP_LEFT=WEAKEST`, `SHIP_LOST`, `DICE=pct` (branches to `<KEY>_FAIL` on failure!), `CHECK_<TRAIT>=n`, `<TRAIT>=n`, `LEVEL_<TRAIT>=n`, `TRG_ADD`, `HIDDEN_BONUS`, `MISSILE_SILO`, `DIPDIALOG_WIN`, `ASK_*`, `<NPC>=delta`, `<NPC>_ANYTIME=n`. |
| `0x14005c0b0` | `CreateTriggerVal` | `0x3ba` | Looks up or inserts a named `float` flag in a `Profile` `HashMap<EscadraName, float>` (`Profile->trigger` at `+0x3f0`, `Profile->unlocks` at `+0x430`, `Profile->events` at `+0x4b0`). Serialized natively in `profile.seria` as `name\|float`. |

#### 3.2.1 Native city-denial actions (verified 2026-12-16)

`mainDialogWithChoices` (`0x1400a6230`) handles two native city action tokens that are present
in the executable strings but unused by every stock dialogue entry:

- `NO_SHIPWORKS` (`0x1400b02f6`–`0x1400b0337`): calls `Gui_DestroyElementsByName("LANDMODE_SHIPWORKS")`
  (`0x1401a9420`) and clears `CURRENT_LOCATION->shipworks` (`Location+0x27d`).
- `NO_SUPPLIES` (`0x1400b033c`–`0x1400b037d`): calls `Gui_DestroyElementsByName("HOUSE_SUPPLIES")`
  and clears `CURRENT_LOCATION->supplies` (`Location+0x27c`).

`Dialog_ExecuteChoiceActions` (`0x1400b1440`) handles the used vanilla token `NO_REPAIR`
(`0x1400b58af`–`0x1400b5988`): it shows the `NO_REPAIR` status line, zeroes
`Location.repairCapacity` (`+0x278`), clears `Location.shipworks` (`+0x27d`), and destroys
`LANDMODE_SHIPWORKS`. The `Location` property registration confirms `+0x278` is
`m_repair_capacity`, `+0x27c` is `m_supplies`, and `+0x27d` is `m_shipworks`
(`Location_RegisterProperties` `0x140102a00`). `Location_InitBaseFields` initializes the two
service bytes to 1.

There is **no native refuel-denial action**: the executable has no `NO_REFUEL` string or handler,
and neither `english.seria_enc` nor `russian.seria_enc` contains one. Refueling is driven by the
docked-fleet branch in `UpdateStrategicFleet` (`0x1401151b0`–`0x140115272`), which only reads the
station fuel stock at `Location+0x274` and has no deny flag. City-service events therefore use
`NO_SHIPWORKS` and `NO_SUPPLIES`; `NO_REPAIR` is a shipworks/repair denial, not refuel.

### 3.3 Event Dispatch: Scheduled Queue vs. Random Pool
 Decompiling `0x1400bb430`, `0x1400a2c90`, `0x1400a57e0`, `0x1400b8d80`, and `0x1400b9030` revealed the exact two-stage campaign event dispatcher:

1. **Cooldown Gate (`0x1400bb430`):** Requires `Profile->days - Profile->daysFromEvent >= 1.0`.
2. **Stage 1 — Scheduled Event Queue (`Profile->schedule`, `vector<EscadraName>`):**
   - Populated via `continueMultipleEvents_` (`0x1400a2c90`), which schedules an event key `N` slots ahead in `Profile->schedule`.
   - When popped, `petrCharacterEvents_` (`0x1400a57e0`) checks hardcoded NPC-alive preconditions for 9 vanilla story keys (`ENDRACE_SPEECH`, `NIGHTFEAR_SPEECH`, `ALSAHIR_REVENGE`, `PETR_DAUD`, `PETR_DEPARTURE`, `ISAIAH_0..3`).
3. **Stage 2 — Random Event Pool (`0x1400b8d80` -> `Profile->events` HashMap at `+0x4b0`):**
   - Runs when `Profile->endwar == 0` and no scheduled event fired.
   - Checks `Profile_GetDiscontentEventName` (`0x1400ba0f0` -> `EVENT_DISCONTENT_01`) first.
   - Otherwise loops up to **100 attempts**, picking a uniform random bucket entry `RandInt(0, Profile->events.size - 1)` from `Profile->events` and calling `variousEvents_(key, location)` (`0x1400b9030`).
   - **Crucial Discovery in `variousEvents_` (`0x1400b9030`):**
     - Checks `Profile->events[key] == 0.0` (unfired) and `location != NULL`.
     - Runs hardcoded C++ gates for ~12 specific keys (`EVENT_CLOTH`, `EVENT_BURN_FUEL`, `EVENT_BLASPHEMY` require `endrace != 0` + specific NPCs; `ILL-CONDITIONED_BOMBS`, `ENGINE_MALFUNCTION`, `EVENT_EXECUTION`, `EVENT_MONK_01`, `EVENT_SLAVERY_01`, `EVENT_DISHONOR`, `EVENT_NAME`, `EVENT_HUSH_01` require `endrace == 0` + specific traits/NPCs/progress).
     - **Default fallthrough (`0x1400b9eda`–`0x1400b9ee2`):** Any other key in `Profile->events` (when `endrace == 0` and `events[key] == 0.0`) **returns `AL = 1` (eligible) automatically!** When chosen, `0x1400b8fc6` increments `Profile->events[key] += 1.0`, sets `daysFromEvent = days`, and launches `#<KEY>`!

### 3.3.1 City event landing flow and hook sites (verified 2026-12-16)

- `Screen_UpdateLevelSeria` calls `Profile_SelectNextEventName` (`0x1400bb430`) at
  `0x1402bc55b` with `RCX` = temp `EscadraName*` (hidden return) and `RDX` = `CURRENT_LOCATION`;
  the returned name is move-assigned into global pending-event string `0x1403c2ba0`.
- The pending display block (`0x1402bf6d7`, duplicated at `0x1402c1a9e`) checks `TUTORIAL` trigger
  zero and pending key length (`0x1403c2bb0`), builds `<pending>_1` at `0x140364ef4`, calls
  `Dialog_FormStrings` (`0x1400a1c70`), then clears the pending key with `String_Tidy` (`0x140061da0`).
- `Dialog_ExecuteChoiceActions` (`0x1400b1440`) receives the pipe-separated effect string in `RCX`
  and the dialog context in `RDX`; its first instruction is `MOV [RSP+0x18],RBX` (5 bytes
  `48 89 5C 24 18`), so an entry detour with `Offset8` can inspect the action tokens before the
  original runs. Clicking a no-choice dialogue node routes its `<SCR>` tail through this function,
  which is why `NO_REPAIR` on card events executes then.
- `Gui_CreateMessagePanel` (`0x1400a31f0`) takes four `EscadraString*` (title, optional second line,
  and two text fields), prepends the `pollock_100`/`dinpro_48_black` formatting, creates the
  stage-0x45 `black_cloud` panel, and consumes/frees all four strings. `Dialog_ExecuteChoiceActions`
  builds `NO_REPAIR` this way after looking it up with `Gui_LookupStringByKey`.

### 3.4 Tarkhans & NPCs: Generic vs. Hardcoded Matrix

| Subsystem | Function (`1.163`) | Generic or Hardcoded? | Exact Behavior |
|---|---|---|---|
| Save/Load & Struct (`0x158` B) | `Npc_RegisterProperties` `0x14023fbd0`, `NPC_ConstructRecord` `0x14028b960` | **100% Generic** | Stored in `Profile->npcs` (`+0x2c0`, `m_npcs` in `profile.seria`). Fields: `m_loyalty` (`+0x48`), `m_name` (`+0x50`), `m_fullname` (`+0x70`), `m_description` (`+0x90`), `m_location` (`+0xb0`), `m_ship_first` (`+0xd0`), `m_joined` (`+0xf6`), `m_tarkhan` (`+0xf9`), attitude traits. |
| Portrait Rendering (`_C` / `_S`) | `Dialog_BuildBriefingPanel` `0x1401c62d0` | **Generic for any `NPC` in `Profile->npcs`** | Takes `NPC*` (`param_1`). If `param_1 == NULL`, draws **no portrait**! Otherwise concatenates `npc->m_name` + (`"_C"` right / `"_S"` left) + `<SPRITE_ADD=...>` and looks up the HGE `Animation` by name. |
| Dialogue Name & Loyalty Stars | `Dialog_BuildNpcStatusPanel` `0x1401c3de0` | **100% Generic** | Uppercases `npc->m_fullname` (`+0x70`), computes `floor(m_loyalty / 3)` stars, renders `attitude_star` + `NPC_STATUS<N>`. |
| City Pier Spawn & Click | `somethingHireShips?` `0x140266100`, `!ClickFunc` `0x140136a75` | **100% Generic** | Any `NPC` with `m_tarkhan == 1` and `m_location == city->name` spawns `m_ship_first` at the pier as `for_tarkhan`; clicking opens `"HELLO_" + m_name + "_1"`. |
| Campaign City Placement | `restOfEventsPrologueAntIsaiah` `0x14028f570` | **Generic iteration, 11-ship roll** | Assigns random cities and rolls `m_ship_first` for all `m_tarkhan != 0 && m_joined == 0` in `Profile->npcs` (ship pool already hookable via `hf_hee` or explicit `m_ship_first` override). |
| Diplomacy Minigame | `somethingLoadForTarkhan` `0x140253c80`, `GetDialogResult?` `0x1400a3d50` | **Generic** | Driven by the `NPC`'s 8 attitude ints (`-2..2`) + `HELLO_*` keys. |
| `<SCR=CHECK_JOINED\|NAME\|KEY>` | `mainDialogWithChoices` `0x1400ab6df` | **Generic** | Calls `validateNpc_(profile, name)` (`0x140295250`) on `Profile->npcs`. |
| **New-Profile Cast Init** | `saveEventsToProfile?` `0x1402a37c0` | **HARDCODED ( Bottleneck #1 )** | Only constructs the 16 vanilla NPCs and ~34 `EVENT_*` keys when creating a new `Profile`. |
| **Top-Left Tarkhan Support Bar** | `TarkhanGUIDispatchOperator` `0x140275850` | **HALF-HARDCODED ( Bottleneck #2 )** | Top half (`0x140275940..0x140277080`) hardcodes 12 `(NPC_NAME, ASK_*)` checks (`PETR`->`ASK_REPAIR`, `DAUD`->`ASK_MORAL`, `FASIL`->`ASK_MONEY`, `HARISHID`->`ASK_INTEL`, `OMAR`->`ASK_MORAL`, `BOY`->`ASK_HIDDEN`, `GIRL`->`ASK_MONEY`, `HISSID`->`ASK_HIDDEN`, `AIRBORNE`->`ASK_REINFORCE`, `KNIGHT`->`ASK_REINFORCE`, `SCOUT`->`ASK_INTEL`, `VETERAN`->`ASK_REPAIR`) into local vector `local_260`. **Bottom half (`0x140277082+`) is 100% generic**: builds `"icon_" + tolower(m_name)` and scales spacing by `tan(pi / (2*N)) * 300.0`! |
| **Loyalty & `_ANYTIME` in `<SCR>`** | `Dialog_ExecuteChoiceActions` `0x1400b1440` | **HARDCODED ( Bottleneck #3 )** | Hardcodes `memcmp` checks for `<NPC>=delta` (`FASIL=-1`) and `<NPC>_ANYTIME=n` against the 14 vanilla names instead of looking up `GetNpcFromProfile`. |

### 3.5 Dialogue Tag Semantics Verified Against the 1.163 English Table

Counts below come from decoding `Data/Dialogs/english.seria_enc` (332,295 bytes, 2,914 entries) with the verified cipher and scanning entry-by-entry. They are what the `.hfd` compiler's lowering rules are built on.

| Fact | Evidence |
|---|---|
| A dialogue node has at most **3** answer buttons | `max(count('<ANS=')) = 3` over all 2,914 entries |
| `PRECHECK_<TRAIT>=n` **hides** the button | 22 occurrences, always on a button that is simply not offered otherwise; no `_FAIL` partner |
| `CHECK_<TRAIT>=n` and `DICE=pct` are always offered and route failure to `<target>_FAIL` | 120 `CHECK_*` tags (74 `CHECK_JOINED`, 10 `CHECK_STARS`, 5 `CHECK_TRIGGER`, 31 trait/`NO*` trait checks), 11 `DICE=`; `Dialog_ExecuteChoiceActions` branches to `<KEY>_FAIL` |
| `<SIDE=1>` is left, `<SIDE=-1>` is right | `renderDialogue?` computes `x = (1 - side) * width` |
| `TRG=NAME\|VALUE` is a standalone header tag | 47 occurrences, 0 inside `<SCR=…>` |
| `TRG_ADD` is never emitted by vanilla | 0 occurrences; named only in a `Dialog_ExecuteChoiceActions` docstring |
| `<SCR=` verbs in data | `CONTINUE` 576, `STOP` 205, `CHECK_JOINED` 74, `END_BRIEFING` 28, `TUTORIAL_CORE` 17, `MORAL` 11, `CHECK_STARS` 10, `HELLO_INIT` 8, `SKIP` 7, `ISAIAH`/`ISAIAH_OFF` 13, `EXIT` 5 (1,010 tags total) |
| Both `MORAL` forms exist | `<SCR=MORAL\|-1>` and `<SCR=CONTINUE\|KEY\|MORAL=1>` |
| `<ANS=…\|EXIT>` exists, `<ANS=…\|STOP>` does not | 49 `\|EXIT>` in buttons vs 0 `\|STOP>`; a `stop` button therefore needs its own terminal key |
| `<SCR>` and `<ANS>` can coexist, but only for verbs/targets | 40 entries; e.g. `<SCR=STOP>` (PRESELECT_1), `<SCR=ISAIAH\|0>` (ISAIAH_0_8), `<SCR=TUTORIAL_RADIO_END\|KUSHAN>` |
| Event card prologue is a fixed template | `{font=dinpro_48_black_blured}{color=4292005823}{align=2}TITLE@10 {animation=…} @30{font=dinpro_25_bold_blured}{shift=40}{align=0}` |
| Effect tokens present in data | `GOLD=` 17, `MORAL=` 42, `CREW=` 13, `FUEL=` 3 (`FUEL=ALL` ×2, `FUEL=6000` ×1), `INTEL=` 3, `NOMOVE=48` 1, `WOUND=24` 3, `NO_REPAIR` 5, `NO_REST` 3, `TREASON_HIGH` 2, `LEVEL_*=` 16, `JOIN=` 6, `LEAVE=` 2 |
| `SPRITE_ADD` is parsed but unused in English text | listed in `variousHUDDisplays?` tag dispatch; 0 occurrences in the table (used by portrait variants such as `<ID>_C_<SUFFIX>`) |
| Vanilla NPC ids | `PETR DAUD FASIL BOY HIRE OMAR GOVERNOR AIRBORNE LOCAL HISSID HARISHID GIRL SCOUT VETERAN KNIGHT PROPHET` |

---

## 4. HGE `.res` & Media Pipeline for New Art/Audio (`Init_HGE` `0x1401ad080`)

Adding a **brand-new** Tarkhan or event without overwriting vanilla PNGs requires registering new `Texture`, `Animation`, and `Sound` records:

1. **Required Art Assets for a New Tarkhan (`<ID>`):**
   - `Animation <ID>_C` and `Animation <ID>_S` (~1000x1100 portrait sprites, `hotspot` centered, `resgroup = 0`, `frames = 1`) — used by `Dialog_BuildBriefingPanel` (`0x1401c62d0`). Optional `<ID>_C_<SUFFIX>` / `<ID>_S_<SUFFIX>` if using `<SPRITE_ADD=_SUFFIX>`.
   - `Animation icon_<id_lowercase>` (`87x87`, `hotspot = 43,43`) — used by `TarkhanGUIDispatchOperator` (`0x14027728c`, `"icon_" + tolower(m_name)`).
2. **Required Art Assets for a New Event Card:**
   - `Animation event_<name>` — referenced inline inside `<EVENT_CARD>` via `{animation=event_<name>}` (vanilla event card animations are ~`640x320` or custom dimensions).
   - Optional full-screen `<BACKGROUND=bg_name>` `Animation` (`1920x1080`) and `<SOUND=...>` / `<MUSIC=...>` `Sound` entries (note: `<SOUND=Media\Snd\custom\foo.wav>` also works via path fallback in `playSFXSound_` `0x1402e30e0`, see `hf_notes/docs/sound.md`).
3. **Startup Sequence in `Init_HGE` (`0x1401ad080`):**
   - `MediaClassConstructor(buf, "Media/media.res")` (`0x14016fd30`) calls `ParseResourceFile_(mediaClass, 0, "Media/media.res")` (`0x14017a620`), recursively parsing all `Include` scripts into linked resource descriptors at `mediaClass[2]`, then instantiating them into `Media_res`'s RB-tree.
   - `Texture_LoadAllFromFolder(Media_res, "Media/Tex", ArrayLoadedByMedia_res)` (`0x140170e30`) enumerates top-level `Media/Tex/*.png` via `FindFirstFileA`.
   - `rep_wrap_0_VCOMP140_DLL___vcomp_fork(Media_res, 3)` (`0x140170a20`) loads all `Texture` files registered in `Media_res` across 3 OpenMP threads.
4. **Two Critical `.res` Rules Discovered in Code:**
   - **Rule A — NEVER put custom unnumbered PNGs directly in `Media/Tex/*.png`!**
     `Texture_LoadAllFromFolder` (`0x140170e30`) scans `Media/Tex/*.png` (non-recursively), strips `.png` AND the final character (`len - 1`), parses that single character with `atoi`, and writes into `entry[atoi(last_char) - 1]`! If `atoi` returns `0` on a non-digit character and the prefix collides with a `Media_res` group stem, `iVar12 - 1 == -1` (`offset = -8`) causes an out-of-bounds write! **Always store mod PNG atlases in a subfolder** (e.g., `Modloader/events/<pack>/tex/*.png` or `Media/Tex/<ModName>/*.png`), where `FindFirstFileA("Media/Tex/*.png")` ignores them and OpenMP texture loading (`0x140170a20`) loads them cleanly by the exact `filename = ...` path in `.res`!
   - **Rule B — First-Definition-Wins (`0x14017a962`) Enables Zero-File-Edit Mounting!**
     HGE's `ParseResourceFile_` logs `"<name> of the same type already has been defined"` and **keeps the first definition**. Because Modloader loads mod DLLs via `bass.dll` *before* `WinMain` -> `Init_HGE`, hooking `MediaClassConstructor` (`0x14016fd30`) lets a mod DLL inject `ParseResourceFile_(mediaClass, 0, "<pack>/media.res")`:
     - **After** `"Media/media.res"` for normal **additive** packs (impossible to accidentally overwrite vanilla UI animations!).
     - **Before** `"Media/media.res"` only for explicit **override** packs (cleanly overriding a vanilla sprite without modifying vanilla PNGs or `Media/media.res` on disk!).

---

## 5. Summary of Corrections to `hf_notes/docs/content.md` & `open-questions.md`

1. **`<NPC=NAME>` is NOT art-only:** `content.md` guessed *"a dialogue-only new character may need only art + text."* In reality, `Dialog_BuildBriefingPanel` (`0x1401c62d0`) checks `if (npc_ptr != NULL)` from `Profile->npcs`. Without an `NPC` record in `Profile->npcs`, `<NPC=NEWNAME>` shows no portrait even if `NEWNAME_C` and `NEWNAME_S` exist in `.res`. Conversely, once an `NPC` record is added to `Profile->npcs`, portraits, status panels, `CHECK_JOINED`, city pier spawning, and `HELLO_<NAME>_1` all work generically!
2. **Random event roots are NOT hardcoded in the roller:** `0x1400b8d80` + `variousEvents_` (`0x1400b9030`) already pick and allow any unseen key (`== 0.0`) present in `Profile->events` (`+0x4b0`) when `endrace == 0`. Only `saveEventsToProfile?` (`0x1402a37c0`) was missing new keys.
3. **Vanilla `media.res` pre-listed includes (`Static10..60.res`, `Hall9..14.res`, etc.):** Confirmed in `Media/media.res` (151 non-existent `Include` slots), useful for pure-data experiments, though runtime `ParseResourceFile_` injection via `MediaClassConstructor` is strictly superior for multi-mod compatibility because two mods won't fight over `Static10.res`.
