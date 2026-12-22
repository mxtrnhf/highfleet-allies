//! Compile source packs into owned dialogue records, entirely in memory.
//!
//! The game reads source packs straight from `Modloader/events/<pack>/`: the Modloader DLL runs
//! the same compiler the host CLI uses, so a modder edits `loc/*.toml` or an `.hfd` file in the
//! game directory and restarts, with no build step and no workspace checkout.
//!
//! Multi-pack staging is two-phase: `compile_source_pack` isolates compile errors per pack,
//! `order_packs` applies `load_after` ordering, and `compose_workspace` runs cross-pack key
//! checks and `vanilla-patches.toml` composition once over all accepted packs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use encoding_rs::Encoding;

use crate::compiler::{compile_pack, CompiledEntry, CompiledEventMeta, CompiledPack};
use crate::diagnostic::{Diagnostics, Severity};
use crate::pack::load_pack;
use crate::seria_enc;
use crate::vanilla_patch;

/// `KEY<TAB>VALUE` records in the language code page, grouped by language.
pub type StagedRows = BTreeMap<&'static str, Vec<Vec<u8>>>;

pub struct StagedPack {
    pub pack_id: String,
    pub rows: StagedRows,
    pub events: Vec<CompiledEventMeta>,
    /// Non-fatal diagnostics, for the caller to report in its own log.
    pub warnings: Vec<String>,
}

/// One pack that compiled cleanly on its own in phase 1.
pub struct SourcePack {
    pub root: PathBuf,
    pub pack_id: String,
    pub primary_language: String,
    pub languages: Vec<String>,
    pub load_after: Vec<String>,
    pub compiled: CompiledPack,
    pub warnings: Vec<String>,
}

/// Result of phase-2 workspace staging across every accepted pack.
#[derive(Default)]
pub struct WorkspaceStage {
    pub rows: StagedRows,
    pub events: Vec<CompiledEventMeta>,
    pub warnings: Vec<String>,
    /// Cross-pack conflicts and skipped packs. Conflicts are isolated: non-conflicting packs
    /// and non-conflicting vanilla keys are still staged.
    pub errors: Vec<String>,
    pub accepted_roots: Vec<PathBuf>,
}

/// Phase 1: compile one source pack directory without touching any vanilla tables.
///
/// Returns every diagnostic on failure so a broken pack can be reported in full and skipped
/// without affecting other packs.
pub fn compile_source_pack(root: &Path) -> Result<SourcePack, String> {
    let mut diagnostics = Diagnostics::new();
    let pack = load_pack(root, &mut diagnostics);
    let compiled = match &pack {
        Some(pack) => compile_pack(pack, &mut diagnostics),
        None => None,
    };
    if compiled.is_none() || diagnostics.has_errors() {
        let rendered: Vec<String> = diagnostics.iter().map(|item| item.render()).collect();
        return Err(format!(
            "{}: pack does not compile\n{}",
            root.display(),
            rendered.join("\n")
        ));
    }
    let warnings: Vec<String> = diagnostics
        .iter()
        .filter(|item| item.severity == Severity::Warning)
        .map(|item| item.render())
        .collect();
    let (Some(pack), Some(compiled)) = (pack, compiled) else {
        return Err(format!(
            "{}: pack did not produce a build result",
            root.display()
        ));
    };

    Ok(SourcePack {
        root: root.to_path_buf(),
        pack_id: pack.manifest.id.clone(),
        primary_language: pack.primary_language().to_string(),
        languages: pack.manifest.languages.clone(),
        load_after: pack.manifest.load_after.clone(),
        compiled,
        warnings,
    })
}

