# Support Carrier role (Steam 1.163)

A carrier should not have to trade fire with warships. A ship with the **Support
Carrier** role stays out of the battle and sends its planes instead.

## Choosing the role

The ally role button above each ship card (the round button next to the ship number)
cycles through three states:

1. **ORDER UNSET** — the ship stays out of the battle.
2. **The ammo icon** — the ship fights as your ally.
3. **The plane icon** (`sign_ammo_craft` from `Midground2.png`) — **Support Carrier**.

A ship that carries no planes has no third state: its button only switches between
ORDER UNSET and the ammo icon. The role stays on for the rest of the game session, per
ship number, and applies only while that ship still carries planes — if the fleet
changes and the ship behind a number has no planes, it fights as a normal ally.

## What happens in battle

- The carrier is **not deployed**. It stays in the reserve and the mod flies its
  planes in from the arena edge on your side of the battle.
- Planes use the armament chosen with the existing plane buttons, and every launch
  is charged to the inventory, rearm launches included.
- Support Carrier planes **never** get the extra 37 mm gunpod, whatever
  `extra_gunpod` says. They dump their payload and go home.
- A plane that used up its payload leaves, parks off-screen and is counted back on
  the ship: it is re-armed and relaunched. The game does not do this bookkeeping
  itself, because its returned-plane list needs a carrier in the level.
- Launch cadence follows the carrier group settings the combat AI already uses,
  read from `Modloader/config/hf_ai.json`: `plane_group_per_launch` planes per
  group (default 3), `plane_group_launch_delay_seconds` between the members of a
  group (default 0.5), then the stock six-second cooldown.
- A plane shot down in battle is **lost from the carrier for good**.

## Status

The role button, the reserve handling and the gunpod rule are straightforward.
The wing itself — creating a plane body with no carrier, flying it without an
owner, parking and relaunching it, and removing a lost plane from the fleet
record — rests on Ghidra readings of the 1.163 image
(`hf_notes/docs/findings/aircraft/ownerless-plane-launch.md`,
`standalone-plane-body-creation.md`, `plane-permanent-loss.md`) and has not been
seen in play yet. Watch `Modloader/logs/` for `SUPPORT CARRIER:` lines: they
report every launch, return, loss and a plane that never finished its take-off.
