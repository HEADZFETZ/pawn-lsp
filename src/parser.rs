//! Lightweight symbol extraction. Not a full PAWN grammar: it finds top-level
//! functions, natives, forwards, macros, enums, global variables, includes,
//! and parameters/locals inside function bodies.

use crate::lexer::{is_ident, lex, Kind, Token};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SymKind {
    Function,
    Native,
    Forward,
    Macro,
    Enum,
    EnumMember,
    Variable,
}

#[derive(Clone, Debug)]
pub struct Symbol {
    pub name: String,
    pub kind: SymKind,
    pub detail: String,
    pub doc: Option<String>,
    /// byte range of the name
    pub sel: (usize, usize),
    /// byte range of the whole declaration
    pub full: (usize, usize),
    pub params: Vec<String>,
    /// text before `(` in a signature label
    pub sig_prefix: String,
    pub children: Vec<Symbol>,
}

impl Symbol {
    pub fn callable(&self) -> bool {
        match self.kind {
            SymKind::Function | SymKind::Native | SymKind::Forward => true,
            SymKind::Macro => !self.params.is_empty(),
            _ => false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Local {
    pub name: String,
    pub detail: String,
    pub sel: (usize, usize),
    pub scope_end: usize,
    pub param: bool,
}

#[derive(Clone, Debug)]
pub struct Include {
    pub path: String,
    pub system: bool,
    pub optional: bool,
    pub range: (usize, usize),
}

pub struct Diag {
    pub start: usize,
    pub end: usize,
    pub msg: String,
    pub error: bool,
}

pub struct Parsed {
    pub src: String,
    pub tokens: Vec<Token>,
    pub comments: Vec<(usize, usize)>,
    pub symbols: Vec<Symbol>,
    pub locals: Vec<Local>,
    pub includes: Vec<Include>,
    pub diags: Vec<Diag>,
    lines: Vec<usize>,
}

const NONE: usize = usize::MAX;

impl Parsed {
    pub fn new(src: String) -> Parsed {
        let lexed = lex(&src);
        let mut diags: Vec<Diag> =
            lexed.errors.iter().map(|(s, e, m)| Diag { start: *s, end: *e, msg: m.clone(), error: true }).collect();
        let (m, bracket_diags) = match_brackets(&src, &lexed.tokens);
        diags.extend(bracket_diags);
        let mut p = P {
            src: &src,
            toks: &lexed.tokens,
            comments: &lexed.comments,
            m,
            symbols: vec![],
            locals: vec![],
            includes: vec![],
        };
        p.run();
        let P { symbols, locals, includes, .. } = p;
        let lines = std::iter::once(0).chain(src.match_indices('\n').map(|(i, _)| i + 1)).collect();
        Parsed { src, tokens: lexed.tokens, comments: lexed.comments, symbols, locals, includes, diags, lines }
    }

    /// All symbols including enum members.
    pub fn all_symbols(&self) -> impl Iterator<Item = &Symbol> {
        self.symbols.iter().flat_map(|s| std::iter::once(s).chain(s.children.iter())).filter(|s| !s.name.is_empty())
    }

    /// Innermost local/parameter named `name` visible at `off`.
    pub fn local_at(&self, name: &str, off: usize) -> Option<&Local> {
        self.locals.iter().filter(|l| l.name == name && l.sel.0 <= off && off <= l.scope_end).max_by_key(|l| l.sel.0)
    }

    /// Byte range of the identifier under (or directly before) `off`.
    pub fn ident_at(&self, off: usize) -> Option<(usize, usize)> {
        let i = self.tokens.partition_point(|t| t.end < off);
        let t = self.tokens[i..]
            .iter()
            .take(2)
            .find(|t| t.start <= off && off <= t.end && matches!(t.kind, Kind::Ident | Kind::Directive))?;
        match t.kind {
            Kind::Ident => Some((t.start, t.end)),
            // macro bodies are one token: take the word around the cursor
            Kind::Directive => {
                let b = self.src.as_bytes();
                let s = (t.start..off).rev().take_while(|&k| is_ident(b[k])).last().unwrap_or(off);
                let e = (off..t.end).find(|&k| !is_ident(b[k])).unwrap_or(t.end);
                (s < e && !b[s].is_ascii_digit()).then_some((s, e))
            }
            _ => None,
        }
    }

    /// (line, utf16 column) of byte offset.
    pub fn pos(&self, off: usize) -> (u32, u32) {
        let line = self.lines.partition_point(|&s| s <= off) - 1;
        let col = self.src[self.lines[line]..off].encode_utf16().count();
        (line as u32, col as u32)
    }

    pub fn offset(&self, line: u32, col: u32) -> usize {
        let Some(&ls) = self.lines.get(line as usize) else { return self.src.len() };
        ls + col_offset(&self.src[ls..], col)
    }

    pub fn line_start(&self, off: usize) -> usize {
        self.lines[self.lines.partition_point(|&s| s <= off) - 1]
    }

    pub fn line_len(&self, line: u32) -> u32 {
        let Some(&ls) = self.lines.get(line as usize) else { return 0 };
        let end = self.src[ls..].find('\n').map_or(self.src.len(), |e| ls + e);
        self.src[ls..end].trim_end_matches('\r').encode_utf16().count() as u32
    }
}

/// Byte index of utf-16 column `col` in `line` (text from a line start on); clamps before `\n` or `\r\n`.
pub fn col_offset(line: &str, col: u32) -> usize {
    let mut n = 0;
    for (i, c) in line.char_indices() {
        if n >= col || c == '\n' || (c == '\r' && line[i + 1..].starts_with('\n')) {
            return i;
        }
        n += c.len_utf16() as u32;
    }
    line.len()
}

fn match_brackets(src: &str, toks: &[Token]) -> (Vec<usize>, Vec<Diag>) {
    let b = src.as_bytes();
    let mut m = vec![NONE; toks.len()];
    let mut stack: Vec<usize> = vec![];
    // open brackets at each enclosing #if: every #else/#elseif branch starts from there again
    let mut ifs: Vec<Vec<usize>> = vec![];
    let mut diags = vec![];
    let unclosed = |j: usize| {
        let t = toks[j];
        Diag { start: t.start, end: t.end, msg: format!("unclosed '{}'", &src[t.start..t.end]), error: false }
    };
    for (i, t) in toks.iter().enumerate() {
        if t.kind == Kind::Directive {
            let kw = src[t.start + 1..t.end].trim_start();
            let kw = &kw[..kw.bytes().take_while(u8::is_ascii_alphabetic).count()];
            match kw {
                "if" => ifs.push(stack.clone()),
                "else" | "elseif" => {
                    if let Some(snap) = ifs.last() {
                        // `public a() {` #else `public b() {`: a bracket the branch left open ends at the #else
                        let keep = stack.iter().zip(snap).take_while(|(x, y)| x == y).count();
                        for &j in &stack[keep..] {
                            m[j] = i;
                        }
                        stack = snap.clone();
                    }
                }
                "endif" => {
                    ifs.pop();
                }
                _ => {}
            }
            continue;
        }
        if t.kind != Kind::Punct {
            continue;
        }
        let c = b[t.start];
        let want = match c {
            b'(' | b'[' | b'{' => {
                stack.push(i);
                continue;
            }
            b')' => b'(',
            b']' => b'[',
            b'}' => b'{',
            _ => continue,
        };
        // one stack for all kinds, so `([)]` is reported; the closer still finds its opener below
        match stack.iter().rposition(|&j| b[toks[j].start] == want) {
            Some(p) => {
                diags.extend(stack.drain(p + 1..).map(unclosed));
                let j = stack.pop().unwrap();
                m[i] = j;
                m[j] = i;
            }
            None => diags.push(Diag { start: t.start, end: t.end, msg: format!("unmatched '{}'", c as char), error: false }),
        }
    }
    diags.extend(stack.into_iter().map(unclosed));
    (m, diags)
}

pub fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate(mut s: String, max: usize) -> String {
    if s.len() > max {
        let cut = (0..=max).rev().find(|&k| s.is_char_boundary(k)).unwrap_or(0);
        s.truncate(cut);
        s.push_str(" ...");
    }
    s
}

fn clean_comment(c: &str) -> String {
    if let Some(b) = c.strip_prefix("/*") {
        let b = b.strip_suffix("*/").unwrap_or(b);
        b.lines()
            .map(|l| {
                let l = l.trim();
                l.strip_prefix('*').unwrap_or(l).trim()
            })
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string()
    } else {
        c.trim_start_matches('/').trim().to_string()
    }
}

fn xml_attr<'s>(tag: &'s str, name: &str) -> &'s str {
    tag.split_once(&format!("{name}=\"")).and_then(|(_, r)| r.split('"').next()).unwrap_or("")
}

/// pawndoc XML (`<summary>`, `<param name="x">`, `<b>`, `<c>`, ...) to markdown.
fn pawndoc_to_md(s: &str) -> String {
    let s = s.lines().map(str::trim).collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    let mut see = vec![];
    let mut rest = s.as_str();
    let mut skip_until: Option<&str> = None;
    while let Some(lt) = rest.find('<') {
        let Some(gt) = rest[lt..].find('>') else { break };
        if skip_until.is_none() {
            out.push_str(&rest[..lt]);
        }
        let tag = &rest[lt + 1..lt + gt];
        rest = &rest[lt + gt + 1..];
        let closing = tag.starts_with('/');
        let name = tag.trim_start_matches('/').split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("");
        if let Some(end) = skip_until {
            if closing && name == end {
                skip_until = None;
            }
            continue;
        }
        match (name, closing) {
            ("param", false) => out.push_str(&format!("\n- `{}`: ", xml_attr(tag, "name"))),
            ("returns", false) => out.push_str("\n\n**Returns:** "),
            ("remarks", false) => out.push_str("\n\n"),
            ("li", false) => out.push_str("\n  - "),
            ("p", _) | ("br", _) => out.push('\n'),
            ("c", _) => out.push('`'),
            ("b", _) => out.push_str("**"),
            ("em", _) | ("i", _) => out.push('*'),
            ("paramref", _) => out.push_str(&format!("`{}`", xml_attr(tag, "name"))),
            ("seealso", false) => see.push(format!("`{}`", xml_attr(tag, "name"))),
            ("library", false) if !tag.ends_with('/') => skip_until = Some("library"),
            ("summary", true) => out.push_str("\n\n"),
            _ => {}
        }
    }
    if skip_until.is_none() {
        out.push_str(rest);
    }
    if !see.is_empty() {
        out.push_str(&format!("\n\n**See also:** {}", see.join(", ")));
    }
    let out = out.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&amp;", "&");
    let mut lines: Vec<String> = vec![];
    for l in out.lines().map(collapse) {
        if !(l.trim().is_empty() && lines.last().is_none_or(|p| p.trim().is_empty())) {
            lines.push(l);
        }
    }
    lines.join("\n").trim().to_string()
}

struct P<'a> {
    src: &'a str,
    toks: &'a [Token],
    comments: &'a [(usize, usize)],
    m: Vec<usize>,
    symbols: Vec<Symbol>,
    locals: Vec<Local>,
    includes: Vec<Include>,
}

