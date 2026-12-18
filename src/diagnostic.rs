//! Source-aware error rendering.
//!
//! Given a byte offset (or span) into the source string, prints a rustc-style
//! diagnostic with file:line:col and a caret pointing at the offending span.

use crate::ast::Span;
use crate::sourcemap::SourceMap;

/// A lightweight "where did this go wrong" pointer. Errors throughout the
/// compiler convert into this to be rendered uniformly.
#[derive(Debug, Clone, Copy)]
pub struct Loc {
    pub start: usize,
    pub end: usize,
}

impl Loc {
    pub fn point(byte: usize) -> Self {
        Self {
            start: byte,
            end: byte + 1,
        }
    }
    pub fn from_span(s: Span) -> Self {
        Self {
            start: s.start,
            end: s.end.max(s.start + 1),
        }
    }
    /// Location at the end of `src`, with the caret on the last source line.
    /// Used for `UnexpectedEof`, which has no byte offset.
    pub fn eof(src: &str) -> Self {
        let end = src.trim_end_matches(['\n', '\r']).len();
        Self::point(end)
    }
}

fn floor_char_boundary(src: &str, byte: usize) -> usize {
    let mut b = byte.min(src.len());
    while !src.is_char_boundary(b) {
        b -= 1;
    }
    b
}

struct Located<'a> {
    line: usize,
    col: usize,
    line_end: usize,
    line_text: &'a str,
}

/// Convert a byte offset into char-based (line_idx_1based, col_idx_1based)
/// plus the line text and end byte offset.
fn locate(src: &str, byte: usize) -> Located<'_> {
    let byte = floor_char_boundary(src, byte);
    let mut line_start = 0;
    let mut line_no = 1;
    for (i, b) in src.bytes().enumerate() {
        if i == byte {
            break;
        }
        if b == b'\n' {
            line_no += 1;
            line_start = i + 1;
        }
    }
    let line_end = src[line_start..]
        .find('\n')
        .map(|p| line_start + p)
        .unwrap_or(src.len());
    let line_text = &src[line_start..line_end];
    // Columns count characters, not bytes, so UTF-8 source before the error
    // does not shift the reported column or caret.
    let col = src[line_start..byte].chars().count() + 1;
    Located {
        line: line_no,
        col,
        line_end,
        line_text,
    }
}

/// Render a diagnostic to a String. `file` is shown in the header, `src`
/// is the full source text for line lookup.
pub fn render(file: &str, src: &str, loc: Loc, message: &str) -> String {
    let start = floor_char_boundary(src, loc.start);
    let Located {
        line,
        col,
        line_end,
        line_text,
    } = locate(src, start);
    let gutter_w = line.to_string().len();
    let pad = " ".repeat(gutter_w);

    // Caret width: span width in chars, clamped to the end of the first line
    // so multiline spans do not emit an oversized caret.
    let clamped_end = floor_char_boundary(src, loc.end.min(line_end).max(start));
    let span_len = if clamped_end > start {
        src[start..clamped_end].chars().count().max(1)
    } else {
        1
    };
    let caret_off = col.saturating_sub(1);
    let caret = format!("{}{}", " ".repeat(caret_off), "^".repeat(span_len));

    format!(
        "error: {msg}\n\
         {pad}--> {file}:{line}:{col}\n\
         {pad} |\n\
         {line:>w$} | {line_text}\n\
         {pad} | {caret}\n",
        msg = message,
        pad = pad,
        file = file,
        line = line,
        col = col,
        line_text = line_text,
        caret = caret,
        w = gutter_w,
    )
}

/// Render a diagnostic whose location uses virtual global offsets from
/// `map`. The span start selects the source file; the span width is remapped
/// locally and clamped to that file's end.
pub fn render_in_map(map: &SourceMap, loc: Loc, message: &str) -> String {
    let Some((file, src, start)) = map.locate(loc.start) else {
        return format!("error: {message}\n  --> <unknown>\n");
    };
    let width = loc.end.saturating_sub(loc.start);
    let end = start.saturating_add(width).min(src.len());
    render(file, src, Loc { start, end }, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_caret_at_correct_column() {
        let src = "(defn main [] -> i32\n  (+ x 1))\n";
        // byte offset of 'x'
        let off = src.find('x').unwrap();
        let out = render("t.rsp", src, Loc::point(off), "undefined variable \"x\"");
        assert!(out.contains("t.rsp:2:6"), "{out}");
        assert!(out.contains("(+ x 1))"), "{out}");
        assert!(out.contains("^"), "{out}");
    }

    #[test]
    fn span_widens_caret() {
        let src = "abc def";
        let loc = Loc { start: 4, end: 7 };
        let out = render("x", src, loc, "bad");
        assert!(out.contains("^^^"), "{out}");
    }

    fn caret_part(out: &str) -> &str {
        out.lines()
            .last()
            .and_then(|line| line.split_once("| "))
            .map(|(_, caret)| caret)
            .unwrap_or("")
    }

    #[test]
    fn utf8_prefix_uses_char_columns_and_caret() {
        let src = r#"(defn main [] -> i32 (println "こんにちは" missing))"#;
        let off = src.find("missing").unwrap();
        let expected_col = src[..off].chars().count() + 1;
        assert!(
            expected_col < off + 1,
            "byte-based columns would differ on this source"
        );

        let out = render(
            "t.rsp",
            src,
            Loc::point(off),
            "undefined variable \"missing\"",
        );
        assert!(out.contains(&format!("t.rsp:1:{expected_col}")), "{out}");
        assert_eq!(
            caret_part(&out),
            format!("{}^", " ".repeat(expected_col - 1)),
            "{out}"
        );
    }

    #[test]
    fn multiline_span_caret_clamps_to_first_line() {
        let src = "abc def\nghi jkl\n";
        let start = src.find("def").unwrap();
        let end = src.find("jkl").unwrap() + 3;
        let out = render("x", src, Loc { start, end }, "bad");
        assert!(out.contains("x:1:5"), "{out}");
        assert_eq!(caret_part(&out), "    ^^^", "{out}");
        assert!(!out.contains("^^^^"), "{out}");
    }

    #[test]
    fn eof_caret_sits_at_end_of_last_line() {
        let src = "line one\nline two\n";
        let out = render("x", src, Loc::eof(src), "unexpected end of input");
        assert!(out.contains("x:2:9"), "{out}");
        assert_eq!(caret_part(&out), "        ^", "{out}");

        let no_newline = "abc";
        let out = render(
            "x",
            no_newline,
            Loc::eof(no_newline),
            "unexpected end of input",
        );
        assert!(out.contains("x:1:4"), "{out}");
        assert_eq!(caret_part(&out), "   ^", "{out}");
    }

    #[test]
    fn render_in_map_uses_imported_file_and_clamps_span_end() {
        let mut map = SourceMap::with_entry("main.rsp", "(import m)\n");
        let mod_src = "(defn bad [] -> i32\n  (+ 1 true))\n";
        let base = map.add("m.rsp", mod_src);
        let off = mod_src.find("true").unwrap();
        let out = render_in_map(
            &map,
            Loc {
                start: base + off,
                end: base + off + 999,
            },
            "type mismatch",
        );
        assert!(out.contains("m.rsp:2:8"), "{out}");
        assert!(out.contains("  (+ 1 true))"), "{out}");
        assert!(out.contains('^'), "{out}");
        assert!(!out.contains("main.rsp"), "{out}");
    }
}
