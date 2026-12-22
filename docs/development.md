# Build and release HighFleet Allies

## Build the player pack DLLs

Use stable Rust. Run this command separately from each crate directory:
[`ally/`](../ally), [`ai/`](../ai), [`aces/`](../aces), [`ccu/`](../ccu),
[`mod_settings/`](../mod_settings), [`ammo_extended/`](../ammo_extended), and the
optional [`qol/`](../qol) companion.

```sh
cargo xwin build --release --locked --no-default-features --target x86_64-pc-windows-msvc
```

For [`events/`](../events) (`hf_events`), **do not pass `--no-default-features`**:
its default `modloader` feature builds the Modloader entry points (`version`,
`init`, `hf_events_v*` exports) and runtime hooks. Build `events/` with default
features and an explicit target (its `.cargo/config.toml` also defaults to
`x86_64-pc-windows-msvc`, like the sibling crates):

```sh
cargo xwin build --release --locked --target x86_64-pc-windows-msvc
```

The command uses `cargo-xwin` to build Windows DLLs from Linux. On Windows, use
`cargo build` with the same options instead. A successful build doesn't validate
hooks or gameplay; verify those in Steam 1.163 before claiming in-game support.

The split builds output `ally.dll`, `hf_ai.dll`, `aces.dll`, `ccu.dll`,
`mod_settings.dll`, `ammo_extended.dll`, and `hf_events.dll`. Use the matching
`hf_<mod>_v<version>.dll` filename (`hf_events_v<version>.dll` for `events`) when
installing a tester build. They use Modloader v4.2.0-preview.1's shared Patchy API;
the vendored Ammo Extended pins the client revision its upstream release ships.

On Linux, `events/.cargo/config.toml` selects `x86_64-pc-windows-msvc` as the
default target, which needs `cargo xwin` to link (plain `cargo test` cannot find
`link.exe` on Linux). Run Windows tests through `cargo xwin` under Wine, or pass
an explicit host target `--target x86_64-unknown-linux-gnu` for host library
tests and the host `hf-events` CLI (put `--` before CLI arguments to `cargo run`):

```sh
cd events
cargo xwin test --locked --target x86_64-pc-windows-msvc
cargo test --locked --target x86_64-unknown-linux-gnu

cargo build --release --locked --target x86_64-unknown-linux-gnu
./target/x86_64-unknown-linux-gnu/release/hf-events check \
  "$HOME/.local/share/Steam/steamapps/common/HighFleet/Modloader/events/cruiser_artillery" \
  --vanilla "$HOME/.local/share/Steam/steamapps/common/HighFleet/Data/Dialogs/english.seria_enc"
```

Authoring and crate docs live in [`events/README.md`](../events/README.md) and
[`events/docs/authoring.md`](../events/docs/authoring.md). The bundled release
pack also ships `release/Modloader/events/cruiser_artillery/` (source pack
compiled by the DLL at launch — no `build/` step needed in game).

The experimental `hf_perf` and `hf_native` DLLs and their research notes live
on the `perf/native` branch. They are not built or shipped with the player pack.

## Package and publish

Run [Build and publish release](../.github/workflows/release.yml) in GitHub Actions
with the three-part pack version, without the `v` prefix. The workflow builds
`ally`, `ai`, `aces`, `ccu`, `qol`, and `ammo_extended` with
`--no-default-features` and `events` with its default `modloader` feature on
Windows, packages their presets, fills version placeholders
in `release/README.txt` and `release/NOTES.md`, and publishes the ZIP to GitHub
Releases. Review the release notes and the workflow's gameplay validation text
for the chosen build before publishing.

For local packaging, build the seven DLLs staged by `package_release.py` (`ally`,
`ai`, `aces`, `ccu`, `qol`, `ammo_extended`, and `events` — with default features
for `events`) and use a clean tracked working tree.
From the repository root, run the following with your chosen pack version:

```sh
python3 tools/package_release.py --version X.Y.Z --output ../release_packs
```

The pack tag is separate from the crate versions. The ZIP's `manifest.json`
records the exact component versions, source commit, validation notes, and
per-file SHA-256 hashes. See [player defaults](player-defaults.md) for how the
tracked presets and compiled defaults are maintained.

## Ally source ownership

`ally/src/lib.rs` is the DLL entry point and wires the modules together; it isn't
a shared state container. `config` owns settings, `precombat` owns pre-combat
buttons and GUI-list validation, and `battle` owns battle arming, tracked allies,
deployment, and retreat. `ally_ammo` owns doctrine, funding records, and refunds.
`sound` retains native sound-status storage, while `battle_diagnostics` owns
callback-local probes and tracking. `native` holds shared addresses and scalar
memory helpers; `native_layout` defines layout contracts. `bootstrap` coordinates
feature patches through one `PatchSession` before permanent installation.

Keep state with the operations that enforce its lifetime. A cached address is
not proof of a live object. Preserve membership checks, traversal bounds, game
ownership, callback order, and blocking versus non-blocking lock behavior when
moving code. See [hf_notes](https://github.com/mxtrnhf/hf_notes) for
reverse-engineering findings on Steam 1.163.
