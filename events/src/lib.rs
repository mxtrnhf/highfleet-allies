//! Highfleet-Events compiler library.
//!
//! A pack is a directory with `pack.toml`, `events/*.hfd`, and `loc/<language>.toml`.
//! `compile_pack` turns it into dialogue-table entries, one table per declared language,
//! plus metadata the runtime DLL uses to register events and Tarkhans.
//!
//! Phase 1 deliberately stops at build artifacts: it does not mount `.res` files and does
//! not touch `profile.seria`.

pub mod ast;
pub mod compiler;
pub mod diagnostic;
pub mod lexer;
pub mod loc;
pub mod overlay;
pub mod pack;
pub mod parser;
pub mod seria_enc;
pub mod staging;
pub mod tarkhan;
pub mod tarkhan_preflight;
pub mod vanilla_patch;

#[cfg(all(
    feature = "modloader",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
mod modloader;
#[cfg(all(
    feature = "modloader",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
mod runtime;

#[cfg(all(
    feature = "modloader",
    windows,
    target_arch = "x86_64",
    target_env = "msvc"
))]
patchy_host::export_patchy!();

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::compiler::{compile_pack, CompiledPack};
use crate::diagnostic::Diagnostics;
use crate::pack::{load_pack, Pack};

#[derive(Debug, Clone)]
pub struct BuildReport {
    pub pack_id: String,
    pub output_dir: PathBuf,
    pub event_count: usize,
    pub node_count: usize,
    pub entry_counts: Vec<(String, usize)>,
    pub patched_counts: Vec<(String, usize)>,
}

pub fn check_pack(root: &Path, diagnostics: &mut Diagnostics) -> Option<CompiledPack> {
    let pack = load_pack(root, diagnostics)?;
    compile_pack(&pack, diagnostics)
}

pub fn build_pack(
    root: &Path,
    output_dir: &Path,
    diagnostics: &mut Diagnostics,
) -> Option<BuildReport> {
    build_pack_with_dialogs(root, output_dir, None, diagnostics)
}

/// Builds a pack, composing its vanilla answer patches against the stock tables in `dialogs`.
///
/// A pack that edits vanilla answers needs `dialogs` (the game's `Data/Dialogs` directory): the
/// build writes the fully composed rows to `vanilla/<language>.seria_enc`, so the runtime only
/// has to register them and never reads or rewrites the live dialogue table.
pub fn build_pack_with_dialogs(
    root: &Path,
    output_dir: &Path,
    dialogs: Option<&Path>,
    diagnostics: &mut Diagnostics,
) -> Option<BuildReport> {
    let pack = load_pack(root, diagnostics)?;
    let compiled = compile_pack(&pack, diagnostics)?;
    write_build(&pack, &compiled, output_dir, dialogs, diagnostics)
}

pub(crate) fn read_vanilla_table(
    dialogs: &Path,
    filename: &str,
    language: &str,
) -> Result<Vec<(String, String)>, String> {
    let path = dialogs.join(filename);
    let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    seria_enc::decode_table(language, &bytes)
        .ok_or_else(|| format!("no code page is defined for language `{language}`"))?
        .map_err(|error| format!("{}: {error}", path.display()))
}

