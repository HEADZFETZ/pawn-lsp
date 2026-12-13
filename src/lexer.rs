//! Tokenizer for PAWN source. Comments are kept apart (for doc comments),
//! preprocessor lines become a single `Directive` token.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Ident,
    Number,
    Str,
    Char,
    Punct,
    Directive,
}

#[derive(Clone, Copy, Debug)]
pub struct Token {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
}

pub struct Lexed {
    pub tokens: Vec<Token>,
    pub comments: Vec<(usize, usize)>,
    pub errors: Vec<(usize, usize, String)>,
}

pub fn is_ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'@'
}

pub fn lex(src: &str) -> Lexed {
    let b = src.as_bytes();
    let n = b.len();
    let mut out = Lexed { tokens: vec![], comments: vec![], errors: vec![] };
    // a UTF-8 BOM must not hide a directive on the first line
    let mut i = if src.starts_with('\u{feff}') { 3 } else { 0 };
    let mut line_start = true;
    while i < n {
        let c = b[i];
        if c == b'\n' {
            line_start = true;
            i += 1;
            continue;
        }
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < n && b[i] != b'\n' {
                i += 1;
            }
            let end = if i > start && b[i - 1] == b'\r' { i - 1 } else { i };
            out.comments.push((start, end));
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            match src[i + 2..].find("*/") {
                Some(p) => i += 2 + p + 2,
                None => {
                    i = n;
                    out.errors.push((start, start + 2, "unterminated comment".into()));
                }
            }
            out.comments.push((start, i));
            continue;
        }
        let at_line_start = line_start;
        line_start = false;
        // raw string `\"C:\dir\"` (also `!\"..."` / `\!"..."`): backslashes inside are plain text
        let pre = b[i..].iter().take(2).take_while(|&&x| x == b'\\' || x == b'!').count();
        let raw = b[i..i + pre].contains(&b'\\') && b.get(i + pre) == Some(&b'"');
        let kind = if c == b'#' && at_line_start {
            let mut in_str = false;
            while i < n && b[i] != b'\n' {
                match b[i] {
                    b'\\' if b.get(i + 1) == Some(&b'\n') => i += 2,
                    b'\\' if b.get(i + 1) == Some(&b'\r') && b.get(i + 2) == Some(&b'\n') => i += 3,
                    b'\\' if in_str => i += 2,
                    b'"' => {
                        in_str = !in_str;
                        i += 1
                    }
                    // a comment inside a directive does not end it
                    b'/' if !in_str && b.get(i + 1) == Some(&b'*') => {
                        let s = i;
                        match src[i + 2..].find("*/") {
                            Some(p) => i += 2 + p + 2,
                            None => {
                                i = n;
                                out.errors.push((s, s + 2, "unterminated comment".into()));
                            }
                        }
                        out.comments.push((s, i));
                    }
                    b'/' if !in_str && b.get(i + 1) == Some(&b'/') => {
                        let e = src[i..].find('\n').map_or(n, |p| i + p);
                        let body = src[i..e].trim_end_matches('\r');
                        if !body.ends_with('\\') {
                            break;
                        }
                        // `// x \` continues the directive on the next line
                        out.comments.push((i, i + body.len()));
                        i = e + 1;
                    }
                    _ => i += 1,
                }
            }
            i = i.min(n);
            Kind::Directive
        } else if c == b'"' || c == b'\'' || raw {
            let q = if raw { b'"' } else { c };
            i += if raw { pre + 1 } else { 1 };
            let mut closed = false;
            while i < n {
                match b[i] {
                    b'\\' if !raw && b.get(i + 1) == Some(&b'\r') => i += 3,
                    b'\\' if !raw => i += 2,
                    b'\n' => break,
                    x if x == q => {
                        i += 1;
                        closed = true;
                        break;
                    }
                    _ => i += 1,
                }
            }
            i = i.min(n);
            if !closed {
                let what = if q == b'"' { "string" } else { "character literal" };
                out.errors.push((start, i, format!("unterminated {what}")));
            }
            if q == b'"' { Kind::Str } else { Kind::Char }
        } else if c.is_ascii_digit() {
            while i < n
                && (is_ident(b[i])
                    || (b[i] == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit))
                    || (matches!(b[i], b'-' | b'+') && matches!(b[i - 1], b'e' | b'E') && src[start..i].contains('.')))
            {
                i += 1;
            }
            Kind::Number
        } else if is_ident(c) {
            while i < n && is_ident(b[i]) {
                i += 1;
            }
            Kind::Ident
        } else if c >= 0x80 {
            // non-ASCII outside strings/comments: not valid PAWN, skip the whole char
            i += 1;
            while i < n && (b[i] & 0xC0) == 0x80 {
                i += 1;
            }
            continue;
        } else {
            i += 1;
            Kind::Punct
        };
        let mut end = i;
        while end > start && b[end - 1].is_ascii_whitespace() {
            end -= 1;
        }
        out.tokens.push(Token { kind, start, end });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<(Kind, &str)> {
        lex(src).tokens.iter().map(|t| (t.kind, &src[t.start..t.end])).collect()
    }

    #[test]
    fn basics() {
        let src = "#include <a_samp> // c\nnew Float:x = 1.5e-3;\n/* b */ printf(\"a\\\"b\", 'c');";
        let l = lex(src);
        assert_eq!(l.comments.len(), 2);
        assert!(l.errors.is_empty());
        assert_eq!(
            kinds(src),
            vec![
                (Kind::Directive, "#include <a_samp>"),
                (Kind::Ident, "new"),
                (Kind::Ident, "Float"),
                (Kind::Punct, ":"),
                (Kind::Ident, "x"),
                (Kind::Punct, "="),
                (Kind::Number, "1.5e-3"),
                (Kind::Punct, ";"),
                (Kind::Ident, "printf"),
                (Kind::Punct, "("),
                (Kind::Str, "\"a\\\"b\""),
                (Kind::Punct, ","),
                (Kind::Char, "'c'"),
                (Kind::Punct, ")"),
                (Kind::Punct, ";"),
            ]
        );
    }

    #[test]
    fn continued_define_and_errors() {
        let src = "#define A(%0) \\\n  (%0 + 1)\nx \"open\n/* never";
        let l = lex(src);
        assert_eq!(&src[l.tokens[0].start..l.tokens[0].end], "#define A(%0) \\\n  (%0 + 1)");
        assert_eq!(l.errors.len(), 2);
    }

    #[test]
    fn comments_inside_define() {
        let src = "#define FOO(%0) \\\n    bar(%0); /* x */ \\\n    baz(%0) // y \\\n    + 1 // z\nstock Real() {}";
        let l = lex(src);
        assert_eq!(&src[l.tokens[0].start..l.tokens[0].end], &src[..src.find(" // z").unwrap()]);
        assert_eq!(l.comments.len(), 3);
        assert_eq!(kinds(src)[1], (Kind::Ident, "stock"));
    }

    #[test]
    fn raw_strings() {
        let src = r#"p(\"C:\samp\", !\"a\", "b\"c");"#;
        assert!(lex(src).errors.is_empty());
        let strs: Vec<_> = kinds(src).into_iter().filter(|k| k.0 == Kind::Str).map(|k| k.1).collect();
        assert_eq!(strs, [r#"\"C:\samp\""#, r#"!\"a\""#, r#""b\"c""#]);
    }

    #[test]
    fn bom() {
        assert_eq!(kinds("\u{feff}#include <a_samp>\n"), vec![(Kind::Directive, "#include <a_samp>")]);
    }
}
