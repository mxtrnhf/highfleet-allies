use std::path::Path;

use crate::diagnostic::Diagnostics;

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Ident(String),
    LocRef(String),
    Label(String),
    String(String),
    Int(i32),
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    LParen,
    RParen,
    Colon,
    Semi,
    Comma,
    Eq,
    Ge,
    Percent,
    PlusEq,
    MinusEq,
    SlashEq,
    Arrow,
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub line: usize,
}

pub fn lex(path: &Path, source: &str, diagnostics: &mut Diagnostics) -> Vec<Token> {
    let mut tokens = Vec::new();
    let bytes = source.as_bytes();
    let mut index = 0;
    let mut line = 1;

    while index < bytes.len() {
        let byte = bytes[index];
        match byte {
            b'\n' => {
                line += 1;
                index += 1;
            }
            b' ' | b'\t' | b'\r' => {
                index += 1;
            }
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                index += 2;
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'#' => {
                index += 1;
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'{' => {
                tokens.push(Token {
                    kind: TokenKind::LBrace,
                    line,
                });
                index += 1;
            }
            b'}' => {
                tokens.push(Token {
                    kind: TokenKind::RBrace,
                    line,
                });
                index += 1;
            }
            b'[' => {
                tokens.push(Token {
                    kind: TokenKind::LBracket,
                    line,
                });
                index += 1;
            }
            b']' => {
                tokens.push(Token {
                    kind: TokenKind::RBracket,
                    line,
                });
                index += 1;
            }
            b'(' => {
                tokens.push(Token {
                    kind: TokenKind::LParen,
                    line,
                });
                index += 1;
            }
            b')' => {
                tokens.push(Token {
                    kind: TokenKind::RParen,
                    line,
                });
                index += 1;
            }
            b':' => {
                tokens.push(Token {
                    kind: TokenKind::Colon,
                    line,
                });
                index += 1;
            }
            b';' => {
                tokens.push(Token {
                    kind: TokenKind::Semi,
                    line,
                });
                index += 1;
            }
            b',' => {
                tokens.push(Token {
                    kind: TokenKind::Comma,
                    line,
                });
                index += 1;
            }
            b'=' => {
                tokens.push(Token {
                    kind: TokenKind::Eq,
                    line,
                });
                index += 1;
            }
            b'>' if bytes.get(index + 1) == Some(&b'=') => {
                tokens.push(Token {
                    kind: TokenKind::Ge,
                    line,
                });
                index += 2;
            }
            b'%' => {
                tokens.push(Token {
                    kind: TokenKind::Percent,
                    line,
                });
                index += 1;
            }
            b'+' if bytes.get(index + 1) == Some(&b'=') => {
                tokens.push(Token {
                    kind: TokenKind::PlusEq,
                    line,
                });
                index += 2;
            }
            b'/' if bytes.get(index + 1) == Some(&b'=') => {
                tokens.push(Token {
                    kind: TokenKind::SlashEq,
                    line,
                });
                index += 2;
            }
            b'-' if bytes.get(index + 1) == Some(&b'>') => {
                tokens.push(Token {
                    kind: TokenKind::Arrow,
                    line,
                });
                index += 2;
            }
            b'-' if bytes.get(index + 1) == Some(&b'=') => {
                tokens.push(Token {
                    kind: TokenKind::MinusEq,
                    line,
                });
                index += 2;
            }
            b'-' | b'0'..=b'9' => {
                let start = index;
                if byte == b'-' {
                    index += 1;
                    if !bytes.get(index).is_some_and(u8::is_ascii_digit) {
                        diagnostics.error(
                            "lex-minus",
                            path,
                            Some(line),
                            "unexpected `-` (expected `->`, `-=`, or a negative integer)",
                        );
                        continue;
                    }
                }
                while bytes.get(index).is_some_and(u8::is_ascii_digit) {
                    index += 1;
                }
                let slice = &source[start..index];
                match slice.parse::<i32>() {
                    Ok(value) => tokens.push(Token {
                        kind: TokenKind::Int(value),
                        line,
                    }),
                    Err(error) => diagnostics.error(
                        "lex-int",
                        path,
                        Some(line),
                        format!("invalid integer `{slice}`: {error}"),
                    ),
                }
            }
            b'"' => {
                let start_line = line;
                index += 1;
                let mut text = String::new();
                let mut closed = false;
                while index < source.len() {
                    let rest = &source[index..];
                    let Some(character) = rest.chars().next() else {
                        break;
                    };
                    index += character.len_utf8();
                    match character {
                        '"' => {
                            closed = true;
                            break;
                        }
                        '\n' => {
                            line += 1;
                            text.push('\n');
                        }
                        '\\' => {
                            let Some(escaped) = source[index..].chars().next() else {
                                break;
                            };
                            index += escaped.len_utf8();
                            match escaped {
                                '"' => text.push('"'),
                                '\\' => text.push('\\'),
                                'n' => text.push('\n'),
                                't' => text.push('\t'),
                                other => {
                                    diagnostics.error(
                                        "lex-escape",
                                        path,
                                        Some(line),
                                        format!("unknown string escape `\\{other}`"),
                                    );
                                    text.push(other);
                                }
                            }
                        }
                        other => text.push(other),
                    }
                }
                if !closed {
                    diagnostics.error(
                        "lex-unterminated",
                        path,
                        Some(start_line),
                        "unterminated string literal",
                    );
                }
                tokens.push(Token {
                    kind: TokenKind::String(text),
                    line: start_line,
                });
            }
            b'$' => {
                index += 1;
                let start = index;
                while bytes
                    .get(index)
                    .is_some_and(|candidate| is_ident_char(*candidate) || *candidate == b'.')
                {
                    index += 1;
                }
                if index == start {
                    diagnostics.error(
                        "lex-loc",
                        path,
                        Some(line),
                        "expected localization key after `$`",
                    );
                } else {
                    tokens.push(Token {
                        kind: TokenKind::LocRef(source[start..index].to_string()),
                        line,
                    });
                }
            }
            b'@' => {
                index += 1;
                let start = index;
                while bytes
                    .get(index)
                    .is_some_and(|candidate| is_ident_char(*candidate))
                {
                    index += 1;
                }
                if index == start {
                    diagnostics.error(
                        "lex-label",
                        path,
                        Some(line),
                        "expected label name after `@`",
                    );
                } else {
                    tokens.push(Token {
                        kind: TokenKind::Label(source[start..index].to_string()),
                        line,
                    });
                }
            }
            _ if is_ident_start(byte) => {
                let start = index;
                while bytes
                    .get(index)
                    .is_some_and(|candidate| is_ident_char(*candidate) || *candidate == b'.')
                {
                    index += 1;
                }
                tokens.push(Token {
                    kind: TokenKind::Ident(source[start..index].to_string()),
                    line,
                });
            }
            _ => {
                let character = source[index..].chars().next().unwrap_or('?');
                index += character.len_utf8();
                diagnostics.error(
                    "lex-char",
                    path,
                    Some(line),
                    format!("unexpected character `{character}`"),
                );
            }
        }
    }

    tokens.push(Token {
        kind: TokenKind::Eof,
        line,
    });
    tokens
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_ident_char(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}