impl<'a> P<'a> {
    fn text(&self, i: usize) -> &'a str {
        let src = self.src;
        self.toks.get(i).map_or("", |t| &src[t.start..t.end])
    }
    fn is(&self, i: usize, s: &str) -> bool {
        self.toks.get(i).is_some_and(|t| matches!(t.kind, Kind::Punct | Kind::Ident)) && self.text(i) == s
    }
    fn ident(&self, i: usize) -> bool {
        self.toks.get(i).is_some_and(|t| t.kind == Kind::Ident)
    }
    fn tag(&self, i: usize) -> bool {
        self.ident(i) && self.is(i + 1, ":")
    }
    fn is_open(&self, i: usize) -> bool {
        self.is(i, "(") || self.is(i, "[") || self.is(i, "{")
    }
    /// Index after the group opened at `i`.
    fn after(&self, i: usize) -> usize {
        match self.m[i] {
            NONE => self.toks.len(),
            j => j + 1,
        }
    }
    fn end_of(&self, i: usize) -> usize {
        self.toks.get(i).map_or(self.src.len(), |t| t.end)
    }

    fn run(&mut self) {
        let mut i = 0;
        while i < self.toks.len() {
            if self.toks[i].kind == Kind::Directive {
                self.directive(i);
                i += 1;
            } else if self.is(i, "{") {
                i = self.body(i);
            } else if self.ident(i) {
                i = self.decl(i).max(i + 1);
            } else {
                i += 1;
            }
        }
    }

    /// A declaration keyword at the start of a line: it ends the statement before it, whose `;` is optional.
    fn new_decl(&self, i: usize) -> bool {
        const KW: [&str; 7] = ["native", "forward", "stock", "public", "static", "new", "enum"];
        i > 0
            && self.ident(i)
            && KW.contains(&self.text(i))
            && self.src[self.toks[i - 1].end..self.toks[i].start].contains('\n')
    }

    fn skip_stmt(&mut self, mut i: usize) -> usize {
        while i < self.toks.len() {
            if self.new_decl(i) {
                return i;
            }
            if self.is(i, ";") {
                return i + 1;
            }
            if self.is(i, "{") {
                return self.body(i);
            }
            if self.toks[i].kind == Kind::Directive {
                return i;
            }
            i = if self.is_open(i) { self.after(i) } else { i + 1 };
        }
        i
    }

    fn decl(&mut self, start: usize) -> usize {
        let src = self.src;
        let mut i = start;
        let mut words: Vec<(usize, usize)> = vec![];
        while i < self.toks.len() {
            if self.tag(i) {
                i += 2;
            } else if self.ident(i) {
                let t = self.toks[i];
                const SPEC: [&str; 8] = ["new", "static", "const", "stock", "public", "native", "forward", "enum"];
                if let Some(&(ps, pe)) = words.last() {
                    // `new a` + line break + `Foo(x)`: a name ends the declaration at the line end
                    if !SPEC.contains(&&src[ps..pe]) && src[self.toks[i - 1].end..t.start].contains('\n') {
                        break;
                    }
                }
                if self.text(i) == "operator" {
                    let mut j = i + 1;
                    while self.toks.get(j).is_some_and(|t| t.kind == Kind::Punct) && !self.is(j, "(") {
                        j += 1;
                    }
                    words.push((t.start, self.end_of(j - 1)));
                    i = j;
                } else {
                    words.push((t.start, t.end));
                    i += 1;
                }
            } else {
                break;
            }
        }
        if words.is_empty() {
            return self.skip_stmt(i.max(start + 1));
        }
        let kws: Vec<&'a str> = words.iter().map(|w| &src[w.0..w.1]).collect();
        if kws[0] == "enum" {
            return self.enum_decl(start, i, &words);
        }
        if self.is(i, "(") {
            return self.func(start, i, &words, &kws);
        }
        const STORAGE: [&str; 5] = ["new", "static", "const", "stock", "public"];
        if kws.iter().any(|k| STORAGE.contains(k)) {
            let mut j = start;
            while self.ident(j) && STORAGE.contains(&self.text(j)) {
                j += 1;
            }
            if j > start {
                let kw = &src[self.toks[start].start..self.toks[j - 1].end];
                return self.vars(j, None, kw, start);
            }
        }
        self.skip_stmt(i)
    }

    fn func(&mut self, start: usize, open: usize, words: &[(usize, usize)], kws: &[&str]) -> usize {
        let src = self.src;
        let name_w = *words.last().unwrap();
        let specs = &kws[..kws.len() - 1];
        let close = self.m[open];
        if close == NONE {
            return self.toks.len();
        }
        let native = specs.contains(&"native");
        let forward = specs.contains(&"forward");
        let mut j = close + 1;
        // state specifier: `public OnX() <idle>`
        if self.is(j, "<") {
            while j < self.toks.len() && !self.is(j, ">") {
                j += 1;
            }
            j += 1;
        }
        let has_body = self.is(j, "{");
        // `stock Foo(a) return a;`: one statement is a body too (a bare `Macro(x)` line is not a function)
        let stmt_body = !has_body && !native && !forward && !specs.is_empty() && !self.is(j, ";");
        if !has_body && !native && !forward && !stmt_body {
            return self.skip_stmt(j);
        }
        let stmt_end = if stmt_body { Some(self.skip_stmt(j)) } else { None };
        let params = self.params(open, close);
        let prefix = collapse(&src[self.toks[start].start..self.toks[open].start]);
        let ptexts: Vec<String> = params.iter().map(|p| p.0.clone()).collect();
        let full_end = match stmt_end {
            Some(e) => self.end_of(e - 1),
            None if has_body => self.end_of(self.m[j]),
            None => self.end_of(close),
        };
        self.symbols.push(Symbol {
            name: src[name_w.0..name_w.1].to_string(),
            kind: if native {
                SymKind::Native
            } else if forward {
                SymKind::Forward
            } else {
                SymKind::Function
            },
            detail: format!("{}({})", prefix, ptexts.join(", ")),
            doc: self.doc_before(self.toks[start].start),
            sel: name_w,
            full: (self.toks[start].start, full_end),
            params: ptexts,
            sig_prefix: prefix,
            children: vec![],
        });
        if !has_body && stmt_end.is_none() {
            return self.skip_stmt(j);
        }
        for (text, name_i) in params {
            if let Some(ni) = name_i {
                let t = self.toks[ni];
                self.locals.push(Local { name: self.text(ni).into(), detail: text, sel: (t.start, t.end), scope_end: full_end, param: true });
            }
        }
        match stmt_end {
            Some(e) => e,
            None => self.body(j),
        }
    }

    /// Parameter texts and the token index of each parameter's name.
    fn params(&self, open: usize, close: usize) -> Vec<(String, Option<usize>)> {
        let mut out = vec![];
        let mut seg = open + 1;
        let mut i = open + 1;
        while i <= close {
            if i == close || self.is(i, ",") {
                if i > seg {
                    out.push((collapse(&self.src[self.toks[seg].start..self.toks[i - 1].end]), self.param_name(seg, i)));
                }
                seg = i + 1;
                i += 1;
            } else if self.is_open(i) {
                i = self.after(i).min(close);
            } else {
                i += 1;
            }
        }
        out
    }

    fn param_name(&self, mut i: usize, end: usize) -> Option<usize> {
        while i < end {
            if self.is(i, "const") || self.is(i, "&") {
                i += 1;
            } else if self.tag(i) {
                i += 2;
            } else if self.is(i, "{") {
                i = self.after(i).min(end);
                if self.is(i, ":") {
                    i += 1;
                }
            } else {
                return self.ident(i).then_some(i);
            }
        }
        None
    }

    /// Variable list after the storage keywords; `scope` is Some(end) for locals.
    fn vars(&mut self, mut i: usize, scope: Option<usize>, kw: &str, first: usize) -> usize {
        let src = self.src;
        let doc = if scope.is_none() { self.doc_before(self.toks[first].start) } else { None };
        loop {
            while self.is(i, "const") {
                i += 1;
            }
            let seg = i;
            // `Float:x` is a tag, `foreach (new i : Player)` is not
            if self.tag(i) && self.toks[i].end == self.toks[i + 1].start {
                i += 2;
            } else if self.is(i, "{") {
                i = self.after(i);
                if self.is(i, ":") {
                    i += 1;
                }
            }
            if !self.ident(i) {
                break;
            }
            let ni = i;
            i += 1;
            while i < self.toks.len() {
                if self.is_open(i) {
                    i = self.after(i);
                    continue;
                }
                if self.is(i, ",")
                    || self.is(i, ";")
                    || self.is(i, ")")
                    || self.is(i, "}")
                    || self.toks[i].kind == Kind::Directive
                    || self.new_decl(i)
                {
                    break;
                }
                i += 1;
            }
            let t = self.toks[ni];
            let name = src[t.start..t.end].to_string();
            let detail = truncate(format!("{} {}", kw, collapse(&src[self.toks[seg].start..self.end_of(i - 1)])), 120);
            match scope {
                Some(end) => self.locals.push(Local { name, detail, sel: (t.start, t.end), scope_end: end, param: false }),
                None => self.symbols.push(Symbol {
                    name,
                    kind: SymKind::Variable,
                    detail,
                    doc: doc.clone(),
                    sel: (t.start, t.end),
                    full: (self.toks[first].start, self.end_of(i - 1)),
                    params: vec![],
                    sig_prefix: String::new(),
                    children: vec![],
                }),
            }
            if self.is(i, ",") {
                i += 1;
                continue;
            }
            break;
        }
        if self.is(i, ";") {
            i += 1;
        }
        i
    }

    fn enum_decl(&mut self, start: usize, i: usize, words: &[(usize, usize)]) -> usize {
        let src = self.src;
        let name_w = (words.len() > 1).then(|| *words.last().unwrap());
        let mut j = i;
        if self.is(j, "(") {
            j = self.after(j);
        }
        if !self.is(j, "{") {
            return self.skip_stmt(j);
        }
        let close = self.m[j];
        if close == NONE {
            return self.toks.len();
        }
        let ename = name_w.map(|w| src[w.0..w.1].to_string()).unwrap_or_default();
        let mut children = vec![];
        let mut k = j + 1;
        while k < close {
            // `#if defined X` between members
            while k < close && self.toks[k].kind == Kind::Directive {
                k += 1;
            }
            let seg = k;
            while self.tag(k) {
                k += 2;
            }
            let ni = self.ident(k).then_some(k);
            while k < close && !self.is(k, ",") {
                k = if self.is_open(k) { self.after(k).min(close) } else { k + 1 };
            }
            if let Some(ni) = ni {
                let t = self.toks[ni];
                let seg_text = collapse(&src[self.toks[seg].start..self.end_of(k - 1)]);
                children.push(Symbol {
                    name: src[t.start..t.end].to_string(),
                    kind: SymKind::EnumMember,
                    detail: if ename.is_empty() { seg_text } else { format!("{ename}: {seg_text}") },
                    doc: self.doc_before(self.toks[seg].start),
                    sel: (t.start, t.end),
                    full: (self.toks[seg].start, self.end_of(k - 1)),
                    params: vec![],
                    sig_prefix: String::new(),
                    children: vec![],
                });
            }
            k += 1;
        }
        let st = self.toks[start];
        self.symbols.push(Symbol {
            name: ename,
            kind: SymKind::Enum,
            detail: collapse(&src[st.start..self.toks[j].start]),
            doc: self.doc_before(st.start),
            sel: name_w.unwrap_or((st.start, st.end)),
            full: (st.start, self.end_of(close)),
            params: vec![],
            sig_prefix: String::new(),
            children,
        });
        let k = close + 1;
        if self.is(k, ";") {
            k + 1
        } else {
            k
        }
    }

    /// Scan a `{...}` body for directives and local declarations; returns index after it.
    fn body(&mut self, open: usize) -> usize {
        let close = self.m[open];
        let end_i = if close == NONE { self.toks.len() } else { close };
        let outer = self.end_of(close);
        let mut stack = vec![outer];
        let mut i = open + 1;
        while i < end_i {
            if self.toks[i].kind == Kind::Directive {
                self.directive(i);
                i += 1;
            } else if self.is(i, "{") {
                stack.push(self.end_of(self.m[i]));
                i += 1;
            } else if self.is(i, "}") {
                stack.pop();
                i += 1;
            } else if (self.is(i, "new") || self.is(i, "static")) && !self.is(i + 1, ":") {
                let scope = stack.last().copied().unwrap_or(outer);
                let kw = self.text(i);
                i = self.vars(i + 1, Some(scope), kw, i);
            } else {
                i += 1;
            }
        }
        end_i + 1
    }

    fn directive(&mut self, i: usize) {
        let t = self.toks[i];
        let text = &self.src[t.start..t.end];
        let rest = text[1..].trim_start();
        let kw_len = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
        let (kw, rest) = rest.split_at(kw_len);
        match kw {
            "define" => {
                let r = rest.trim_start();
                let nl = r.bytes().take_while(|&b| is_ident(b)).count();
                if nl == 0 {
                    return;
                }
                let name = &r[..nl];
                let after = &r[nl..];
                let params = after
                    .strip_prefix('(')
                    .and_then(|a| a.find(')').map(|e| &a[..e]))
                    .map(|a| a.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
                    .unwrap_or_default();
                let s = t.start + (name.as_ptr() as usize - text.as_ptr() as usize);
                self.symbols.push(Symbol {
                    name: name.to_string(),
                    kind: SymKind::Macro,
                    detail: truncate(collapse(text), 200),
                    doc: self.doc_before(t.start),
                    sel: (s, s + nl),
                    full: (t.start, t.end),
                    params,
                    sig_prefix: name.to_string(),
                    children: vec![],
                });
            }
            "include" | "tryinclude" => {
                let r = rest.trim();
                let (path, system) = if let Some(x) = r.strip_prefix('<') {
                    (x.split('>').next().unwrap_or(""), true)
                } else if let Some(x) = r.strip_prefix('"') {
                    (x.split('"').next().unwrap_or(""), false)
                } else {
                    (r.split_whitespace().next().unwrap_or(""), true)
                };
                if !path.trim().is_empty() {
                    self.includes.push(Include {
                        path: path.trim().to_string(),
                        system,
                        optional: kw == "tryinclude",
                        range: (t.start, t.end),
                    });
                }
            }
            _ => {}
        }
    }

    /// Comment block directly above `off` (on its own lines).
    fn doc_before(&self, off: usize) -> Option<String> {
        let src = self.src;
        let mut k = self.comments.partition_point(|c| c.1 <= off);
        let mut parts = vec![];
        let mut cur = off;
        while k > 0 {
            let (s, e) = self.comments[k - 1];
            let gap = &src[e..cur];
            if !gap.trim().is_empty() || gap.matches('\n').count() > 1 {
                break;
            }
            let ls = src[..s].rfind('\n').map_or(0, |p| p + 1);
            if !src[ls..s].trim().is_empty() {
                break;
            }
            parts.push(clean_comment(&src[s..e]));
            cur = s;
            k -= 1;
            if !src[s..e].starts_with("//") {
                break;
            }
        }
        parts.reverse();
        let mut d = parts.join("\n");
        if d.contains("</") || d.contains("/>") {
            d = pawndoc_to_md(&d);
        }
        (!d.trim().is_empty()).then_some(d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = r#"
#include <a_samp>
#tryinclude "utils.inc"
#define MAX_HOUSES (100)
#define Clamp(%0,%1) ((%0) > (%1) ? (%1) : (%0))

/** Player data */
enum E_PLAYER {
    pName[MAX_PLAYER_NAME],
    Float:pHealth,
    pScore
};

new gPlayer[MAX_PLAYERS][E_PLAYER], Float:gPos[3] = {0.0, 0.0, 0.0};
static const VERSION[] = "1.0";

// Native from plugin
native SomePlugin_Do(const name[], &Float:out, ...);
forward OnTimer(playerid);

/// Adds two numbers.
stock Float:Add(Float:a, Float:b)
{
    new Float:sum = a + b;
    for (new i = 0; i < 3; i++) {
        new tmp = i;
    }
    return sum;
}

public OnTimer(playerid) { SendClientMessage(playerid, -1, "hi"); }

main() {}

CMD:help(playerid, params[]) { return 1; }
Float:operator+(Float:a, b) { return a; }
"#;

    fn find<'a>(p: &'a Parsed, name: &str) -> &'a Symbol {
        p.all_symbols().find(|s| s.name == name).unwrap_or_else(|| panic!("{name} missing"))
    }

    #[test]
    fn symbols() {
        let p = Parsed::new(SRC.into());
        assert!(p.diags.is_empty(), "{:?}", p.diags.iter().map(|d| &d.msg).collect::<Vec<_>>());
        assert_eq!(p.includes.len(), 2);
        assert!(p.includes[0].system && !p.includes[1].system && p.includes[1].optional);
        assert_eq!(find(&p, "MAX_HOUSES").kind, SymKind::Macro);
        assert_eq!(find(&p, "Clamp").params, vec!["%0", "%1"]);
        let e = find(&p, "E_PLAYER");
        assert_eq!(e.kind, SymKind::Enum);
        assert_eq!(e.doc.as_deref(), Some("Player data"));
        assert_eq!(e.children.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["pName", "pHealth", "pScore"]);
        assert_eq!(find(&p, "gPlayer").kind, SymKind::Variable);
        assert_eq!(find(&p, "gPos").detail, "new Float:gPos[3] = {0.0, 0.0, 0.0}");
        assert_eq!(find(&p, "VERSION").kind, SymKind::Variable);
        let n = find(&p, "SomePlugin_Do");
        assert_eq!(n.kind, SymKind::Native);
        assert_eq!(n.params, vec!["const name[]", "&Float:out", "..."]);
        assert_eq!(n.doc.as_deref(), Some("Native from plugin"));
        let add = find(&p, "Add");
        assert_eq!(add.detail, "stock Float:Add(Float:a, Float:b)");
        assert_eq!(add.doc.as_deref(), Some("Adds two numbers."));
        assert_eq!(p.all_symbols().filter(|s| s.name == "OnTimer").count(), 2);
        assert_eq!(find(&p, "main").kind, SymKind::Function);
        assert_eq!(find(&p, "help").detail, "CMD:help(playerid, params[])");
        assert_eq!(find(&p, "operator+").kind, SymKind::Function);
        // nothing from bodies leaks to globals
        assert!(p.all_symbols().all(|s| !["sum", "i", "tmp", "SendClientMessage"].contains(&s.name.as_str())));
    }

    #[test]
    fn locals_and_scopes() {
        let p = Parsed::new(SRC.into());
        let at = |needle: &str| SRC.find(needle).unwrap();
        let ret = at("return sum");
        assert!(p.local_at("sum", ret).is_some());
        assert!(p.local_at("a", ret).is_some());
        assert!(p.local_at("i", ret).is_some()); // for-init scoped to enclosing block (approximation)
        assert!(p.local_at("tmp", ret).is_none());
        assert!(p.local_at("tmp", at("new tmp") + 5).is_some());
        assert!(p.local_at("playerid", at("SendClientMessage")).is_some());
        assert!(p.local_at("sum", at("main()")).is_none());
    }

    #[test]
    fn positions() {
        let p = Parsed::new("ab\näö x\n".into());
        let off = p.src.find('x').unwrap();
        assert_eq!(p.pos(off), (1, 3));
        assert_eq!(p.offset(1, 3), off);
        assert_eq!(p.offset(1, 99), p.src.len() - 1);
        assert_eq!(Parsed::new("ab\r\nc".into()).offset(0, 99), 2);
        assert_eq!(p.line_len(1), 4);
        assert_eq!(p.ident_at(off + 1), Some((off, off + 1)));
        let p = Parsed::new("#define A (MAX_X+1)\nf(b)".into());
        let m = p.src.find("MAX_X").unwrap();
        assert_eq!(p.ident_at(m + 2), Some((m, m + 5)));
        let b = p.src.find('b').unwrap();
        assert_eq!(p.ident_at(b), Some((b, b + 1)));
    }

    /// `PAWN_INCLUDE_DIR=/path/to/include cargo test -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_includes() {
        let dir = std::env::var("PAWN_INCLUDE_DIR").expect("set PAWN_INCLUDE_DIR");
        for e in std::fs::read_dir(dir).unwrap().flatten().filter(|e| e.path().is_file()) {
            let src = String::from_utf8_lossy(&std::fs::read(e.path()).unwrap()).into_owned();
            let p = Parsed::new(src);
            let count = |k: SymKind| p.all_symbols().filter(|s| s.kind == k).count();
            println!(
                "{:?}: natives={} fns={} fwd={} macros={} vars={} diags={:?}",
                e.file_name(),
                count(SymKind::Native),
                count(SymKind::Function),
                count(SymKind::Forward),
                count(SymKind::Macro),
                count(SymKind::Variable),
                p.diags.iter().map(|d| (p.pos(d.start).0 + 1, d.msg.as_str())).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn pawndoc() {
        let d = "<summary>Sends a <b>message</b>.</summary>
<param name=\"color\">The color (<c>RGBA</c>)</param>
<seealso name=\"Foo\"/>
<returns>
  <b><c>1</c></b>: ok.<p/>
  <b><c>0</c></b>: fail.
</returns>
<library>samp</library>";
        assert_eq!(
            pawndoc_to_md(d),
            "Sends a **message**.

- `color`: The color (`RGBA`)

**Returns:** **`1`**: ok.
**`0`**: fail.

**See also:** `Foo`"
        );
    }

    #[test]
    fn bracket_diags() {
        let p = Parsed::new("main() { if (x) {\n}".into());
        assert_eq!(p.diags.len(), 1);
        assert_eq!(p.diags[0].msg, "unclosed '{'");
        let p = Parsed::new("f() { a([)]; }".into());
        assert_eq!(p.diags.iter().map(|d| d.msg.as_str()).collect::<Vec<_>>(), ["unclosed '['", "unmatched ']'"]);
    }

    #[test]
    fn optional_semicolons() {
        let names = |src: &str| Parsed::new(src.into()).all_symbols().map(|s| s.name.clone()).collect::<Vec<_>>();
        assert_eq!(names("native A(x)\nnative B(y)\nstock C() {}"), ["A", "B", "C"]);
        assert_eq!(names("stock Foo(a)\n    return a;\nstock Bar() {}"), ["Foo", "Bar"]);
        assert_eq!(names("public OnX() <idle> { return 1; }\nstock Y() {}"), ["OnX", "Y"]);
        assert_eq!(names("new a\nnew b\nMacro(x)\nstock Z() {}"), ["a", "b", "Z"]);
        let p = Parsed::new("main() {\n    new a = 1\n    new b = 2;\n}".into());
        assert_eq!(p.locals.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        let src = "stock Foo(a)\n    return a;\n";
        assert!(Parsed::new(src.into()).local_at("a", src.find("return a").unwrap() + 7).is_some());
    }

    #[test]
    fn foreach_variable() {
        let src = "main() { foreach (new i : Player) { Kick(i); } }";
        let p = Parsed::new(src.into());
        assert_eq!(p.locals.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["i"]);
        assert!(p.local_at("i", src.find("Kick").unwrap()).is_some());
    }

    #[test]
    fn directives_in_enum() {
        let p = Parsed::new("enum E {\n    A,\n#if defined X\n    B,\n#endif\n    C\n};\n".into());
        let names: Vec<_> = find(&p, "E").children.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["A", "B", "C"]);
    }

    #[test]
    fn braces_split_by_if_else() {
        let src = "#if defined A\npublic foo(a) {\n#else\npublic bar(a) {\n#endif\n    return 1;\n}\nstock After() {}\n";
        let p = Parsed::new(src.into());
        assert!(p.diags.is_empty(), "{:?}", p.diags.iter().map(|d| &d.msg).collect::<Vec<_>>());
        for name in ["foo", "bar", "After"] {
            find(&p, name);
        }
    }
}
