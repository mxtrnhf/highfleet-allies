//! Compile small, bilingual edits against vanilla dialogue without changing game files.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::compiler::{CompiledEventMeta, CompiledPack, MAX_CHOICES};
use crate::pack::Pack;
use crate::seria_enc;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PatchFile {
    patch: Vec<PatchSource>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum PatchSource {
    ReplaceAnswer {
        key: String,
        text: String,
        slot: usize,
        expect_target: String,
    },
    AppendAnswer {
        key: String,
        text: String,
        event: String,
    },
}

#[derive(Debug, Serialize)]
pub struct VanillaPatch {
    key: String,
    labels: BTreeMap<String, String>,
    #[serde(flatten)]
    edit: Edit,
}

#[derive(Debug, Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Edit {
    ReplaceAnswer { slot: usize, expect_target: String },
    AppendAnswer { target: String },
}

pub(crate) fn compile_patches(
    pack: &Pack,
    events: &[CompiledEventMeta],
    used_loc_keys: &mut BTreeSet<String>,
    diagnostics: &mut crate::diagnostic::Diagnostics,
) -> Result<Vec<VanillaPatch>, String> {
    let patch_path = pack.root.join("vanilla-patches.toml");
    let source = match std::fs::read_to_string(&patch_path) {
        Ok(source) => source,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    let source: PatchFile = toml::from_str(&source).map_err(|error| error.to_string())?;
    if pack.locales.is_empty() {
        return Err("vanilla patches require at least one declared language".into());
    }
    let primary_language = pack.primary_language();
    let primary_locale = pack.locales.get(primary_language);

    let mut patches = Vec::new();
    for patch in source.patch {
        let (key, text, edit) = match patch {
            PatchSource::ReplaceAnswer {
                key,
                text,
                slot,
                expect_target,
            } if (1..=MAX_CHOICES).contains(&slot) && valid_key(&expect_target) => (
                key,
                text,
                Edit::ReplaceAnswer {
                    slot,
                    expect_target,
                },
            ),
            PatchSource::ReplaceAnswer { .. } => return Err("invalid answer slot or target".into()),
            PatchSource::AppendAnswer { key, text, event } => {
                let mut matches = events.iter().filter(|entry| entry.name == event);
                let entry = matches
                    .next()
                    .filter(|entry| entry.trigger == "scripted_only")
                    .ok_or_else(|| {
                        format!("`{event}` must name a scripted_only event in this pack")
                    })?;
                if matches.next().is_some() {
                    return Err(format!("ambiguous event name `{event}`"));
                }
                (
                    key,
                    text,
                    Edit::AppendAnswer {
                        target: entry.root_key.clone(),
                    },
                )
            }
        };
        if !valid_key(&key) || key.starts_with("HFE_") {
            return Err(format!("invalid vanilla key `{key}`"));
        }
        let mut labels = BTreeMap::new();
        for language in ["en", "ru"] {
            let declared = pack.manifest.languages.iter().any(|lang| lang == language);
            let direct = if declared {
                pack.locales
                    .get(language)
                    .and_then(|locale| locale.get(&text))
            } else {
                None
            };
            let label = match direct.or_else(|| primary_locale.and_then(|locale| locale.get(&text)))
            {
                Some(label) => label,
                None => {
                    return Err(format!("missing `{text}` in loc/{primary_language}.toml"));
                }
            };
            let valid_shape = !label.trim().is_empty()
                && !label
                    .chars()
                    .any(|ch| ch.is_control() || "#<>|{}".contains(ch));
            let encodable =
                seria_enc::code_page(language).is_some_and(|encoding| !encoding.encode(label).2);
            if !valid_shape || !encodable {
                if !declared && valid_shape {
                    diagnostics.warning(
                        "vanilla-patch-language-skip",
                        &patch_path,
                        None,
                        format!(
                            "vanilla patch label `{text}` from loc/{primary_language}.toml cannot be encoded in the `{language}` code page; `{language}` vanilla rows are left untouched (declare `{language}` in pack.toml with a translation to patch it)"
                        ),
                    );
                    continue;
                }
                return Err(format!("invalid answer label `{text}` in {language}"));
            }
            if declared && direct.is_none() && language != primary_language {
                diagnostics.warning(
                    "loc-fallback",
                    pack.root
                        .join("loc")
                        .join(format!("{language}.toml")),
                    None,
                    format!(
                        "vanilla patch label `{text}` is missing in loc/{language}.toml; falling back to {primary_language} text"
                    ),
                );
            }
            labels.insert(language.to_string(), label.clone());
        }
        used_loc_keys.insert(text);
        patches.push(VanillaPatch { key, labels, edit });
    }
    Ok(patches)
}

fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

struct Answer<'a> {
    label: std::ops::Range<usize>,
    /// `None` for a vanilla button that carries no destination and falls through to the next
    /// entry, as `INTERCOM_PETR_1` and `INTERCOM_PETR_2` do.
    target: Option<&'a str>,
}

