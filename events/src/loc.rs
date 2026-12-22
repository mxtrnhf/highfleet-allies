use std::collections::BTreeMap;
use std::path::Path;

use crate::diagnostic::Diagnostics;

pub type Locale = BTreeMap<String, String>;

pub fn load_locale(path: &Path, diagnostics: &mut Diagnostics) -> Locale {
    let mut locale = Locale::new();
    let source = match std::fs::read_to_string(path) {
        Ok(source) => source,
        Err(error) => {
            diagnostics.error(
                "loc-read",
                path,
                None,
                format!("cannot read localization table: {error}"),
            );
            return locale;
        }
    };

    let value: toml::Value = match toml::from_str(&source) {
        Ok(value) => value,
        Err(error) => {
            diagnostics.error("loc-toml", path, None, format!("invalid TOML: {error}"));
            return locale;
        }
    };

    let Some(table) = value.as_table() else {
        diagnostics.error(
            "loc-table",
            path,
            None,
            "localization root must be a TOML table",
        );
        return locale;
    };

    flatten_table(path, "", table, &mut locale, diagnostics);
    locale
}

fn flatten_table(
    path: &Path,
    prefix: &str,
    table: &toml::value::Table,
    output: &mut Locale,
    diagnostics: &mut Diagnostics,
) {
    for (key, value) in table {
        let full_key = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };

        match value {
            toml::Value::String(text) => {
                if let Some(previous) = output.insert(full_key.clone(), text.clone()) {
                    diagnostics.error(
                        "loc-duplicate",
                        path,
                        None,
                        format!("duplicate localization key `{full_key}` (previous value: `{previous}`)"),
                    );
                }
            }
            toml::Value::Table(child) => flatten_table(path, &full_key, child, output, diagnostics),
            other => diagnostics.error(
                "loc-type",
                path,
                None,
                format!(
                    "`{full_key}` must be a string, found {}",
                    toml_type_name(other)
                ),
            ),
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
