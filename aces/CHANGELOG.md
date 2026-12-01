# 0.2.1

- Use the campaign's `-100 / -10 / +10 / +100` shell-amount buttons in the
  Shipworks SHELLING panel instead of a slider, while keeping the distance
  slider and the live range/hit estimate.
- Add the existing ACES **DMG VIEW** after a shelling raid, with **PREV** and
  **NEXT** over the staged ships. The raid's native module panels and damage
  are captured like Missile Defense results.
- Fix the Shipworks raid refusing to start with `compact defender design
  missing`: test fleets already own assembled designs, so CCU no longer runs
  the campaign compact-record expansion on them.

# 0.2.0

- Add **A.C.E. → SHELLING** when CCU is loaded and enabled. The panel shells
  the current roster: the editor design and added allies by default, or the
  enemy roster when only enemies are added. Shell count and firing distance are
  adjustable, and CCU's range, ETA, expected hits and any-hit chance are shown
  before launch.
- Launching reuses CCU's spectator barrage with the staged roster and returns
  to `Editor.seria`. The A.C.E. entry stays hidden when CCU is absent or
  disabled.

# 0.1.0

- Extract Shipworks custom rosters, Airstrike, Missile Defense, Silent Strike,
  and the optional crash button from Allies into `aces.dll`.
- Add `Modloader/config/aces.json` with `enable` and `crash_button`.
- Use the stock friendly reserve when Allies is absent. When Allies is loaded,
  keep automatic test wingman selection and restore the prior selection on exit.