/// Orders phase-1 packs so every present `load_after` dependency comes before its dependents.
/// Ties break by `pack_id`; cycles are broken deterministically by `pack_id` with a warning.
/// `load_after` entries for packs that are not installed are ignored (optional dependencies).
pub fn order_packs(packs: Vec<SourcePack>) -> (Vec<SourcePack>, Vec<String>) {
    let mut warnings = Vec::new();
    let mut by_id: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (index, pack) in packs.iter().enumerate() {
        by_id.entry(pack.pack_id.clone()).or_default().push(index);
    }

    let count = packs.len();
    let mut indegree = vec![0usize; count];
    let mut dependents: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    for (index, pack) in packs.iter().enumerate() {
        let mut seen_deps = BTreeSet::new();
        for dep in &pack.load_after {
            if dep == &pack.pack_id || dep.trim().is_empty() || !seen_deps.insert(dep.as_str()) {
                continue;
            }
            if let Some(providers) = by_id.get(dep) {
                if !providers.is_empty() {
                    indegree[index] += 1;
                    dependents.entry(dep.clone()).or_default().insert(index);
                }
            }
        }
    }

    let mut ready: BTreeSet<(String, usize)> = BTreeSet::new();
    for (index, degree) in indegree.iter().enumerate() {
        if *degree == 0 {
            ready.insert((packs[index].pack_id.clone(), index));
        }
    }

    let mut order = Vec::with_capacity(count);
    while let Some((pack_id, index)) = ready.iter().next().cloned() {
        ready.remove(&(pack_id.clone(), index));
        order.push(index);
        if let Some(followers) = dependents.get(&pack_id) {
            for follower in followers {
                if let Some(degree) = indegree.get_mut(*follower) {
                    *degree = degree.saturating_sub(1);
                    if *degree == 0 {
                        ready.insert((packs[*follower].pack_id.clone(), *follower));
                    }
                }
            }
        }
    }

    if order.len() < count {
        let mut remaining: Vec<(String, usize)> = (0..count)
            .filter(|index| indegree[*index] > 0)
            .map(|index| (packs[index].pack_id.clone(), index))
            .collect();
        remaining.sort();
        let ids: Vec<&str> = remaining
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        warnings.push(format!(
            "`load_after` dependency cycle involving {}; breaking the cycle by pack id order for those packs",
            ids.join(", ")
        ));
        order.extend(remaining.into_iter().map(|(_, index)| index));
    }

    let mut slots: Vec<Option<SourcePack>> = packs.into_iter().map(Some).collect();
    let ordered: Vec<SourcePack> = order
        .into_iter()
        .filter_map(|index| slots.get_mut(index).and_then(Option::take))
        .collect();
    (ordered, warnings)
}

fn language_code(language: &str) -> Result<&'static str, String> {
    match language {
        "en" => Ok("en"),
        "ru" => Ok("ru"),
        other => Err(format!("unsupported dialogue language `{other}`")),
    }
}

fn push_entries(
    rows: &mut StagedRows,
    language: &str,
    entries: &[CompiledEntry],
) -> Result<(), String> {
    let code = language_code(language)?;
    let encoding = seria_enc::code_page(language)
        .ok_or_else(|| format!("no code page is defined for language `{language}`"))?;
    let mut encoded = Vec::with_capacity(entries.len());
    for entry in entries {
        encoded.push(record(&entry.key, &entry.value, encoding)?);
    }
    rows.entry(code).or_default().extend(encoded);
    Ok(())
}

fn push_patched_value(
    rows: &mut StagedRows,
    language: &str,
    key: &str,
    value: &str,
) -> Result<(), String> {
    let code = language_code(language)?;
    let encoding = seria_enc::code_page(language)
        .ok_or_else(|| format!("no code page is defined for language `{language}`"))?;
    let encoded = record(key, value, encoding)?;
    rows.entry(code).or_default().push(encoded);
    Ok(())
}

