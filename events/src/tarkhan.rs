//! Host-side contract for a custom pier Tarkhan; no native NPC creation here.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::compiler::{sanitize_key_part, CompiledEntry, CompiledEventMeta};
use crate::pack::Pack;
use crate::seria_enc;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    tarkhan: BTreeMap<String, Profile>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    name: String,
    description: String,
    flagship: String,
    greeting: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CompiledTarkhan {
    pub(crate) id: String,
    names: BTreeMap<String, String>,
    descriptions: BTreeMap<String, String>,
    pub(crate) flagship: String,
    pub(crate) greeting_key: String,
    pub(crate) greeting_root: String,
    portrait_c: String,
    portrait_s: String,
    icon: String,
}

impl CompiledTarkhan {
    pub(crate) fn validate_metadata(&self) -> Result<(), String> {
        let id = &self.id;
        if !is_tarkhan_id(id)
            || !valid_flagship(&self.flagship)
            || self.greeting_key != greeting_key(id)
            || self.portrait_c != format!("{id}_C")
            || self.portrait_s != format!("{id}_S")
            || self.icon != format!("icon_{}", id.to_ascii_lowercase())
        {
            return Err(format!(
                "{id}: invalid Tarkhan id, flagship, greeting key, or art names"
            ));
        }
        for fields in [&self.names, &self.descriptions] {
            if fields.is_empty()
                || self.names.len() != self.descriptions.len()
                || !self
                    .names
                    .keys()
                    .all(|key| self.descriptions.contains_key(key))
                || fields
                    .iter()
                    .any(|(lang, text)| !valid_profile_text(lang, text))
            {
                return Err(format!("{id}: invalid or missing profile text"));
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Definitions {
    profiles: BTreeMap<String, Profile>,
}

pub(crate) fn read(pack: &Pack) -> Result<Definitions, String> {
    let path = pack.root.join("tarkhans.toml");
    let source = match std::fs::read_to_string(path) {
        Ok(source) => source,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Definitions::default()),
        Err(err) => return Err(err.to_string()),
    };
    let source: Source = toml::from_str(&source).map_err(|err| err.to_string())?;
    if pack.locales.is_empty() {
        return Err("custom Tarkhans require at least one declared language".into());
    }
    let mut profiles = BTreeMap::new();
    for (name, profile) in source.tarkhan {
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err(format!(
                "Tarkhan `{name}` must use lowercase ASCII letters, digits or underscores"
            ));
        }
        let id = format!(
            "HFE_{}_{}",
            sanitize_key_part(&pack.manifest.id),
            sanitize_key_part(&name)
        );
        if !is_tarkhan_id(&id) {
            return Err(format!(
                "generated Tarkhan id `{id}` is invalid or longer than 48 bytes"
            ));
        }
        if !valid_flagship(&profile.flagship) {
            return Err(format!(
                "{id}: flagship must be a vanilla design name, not a path or .seria file"
            ));
        }
        profiles.insert(id, profile);
    }
    Ok(Definitions { profiles })
}

fn valid_flagship(value: &str) -> bool {
    !value.is_empty()
        && value.trim() == value
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'_' | b'-'))
}

fn valid_profile_text(language: &str, text: &str) -> bool {
    !text.trim().is_empty()
        && !text
            .chars()
            .any(|ch| ch.is_control() || "#<>|{}".contains(ch))
        && seria_enc::code_page(language).is_some_and(|encoding| !encoding.encode(text).2)
}

pub(crate) fn is_tarkhan_id(id: &str) -> bool {
    id.strip_prefix("HFE_").is_some_and(|suffix| {
        !suffix.is_empty()
            && id.len() <= 48
            && suffix
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    })
}

pub(crate) fn greeting_key(id: &str) -> String {
    format!("HELLO_{id}_1")
}

pub(crate) fn greeting_value(target: &str) -> String {
    format!("<SCR=CONTINUE|{target}>")
}

impl Definitions {
    pub(crate) fn has_speaker(&self, npc: &str) -> bool {
        self.profiles.contains_key(npc)
    }

    pub(crate) fn compile(
        &self,
        pack: &Pack,
        events: &[CompiledEventMeta],
        entries: &mut BTreeMap<String, Vec<CompiledEntry>>,
        used_loc: &mut BTreeSet<String>,
        diagnostics: &mut crate::diagnostic::Diagnostics,
    ) -> Result<Vec<CompiledTarkhan>, String> {
        let primary_language = pack.primary_language();
        let primary_locale = pack.locales.get(primary_language);
        let mut output = Vec::new();
        for (id, profile) in &self.profiles {
            let mut matching = events.iter().filter(|event| event.name == profile.greeting);
            let event = matching
                .next()
                .filter(|event| event.trigger == "scripted_only")
                .ok_or_else(|| {
                    format!(
                        "{id}: `{}` must name a scripted_only event in this pack",
                        profile.greeting
                    )
                })?;
            if matching.next().is_some() {
                return Err(format!("{id}: ambiguous greeting `{}`", profile.greeting));
            }
            let mut names = BTreeMap::new();
            let mut descriptions = BTreeMap::new();
            for (language, locale) in &pack.locales {
                let loc_path = pack.root.join("loc").join(format!("{language}.toml"));
                let mut encoded_text = |key: &str| -> Result<String, String> {
                    let direct = locale.get(key);
                    let value = match direct.or_else(|| primary_locale.and_then(|map| map.get(key)))
                    {
                        Some(value) => value,
                        None => {
                            return Err(format!("{id}: missing `{key}` in loc/{language}.toml"));
                        }
                    };
                    if direct.is_none() && language != primary_language {
                        diagnostics.warning(
                            "loc-fallback",
                            &loc_path,
                            None,
                            format!(
                                "`{key}` for Tarkhan `{id}` is missing in loc/{language}.toml; falling back to {primary_language} text"
                            ),
                        );
                    }
                    if !valid_profile_text(language, value) {
                        return Err(format!(
                            "{id}: invalid or non-encodable plain text for `{key}` in {language} (add a {language} translation to loc/{language}.toml)"
                        ));
                    }
                    Ok(value.clone())
                };
                names.insert(language.clone(), encoded_text(&profile.name)?);
                descriptions.insert(language.clone(), encoded_text(&profile.description)?);
            }
            used_loc.extend([profile.name.clone(), profile.description.clone()]);
            let key = greeting_key(id);
            for rows in entries.values_mut() {
                rows.push(CompiledEntry {
                    key: key.clone(),
                    value: greeting_value(&event.root_key),
                });
            }
            output.push(CompiledTarkhan {
                id: id.clone(),
                names,
                descriptions,
                flagship: profile.flagship.clone(),
                greeting_key: key,
                greeting_root: event.root_key.clone(),
                portrait_c: format!("{id}_C"),
                portrait_s: format!("{id}_S"),
                icon: format!("icon_{}", id.to_ascii_lowercase()),
            });
        }
        Ok(output)
    }
}