fn write_build(
    pack: &Pack,
    compiled: &CompiledPack,
    output_dir: &Path,
    dialogs: Option<&Path>,
    diagnostics: &mut Diagnostics,
) -> Option<BuildReport> {
    if let Err(error) = std::fs::create_dir_all(output_dir) {
        diagnostics.error_plain(
            "build-dir",
            format!(
                "cannot create output directory {}: {error}",
                output_dir.display()
            ),
        );
        return None;
    }

    let dialogs_dir = output_dir.join("dialogs");
    if let Err(error) = std::fs::create_dir_all(&dialogs_dir) {
        diagnostics.error_plain(
            "build-dir",
            format!("cannot create {}: {error}", dialogs_dir.display()),
        );
        return None;
    }

    let mut entry_counts = Vec::new();
    for (language, entries) in &compiled.entries_by_language {
        let pairs: Vec<(String, String)> = entries
            .iter()
            .map(|entry| (entry.key.clone(), entry.value.clone()))
            .collect();

        let Some((encoded, lossy)) = seria_enc::encode_table(language, &pairs) else {
            diagnostics.error_plain(
                "build-language",
                format!("no code page is defined for language `{language}`"),
            );
            continue;
        };
        if lossy {
            diagnostics.error_plain(
                "build-lossy",
                format!(
                    "language `{language}` contains characters that were replaced while encoding"
                ),
            );
            continue;
        }

        let table_path = dialogs_dir.join(format!("{language}.seria_enc"));
        if let Err(error) = std::fs::write(&table_path, &encoded) {
            diagnostics.error_plain(
                "build-write",
                format!("cannot write {}: {error}", table_path.display()),
            );
            continue;
        }

        let tsv_path = dialogs_dir.join(format!("{language}.tsv"));
        let mut tsv = String::new();
        for entry in entries {
            tsv.push('#');
            tsv.push_str(&entry.key);
            tsv.push('\t');
            tsv.push_str(&entry.value);
            tsv.push('\n');
        }
        if let Err(error) = std::fs::write(&tsv_path, tsv) {
            diagnostics.error_plain(
                "build-write",
                format!("cannot write {}: {error}", tsv_path.display()),
            );
            continue;
        }

        entry_counts.push((language.clone(), entries.len()));
    }

    let mut patched_counts = Vec::new();
    if !compiled.vanilla_patches.is_empty() {
        let Some(dialogs) = dialogs else {
            diagnostics.error_plain(
                "vanilla-patch-dialogs",
                "this pack edits vanilla answers; pass `--dialogs <game>/Data/Dialogs` so the build can compose the patched rows",
            );
            return None;
        };
        let composed = (|| {
            let english = read_vanilla_table(dialogs, "english.seria_enc", "en")?;
            let russian = read_vanilla_table(dialogs, "russian.seria_enc", "ru")?;
            crate::vanilla_patch::compose_checked(
                std::slice::from_ref(compiled),
                &english,
                &russian,
            )
        })();
        let composed = match composed {
            Ok(composed) => composed,
            Err(error) => {
                diagnostics.error_plain("vanilla-patch", error);
                return None;
            }
        };
        let vanilla_dir = output_dir.join("vanilla");
        if let Err(error) = std::fs::create_dir_all(&vanilla_dir) {
            diagnostics.error_plain(
                "build-dir",
                format!("cannot create {}: {error}", vanilla_dir.display()),
            );
            return None;
        }
        for (language, index, patched_keys) in [
            ("en", 0_usize, &composed.en_keys),
            ("ru", 1_usize, &composed.ru_keys),
        ] {
            if patched_keys.is_empty() {
                continue;
            }
            let pairs: Vec<(String, String)> = composed
                .rows
                .iter()
                .filter(|(key, _)| patched_keys.contains(*key))
                .map(|(key, values)| (key.clone(), values[index].clone()))
                .collect();
            if let Some((key, _)) = pairs.iter().find(|(_, value)| value.contains('#')) {
                diagnostics.error_plain(
                    "vanilla-patch",
                    format!(
                        "patched row `{key}` contains `#`, which the dialogue table format cannot carry"
                    ),
                );
                return None;
            }
            let Some((encoded, lossy)) = seria_enc::encode_table(language, &pairs) else {
                diagnostics.error_plain(
                    "build-language",
                    format!("no code page is defined for language `{language}`"),
                );
                return None;
            };
            if lossy {
                diagnostics.error_plain(
                    "build-lossy",
                    format!(
                        "patched row for language `{language}` contains characters that were replaced while encoding"
                    ),
                );
                return None;
            }
            let table_path = vanilla_dir.join(format!("{language}.seria_enc"));
            if let Err(error) = std::fs::write(&table_path, &encoded) {
                diagnostics.error_plain(
                    "build-write",
                    format!("cannot write {}: {error}", table_path.display()),
                );
                return None;
            }
            let tsv_path = vanilla_dir.join(format!("{language}.tsv"));
            let mut tsv = String::new();
            for (key, value) in &pairs {
                tsv.push('#');
                tsv.push_str(key);
                tsv.push('\t');
                tsv.push_str(value);
                tsv.push('\n');
            }
            if let Err(error) = std::fs::write(&tsv_path, tsv) {
                diagnostics.error_plain(
                    "build-write",
                    format!("cannot write {}: {error}", tsv_path.display()),
                );
                return None;
            }
            patched_counts.push((language.to_string(), pairs.len()));
        }
    }

    let metadata_path = output_dir.join("events.json");
    let metadata = render_metadata(compiled);
    if let Err(error) = std::fs::write(&metadata_path, metadata) {
        diagnostics.error_plain(
            "build-write",
            format!("cannot write {}: {error}", metadata_path.display()),
        );
        return None;
    }

    let readme_path = output_dir.join("README.txt");
    let readme = format!(
        "Highfleet-Events build for pack `{}` v{}\n\
         \n\
         dialogs/<language>.seria_enc  encrypted table fragment (only this pack's keys)\n\
         dialogs/<language>.tsv        same entries in plain text, for review and diffing\n\
         vanilla/<language>.seria_enc  fully composed replacements for edited vanilla rows\n\
         vanilla/<language>.tsv        the same rows in plain text, for review and diffing\n\
         events.json                   event metadata for the runtime DLL\n\
         \n\
         These files are overlays. Do not copy them over vanilla Data/Dialogs files;\n\
         the runtime merges the fragments into the in-memory dialogue table.\n",
        pack.manifest.id, pack.manifest.version
    );
    let _ = std::fs::write(&readme_path, readme);

    let event_count = compiled.events.len();
    let node_count = compiled.events.iter().map(|event| event.node_count).sum();

    Some(BuildReport {
        pack_id: compiled.pack_id.clone(),
        output_dir: output_dir.to_path_buf(),
        event_count,
        node_count,
        entry_counts,
        patched_counts,
    })
}

fn render_metadata(compiled: &CompiledPack) -> String {
    let events: Vec<serde_json::Value> = compiled
        .events
        .iter()
        .map(|event| {
            serde_json::json!({
                "namespace": event.namespace,
                "name": event.name,
                "base_key": event.base_key,
                "root_key": event.root_key,
                "trigger": event.trigger,
                "weight": event.weight,
                "max_fires": event.max_fires,
                "cooldown_days": event.cooldown_days,
                "node_count": event.node_count,
            })
        })
        .collect();

    serde_json::to_string_pretty(&serde_json::json!({
        "pack": compiled.pack_id,
        "languages": compiled.entries_by_language.keys().collect::<Vec<_>>(),
        "events": events,
        "vanilla_patches": compiled.vanilla_patches,
        "tarkhans": compiled.tarkhans,
    }))
    .unwrap_or_else(|_| "{\"pack\":\"\",\"events\":[]}".to_string())
}

/// Reads the keys of a vanilla `*.seria_enc` table. Used by `check --vanilla` to catch a pack
/// accidentally reusing a vanilla key; pack keys are namespaced, so any hit is a bug.
pub fn vanilla_keys(path: &Path, language: &str) -> Result<BTreeSet<String>, String> {
    let bytes =
        std::fs::read(path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let table = seria_enc::decode_table(language, &bytes)
        .ok_or_else(|| format!("no code page is defined for language `{language}`"))??;
    Ok(table.into_iter().map(|(key, _)| key).collect())
}