/// Phase 2: cross-pack key collision checks and `vanilla-patches.toml` composition once across
/// all valid packs. Vanilla tables are read from disk at most once per call.
pub fn compose_workspace(packs: &[SourcePack], dialogs: &Path) -> Result<WorkspaceStage, String> {
    let mut stage = WorkspaceStage::default();
    if packs.is_empty() {
        return Ok(stage);
    }

    let (english, en_read_ok) = match crate::read_vanilla_table(dialogs, "english.seria_enc", "en")
    {
        Ok(rows) => (rows, true),
        Err(error) => {
            stage.errors.push(format!(
                "cannot read stock English dialogue table for collision checks and vanilla patches: {error}; vanilla patches are skipped"
            ));
            (Vec::new(), false)
        }
    };
    let (russian, ru_read_ok) = match crate::read_vanilla_table(dialogs, "russian.seria_enc", "ru")
    {
        Ok(rows) => (rows, true),
        Err(error) => {
            stage.errors.push(format!(
                "cannot read stock Russian dialogue table for collision checks and vanilla patches: {error}; vanilla patches are skipped"
            ));
            (Vec::new(), false)
        }
    };
    let en_vanilla: BTreeSet<&str> = english.iter().map(|(key, _)| key.as_str()).collect();
    let ru_vanilla: BTreeSet<&str> = russian.iter().map(|(key, _)| key.as_str()).collect();

    let mut id_counts = BTreeMap::<&str, usize>::new();
    for pack in packs {
        *id_counts.entry(pack.pack_id.as_str()).or_default() += 1;
    }
    let duplicate_ids: BTreeSet<&str> = id_counts
        .iter()
        .filter(|(_, count)| **count > 1)
        .map(|(id, _)| *id)
        .collect();
    for id in &duplicate_ids {
        stage.errors.push(format!(
            "pack id `{id}` is declared by {} different pack folders; skipping all packs with this id (give each pack a unique `id` in pack.toml)",
            id_counts.get(id).copied().unwrap_or(0)
        ));
    }

    let mut seen_custom = BTreeMap::<String, String>::new();
    let mut accepted: Vec<&SourcePack> = Vec::new();
    for pack in packs {
        if duplicate_ids.contains(pack.pack_id.as_str()) {
            continue;
        }
        let pack_keys: BTreeSet<String> = pack
            .compiled
            .entries_by_language
            .values()
            .flatten()
            .map(|entry| entry.key.clone())
            .collect();
        let collisions: Vec<String> = pack_keys
            .iter()
            .filter_map(|key| {
                if en_vanilla.contains(key.as_str()) || ru_vanilla.contains(key.as_str()) {
                    Some(format!("`{key}` collides with a stock vanilla key"))
                } else {
                    seen_custom
                        .get(key)
                        .map(|owner| format!("`{key}` is also generated by pack `{owner}`"))
                }
            })
            .collect();
        if !collisions.is_empty() {
            let shown = collisions
                .iter()
                .take(8)
                .cloned()
                .collect::<Vec<_>>()
                .join("; ");
            let more = if collisions.len() > 8 {
                format!("; … ({} total)", collisions.len())
            } else {
                String::new()
            };
            stage.errors.push(format!(
                "skipping pack `{}` ({}): cross-pack/vanilla key collision: {shown}{more}",
                pack.pack_id,
                pack.root.display()
            ));
            continue;
        }

        let mut pack_rows: StagedRows = BTreeMap::new();
        let mut pack_failed = false;
        for (language, entries) in &pack.compiled.entries_by_language {
            if let Err(error) = push_entries(&mut pack_rows, language, entries) {
                stage.errors.push(format!(
                    "skipping pack `{}` ({}): {error}",
                    pack.pack_id,
                    pack.root.display()
                ));
                pack_failed = true;
                break;
            }
        }
        if pack_failed {
            continue;
        }
        if !pack.languages.iter().any(|lang| lang == "en")
            || !pack.languages.iter().any(|lang| lang == "ru")
        {
            if let Some(primary_entries) = pack
                .compiled
                .entries_by_language
                .get(&pack.primary_language)
            {
                for game_language in ["en", "ru"] {
                    if pack.languages.iter().any(|lang| lang == game_language) {
                        continue;
                    }
                    let mut fallback_rows: StagedRows = BTreeMap::new();
                    match push_entries(&mut fallback_rows, game_language, primary_entries) {
                        Ok(()) => {
                            for (code, records) in fallback_rows {
                                pack_rows.entry(code).or_default().extend(records);
                            }
                        }
                        Err(_) => {
                            // E.g. Cyrillic `ru` text cannot be encoded into the `en` cp1252
                            // table. Keep the pack's declared rows; skip only this fallback.
                            stage.warnings.push(format!(
                                "pack `{}` has no `{game_language}` text and its `{primary}` rows cannot be encoded in the `{game_language}` code page; its events are staged only for `{declared}` sessions",
                                pack.pack_id,
                                primary = pack.primary_language,
                                declared = pack.languages.join("/"),
                            ));
                        }
                    }
                }
            }
        }
        if pack_failed {
            continue;
        }

        for key in pack_keys {
            seen_custom.insert(key, pack.pack_id.clone());
        }
        for (code, records) in pack_rows {
            stage.rows.entry(code).or_default().extend(records);
        }
        stage.events.extend(pack.compiled.events.iter().cloned());
        stage.accepted_roots.push(pack.root.clone());
        accepted.push(pack);
    }

    if en_read_ok
        && ru_read_ok
        && accepted
            .iter()
            .any(|p| !p.compiled.vanilla_patches.is_empty())
    {
        let compiled_refs: Vec<&CompiledPack> =
            accepted.iter().map(|pack| &pack.compiled).collect();
        let (composed, patch_errors) =
            vanilla_patch::compose_isolated(&compiled_refs, &english, &russian);
        stage.errors.extend(patch_errors);
        for (key, values) in &composed.rows {
            if composed.en_keys.contains(key) {
                if let Err(error) = push_patched_value(&mut stage.rows, "en", key, &values[0]) {
                    stage
                        .errors
                        .push(format!("vanilla patch `{key}` in `en` skipped: {error}"));
                }
            }
            if composed.ru_keys.contains(key) {
                if let Err(error) = push_patched_value(&mut stage.rows, "ru", key, &values[1]) {
                    stage
                        .errors
                        .push(format!("vanilla patch `{key}` in `ru` skipped: {error}"));
                }
            }
        }
    }

    Ok(stage)
}

