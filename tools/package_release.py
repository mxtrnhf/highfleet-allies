#!/usr/bin/env python3
"""Package existing Windows builds with the tracked player presets; no publishing."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import tomllib
import zipfile

REPO = Path(__file__).resolve().parents[1]
TARGET = "x86_64-pc-windows-msvc"
MANUAL = "Allies_Manual_V2.pdf"
GUIDES = (
    "ally-config.md", "debug-overlay.md", "shell-launch-speed.md", "hf-ai-config-reference.md", "hf-ai-tuning-guide.md",
    "qol-guide.md", "player-defaults.md", "retired-diagnostics.md", "retired-settings.md",
    "ship-bombers.md", "ship-switching.md", "shipworks-test-allies.md",
    "strategic-shelling.md", "split-mod-test-matrix.md",
)


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def component_versions():
    return {
        crate: tomllib.loads((REPO / crate / "Cargo.toml").read_text())["package"]["version"]
        for crate in ("ally", "ai", "aces", "ccu", "qol", "ammo_extended", "events")
    }


def populate(stage, version, versions, commit, validation):
    shutil.copytree(REPO / "release", stage, dirs_exist_ok=True)
    shutil.copy2(REPO / "LICENSE", stage / "LICENSE.txt")
    shutil.copy2(REPO / "docs" / MANUAL, stage / MANUAL)
    configs = stage / "Modloader/config"
    if (configs / "qol.full.json").exists():
        raise RuntimeError("Ship the active qol.json preset, not qol.full.json")
    qol_preset = json.loads((configs / "qol.json").read_bytes())
    if qol_preset.get("enable_flare_crash_fix") is not True:
        raise RuntimeError("The QoL preset must enable the flare crash fix for hf_ai")

    placeholders = {
        "PACK_VERSION": version,
        "ALLY_VERSION": versions["ally"],
        "AI_VERSION": versions["ai"],
        "ACES_VERSION": versions["aces"],
        "CCU_VERSION": versions["ccu"],
        "QOL_VERSION": versions["qol"],
        "AMMO_EXTENDED_VERSION": versions["ammo_extended"],
        "EVENTS_VERSION": versions["events"],
    }
    for name in ("README.txt", "NOTES.md"):
        destination = stage / name
        text = destination.read_text()
        for key, value in placeholders.items():
            text = text.replace("@" + key + "@", value)
        destination.write_text(text)
    (stage / "docs").mkdir()
    for name in GUIDES:
        destination = stage / "docs" / name
        text = (REPO / "docs" / name).read_text()
        text = text.replace("../ally/config/ally.json", "../Modloader/config/ally.json")
        text = text.replace("../ai/config/hf_ai.json", "../Modloader/config/hf_ai.json")
        destination.write_text(text)
    mods = stage / "Modloader/mods"
    mods.mkdir()
    for crate, library, destination in (
        ("ally", "ally.dll", f'hf_ally_v{versions["ally"]}.dll'),
        ("ai", "hf_ai.dll", f'hf_ai_v{versions["ai"]}.dll'),
        ("aces", "aces.dll", f'hf_aces_v{versions["aces"]}.dll'),
        ("ccu", "ccu.dll", f'hf_ccu_v{versions["ccu"]}.dll'),
        ("qol", "highfleet_qol.dll", f'hf_qol_v{versions["qol"]}.dll'),
        ("ammo_extended", "ammo_extended.dll", f'hf_ammo_extended_v{versions["ammo_extended"]}.dll'),
        ("events", "hf_events.dll", f'hf_events_v{versions["events"]}.dll'),
    ):
        source = REPO / crate / "target" / TARGET / "release" / library
        if source.read_bytes()[:2] != b"MZ":
            raise RuntimeError(f"Not a Windows DLL: {source}")
        shutil.copy2(source, mods / destination)
    media = stage / "Media/Tex_Extra"
    media.mkdir(parents=True, exist_ok=True)
    for name in ("HGBB_ICON.png", "HGBB.res"):
        shutil.copy2(REPO / "ccu" / "media" / name, media / name)
    for crate, name in (("ally", "ally.json"), ("ai", "hf_ai.json"), ("aces", "aces.json"), ("ccu", "ccu.json"), ("ammo_extended", "ammo_extended.json")):
        preset = REPO / crate / "config" / name
        json.loads(preset.read_bytes())
        destination = configs / name
        shutil.copy2(preset, destination)
        assert destination.read_bytes() == preset.read_bytes()
    events_toml = tomllib.loads((configs / "hf_events.toml").read_text(encoding="utf-8"))
    if not isinstance(events_toml.get("enabled"), bool):
        raise RuntimeError("The hf_events release preset must set boolean `enabled`")
    artillery_pack = tomllib.loads(
        (stage / "Modloader/events/cruiser_artillery/pack.toml").read_text(encoding="utf-8")
    )
    if artillery_pack.get("id") != "cruiser_artillery":
        raise RuntimeError("Bundled cruiser_artillery pack.toml has an unexpected id")
    manifest = {
        "pack_version": version, "source_commit": commit, "components": versions,
        "build_origin": {
            "github_actions": os.environ.get("GITHUB_ACTIONS") == "true",
            "run_url": (
                os.environ.get("GITHUB_SERVER_URL", "https://github.com") + "/"
                + os.environ.get("GITHUB_REPOSITORY", "") + "/actions/runs/"
                + os.environ["GITHUB_RUN_ID"]
            ) if os.environ.get("GITHUB_RUN_ID") else None,
        },
        "target": TARGET,
        "cargo_features": {crate: (["modloader"] if crate == "events" else []) for crate in versions},
        "gameplay_validation": validation,
        "files": {
            str(path.relative_to(stage)): digest(path)
            for path in sorted(stage.rglob("*")) if path.is_file()
        },
    }
    (stage / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True)
    parser.add_argument("--validation", default="See NOTES.md.")
    parser.add_argument("--output", type=Path, default=REPO.parent / "release_packs")
    args = parser.parse_args()
    if not re.fullmatch(r"\d+\.\d+\.\d+", args.version):
        parser.error("--version must be a three-part numeric version")
    dirty = subprocess.check_output(
        ["git", "status", "--porcelain", "--untracked-files=no"], cwd=REPO, text=True
    )
    if dirty:
        parser.error("Commit tracked source/preset changes before packaging")
    commit = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=REPO, text=True).strip()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    name = "hf_release_pack_v" + args.version
    pack, archive = output / name, output / (name + ".zip")
    if pack.exists() or archive.exists():
        parser.error("Release output already exists; choose a new version or output directory")
    with tempfile.TemporaryDirectory(prefix="hf-pack-", dir=output) as temporary:
        stage = Path(temporary) / "pack"
        stage.mkdir()
        populate(stage, args.version, component_versions(), commit, args.validation)
        pending = Path(temporary) / "pack.zip"
        with zipfile.ZipFile(pending, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as handle:
            for path in sorted(stage.rglob("*")):
                if path.is_file():
                    handle.write(path, str(path.relative_to(stage)))
        with zipfile.ZipFile(pending) as handle:
            assert handle.testzip() is None
        stage.replace(pack)
        pending.replace(archive)
    print(archive)


if __name__ == "__main__":
    main()
