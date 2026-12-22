# Kazimir: spawn acceptance checklist

**Scope:** Steam 1.163 · Modloader v4 · `pier_tarkhan` pack. Pass means Kazimir appears once at a city pier in a stock `Nomad`, and clicking it opens his greeting. Recruitment, custom portraits, and support actions are out of scope.

**Status:** v0.5.0 has passed host preflight and the Windows target check. Native tests below are **pending**. Do not install or run against campaign saves until an in-game test is approved.

## Before launch — repeat for each candidate

- **Pack and ship:** Build Kazimir’s pack and run `inspect` and scratch-layout `preflight`. Expect one candidate, `HFE_PIER_TARKHAN_KAZIMIR`, two dialogue records per language, and a stock `Nomad` design. A missing design, damaged greeting, or duplicate key must fail preflight.
- **Native gate:** Verify the hook runs only on actual New Campaign creation, on the game thread and against the intended active profile. A shared setup routine is not sufficient: Quit Campaign calls it too. Log registration outcome, NPC ID, assigned city, and final flagship after placement.

## In game — use disposable campaign slots

| Check | Action and pass condition |
|---|---|
| **1. New Campaign** | Enable the pack and start a new campaign. The log shows exactly one Kazimir record, an assigned city, and `Nomad` after placement. Dock in the logged city and confirm his `Nomad` is at the pier. |
| **2. Click and language** | Click his ship. The greeting opens and closes normally. Repeat in English and Russian, including after an in-game language switch. No missing key, garbled Cyrillic, or crash. |
| **3. Save and reload** | Save the new campaign; reload and revisit the pier. Kazimir is still there once, with the same city and flagship. The log shows no second insertion. |
| **4. Existing save stays unchanged** | Load a copy of a save created without the pack. Also exercise Quit Campaign and the difficulty toggle from a clean test state. None of these paths inserts Kazimir. Check the registration log, not just the pier. |
| **5. Fail closed** | In separate test copies, remove `Nomad` from the staged design inputs or make the greeting invalid. Start the candidate with each bad input. Expect a clear error and no partial NPC registration; vanilla still starts normally. |

**Record:** game/mod/pack versions, save or campaign seed, language, city, and pass/fail for each row. Attach log excerpts and a screenshot of Kazimir’s pier greeting to Kata `#6k7n`. Do not mark “spawnable” until the in-game checks pass.