/// Compiles and stages one source pack through the same pipeline the game uses. Intended for
/// the host CLI (`hf-events stage`); strict on any cross-pack or patch error for this pack.
pub fn stage_pack(root: &Path, dialogs: &Path) -> Result<StagedPack, String> {
    let source = compile_source_pack(root)?;
    let stage = compose_workspace(std::slice::from_ref(&source), dialogs)?;
    if !stage.errors.is_empty() {
        return Err(format!(
            "{}: pack staging failed\n{}",
            root.display(),
            stage.errors.join("\n")
        ));
    }
    let mut warnings = source.warnings;
    warnings.extend(stage.warnings);
    Ok(StagedPack {
        pack_id: source.pack_id,
        rows: stage.rows,
        events: stage.events,
        warnings,
    })
}

/// One `KEY<TAB>VALUE` record, in the language code page, with the newlines the game's own
/// loader would have dropped.
pub(crate) fn record(
    key: &str,
    value: &str,
    encoding: &'static Encoding,
) -> Result<Vec<u8>, String> {
    if key.is_empty() || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(format!("invalid dialogue key `{key}`"));
    }
    if value.contains('#') || value.contains('\r') {
        return Err(format!(
            "`{key}` contains a character the dialogue table format cannot carry"
        ));
    }
    let (encoded, _, lossy) = encoding.encode(value);
    if lossy {
        return Err(format!(
            "`{key}` contains characters the language code page cannot encode"
        ));
    }
    let mut out = Vec::with_capacity(key.len() + 1 + encoded.len());
    out.extend_from_slice(key.as_bytes());
    out.push(b'\t');
    out.extend(encoded.iter().copied().filter(|&byte| byte != b'\n'));
    Ok(out)
}
