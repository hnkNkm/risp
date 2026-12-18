//! Lexer for Risp.

use crate::ast::Span;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq)]
pub enum Token {
    LParen,
    RParen,
    LBracket,
    RBracket,
    Colon,
    Comma,
    Arrow, // ->
    /// Identifier or keyword. We don't pre-classify keywords here;
    /// the parser decides based on position.
    Ident(String),
    Int(i64, Option<IntSuffix>),
    Float(f64, Option<FloatSuffix>),
    Str(String),
    Bool(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntSuffix {
    I32,
    I64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatSuffix {
    F32,
    F64,
}

#[derive(Debug, Clone)]
pub struct Spanned {
    pub tok: Token,
    pub span: Span,
}

#[derive(Debug, Error)]
pub enum LexError {
    #[error("unexpected character {0:?}")]
    UnexpectedChar(char, usize),
    #[error("unterminated string")]
    UnterminatedString(usize),
    #[error("invalid escape sequence \\{0}")]
    InvalidEscape(char, usize),
    #[error("invalid number literal {0:?}")]
    InvalidNumber(String, usize),
    #[error("type suffix {0:?} does not match literal kind")]
    SuffixMismatch(String, usize),
}

impl LexError {
    pub fn byte(&self) -> usize {
        match self {
            LexError::UnexpectedChar(_, b)
            | LexError::UnterminatedString(b)
            | LexError::InvalidEscape(_, b)
            | LexError::InvalidNumber(_, b)
            | LexError::SuffixMismatch(_, b) => *b,
        }
    }
}

pub fn lex(src: &str) -> Result<Vec<Spanned>, LexError> {
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();

    while i < src.len() {
        let c = src[i..].chars().next().unwrap();

        // whitespace
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // line comment
        if c == ';' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        let start = i;

        match c {
            '(' => {
                out.push(Spanned {
                    tok: Token::LParen,
                    span: Span::new(start, start + 1),
                });
                i += 1;
            }
            ')' => {
                out.push(Spanned {
                    tok: Token::RParen,
                    span: Span::new(start, start + 1),
                });
                i += 1;
            }
            '[' => {
                out.push(Spanned {
                    tok: Token::LBracket,
                    span: Span::new(start, start + 1),
                });
                i += 1;
            }
            ']' => {
                out.push(Spanned {
                    tok: Token::RBracket,
                    span: Span::new(start, start + 1),
                });
                i += 1;
            }
            ':' => {
                out.push(Spanned {
                    tok: Token::Colon,
                    span: Span::new(start, start + 1),
                });
                i += 1;
            }
            ',' => {
                out.push(Spanned {
                    tok: Token::Comma,
                    span: Span::new(start, start + 1),
                });
                i += 1;
            }
            '"' => {
                let (s, end) = lex_string(src, i)?;
                out.push(Spanned {
                    tok: Token::Str(s),
                    span: Span::new(start, end),
                });
                i = end;
            }
            // '-' could be arrow, negative number, or identifier-start
            '-' if i + 1 < bytes.len() && bytes[i + 1] == b'>' => {
                out.push(Spanned {
                    tok: Token::Arrow,
                    span: Span::new(start, start + 2),
                });
                i += 2;
            }
            '-' if i + 1 < bytes.len() && (bytes[i + 1] as char).is_ascii_digit() => {
                let (tok, end) = lex_number(bytes, i)?;
                out.push(Spanned {
                    tok,
                    span: Span::new(start, end),
                });
                i = end;
            }
            c if c.is_ascii_digit() => {
                let (tok, end) = lex_number(bytes, i)?;
                out.push(Spanned {
                    tok,
                    span: Span::new(start, end),
                });
                i = end;
            }
            c if is_ident_start(c) => {
                let (tok, end) = lex_ident(bytes, i);
                out.push(Spanned {
                    tok,
                    span: Span::new(start, end),
                });
                i = end;
            }
            _ => return Err(LexError::UnexpectedChar(c, i)),
        }
    }

    Ok(out)
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic()
        || matches!(
            c,
            '_' | '+' | '-' | '*' | '/' | '<' | '>' | '=' | '!' | '?' | '%'
        )
}

fn is_ident_continue(c: char) -> bool {
    // `/` is included via `is_ident_start`, so qualified names like `math/add`
    // lex as a single Ident.
    is_ident_start(c) || c.is_ascii_digit()
}

fn lex_ident(bytes: &[u8], start: usize) -> (Token, usize) {
    let mut i = start;
    while i < bytes.len() && is_ident_continue(bytes[i] as char) {
        i += 1;
    }
    let s = std::str::from_utf8(&bytes[start..i]).unwrap().to_string();
    let tok = match s.as_str() {
        "true" => Token::Bool(true),
        "false" => Token::Bool(false),
        _ => Token::Ident(s),
    };
    (tok, i)
}

fn lex_number(bytes: &[u8], start: usize) -> Result<(Token, usize), LexError> {
    let mut i = start;
    if bytes[i] == b'-' {
        i += 1;
    }
    while i < bytes.len() && (bytes[i] as char).is_ascii_digit() {
        i += 1;
    }
    let mut had_frac = false;
    if i < bytes.len()
        && bytes[i] == b'.'
        && i + 1 < bytes.len()
        && (bytes[i + 1] as char).is_ascii_digit()
    {
        had_frac = true;
        i += 1;
        while i < bytes.len() && (bytes[i] as char).is_ascii_digit() {
            i += 1;
        }
    }

    let num_end = i;
    // optional suffix: i32, i64, f32, f64. A suffix must match the literal
    // kind: a float may not take an int suffix (e.g. `12.5i32`) and an int
    // may not take a float suffix (e.g. `5f32`).
    let mut suffix_int: Option<IntSuffix> = None;
    let mut suffix_float: Option<FloatSuffix> = None;
    if i + 3 <= bytes.len() {
        let suffix_pos = i;
        let s = std::str::from_utf8(&bytes[i..i + 3]).unwrap_or("");
        match s {
            "i32" => {
                if had_frac {
                    return Err(LexError::SuffixMismatch("i32".into(), suffix_pos));
                }
                suffix_int = Some(IntSuffix::I32);
                i += 3;
            }
            "i64" => {
                if had_frac {
                    return Err(LexError::SuffixMismatch("i64".into(), suffix_pos));
                }
                suffix_int = Some(IntSuffix::I64);
                i += 3;
            }
            "f32" => {
                if !had_frac {
                    return Err(LexError::SuffixMismatch("f32".into(), suffix_pos));
                }
                suffix_float = Some(FloatSuffix::F32);
                i += 3;
            }
            "f64" => {
                if !had_frac {
                    return Err(LexError::SuffixMismatch("f64".into(), suffix_pos));
                }
                suffix_float = Some(FloatSuffix::F64);
                i += 3;
            }
            _ => {}
        }
    }

    let raw = std::str::from_utf8(&bytes[start..num_end]).unwrap();

    if had_frac {
        let v: f64 = raw
            .parse()
            .map_err(|_| LexError::InvalidNumber(raw.to_string(), start))?;
        Ok((Token::Float(v, suffix_float), i))
    } else {
        let v: i64 = raw
            .parse()
            .map_err(|_| LexError::InvalidNumber(raw.to_string(), start))?;
        Ok((Token::Int(v, suffix_int), i))
    }
}

fn lex_string(src: &str, start: usize) -> Result<(String, usize), LexError> {
    debug_assert_eq!(&src[start..start + 1], "\"");
    let mut i = start + 1;
    let mut out = String::new();
    while i < src.len() {
        let c = src[i..].chars().next().unwrap();
        match c {
            '"' => return Ok((out, i + 1)),
            '\\' => {
                if i + 1 >= src.len() {
                    return Err(LexError::UnterminatedString(start));
                }
                let esc = src[i + 1..].chars().next().unwrap();
                let ch = match esc {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    '\\' => '\\',
                    '"' => '"',
                    other => return Err(LexError::InvalidEscape(other, i)),
                };
                out.push(ch);
                i += 1 + esc.len_utf8();
            }
            c => {
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
    Err(LexError::UnterminatedString(start))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lex_basic() {
        let src = "(defn add [x: i32, y: i32] -> i32 (+ x y))";
        let toks = lex(src).unwrap();
        assert!(toks.len() > 5);
    }

    #[test]
    fn lex_string_with_escape() {
        let src = r#""hello\nworld""#;
        let toks = lex(src).unwrap();
        match &toks[0].tok {
            Token::Str(s) => assert_eq!(s, "hello\nworld"),
            _ => panic!("expected string"),
        }
    }

    #[test]
    fn lex_numbers() {
        let toks = lex("42 -7 3.14 2i64 1.5f32").unwrap();
        assert!(matches!(toks[0].tok, Token::Int(42, None)));
        assert!(matches!(toks[1].tok, Token::Int(-7, None)));
        assert!(matches!(toks[2].tok, Token::Float(_, None)));
        assert!(matches!(toks[3].tok, Token::Int(2, Some(IntSuffix::I64))));
        assert!(matches!(
            toks[4].tok,
            Token::Float(_, Some(FloatSuffix::F32))
        ));
    }

    #[test]
    fn lex_utf8_string_literal() {
        let src = "\"こんにちは\"";
        let toks = lex(src).unwrap();
        assert_eq!(toks.len(), 1);
        match &toks[0].tok {
            Token::Str(s) => assert_eq!(s, "こんにちは"),
            other => panic!("expected string, got {other:?}"),
        }
        assert_eq!(toks[0].span, Span::new(0, src.len()));
    }

    #[test]
    fn lex_utf8_string_followed_by_token() {
        let src = "\"あ\" x";
        let toks = lex(src).unwrap();
        assert_eq!(toks.len(), 2);
        assert!(matches!(&toks[0].tok, Token::Str(s) if s == "あ"));
        assert!(matches!(&toks[1].tok, Token::Ident(id) if id == "x"));
        assert_eq!(toks[1].span, Span::new(6, 7));
    }

    #[test]
    fn lex_mixed_utf8_and_escapes() {
        let src = r#""日本語\n\t\r\\\"ok""#;
        let toks = lex(src).unwrap();
        match &toks[0].tok {
            Token::Str(s) => assert_eq!(s, "日本語\n\t\r\\\"ok"),
            other => panic!("expected string, got {other:?}"),
        }
        assert_eq!(toks[0].span, Span::new(0, src.len()));
    }

    #[test]
    fn nul_escape_is_rejected() {
        let src = "\"a\\0b\"";
        let e = lex(src).unwrap_err();
        match e {
            LexError::InvalidEscape(c, b) => {
                assert_eq!(c, '0');
                assert_eq!(b, src.find('\\').unwrap());
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn stray_multibyte_char_reports_actual_char_and_byte_offset() {
        let src = "(def é";
        let e = lex(src).unwrap_err();
        match e {
            LexError::UnexpectedChar(c, b) => {
                assert_eq!(c, 'é');
                assert_eq!(b, src.find('é').unwrap());
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn unterminated_string_reports_start_offset() {
        let e = lex("\"abc").unwrap_err();
        assert!(matches!(&e, LexError::UnterminatedString(0)), "{e:?}");
        assert_eq!(e.byte(), 0);

        let e = lex("\"あ\\").unwrap_err();
        assert!(matches!(&e, LexError::UnterminatedString(0)), "{e:?}");
        assert_eq!(e.byte(), 0);
    }

    #[test]
    fn invalid_escape_reports_backslash_offset() {
        let src = "\"あ\\q\"";
        let e = lex(src).unwrap_err();
        match e {
            LexError::InvalidEscape(c, b) => {
                assert_eq!(c, 'q');
                assert_eq!(b, src.find('\\').unwrap());
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn float_with_int_suffix_is_error() {
        let e = lex("12.5i32").unwrap_err();
        assert!(matches!(e, LexError::SuffixMismatch(_, _)), "{e:?}");
        assert_eq!(e.byte(), 4);

        let e = lex("-3.0i64").unwrap_err();
        assert!(matches!(e, LexError::SuffixMismatch(_, _)), "{e:?}");
        assert_eq!(e.byte(), 4);
    }

    #[test]
    fn int_with_float_suffix_is_error() {
        let e = lex("5f32").unwrap_err();
        assert!(matches!(e, LexError::SuffixMismatch(_, _)), "{e:?}");
        assert_eq!(e.byte(), 1);

        let e = lex("42f64").unwrap_err();
        assert!(matches!(e, LexError::SuffixMismatch(_, _)), "{e:?}");
        assert_eq!(e.byte(), 2);
    }

    #[test]
    fn matched_suffixes_still_lex() {
        let toks = lex("7.0f64 9.5f32 12i64 -3i32").unwrap();
        assert!(matches!(
            toks[0].tok,
            Token::Float(_, Some(FloatSuffix::F64))
        ));
        assert!(matches!(
            toks[1].tok,
            Token::Float(_, Some(FloatSuffix::F32))
        ));
        assert!(matches!(toks[2].tok, Token::Int(12, Some(IntSuffix::I64))));
        assert!(matches!(toks[3].tok, Token::Int(-3, Some(IntSuffix::I32))));
    }

    #[test]
    fn lex_comment() {
        let toks = lex("; this is a comment\n42").unwrap();
        assert_eq!(toks.len(), 1);
    }

    #[test]
    fn lex_qualified_ident() {
        let toks = lex("math/add").unwrap();
        assert_eq!(toks.len(), 1);
        match &toks[0].tok {
            Token::Ident(s) => assert_eq!(s, "math/add"),
            other => panic!("expected Ident, got {other:?}"),
        }
    }
}
