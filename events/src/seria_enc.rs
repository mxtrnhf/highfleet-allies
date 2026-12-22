//! HighFleet dialogue-table cipher (`*.seria_enc`).
//!
//! The game decodes these files with the MSVC `rand()` LCG: seed `2531011`, step `214013`,
//! keystream byte `((state >> 15) ^ state) & 0xff`. The cipher is symmetric, so the same
//! routine both decodes vanilla tables and encodes pack fragments.
//!
//! Text is stored in the language's Windows code page: `cp1252` for English, `cp1251` for
//! Russian. There is no header, BOM, or length prefix.

use encoding_rs::{Encoding, WINDOWS_1251, WINDOWS_1252};

const LCG_SEED: u32 = 2_531_011;
const LCG_STEP: u32 = 214_013;

fn keystream_byte(state: &mut u32) -> u8 {
    let current = *state;
    *state = state.wrapping_add(LCG_STEP);
    (((current >> 15) ^ current) & 0xff) as u8
}

pub fn xor_in_place(data: &mut [u8]) {
    let mut state = LCG_SEED;
    for byte in data.iter_mut() {
        *byte ^= keystream_byte(&mut state);
    }
}

pub fn decode(bytes: &[u8]) -> Vec<u8> {
    let mut output = bytes.to_vec();
    xor_in_place(&mut output);
    output
}

pub fn encode(bytes: &[u8]) -> Vec<u8> {
    let mut output = bytes.to_vec();
    xor_in_place(&mut output);
    output
}

pub fn code_page_name(language: &str) -> Option<&'static str> {
    match language {
        "en" => Some("windows-1252"),
        "ru" => Some("windows-1251"),
        _ => None,
    }
}

pub fn code_page(language: &str) -> Option<&'static Encoding> {
    match language {
        "en" => Some(WINDOWS_1252),
        "ru" => Some(WINDOWS_1251),
        _ => None,
    }
}

/// Encodes one `#KEY<TAB>VALUE\n` table into the on-disk cipher.
///
/// Returns `None` when the language has no known code page. The caller is responsible for
/// having validated that every value is representable; this function encodes unrepresentable
/// characters as `?` and reports whether that happened.
pub fn encode_table(language: &str, entries: &[(String, String)]) -> Option<(Vec<u8>, bool)> {
    let encoding = code_page(language)?;
    let mut plain = Vec::new();
    let mut lossy = false;

    for (key, value) in entries {
        plain.push(b'#');
        plain.extend_from_slice(key.as_bytes());
        plain.push(b'\t');
        let (encoded, _, had_unmappable) = encoding.encode(value);
        if had_unmappable {
            lossy = true;
        }
        plain.extend_from_slice(&encoded);
        plain.push(b'\n');
    }

    Some((encode(&plain), lossy))
}

/// Decodes a table into `(key, value)` pairs without interpreting tags.
///
/// One entry is `#KEY<TAB>VALUE`; `VALUE` continues onto following lines until the next line
/// that begins with `#`. Vanilla tables put every `<ANS=...>` button on its own line, so values
/// legitimately contain newlines and those are preserved verbatim.
pub fn decode_table(language: &str, bytes: &[u8]) -> Option<Result<Vec<(String, String)>, String>> {
    let encoding = code_page(language)?;
    let plain = decode(bytes);
    let (text, _, had_errors) = encoding.decode(&plain);
    if had_errors {
        return Some(Err(
            "table is not valid in the language code page".to_string()
        ));
    }

    let mut entries: Vec<(String, String)> = Vec::new();
    let mut current: Option<(String, String)> = None;

    for (index, raw_line) in text.split('\n').enumerate() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let line_number = index + 1;

        if let Some(rest) = line.strip_prefix('#') {
            if let Some(entry) = current.take() {
                entries.push(entry);
            }
            let Some((key, value)) = rest.split_once('\t') else {
                // Vanilla has tab-less junk lines such as `#EXTRA4 /////...`; the game reads them
                // as an empty entry whose key is never looked up, so keep them rather than fail.
                let key = rest.trim_end();
                if key.is_empty() {
                    return Some(Err(format!("line {line_number} has an empty key")));
                }
                current = Some((key.to_string(), String::new()));
                continue;
            };
            if key.is_empty() {
                return Some(Err(format!("line {line_number} has an empty key")));
            }
            current = Some((key.to_string(), value.to_string()));
            continue;
        }

        if line.is_empty() {
            continue;
        }

        let Some((_, value)) = current.as_mut() else {
            return Some(Err(format!(
                "line {line_number} appears before the first `#KEY` entry"
            )));
        };
        value.push('\n');
        value.push_str(line);
    }

    if let Some(entry) = current.take() {
        entries.push(entry);
    }

    Some(Ok(entries))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cipher_is_symmetric() {
        let original = b"#HELLO\tworld\n".to_vec();
        let encoded = encode(&original);
        assert_ne!(encoded, original);
        assert_eq!(decode(&encoded), original);
    }

    #[test]
    fn table_round_trip() {
        let entries = vec![("#KEY".to_string(), "value".to_string())];
        let (bytes, lossy) = encode_table("en", &entries).expect("cp1252");
        assert!(!lossy);
        let decoded = decode_table("en", &bytes)
            .expect("cp1252")
            .expect("valid table");
        assert_eq!(decoded, entries);
    }
}