fn answers(value: &str) -> Result<Vec<Answer<'_>>, String> {
    value
        .match_indices("<ANS=")
        .map(|(start, _)| {
            let start = start + "<ANS=".len();
            let (body, _) = value[start..]
                .split_once('>')
                .ok_or("unclosed answer tag")?;
            if body.contains('<') {
                return Err("nested tag in answer".into());
            }
            let (label, tokens) = body.split_once('|').unwrap_or((body, ""));
            let target = if tokens.is_empty() {
                None
            } else {
                match tokens.split('|').next() {
                    Some(key) if valid_key(key) => Some(key),
                    _ => return Err("invalid answer destination".into()),
                }
            };
            Ok(Answer {
                label: start..start + label.len(),
                target,
            })
        })
        .collect()
}

/// Result of composing vanilla answer patches across packs, recording which language
/// tables were actually modified for each key. Untouched stock rows are never published.
pub struct ComposedVanilla {
    pub rows: BTreeMap<String, [String; 2]>,
    pub en_keys: BTreeSet<String>,
    pub ru_keys: BTreeSet<String>,
}

fn find_row(rows: &[(String, String)], key: &str) -> Result<String, String> {
    let mut matches = rows.iter().filter(|(candidate, _)| candidate == key);
    let (_, value) = matches.next().ok_or("missing vanilla row")?;
    if matches.next().is_some() {
        return Err("ambiguous vanilla row".into());
    }
    Ok(value.replace('\n', ""))
}

