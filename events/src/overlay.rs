//! Read compiler output without touching native game state.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::seria_enc;
use crate::tarkhan::CompiledTarkhan;

/// Owned, code-page-encoded `KEY<TAB>VALUE` records, grouped by language.
pub struct DialogueOverlay {
    pub pack: String,
    pub records: BTreeMap<String, Vec<Vec<u8>>>,
    /// Fully composed replacements for vanilla rows this pack edits.
    pub patched: BTreeMap<String, Vec<Vec<u8>>>,
    pub(crate) tarkhans: Vec<CompiledTarkhan>,
}

/// Stage one built pack. Reject malformed fragments before exposing any records.
pub fn load_overlay(build: &Path) -> Result<DialogueOverlay, String> {
    let metadata = build.join("events.json");
    let read = |path: &Path| std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()));
    let data: serde_json::Value = serde_json::from_slice(&read(&metadata)?)
        .map_err(|e| format!("{}: {e}", metadata.display()))?;
    let pack = data["pack"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("missing pack id")?;
    let events = data["events"].as_array().ok_or("missing events array")?;
    let tarkhans: Vec<CompiledTarkhan> = match data.get("tarkhans") {
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|err| format!("{}: {err}", metadata.display()))?,
        None => Vec::new(),
    };
    let mut greetings = BTreeMap::new();
    for tarkhan in &tarkhans {
        tarkhan.validate_metadata()?;
        let root = &tarkhan.greeting_root;
        if !events
            .iter()
            .any(|e| e["root_key"] == root.as_str() && e["trigger"] == "scripted_only")
        {
            return Err(format!(
                "{}: greeting root is not a scripted_only event",
                tarkhan.id
            ));
        }
        if greetings
            .insert(
                tarkhan.greeting_key.as_str(),
                crate::tarkhan::greeting_value(root),
            )
            .is_some()
        {
            return Err(format!("{}: duplicate Tarkhan", tarkhan.id));
        }
    }
    let mut records = BTreeMap::new();
    let mut reference_keys = None;
    let languages = data["languages"]
        .as_array()
        .ok_or("missing languages; rebuild this pack")?;
    if !greetings.is_empty() && languages.is_empty() {
        return Err("custom Tarkhan greetings require at least one declared language".into());
    }
    for declared in languages {
        let language = declared
            .as_str()
            .filter(|lang| matches!(*lang, "en" | "ru"))
            .ok_or("unsupported dialogue language")?;
        if records.contains_key(language) {
            return Err(format!("duplicate language {language}"));
        }
        let path = build.join("dialogs").join(format!("{language}.seria_enc"));
        let mut fragment = read(&path)?;
        seria_enc::xor_in_place(&mut fragment);
        let mut keys = BTreeSet::new();
        let mut rows = Vec::new();
        // A text-only vanilla patch pack can legitimately have no standalone rows.
        if fragment.is_empty()
            && events.is_empty()
            && data["vanilla_patches"]
                .as_array()
                .is_some_and(|patches| !patches.is_empty())
        {
            if reference_keys.as_ref().is_some_and(|other| *other != keys) {
                return Err(format!("{}: EN/RU dialogue keys differ", build.display()));
            }
            reference_keys = Some(keys);
            records.insert(language.to_owned(), rows);
            continue;
        }
        let body = fragment
            .strip_prefix(b"#")
            .ok_or_else(|| format!("{}: missing first record", path.display()))?;
        for (index, row) in body.split(|&b| b == b'#').enumerate() {
            let invalid = || {
                format!(
                    "{}:{}: invalid compiled dialogue record",
                    path.display(),
                    index + 1
                )
            };
            let tab = row.iter().position(|&b| b == b'\t').ok_or_else(invalid)?;
            let key = std::str::from_utf8(&row[..tab]).map_err(|_| invalid())?;
            let greeting = greetings.get(key);
            if (!key.starts_with("HFE_") && greeting.is_none())
                || !key.bytes().all(|b| b.is_ascii_graphic())
                || row.iter().any(|&b| matches!(b, 0 | b'\r'))
            {
                return Err(invalid());
            }
            if !keys.insert(key.to_owned()) {
                return Err(format!("{}: duplicate key {key}", path.display()));
            }
            // LoadDialogue drops LF without inserting spaces, including before <ANS>.
            let record: Vec<_> = row.iter().copied().filter(|&b| b != b'\n').collect();
            if greeting.is_some_and(|value| record.get(tab + 1..) != Some(value.as_bytes())) {
                return Err(format!(
                    "{}: incorrect Tarkhan greeting {key}",
                    path.display()
                ));
            }
            rows.push(record);
        }
        for event in events {
            let root = event["root_key"].as_str().ok_or("missing event root_key")?;
            if !keys.contains(root) {
                return Err(format!("{}: missing root {root}", path.display()));
            }
        }
        for key in greetings.keys() {
            if !keys.contains(*key) {
                return Err(format!(
                    "{}: missing Tarkhan greeting {key}",
                    path.display()
                ));
            }
        }
        if reference_keys.as_ref().is_some_and(|other| *other != keys) {
            return Err(format!("{}: EN/RU dialogue keys differ", build.display()));
        }
        reference_keys = Some(keys);
        records.insert(language.to_owned(), rows);
    }
    if records.is_empty() {
        return Err(format!("{}: no built dialogue fragments", build.display()));
    }

    let mut patched = BTreeMap::new();
    if data["vanilla_patches"]
        .as_array()
        .is_some_and(|patches| !patches.is_empty())
    {
        for language in records.keys() {
            let path = build.join("vanilla").join(format!("{language}.seria_enc"));
            let mut fragment = match std::fs::read(&path) {
                Ok(fragment) => fragment,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    // Single-language packs can leave the other vanilla table untouched.
                    patched.insert(language.clone(), Vec::new());
                    continue;
                }
                Err(error) => {
                    return Err(format!(
                        "{}: {error}; rebuild this pack with `--dialogs` to compose its vanilla patches",
                        path.display()
                    ));
                }
            };
            seria_enc::xor_in_place(&mut fragment);
            let body = fragment
                .strip_prefix(b"#")
                .ok_or_else(|| format!("{}: missing first record", path.display()))?;
            let mut keys = BTreeSet::new();
            let mut rows = Vec::new();
            for (index, row) in body.split(|&b| b == b'#').enumerate() {
                let invalid = || {
                    format!(
                        "{}:{}: invalid patched vanilla record",
                        path.display(),
                        index + 1
                    )
                };
                let tab = row.iter().position(|&b| b == b'\t').ok_or_else(invalid)?;
                let key = std::str::from_utf8(&row[..tab]).map_err(|_| invalid())?;
                if key.is_empty()
                    || !key.bytes().all(|b| b.is_ascii_graphic())
                    || row.iter().any(|&b| matches!(b, 0 | b'\r'))
                {
                    return Err(invalid());
                }
                if !keys.insert(key.to_owned()) {
                    return Err(format!("{}: duplicate key {key}", path.display()));
                }
                // LoadDialogue drops LF without inserting spaces, including before <ANS>.
                rows.push(row.iter().copied().filter(|&b| b != b'\n').collect());
            }
            patched.insert(language.clone(), rows);
        }
    }

    Ok(DialogueOverlay {
        pack: pack.to_owned(),
        records,
        patched,
        tarkhans,
    })
}
