use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::diagnostic::Diagnostics;
use crate::loc::{load_locale, Locale};

#[derive(Debug, Clone)]
pub struct PackManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub authors: Vec<String>,
    pub languages: Vec<String>,
    pub load_after: Vec<String>,
}

#[derive(Debug)]
pub struct Pack {
    pub root: PathBuf,
    pub manifest: PackManifest,
    pub event_sources: Vec<PathBuf>,
    pub locales: BTreeMap<String, Locale>,
}

impl Pack {
    /// Source-of-truth locale used when a secondary locale is missing a key: `en` when
    /// declared, otherwise the pack's first declared language.
    pub fn primary_language(&self) -> &str {
        if self.manifest.languages.iter().any(|lang| lang == "en") {
            "en"
        } else {
            self.manifest
                .languages
                .first()
                .map(String::as_str)
                .unwrap_or("en")
        }
    }
}

pub fn load_pack(root: &Path, diagnostics: &mut Diagnostics) -> Option<Pack> {
    let manifest_path = root.join("pack.toml");
    let source = match std::fs::read_to_string(&manifest_path) {
        Ok(source) => source,
        Err(error) => {
            diagnostics.error(
                "pack-read",
                &manifest_path,
                None,
                format!("cannot read pack manifest: {error}"),
            );
            return None;
        }
    };

    let value: toml::Value = match toml::from_str(&source) {
        Ok(value) => value,
        Err(error) => {
            diagnostics.error(
                "pack-toml",
                &manifest_path,
                None,
                format!("invalid TOML: {error}"),
            );
            return None;
        }
    };

    let Some(table) = value.as_table() else {
        diagnostics.error(
            "pack-table",
            &manifest_path,
            None,
            "pack.toml root must be a TOML table",
        );
        return None;
    };

    let id = match required_string(table, "id", &manifest_path, diagnostics) {
        Some(id) => id,
        None => return None,
    };

    if !id
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || character == '_' || character == '-')
    {
        diagnostics.error(
            "pack-id",
            &manifest_path,
            None,
            format!("pack id `{id}` may contain only ASCII letters, digits, `_` and `-`"),
        );
    }

    let name = optional_string(table, "name").unwrap_or_else(|| id.clone());
    let version = optional_string(table, "version").unwrap_or_else(|| "0.0.0".to_string());
    let description = optional_string(table, "description").unwrap_or_default();
    let authors = optional_string_array(table, "authors", &manifest_path, diagnostics);
    let languages = optional_string_array(table, "languages", &manifest_path, diagnostics);
    let languages = if languages.is_empty() {
        vec!["en".to_string()]
    } else {
        languages
    };

    let mut seen_languages = std::collections::BTreeSet::new();
    for language in &languages {
        if !seen_languages.insert(language.clone()) {
            diagnostics.error(
                "pack-language-duplicate",
                &manifest_path,
                None,
                format!("language `{language}` is listed more than once"),
            );
        }
        if crate::seria_enc::code_page(language).is_none() {
            diagnostics.error(
                "pack-language-unsupported",
                &manifest_path,
                None,
                format!(
                    "language `{language}` has no HighFleet dialogue table code page; supported pack languages are `en` and `ru`"
                ),
            );
        }
    }

    let load_after = optional_string_array(table, "load_after", &manifest_path, diagnostics);
    for dependency in &load_after {
        if dependency == &id {
            diagnostics.warning(
                "pack-load-after-self",
                &manifest_path,
                None,
                format!(
                    "`load_after` lists this pack's own id `{id}`; ignoring the self-dependency"
                ),
            );
        } else if dependency.trim().is_empty() {
            diagnostics.warning(
                "pack-load-after-empty",
                &manifest_path,
                None,
                "`load_after` contains an empty pack id; ignoring it",
            );
        }
    }

    let mut event_sources = Vec::new();
    let events_dir = root.join("events");
    if events_dir.is_dir() {
        collect_files(&events_dir, "hfd", &mut event_sources);
        event_sources.sort();
    } else {
        diagnostics.warning(
            "pack-events-missing",
            root,
            None,
            "no `events/` directory; the pack currently defines no narrative events",
        );
    }

    let mut locales = BTreeMap::new();
    for language in &languages {
        let path = root.join("loc").join(format!("{language}.toml"));
        if path.is_file() {
            locales.insert(language.clone(), load_locale(&path, diagnostics));
        } else {
            diagnostics.error(
                "loc-missing",
                &path,
                None,
                format!("missing localization table for language `{language}`"),
            );
            locales.insert(language.clone(), Locale::new());
        }
    }

    let loc_dir = root.join("loc");
    if loc_dir.is_dir() {
        let mut extra = Vec::new();
        collect_files(&loc_dir, "toml", &mut extra);
        for path in extra {
            let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if !languages.iter().any(|language| language == stem) {
                diagnostics.warning(
                    "loc-extra",
                    &path,
                    None,
                    format!("localization file `{stem}.toml` is not listed in pack.toml languages"),
                );
            }
        }
    }

    Some(Pack {
        root: root.to_path_buf(),
        manifest: PackManifest {
            id,
            name,
            version,
            description,
            authors,
            languages,
            load_after,
        },
        event_sources,
        locales,
    })
}

fn required_string(
    table: &toml::value::Table,
    key: &str,
    path: &Path,
    diagnostics: &mut Diagnostics,
) -> Option<String> {
    match table.get(key) {
        Some(toml::Value::String(value)) => Some(value.clone()),
        Some(other) => {
            diagnostics.error(
                "pack-type",
                path,
                None,
                format!("`{key}` must be a string, found {}", toml_type_name(other)),
            );
            None
        }
        None => {
            diagnostics.error(
                "pack-required",
                path,
                None,
                format!("missing required key `{key}`"),
            );
            None
        }
    }
}

fn optional_string(table: &toml::value::Table, key: &str) -> Option<String> {
    table
        .get(key)
        .and_then(|value| value.as_str())
        .map(str::to_string)
}

fn optional_string_array(
    table: &toml::value::Table,
    key: &str,
    path: &Path,
    diagnostics: &mut Diagnostics,
) -> Vec<String> {
    let Some(value) = table.get(key) else {
        return Vec::new();
    };
    let Some(array) = value.as_array() else {
        diagnostics.error(
            "pack-type",
            path,
            None,
            format!(
                "`{key}` must be an array of strings, found {}",
                toml_type_name(value)
            ),
        );
        return Vec::new();
    };

    let mut result = Vec::new();
    for item in array {
        match item {
            toml::Value::String(text) => result.push(text.clone()),
            other => diagnostics.error(
                "pack-type",
                path,
                None,
                format!(
                    "`{key}` must contain only strings, found {}",
                    toml_type_name(other)
                ),
            ),
        }
    }
    result
}

fn collect_files(directory: &Path, extension: &str, output: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, extension, output);
        } else if path.extension().and_then(|value| value.to_str()) == Some(extension) {
            output.push(path);
        }
    }
}

fn toml_type_name(value: &toml::Value) -> &'static str {
    match value {
        toml::Value::String(_) => "string",
        toml::Value::Integer(_) => "integer",
        toml::Value::Float(_) => "float",
        toml::Value::Boolean(_) => "boolean",
        toml::Value::Datetime(_) => "datetime",
        toml::Value::Array(_) => "array",
        toml::Value::Table(_) => "table",
    }
}