fn apply_language(
    value: &mut String,
    language: &str,
    patches: &[(&str, &VanillaPatch)],
) -> Result<(), String> {
    if patches.is_empty() {
        return Ok(());
    }
    let parsed = answers(value)?;
    if parsed.is_empty() {
        return Err(format!(
            "target must already be a vanilla choice node ({language})"
        ));
    }
    let append_count = patches
        .iter()
        .filter(|(_, p)| matches!(p.edit, Edit::AppendAnswer { .. }))
        .count();
    if parsed.len() + append_count > MAX_CHOICES {
        return Err(format!(
            "answer capacity exceeded in `{language}` by patches from {}",
            patches
                .iter()
                .map(|(id, _)| *id)
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let mut slots = BTreeMap::new();
    for (pack, patch) in patches {
        if let Edit::ReplaceAnswer {
            slot,
            expect_target,
        } = &patch.edit
        {
            if let Some((previous, _)) = slots.insert(*slot, (*pack, *patch)) {
                return Err(format!(
                    "answer {slot} in `{language}` edited by both {previous} and {pack}"
                ));
            }
            if slot
                .checked_sub(1)
                .and_then(|index| parsed.get(index))
                .is_none_or(|answer| answer.target != Some(expect_target.as_str()))
            {
                return Err(format!(
                    "answer {slot} in `{language}` no longer points to `{expect_target}`"
                ));
            }
        }
    }
    let ranges: Vec<_> = answers(value)?.into_iter().map(|a| a.label).collect();
    for (slot, (_, patch)) in slots.iter().rev() {
        let range = slot
            .checked_sub(1)
            .and_then(|index| ranges.get(index))
            .cloned()
            .ok_or("invalid answer slot")?;
        let label = patch
            .labels
            .get(language)
            .ok_or("missing label for language")?;
        value.replace_range(range, label);
    }
    for (_, patch) in patches {
        if let Edit::AppendAnswer { target } = &patch.edit {
            let label = patch
                .labels
                .get(language)
                .ok_or("missing label for language")?;
            value.push_str(&format!("<ANS={label}|{target}>"));
        }
    }
    Ok(())
}

fn compose_key(
    key: &str,
    patches: &[(&str, &VanillaPatch)],
    english: &[(String, String)],
    russian: &[(String, String)],
) -> Result<ComposedVanilla, String> {
    let en_patches: Vec<(&str, &VanillaPatch)> = patches
        .iter()
        .copied()
        .filter(|(_, patch)| patch.labels.contains_key("en"))
        .collect();
    let ru_patches: Vec<(&str, &VanillaPatch)> = patches
        .iter()
        .copied()
        .filter(|(_, patch)| patch.labels.contains_key("ru"))
        .collect();

    let mut en_value = find_row(english, key)?;
    apply_language(&mut en_value, "en", &en_patches)?;
    let mut ru_value = find_row(russian, key)?;
    apply_language(&mut ru_value, "ru", &ru_patches)?;

    let mut result = ComposedVanilla {
        rows: BTreeMap::new(),
        en_keys: BTreeSet::new(),
        ru_keys: BTreeSet::new(),
    };
    if !en_patches.is_empty() {
        result.en_keys.insert(key.to_owned());
    }
    if !ru_patches.is_empty() {
        result.ru_keys.insert(key.to_owned());
    }
    result.rows.insert(key.to_owned(), [en_value, ru_value]);
    Ok(result)
}

fn check_strict_pack_keys(
    packs: &[CompiledPack],
    english: &[(String, String)],
    russian: &[(String, String)],
) -> Result<(), String> {
    let en_vanilla: BTreeSet<&str> = english.iter().map(|(key, _)| key.as_str()).collect();
    let ru_vanilla: BTreeSet<&str> = russian.iter().map(|(key, _)| key.as_str()).collect();
    let mut ids = BTreeSet::new();
    let mut custom_keys = BTreeSet::new();
    for pack in packs {
        if !ids.insert(&pack.pack_id) {
            return Err(format!("duplicate pack `{}`", pack.pack_id));
        }
        let pack_keys: BTreeSet<&str> = pack
            .entries_by_language
            .values()
            .flatten()
            .map(|entry| entry.key.as_str())
            .collect();
        for key in pack_keys {
            if !custom_keys.insert(key) || en_vanilla.contains(key) || ru_vanilla.contains(key) {
                return Err(format!("custom key collision: `{key}`"));
            }
        }
    }
    Ok(())
}

/// Strict single/multi-pack composition used by `build` and CLI checks. Returns only rows
/// that were composed, plus the exact per-language set of modified keys.
pub fn compose_checked(
    packs: &[CompiledPack],
    english: &[(String, String)],
    russian: &[(String, String)],
) -> Result<ComposedVanilla, String> {
    check_strict_pack_keys(packs, english, russian)?;
    let mut groups = BTreeMap::<&str, Vec<(&str, &VanillaPatch)>>::new();
    for pack in packs {
        for patch in &pack.vanilla_patches {
            groups
                .entry(patch.key.as_str())
                .or_default()
                .push((pack.pack_id.as_str(), patch));
        }
    }

    let mut composed = ComposedVanilla {
        rows: BTreeMap::new(),
        en_keys: BTreeSet::new(),
        ru_keys: BTreeSet::new(),
    };
    for (key, patches) in groups {
        let one = compose_key(key, &patches, english, russian)
            .map_err(|error| format!("{key}: {error}"))?;
        for key in one.en_keys {
            composed.en_keys.insert(key);
        }
        for key in one.ru_keys {
            composed.ru_keys.insert(key);
        }
        composed.rows.extend(one.rows);
    }
    Ok(composed)
}

/// Backwards-compatible `compose` entry point returning `[en, ru]` values for patched keys.
/// Input slice order determines the order of `AppendAnswer` additions from different packs.
pub fn compose(
    packs: &[CompiledPack],
    english: &[(String, String)],
    russian: &[(String, String)],
) -> Result<BTreeMap<String, [String; 2]>, String> {
    compose_checked(packs, english, russian).map(|composed| composed.rows)
}

/// Non-aborting per-key composition across already key-validated workspace packs. A conflict
/// on one vanilla key is reported in `errors` and leaves that stock row untouched while all
/// other keys from the same packs still compose. `AppendAnswer` order follows `packs` order.
pub(crate) fn compose_isolated(
    packs: &[&CompiledPack],
    english: &[(String, String)],
    russian: &[(String, String)],
) -> (ComposedVanilla, Vec<String>) {
    let mut groups = BTreeMap::<&str, Vec<(&str, &VanillaPatch)>>::new();
    for pack in packs {
        for patch in &pack.vanilla_patches {
            groups
                .entry(patch.key.as_str())
                .or_default()
                .push((pack.pack_id.as_str(), patch));
        }
    }

    let mut composed = ComposedVanilla {
        rows: BTreeMap::new(),
        en_keys: BTreeSet::new(),
        ru_keys: BTreeSet::new(),
    };
    let mut errors = Vec::new();
    for (key, patches) in groups {
        match compose_key(key, &patches, english, russian) {
            Ok(one) => {
                for key in one.en_keys {
                    composed.en_keys.insert(key);
                }
                for key in one.ru_keys {
                    composed.ru_keys.insert(key);
                }
                composed.rows.extend(one.rows);
            }
            Err(error) => errors.push(format!(
                "vanilla patch conflict on `{key}`: {error}; leaving stock `{key}` rows untouched"
            )),
        }
    }
    (composed, errors)
}
