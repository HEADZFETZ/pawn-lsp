mod compiler;
mod lexer;
mod parser;

use compiler::{CDiag, CompilerCfg};
use crossbeam_channel::{select, unbounded, Sender};
use lsp_server::{Connection, ErrorCode, Message, Notification, Request, Response};
use lsp_types::notification::{
    DidChangeTextDocument, DidCloseTextDocument, DidOpenTextDocument, DidSaveTextDocument, Notification as _,
    PublishDiagnostics, ShowMessage,
};
use lsp_types::request::{
    Completion, DocumentHighlightRequest, DocumentSymbolRequest, FoldingRangeRequest, GotoDefinition, HoverRequest, InlayHintRequest, PrepareRenameRequest, References, Rename, Request as _,
    SemanticTokensFullDeltaRequest, SemanticTokensFullRequest, SignatureHelpRequest, WorkspaceSymbolRequest,
};
use lsp_types::*;
use parser::{Parsed, SymKind, Symbol};
use serde::Deserialize;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::path::{Component, Path, PathBuf};
use std::process::Child;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::SystemTime;

type Result<T> = std::result::Result<T, Box<dyn Error + Sync + Send>>;

const KEYWORDS: &[&str] = &[
    "assert", "break", "case", "char", "const", "continue", "default", "defined", "do", "else", "enum", "exit",
    "for", "forward", "goto", "if", "native", "new", "operator", "public", "return", "sizeof", "sleep", "state",
    "static", "stock", "switch", "tagof", "while", "true", "false", "Float", "bool",
];
/// Semantic token legend; indices are used in `semantic_tokens`.
const TOKEN_TYPES: [SemanticTokenType; 6] = [
    SemanticTokenType::FUNCTION,
    SemanticTokenType::MACRO,
    SemanticTokenType::ENUM_MEMBER,
    SemanticTokenType::TYPE,
    SemanticTokenType::VARIABLE,
    SemanticTokenType::PARAMETER,
];
const T_FUNCTION: u32 = 0;
const T_MACRO: u32 = 1;
const T_ENUM_MEMBER: u32 = 2;
const T_TYPE: u32 = 3;
const T_VARIABLE: u32 = 4;
const T_PARAMETER: u32 = 5;
/// bit 0: natives
const M_DEFAULT_LIBRARY: u32 = 1;
/// above this many tokens a document gets the reduced set (see `token_data`)
const MAX_FULL_TOKENS: usize = 50_000;

const DIRECTIVES: &[&str] = &[
    "include", "tryinclude", "define", "undef", "if", "elseif", "else", "endif", "endinput", "error", "warning",
    "pragma", "assert", "emit", "line", "section",
];

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Config {
    include_paths: Vec<String>,
    compiler: Option<CompilerCfg>,
    /// gamemode that includes everything; detected when unset
    main_file: Option<String>,
}

/// Main scripts of the project, so a module sees what the gamemode around it declares.
fn find_mains(root: &Path, cfg: &Config) -> Vec<PathBuf> {
    let json = |f: &str| std::fs::read(root.join(f)).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    // open.mp / SA-MP name scripts without folder and extension: "nova_network 1"
    let gamemode = |name: &str| root.join("gamemodes").join(name.split_whitespace().next().unwrap_or("")).with_extension("pwn");
    // `compiler.main` only stands in for an unset `mainFile`; it stays the compile target either way
    let mut mains: Vec<PathBuf> =
        cfg.main_file.as_ref().or(cfg.compiler.as_ref().and_then(|c| c.main.as_ref())).map(|m| root.join(m)).into_iter().collect();
    if mains.is_empty() {
        if let Some(list) = json("config.json").and_then(|c| c["pawn"]["main_scripts"].as_array().cloned()) {
            mains.extend(list.iter().filter_map(|v| v.as_str()).map(gamemode));
        }
    }
    if mains.is_empty() {
        let cfg_text = std::fs::read(root.join("server.cfg")).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        mains.extend(cfg_text.lines().filter_map(|l| l.trim().strip_prefix("gamemode0")).map(gamemode));
    }
    if mains.is_empty() {
        mains.extend(json("pawn.json").and_then(|p| p["entry"].as_str().map(|e| root.join(e))));
    }
    mains.into_iter().filter(|p| p.is_file()).map(|p| normalize(&p)).collect()
}

struct Doc {
    path: PathBuf,
    uri: Url,
    p: Parsed,
}

struct Server<'a> {
    conn: &'a Connection,
    root: Option<PathBuf>,
    include_paths: Vec<PathBuf>,
    lib_dirs: Vec<PathBuf>,
    compiler: Option<CompilerCfg>,
    mains: Vec<PathBuf>,
    open: HashMap<String, Rc<Doc>>,
    disk: RefCell<HashMap<String, (SystemTime, Rc<Doc>)>>,
    /// (dir, include, system) -> file; cleared on open/save so new files are found
    resolved: RefCell<HashMap<(PathBuf, String, bool), Option<PathBuf>>>,
    cdiags: HashMap<String, (PathBuf, Vec<CDiag>)>,
    /// last semantic tokens sent per document, for delta requests
    tokens: HashMap<String, (String, Vec<SemanticToken>)>,
    token_gen: u64,
    /// compiler runs in a thread (big gamemodes take tens of seconds); only the newest run counts
    compile_tx: Sender<(u64, Vec<CDiag>)>,
    compile_gen: u64,
    /// compile in progress: killed by a newer save and on exit
    running: Option<(Arc<Mutex<Child>>, JoinHandle<()>)>,
}

/// Map key for a path; Windows paths are case-insensitive.
fn key(p: &Path) -> String {
    let s = p.to_string_lossy();
    if cfg!(windows) {
        s.replace('/', "\\").to_lowercase()
    } else {
        s.into_owned()
    }
}

fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

fn path_of(uri: &Url) -> PathBuf {
    uri.to_file_path().map(|p| normalize(&p)).unwrap_or_else(|_| PathBuf::from(uri.as_str()))
}

/// Byte offset of an LSP position (utf-16 column) in `text`; clamps to line and text end.
fn offset_in(text: &str, pos: Position) -> usize {
    let mut start = 0;
    for _ in 0..pos.line {
        match text[start..].find('\n') {
            Some(i) => start += i + 1,
            None => return text.len(),
        }
    }
    start + parser::col_offset(&text[start..], pos.character)
}

/// Name in a parameter text: `const &Float:pos[3] = 0` -> `pos`; None for `...`.
fn param_name(text: &str) -> Option<&str> {
    let mut t = text.trim();
    loop {
        if let Some(r) = t.strip_prefix("const ").or_else(|| t.strip_prefix('&')) {
            t = r.trim_start();
        } else if t.starts_with('{') {
            t = t[t.find('}')? + 1..].trim_start().strip_prefix(':')?.trim_start();
        } else {
            let n = t.bytes().take_while(|&b| lexer::is_ident(b)).count();
            match t[n..].strip_prefix(':') {
                Some(r) if n > 0 => t = r.trim_start(),
                _ => return (n > 0).then(|| &t[..n]),
            }
        }
    }
}

/// Whole-word `name` inside preprocessor lines (macro bodies, `#if defined`), not in `#include` paths.
fn directive_words(p: &Parsed, name: &str) -> Vec<(usize, usize)> {
    let b = p.src.as_bytes();
    let mut out = vec![];
    for t in p.tokens.iter().filter(|t| t.kind == lexer::Kind::Directive) {
        let text = &p.src[t.start..t.end];
        if text[1..].trim_start().starts_with("include") || text[1..].trim_start().starts_with("tryinclude") {
            continue;
        }
        // `#define LABEL "Helper"`: text in quotes is not a use of the name
        let tb = text.as_bytes();
        let quotes: Vec<usize> = (0..tb.len()).filter(|&k| tb[k] == b'"' && (k == 0 || tb[k - 1] != b'\\')).collect();
        let quoted = |k: usize| quotes.iter().filter(|&&q| q < k).count() % 2 == 1;
        for (i, _) in text.match_indices(name) {
            let (s, e) = (t.start + i, t.start + i + name.len());
            if !quoted(i) && !lexer::is_ident(b[s - 1]) && !b.get(e).is_some_and(|&c| lexer::is_ident(c)) {
                out.push((s, e));
            }
        }
    }
    out
}

/// Occurrences of `name` in one file: of the local declared at `local`, or of the global (not shadowed).
fn refs_in(p: &Parsed, name: &str, local: Option<(usize, usize)>) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = p
        .tokens
        .iter()
        .filter(|t| t.kind == lexer::Kind::Ident && &p.src[t.start..t.end] == name)
        .filter(|t| p.local_at(name, t.start).map(|l| l.sel) == local)
        .map(|t| (t.start, t.end))
        .collect();
    if local.is_none() {
        // macro names live inside directive tokens
        out.extend(p.all_symbols().filter(|s| s.kind == SymKind::Macro && s.name == name).map(|s| s.sel));
    }
    out
}

/// Token `i` is followed by the `:` of a `case A, B:` label or of `c ? x : y`, not by a tag colon.
fn case_or_ternary(p: &Parsed, i: usize) -> bool {
    p.tokens[..i]
        .iter()
        .rev()
        .take(64)
        .map(|t| &p.src[t.start..t.end])
        .take_while(|s| !matches!(*s, ";" | "{" | "}"))
        .any(|s| s == "case" || s == "?")
}

/// Single edit turning `old` into `new` (common prefix and suffix kept); offsets count integers.
fn token_edit(old: &[SemanticToken], new: &[SemanticToken]) -> SemanticTokensEdit {
    let pre = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let max_suf = old.len().min(new.len()) - pre;
    let suf = old.iter().rev().zip(new.iter().rev()).take(max_suf).take_while(|(a, b)| a == b).count();
    SemanticTokensEdit {
        start: (pre * 5) as u32,
        delete_count: ((old.len() - pre - suf) * 5) as u32,
        data: Some(new[pre..new.len() - suf].to_vec()),
    }
}

/// One `didChange` content change: a range edit, or the whole text when `range` is None.
fn apply_change(text: &mut String, range: Option<Range>, new: &str) {
    match range {
        Some(r) => {
            let s = offset_in(text, r.start);
            let e = offset_in(text, r.end).max(s);
            text.replace_range(s..e, new);
        }
        None => *text = new.to_string(),
    }
}

fn range(p: &Parsed, (s, e): (usize, usize)) -> Range {
    let (a, b) = (p.pos(s), p.pos(e));
    Range::new(Position::new(a.0, a.1), Position::new(b.0, b.1))
}

fn markdown(value: String) -> MarkupContent {
    MarkupContent { kind: MarkupKind::Markdown, value }
}

/// `typed` chars appear in `label` in order, ignoring case (looser than any client fuzzy matcher).
fn fuzzy_match(label: &str, typed: &str) -> bool {
    let mut l = label.bytes().map(|b| b.to_ascii_lowercase());
    typed.bytes().all(|t| l.any(|c| c == t.to_ascii_lowercase()))
}

fn completion_kind(k: SymKind) -> CompletionItemKind {
    match k {
        SymKind::Function | SymKind::Native | SymKind::Forward => CompletionItemKind::FUNCTION,
        SymKind::Macro => CompletionItemKind::CONSTANT,
        SymKind::Enum => CompletionItemKind::ENUM,
        SymKind::EnumMember => CompletionItemKind::ENUM_MEMBER,
        SymKind::Variable => CompletionItemKind::VARIABLE,
    }
}

fn symbol_kind(k: SymKind) -> SymbolKind {
    match k {
        SymKind::Function | SymKind::Native | SymKind::Forward => SymbolKind::FUNCTION,
        SymKind::Macro => SymbolKind::CONSTANT,
        SymKind::Enum => SymbolKind::ENUM,
        SymKind::EnumMember => SymbolKind::ENUM_MEMBER,
        SymKind::Variable => SymbolKind::VARIABLE,
    }
}

impl<'a> Server<'a> {
    fn new(conn: &'a Connection, init: InitializeParams, compile_tx: Sender<(u64, Vec<CDiag>)>) -> Self {
        #[allow(deprecated)]
        let root = init
            .workspace_folders
            .as_ref()
            .and_then(|f| f.first())
            .map(|f| f.uri.clone())
            .or(init.root_uri)
            .and_then(|u| u.to_file_path().ok());
        let cfg: Config =
            init.initialization_options.and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
        let mut include_paths: Vec<PathBuf> = cfg
            .include_paths
            .iter()
            .map(|p| match &root {
                Some(r) => r.join(p),
                None => PathBuf::from(p),
            })
            .collect();
        if let Some(r) = &root {
            for d in ["include", "pawno/include", "qawno/include"] {
                include_paths.push(r.join(d));
            }
            // sampctl packages
            if let Ok(rd) = std::fs::read_dir(r.join("dependencies")) {
                for e in rd.flatten() {
                    include_paths.push(e.path());
                    include_paths.push(e.path().join("include"));
                }
            }
        }
        include_paths.retain(|p| p.is_dir());
        // vendored code that a rename must not touch: include paths outside the project, compiler and sampctl folders
        let mut lib_dirs: Vec<PathBuf> =
            include_paths.iter().filter(|p| root.as_ref().is_none_or(|r| !p.starts_with(r))).cloned().collect();
        if let Some(r) = &root {
            lib_dirs.extend(["pawno", "qawno", "dependencies"].map(|d| r.join(d)));
        }
        let mains = root.as_ref().map(|r| find_mains(r, &cfg)).unwrap_or_default();
        let compiler = cfg.compiler.map(|mut c| {
            // "pawno/pawncc.exe" is relative to the project; a bare "pawncc" is looked up in PATH
            if let Some(r) = root.as_ref().filter(|_| c.path.contains(['/', '\\']) && Path::new(&c.path).is_relative()) {
                c.path = r.join(&c.path).to_string_lossy().into_owned();
            }
            c
        });
        Server {
            conn,
            root,
            include_paths: include_paths.iter().map(|p| normalize(p)).collect(),
            lib_dirs: lib_dirs.iter().map(|p| normalize(p)).collect(),
            compiler,
            mains,
            open: HashMap::new(),
            disk: RefCell::new(HashMap::new()),
            resolved: RefCell::new(HashMap::new()),
            cdiags: HashMap::new(),
            tokens: HashMap::new(),
            token_gen: 0,
            compile_tx,
            compile_gen: 0,
            running: None,
        }
    }

    fn notify<N: lsp_types::notification::Notification>(&self, params: N::Params) {
        let _ = self.conn.sender.send(Message::Notification(Notification::new(N::METHOD.to_string(), params)));
    }

    /// Open document, else cached/parsed file from disk.
    fn load(&self, path: &Path) -> Option<Rc<Doc>> {
        let k = key(path);
        if let Some(d) = self.open.get(&k) {
            return Some(d.clone());
        }
        let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
        if let Some((t, d)) = self.disk.borrow().get(&k) {
            if *t == mtime {
                return Some(d.clone());
            }
        }
        let bytes = std::fs::read(path).ok()?;
        let doc = Rc::new(Doc {
            path: path.to_path_buf(),
            uri: Url::from_file_path(path).ok()?,
            p: Parsed::new(String::from_utf8_lossy(&bytes).into_owned()),
        });
        self.disk.borrow_mut().insert(k, (mtime, doc.clone()));
        Some(doc)
    }

    fn is_library(&self, p: &Path) -> bool {
        let k = key(p);
        self.lib_dirs.iter().any(|d| k.strip_prefix(&key(d)).is_some_and(|r| r.starts_with(['/', '\\'])))
    }

    fn doc(&self, uri: &Url) -> Option<Rc<Doc>> {
        self.load(&path_of(uri))
    }

    fn resolve(&self, from: &Path, inc: &parser::Include) -> Option<PathBuf> {
        let k = (from.parent().unwrap_or(from).to_path_buf(), inc.path.clone(), inc.system);
        if let Some(r) = self.resolved.borrow().get(&k) {
            return r.clone();
        }
        let r = self.resolve_uncached(from, inc);
        self.resolved.borrow_mut().insert(k, r.clone());
        r
    }

    fn resolve_uncached(&self, from: &Path, inc: &parser::Include) -> Option<PathBuf> {
        // like pawncc: `"file"` next to the source first, `<file>` only via the include paths
        let mut bases: Vec<PathBuf> = vec![];
        if !inc.system {
            bases.extend(from.parent().map(Path::to_path_buf));
        }
        bases.extend(self.include_paths.iter().cloned());
        let rel = inc.path.replace('\\', "/");
        for b in &bases {
            for ext in ["", ".inc", ".p", ".pawn", ".pwn"] {
                let p = b.join(format!("{rel}{ext}"));
                if p.is_file() {
                    return Some(normalize(&p));
                }
            }
        }
        None
    }

    /// Open documents and main files: the roots `graph` and `program` start from.
    fn roots(&self, start: &Rc<Doc>) -> Vec<Rc<Doc>> {
        let mut v: Vec<Rc<Doc>> = self.open.values().cloned().collect();
        v.extend(self.mains.iter().filter_map(|m| self.load(m)));
        v.push(start.clone());
        v
    }

    /// `start`, everything it includes, plus other open documents and their includes.
    fn graph(&self, start: &Rc<Doc>) -> Vec<Rc<Doc>> {
        self.walk(self.roots(start))
    }

    /// The programs `doc` is part of: each root whose includes reach `doc`, with everything it includes.
    /// Unlike `graph`, a filterscript open next to the gamemode stays out.
    fn program(&self, doc: &Rc<Doc>) -> Vec<Rc<Doc>> {
        let k = key(&doc.path);
        let mut seen = HashSet::new();
        let mut out = vec![];
        for r in self.roots(doc) {
            let docs = self.walk(vec![r]);
            if docs.iter().any(|d| key(&d.path) == k) {
                out.extend(docs.into_iter().filter(|d| seen.insert(key(&d.path))));
            }
        }
        out
    }

    /// `stack` and everything it includes, each document once.
    fn walk(&self, mut stack: Vec<Rc<Doc>>) -> Vec<Rc<Doc>> {
        let mut seen = HashSet::new();
        let mut out = vec![];
        while let Some(d) = stack.pop() {
            if !seen.insert(key(&d.path)) {
                continue;
            }
            for inc in d.p.includes.iter().rev() {
                if let Some(x) = self.resolve(&d.path, inc).and_then(|p| self.load(&p)) {
                    stack.push(x);
                }
            }
            out.push(d);
        }
        out
    }

    /// Definitions of `name` as seen from `off` in `doc`: a local, else globals.
    fn defs(&self, doc: &Rc<Doc>, name: &str, off: usize) -> Vec<(Rc<Doc>, Symbol)> {
        if let Some(l) = doc.p.local_at(name, off) {
            let s = Symbol {
                name: l.name.clone(),
                kind: SymKind::Variable,
                detail: l.detail.clone(),
                doc: None,
                sel: l.sel,
                full: l.sel,
                params: vec![],
                sig_prefix: String::new(),
                children: vec![],
            };
            return vec![(doc.clone(), s)];
        }
        let mut v: Vec<(Rc<Doc>, Symbol)> = vec![];
        for d in self.graph(doc) {
            for s in d.p.all_symbols().filter(|s| s.name == name) {
                v.push((d.clone(), s.clone()));
            }
        }
        if v.iter().any(|(_, s)| s.kind != SymKind::Forward) {
            v.retain(|(_, s)| s.kind != SymKind::Forward);
        }
        v
    }

    fn at(&self, tdp: &TextDocumentPositionParams) -> Option<(Rc<Doc>, usize)> {
        let doc = self.doc(&tdp.text_document.uri)?;
        let off = doc.p.offset(tdp.position.line, tdp.position.character);
        Some((doc, off))
    }

    fn word_at(&self, tdp: &TextDocumentPositionParams) -> Option<(Rc<Doc>, usize, String)> {
        let (doc, off) = self.at(tdp)?;
        let (s, e) = doc.p.ident_at(off)?;
        let name = doc.p.src[s..e].to_string();
        Some((doc, off, name))
    }

    // ---- requests ----

    fn completion(&mut self, p: CompletionParams) -> Option<CompletionResponse> {
        let (doc, off) = self.at(&p.text_document_position)?;
        let before = &doc.p.src[doc.p.line_start(off)..off];
        let t = before.trim_start();
        if t.starts_with('#') && !t.contains(char::is_whitespace) {
            let items = DIRECTIVES
                .iter()
                .map(|d| CompletionItem { label: d.to_string(), kind: Some(CompletionItemKind::KEYWORD), ..Default::default() })
                .collect();
            return Some(CompletionResponse::Array(items));
        }
        // big include sets have tens of thousands of symbols: send only those matching the typed word
        let typed = &before[before.len() - before.bytes().rev().take_while(|&b| lexer::is_ident(b)).count()..];
        let matches = |label: &str| fuzzy_match(label, typed);
        let mut seen = HashSet::new();
        let mut items = vec![];
        let mut locals: Vec<_> =
            doc.p.locals.iter().filter(|l| l.sel.1 <= off && off <= l.scope_end && matches(&l.name)).collect();
        locals.sort_by_key(|l| std::cmp::Reverse(l.sel.0));
        for l in locals {
            if seen.insert(l.name.clone()) {
                items.push(CompletionItem {
                    label: l.name.clone(),
                    kind: Some(CompletionItemKind::VARIABLE),
                    detail: Some(l.detail.clone()),
                    ..Default::default()
                });
            }
        }
        for d in self.graph(&doc) {
            for s in d.p.all_symbols().filter(|s| matches(&s.name)) {
                if seen.insert(s.name.clone()) {
                    items.push(CompletionItem {
                        label: s.name.clone(),
                        kind: Some(completion_kind(s.kind)),
                        detail: Some(s.detail.clone()),
                        documentation: s.doc.clone().map(|d| Documentation::MarkupContent(markdown(d))),
                        ..Default::default()
                    });
                }
            }
        }
        for k in KEYWORDS.iter().filter(|k| matches(k)) {
            if seen.insert(k.to_string()) {
                items.push(CompletionItem { label: k.to_string(), kind: Some(CompletionItemKind::KEYWORD), ..Default::default() });
            }
        }
        Some(CompletionResponse::List(CompletionList { is_incomplete: true, items }))
    }

    fn hover(&mut self, p: HoverParams) -> Option<Hover> {
        let (doc, off, name) = self.word_at(&p.text_document_position_params)?;
        let (d, s) = self.defs(&doc, &name, off).into_iter().next()?;
        let mut v = format!("```pawn\n{}\n```", s.detail);
        if let Some(text) = &s.doc {
            v += &format!("\n\n{text}");
        }
        if !Rc::ptr_eq(&d, &doc) {
            v += &format!("\n\n*{}*", d.path.file_name().map_or(String::new(), |f| f.to_string_lossy().into_owned()));
        }
        Some(Hover { contents: HoverContents::Markup(markdown(v)), range: None })
    }

    fn definition(&mut self, p: GotoDefinitionParams) -> Option<GotoDefinitionResponse> {
        let (doc, off, name) = self.word_at(&p.text_document_position_params)?;
        let locs: Vec<Location> =
            self.defs(&doc, &name, off).iter().map(|(d, s)| Location::new(d.uri.clone(), range(&d.p, s.sel))).collect();
        (!locs.is_empty()).then_some(GotoDefinitionResponse::Array(locs))
    }

    fn references(&mut self, p: ReferenceParams) -> Option<Vec<Location>> {
        let (doc, off, name) = self.word_at(&p.text_document_position)?;
        let local = doc.p.local_at(&name, off).map(|l| l.sel);
        let docs = if local.is_some() { vec![doc.clone()] } else { self.graph(&doc) };
        let mut out = vec![];
        for d in docs {
            let decls: Vec<(usize, usize)> = match local {
                _ if p.context.include_declaration => vec![],
                Some(l) => vec![l],
                None => d.p.all_symbols().filter(|s| s.name == name).map(|s| s.sel).collect(),
            };
            out.extend(
                refs_in(&d.p, &name, local)
                    .into_iter()
                    .filter(|r| !decls.contains(r))
                    .map(|r| Location::new(d.uri.clone(), range(&d.p, r))),
            );
        }
        Some(out)
    }

    fn document_highlight(&mut self, p: DocumentHighlightParams) -> Option<Vec<DocumentHighlight>> {
        let (doc, off, name) = self.word_at(&p.text_document_position_params)?;
        let local = doc.p.local_at(&name, off).map(|l| l.sel);
        let refs = refs_in(&doc.p, &name, local);
        Some(refs.into_iter().map(|r| DocumentHighlight { range: range(&doc.p, r), kind: None }).collect())
    }

    fn workspace_symbols(&mut self, p: WorkspaceSymbolParams) -> Option<WorkspaceSymbolResponse> {
        // graph() always adds open documents and main files, so any of them is a good start
        let start = self.open.values().next().cloned().or_else(|| self.mains.iter().find_map(|m| self.load(m)))?;
        let q = p.query.to_ascii_lowercase();
        // exact, then prefix, then substring, then fuzzy
        let rank = |name: &str| {
            let n = name.to_ascii_lowercase();
            if n == q { 0 } else if n.starts_with(&q) { 1 } else if n.contains(&q) { 2 } else { 3 }
        };
        let mut out = vec![];
        for d in self.graph(&start) {
            for s in d.p.all_symbols().filter(|s| s.kind != SymKind::Forward && fuzzy_match(&s.name, &p.query)) {
                #[allow(deprecated)]
                out.push((
                    rank(&s.name),
                    SymbolInformation {
                        name: s.name.clone(),
                        kind: symbol_kind(s.kind),
                        tags: None,
                        deprecated: None,
                        location: Location::new(d.uri.clone(), range(&d.p, s.sel)),
                        container_name: d.path.file_name().map(|f| f.to_string_lossy().into_owned()),
                    },
                ));
            }
        }
        out.sort_by_key(|(r, _)| *r);
        // shortcut: clients re-query while typing, so a cap keeps a vague query cheap; raise if results go missing
        out.truncate(1000);
        Some(WorkspaceSymbolResponse::Flat(out.into_iter().map(|(_, s)| s).collect()))
    }

    /// Parameter names before call arguments: `SendClientMessage(playerid: 0, color: -1, ...)`.
    fn inlay_hints(&mut self, p: InlayHintParams) -> Option<Vec<InlayHint>> {
        let doc = self.doc(&p.text_document.uri)?;
        let pp = &doc.p;
        let (a, b) = (pp.offset(p.range.start.line, p.range.start.character), pp.offset(p.range.end.line, p.range.end.character));
        let graph = self.graph(&doc);
        let mut funcs: HashMap<&str, &Symbol> = HashMap::new();
        for d in &graph {
            for s in d.p.all_symbols().filter(|s| matches!(s.kind, SymKind::Function | SymKind::Native | SymKind::Forward)) {
                funcs.entry(&s.name).and_modify(|e| if e.kind == SymKind::Forward { *e = s }).or_insert(s);
            }
        }
        let toks = &pp.tokens;
        let text = |j: usize| toks.get(j).map_or("", |t| &pp.src[t.start..t.end]);
        let is_punct = |j: usize| toks.get(j).is_some_and(|t| t.kind == lexer::Kind::Punct);
        let declared_here: HashSet<usize> = pp.all_symbols().map(|s| s.sel.0).collect();
        let mut out = vec![];
        for i in toks.partition_point(|t| t.end < a)..toks.len() {
            let t = toks[i];
            if t.start > b {
                break;
            }
            if t.kind != lexer::Kind::Ident || text(i + 1) != "(" || declared_here.contains(&t.start) {
                continue;
            }
            let Some(f) = funcs.get(&pp.src[t.start..t.end]) else { continue };
            let names: Vec<Option<&str>> = f.params.iter().map(|p| param_name(p)).collect();
            let (mut j, mut depth, mut arg, mut arg_start) = (i + 2, 0, 0, Some(i + 2));
            while j < toks.len() && toks[j].kind != lexer::Kind::Directive {
                let tx = if is_punct(j) { text(j) } else { "" };
                if arg_start == Some(j) && tx != ")" {
                    arg_start = None;
                    if let Some(Some(n)) = names.get(arg) {
                        let same = text(j) == *n && matches!(text(j + 1), "," | ")");
                        if !same {
                            let (l, c) = pp.pos(toks[j].start);
                            out.push(InlayHint {
                                position: Position::new(l, c),
                                label: InlayHintLabel::String(format!("{n}:")),
                                kind: Some(InlayHintKind::PARAMETER),
                                text_edits: None,
                                tooltip: None,
                                padding_left: None,
                                padding_right: Some(true),
                                data: None,
                            });
                        }
                    }
                }
                match tx {
                    "(" | "[" | "{" => depth += 1,
                    ")" | "]" | "}" if depth > 0 => depth -= 1,
                    ")" | ";" => break,
                    "," if depth == 0 => {
                        arg += 1;
                        arg_start = Some(j + 1);
                    }
                    _ => {}
                }
                j += 1;
            }
        }
        Some(out)
    }

    fn folding_ranges(&mut self, p: FoldingRangeParams) -> Option<Vec<FoldingRange>> {
        let doc = self.doc(&p.text_document.uri)?;
        let pp = &doc.p;
        let fold = |s: usize, e: usize, kind: FoldingRangeKind| {
            let (a, b) = (pp.pos(s).0, pp.pos(e).0);
            // keep the closing line visible: `}` or `*/`
            (b > a + 1).then(|| FoldingRange {
                start_line: a,
                start_character: None,
                end_line: b - 1,
                end_character: None,
                kind: Some(kind),
                collapsed_text: None,
            })
        };
        let mut out = vec![];
        let mut open = vec![];
        for t in pp.tokens.iter().filter(|t| t.kind == lexer::Kind::Punct) {
            match &pp.src[t.start..t.end] {
                "{" => open.push(t.start),
                "}" => out.extend(open.pop().and_then(|s| fold(s, t.start, FoldingRangeKind::Region))),
                _ => {}
            }
        }
        out.extend(pp.comments.iter().filter(|c| pp.src[c.0..].starts_with("/*")).filter_map(|c| fold(c.0, c.1, FoldingRangeKind::Comment)));
        Some(out)
    }

    /// What a rename at `tdp` would change: the word, and every occurrence per document.
    #[allow(clippy::type_complexity)]
    fn rename_target(
        &self,
        tdp: &TextDocumentPositionParams,
    ) -> std::result::Result<((usize, usize), String, Vec<(Rc<Doc>, Vec<(usize, usize)>, usize)>), String> {
        let (doc, off) = self.at(tdp).ok_or("no document")?;
        let word = doc.p.ident_at(off).ok_or("no symbol under the cursor")?;
        let name = doc.p.src[word.0..word.1].to_string();
        let local = doc.p.local_at(&name, off).map(|l| l.sel);
        if local.is_some() {
            let refs = refs_in(&doc.p, &name, local);
            return Ok((word, name, vec![(doc, refs, 0)]));
        }
        let prog = self.program(&doc);
        let defs: Vec<(&Rc<Doc>, &Symbol)> =
            prog.iter().flat_map(|d| d.p.all_symbols().filter(|s| s.name == name).map(move |s| (d, s))).collect();
        if defs.is_empty() {
            return Err(format!("'{name}' is not declared in this project"));
        }
        if name == "main" {
            return Err("'main' is the entry point: the compiler and server look for it by this name".into());
        }
        for (d, s) in &defs {
            if self.is_library(&d.path) {
                return Err(format!(
                    "'{name}' comes from the library include {}: renaming it would change a vendored file",
                    d.path.file_name().map_or(String::new(), |f| f.to_string_lossy().into_owned())
                ));
            }
            if s.kind == SymKind::Native {
                return Err(format!("'{name}' is a native: the server or a plugin provides it under this name"));
            }
            // `@Name()` is public without the keyword
            if s.kind == SymKind::Forward || name.starts_with('@') || s.sig_prefix.split_whitespace().any(|w| w == "public") {
                return Err(format!(
                    "'{name}' is public: callbacks, SetTimer and CallLocalFunction call it by its name in a string"
                ));
            }
        }
        let mut out = vec![];
        for d in prog.iter().cloned() {
            let mut refs = refs_in(&d.p, &name, None);
            let in_directives: Vec<(usize, usize)> =
                directive_words(&d.p, &name).into_iter().filter(|r| !refs.contains(r)).collect();
            let n = in_directives.len();
            refs.extend(in_directives);
            if !refs.is_empty() {
                out.push((d, refs, n));
            }
        }
        Ok((word, name, out))
    }

    fn prepare_rename(&mut self, p: TextDocumentPositionParams) -> std::result::Result<Option<PrepareRenameResponse>, String> {
        let (word, ..) = self.rename_target(&p)?;
        let doc = self.doc(&p.text_document.uri).ok_or("no document")?;
        Ok(Some(PrepareRenameResponse::Range(range(&doc.p, word))))
    }

    fn rename(&mut self, p: RenameParams) -> std::result::Result<Option<WorkspaceEdit>, String> {
        let new = p.new_name.trim();
        if new.is_empty() || new.as_bytes()[0].is_ascii_digit() || !new.bytes().all(lexer::is_ident) || KEYWORDS.contains(&new) {
            return Err(format!("'{new}' is not a valid PAWN name"));
        }
        let (_, name, targets) = self.rename_target(&p.text_document_position)?;
        // a clash breaks the build, or worse: a local shadowing a global (warning 219) reads the wrong variable
        let (doc, off) = self.at(&p.text_document_position).ok_or("no document")?;
        let local = doc.p.local_at(&name, off);
        let scope = local.map_or((off, off), |l| (l.sel.0, l.scope_end));
        let local_clash = doc.p.locals.iter().any(|l| l.name == new && l.sel.0 <= scope.1 && l.scope_end >= scope.0);
        let global_clash = || self.program(&doc).iter().any(|d| d.p.all_symbols().any(|s| s.name == new));
        if local_clash || doc.p.local_at(new, off).is_some() || global_clash() {
            return Err(format!("'{new}' already exists here"));
        }
        // a global use inside a function with a local `new` would read that local after the rename
        if local.is_none() && targets.iter().any(|(d, refs, _)| refs.iter().any(|r| d.p.local_at(new, r.0).is_some())) {
            return Err(format!("'{new}' is a local or parameter where '{name}' is used"));
        }
        let mut changes: HashMap<Url, Vec<TextEdit>> = HashMap::new();
        let mut macro_hits = vec![];
        for (d, refs, in_directives) in &targets {
            if *in_directives > 0 {
                macro_hits.push(format!("{} in {}", in_directives, d.path.file_name().map_or(String::new(), |f| f.to_string_lossy().into_owned())));
            }
            let edits = refs.iter().map(|&r| TextEdit::new(range(&d.p, r), new.to_string())).collect();
            changes.insert(d.uri.clone(), edits);
        }
        if !macro_hits.is_empty() {
            self.notify::<ShowMessage>(ShowMessageParams {
                typ: MessageType::WARNING,
                message: format!(
                    "Renamed '{name}' also inside #define/#if lines ({}). Names built by macros (e.g. cmd_%0) are not found: check them.",
                    macro_hits.join(", ")
                ),
            });
        }
        Ok(Some(WorkspaceEdit { changes: Some(changes), ..Default::default() }))
    }

    fn signature_help(&mut self, p: SignatureHelpParams) -> Option<SignatureHelp> {
        let (doc, off) = self.at(&p.text_document_position_params)?;
        let toks = &doc.p.tokens;
        let n = toks.partition_point(|t| t.end <= off);
        let mut depth = 0;
        let mut commas = 0;
        for i in (0..n).rev() {
            let t = toks[i];
            match t.kind {
                lexer::Kind::Directive => return None,
                lexer::Kind::Punct => {}
                _ => continue,
            }
            match doc.p.src.as_bytes()[t.start] {
                b')' | b']' | b'}' => depth += 1,
                b'(' | b'[' | b'{' if depth > 0 => depth -= 1,
                b'(' => {
                    let f = *toks.get(i.checked_sub(1)?)?;
                    if f.kind != lexer::Kind::Ident {
                        return None;
                    }
                    let sigs: Vec<SignatureInformation> = self
                        .defs(&doc, &doc.p.src[f.start..f.end], f.start)
                        .into_iter()
                        .filter(|(_, s)| s.callable())
                        .map(|(_, s)| SignatureInformation {
                            label: format!("{}({})", s.sig_prefix, s.params.join(", ")),
                            documentation: s.doc.map(|d| Documentation::MarkupContent(markdown(d))),
                            parameters: Some(
                                s.params
                                    .iter()
                                    .map(|p| ParameterInformation { label: ParameterLabel::Simple(p.clone()), documentation: None })
                                    .collect(),
                            ),
                            active_parameter: None,
                        })
                        .collect();
                    return (!sigs.is_empty()).then_some(SignatureHelp {
                        signatures: sigs,
                        active_signature: Some(0),
                        active_parameter: Some(commas),
                    });
                }
                b'[' | b'{' | b';' => return None,
                b',' if depth == 0 => commas += 1,
                _ => {}
            }
        }
        None
    }

    fn document_symbols(&mut self, p: DocumentSymbolParams) -> Option<DocumentSymbolResponse> {
        let doc = self.doc(&p.text_document.uri)?;
        #[allow(deprecated)]
        fn conv(p: &Parsed, s: &Symbol) -> DocumentSymbol {
            DocumentSymbol {
                name: if s.name.is_empty() { "enum".into() } else { s.name.clone() },
                detail: Some(s.detail.clone()),
                kind: symbol_kind(s.kind),
                tags: None,
                deprecated: None,
                range: range(p, s.full),
                selection_range: range(p, s.sel),
                children: (!s.children.is_empty()).then(|| s.children.iter().map(|c| conv(p, c)).collect()),
            }
        }
        Some(DocumentSymbolResponse::Nested(doc.p.symbols.iter().map(|s| conv(&doc.p, s)).collect()))
    }

    fn semantic_tokens(&mut self, p: SemanticTokensParams) -> Option<SemanticTokensResult> {
        let doc = self.doc(&p.text_document.uri)?;
        let data = self.token_data(&doc);
        let result_id = self.remember_tokens(&doc, &data);
        Some(SemanticTokensResult::Tokens(SemanticTokens { result_id: Some(result_id), data }))
    }

    /// Only what changed since `previous_result_id`: a keystroke touches a few tokens out of 300k.
    fn semantic_tokens_delta(&mut self, p: SemanticTokensDeltaParams) -> Option<SemanticTokensFullDeltaResult> {
        let doc = self.doc(&p.text_document.uri)?;
        let new = self.token_data(&doc);
        let k = key(&doc.path);
        let edits = match self.tokens.get(&k) {
            Some((id, old)) if *id == p.previous_result_id => vec![token_edit(old, &new)],
            _ => {
                let result_id = self.remember_tokens(&doc, &new);
                return Some(SemanticTokensFullDeltaResult::Tokens(SemanticTokens { result_id: Some(result_id), data: new }));
            }
        };
        let result_id = self.remember_tokens(&doc, &new);
        Some(SemanticTokensFullDeltaResult::TokensDelta(SemanticTokensDelta { result_id: Some(result_id), edits }))
    }

    fn remember_tokens(&mut self, doc: &Doc, data: &[SemanticToken]) -> String {
        self.token_gen += 1;
        let id = self.token_gen.to_string();
        self.tokens.insert(key(&doc.path), (id.clone(), data.to_vec()));
        id
    }

    fn token_data(&self, doc: &Rc<Doc>) -> Vec<SemanticToken> {
        let graph = self.graph(doc);
        let mut globals: HashMap<&str, SymKind> = HashMap::new();
        for d in &graph {
            for s in d.p.all_symbols() {
                globals.entry(&s.name).and_modify(|k| if *k == SymKind::Forward { *k = s.kind }).or_insert(s.kind);
            }
        }
        let p = &doc.p;
        let mut locals: Vec<&parser::Local> = p.locals.iter().collect();
        locals.sort_by_key(|l| l.sel.0);
        let (mut next, mut active) = (0, Vec::<&parser::Local>::new());
        // macro names sit inside directive tokens
        let mut out: Vec<(usize, usize, u32, u32)> =
            p.symbols.iter().filter(|s| s.kind == SymKind::Macro).map(|s| (s.sel.0, s.sel.1, T_MACRO, 0)).collect();
        let toks = &p.tokens;
        for (i, t) in toks.iter().enumerate() {
            if t.kind != lexer::Kind::Ident {
                continue;
            }
            while next < locals.len() && locals[next].sel.0 <= t.start {
                active.push(locals[next]);
                next += 1;
            }
            active.retain(|l| l.scope_end >= t.start);
            let name = &p.src[t.start..t.end];
            let text = |j: usize| toks.get(j).map_or("", |t| &p.src[t.start..t.end]);
            let class = if let Some(l) = active.iter().rev().find(|l| l.name == name) {
                (if l.param { T_PARAMETER } else { T_VARIABLE }, 0)
            } else if let Some(k) = globals.get(name) {
                match k {
                    SymKind::Function | SymKind::Forward => (T_FUNCTION, 0),
                    SymKind::Native => (T_FUNCTION, M_DEFAULT_LIBRARY),
                    SymKind::Macro => (T_MACRO, 0),
                    SymKind::Enum => (T_TYPE, 0),
                    SymKind::EnumMember => (T_ENUM_MEMBER, 0),
                    SymKind::Variable => (T_VARIABLE, 0),
                }
            } else if text(i + 1) == ":" && text(i + 2) != ":" && (matches!(name, "Float" | "bool") || !KEYWORDS.contains(&name)) && !case_or_ternary(p, i) {
                (T_TYPE, 0) // tag such as Float: or Text3D:
            } else {
                continue;
            };
            out.push((t.start, t.end, class.0, class.1));
        }
        // Neovim 0.11 rebuilds its whole token array on every update, even for a delta (~200 ms at 300k tokens).
        // For huge files keep only what the syntax file cannot know: natives, macros, enum members.
        if out.len() > MAX_FULL_TOKENS {
            out.retain(|&(_, _, ty, m)| ty == T_MACRO || ty == T_ENUM_MEMBER || m & M_DEFAULT_LIBRARY != 0);
        }
        out.sort_by_key(|o| o.0);
        let (mut line, mut col) = (0, 0);
        let data = out
            .into_iter()
            .map(|(s, e, ty, m)| {
                let (l, c) = p.pos(s);
                let tok = SemanticToken {
                    delta_line: l - line,
                    delta_start: if l == line { c - col } else { c },
                    length: p.src[s..e].encode_utf16().count() as u32,
                    token_type: ty,
                    token_modifiers_bitset: m,
                };
                (line, col) = (l, c);
                tok
            })
            .collect::<Vec<_>>();
        data
    }

    // ---- diagnostics ----

    fn publish(&self, doc: &Doc) {
        let p = &doc.p;
        let mut diags: Vec<Diagnostic> = p
            .diags
            .iter()
            .map(|d| Diagnostic {
                range: range(p, (d.start, d.end)),
                severity: Some(if d.error { DiagnosticSeverity::ERROR } else { DiagnosticSeverity::WARNING }),
                source: Some("pawn-lsp".into()),
                message: d.msg.clone(),
                ..Default::default()
            })
            .collect();
        for inc in p.includes.iter().filter(|i| !i.optional) {
            if self.resolve(&doc.path, inc).is_none() {
                diags.push(Diagnostic {
                    range: range(p, inc.range),
                    severity: Some(DiagnosticSeverity::WARNING),
                    source: Some("pawn-lsp".into()),
                    message: format!("cannot find include file \"{}\"", inc.path),
                    ..Default::default()
                });
            }
        }
        if let Some((_, cds)) = self.cdiags.get(&key(&doc.path)) {
            diags.extend(cds.iter().map(|c| Diagnostic {
                range: Range::new(Position::new(c.line_from, 0), Position::new(c.line_to, p.line_len(c.line_to))),
                severity: Some(if c.error { DiagnosticSeverity::ERROR } else { DiagnosticSeverity::WARNING }),
                source: Some("pawncc".into()),
                message: c.msg.clone(),
                ..Default::default()
            }));
        }
        self.notify::<PublishDiagnostics>(PublishDiagnosticsParams { uri: doc.uri.clone(), diagnostics: diags, version: None });
    }

    /// File to compile when `saved` is saved: `compiler.main`, else the main file that includes `saved`
    /// (a module alone reports every gamemode global as undefined), else `saved` itself.
    fn compile_target(&self, saved: &Path) -> Option<PathBuf> {
        if let Some(m) = self.compiler.as_ref()?.main.as_ref() {
            return Some(self.root.as_ref().map_or(PathBuf::from(m), |r| r.join(m)));
        }
        let k = key(saved);
        if self.mains.iter().any(|m| key(m) == k) {
            return Some(saved.to_path_buf());
        }
        let reaches = |m: &PathBuf| self.load(m).is_some_and(|d| self.walk(vec![d]).iter().any(|x| key(&x.path) == k));
        if let Some(m) = self.mains.iter().find(|m| reaches(m)) {
            return Some(m.clone());
        }
        if saved.extension().is_some_and(|e| e.eq_ignore_ascii_case("inc")) {
            return self.mains.first().cloned();
        }
        Some(saved.to_path_buf())
    }

    fn compile(&mut self, saved: &Path) {
        let Some(target) = self.compile_target(saved) else { return };
        let Some(cfg) = &self.compiler else { return };
        // the running compile counts until a newer one has really started
        let gen = self.compile_gen + 1;
        let job = match compiler::spawn(cfg, &target, &self.include_paths, gen) {
            Ok(j) => j,
            Err(e) => {
                self.notify::<ShowMessage>(ShowMessageParams { typ: MessageType::ERROR, message: e });
                return;
            }
        };
        self.stop_compile();
        self.compile_gen = gen;
        let (child, tx) = (job.child.clone(), self.compile_tx.clone());
        let handle = std::thread::spawn(move || {
            let _ = tx.send((gen, job.wait()));
        });
        self.running = Some((child, handle));
    }

    fn stop_compile(&mut self) {
        if let Some((child, handle)) = self.running.take() {
            let _ = child.lock().unwrap().kill();
            let _ = handle.join(); // removes the half-written output
        }
    }

    fn compiled(&mut self, gen: u64, out: Vec<CDiag>) {
        if gen != self.compile_gen {
            return; // a newer save is compiling
        }
        self.running = None;
        let mut new: HashMap<String, (PathBuf, Vec<CDiag>)> = HashMap::new();
        for c in out {
            let p = normalize(&c.file);
            new.entry(key(&p)).or_insert_with(|| (p, vec![])).1.push(c);
        }
        let old = std::mem::replace(&mut self.cdiags, new);
        let mut paths: HashMap<String, PathBuf> = old.into_iter().map(|(k, (p, _))| (k, p)).collect();
        paths.extend(self.cdiags.iter().map(|(k, (p, _))| (k.clone(), p.clone())));
        for path in paths.values() {
            if let Some(d) = self.load(path) {
                self.publish(&d);
            }
        }
    }

    // ---- dispatch ----

    fn reply<R: lsp_types::request::Request>(&mut self, req: Request, f: fn(&mut Self, R::Params) -> R::Result) -> Response {
        match serde_json::from_value::<R::Params>(req.params) {
            Ok(p) => Response::new_ok(req.id, f(self, p)),
            Err(e) => Response::new_err(req.id, ErrorCode::InvalidParams as i32, e.to_string()),
        }
    }

    /// Like `reply`, but the handler can refuse with a message the editor shows.
    fn try_reply<R: lsp_types::request::Request>(
        &mut self,
        req: Request,
        f: fn(&mut Self, R::Params) -> std::result::Result<R::Result, String>,
    ) -> Response {
        match serde_json::from_value::<R::Params>(req.params) {
            Ok(p) => match f(self, p) {
                Ok(r) => Response::new_ok(req.id, r),
                Err(e) => Response::new_err(req.id, ErrorCode::RequestFailed as i32, e),
            },
            Err(e) => Response::new_err(req.id, ErrorCode::InvalidParams as i32, e.to_string()),
        }
    }

    fn request(&mut self, req: Request) -> Response {
        match req.method.as_str() {
            Completion::METHOD => self.reply::<Completion>(req, Self::completion),
            HoverRequest::METHOD => self.reply::<HoverRequest>(req, Self::hover),
            GotoDefinition::METHOD => self.reply::<GotoDefinition>(req, Self::definition),
            References::METHOD => self.reply::<References>(req, Self::references),
            DocumentHighlightRequest::METHOD => self.reply::<DocumentHighlightRequest>(req, Self::document_highlight),
            FoldingRangeRequest::METHOD => self.reply::<FoldingRangeRequest>(req, Self::folding_ranges),
            PrepareRenameRequest::METHOD => self.try_reply::<PrepareRenameRequest>(req, Self::prepare_rename),
            Rename::METHOD => self.try_reply::<Rename>(req, Self::rename),
            InlayHintRequest::METHOD => self.reply::<InlayHintRequest>(req, Self::inlay_hints),
            SignatureHelpRequest::METHOD => self.reply::<SignatureHelpRequest>(req, Self::signature_help),
            DocumentSymbolRequest::METHOD => self.reply::<DocumentSymbolRequest>(req, Self::document_symbols),
            WorkspaceSymbolRequest::METHOD => self.reply::<WorkspaceSymbolRequest>(req, Self::workspace_symbols),
            SemanticTokensFullRequest::METHOD => self.reply::<SemanticTokensFullRequest>(req, Self::semantic_tokens),
            SemanticTokensFullDeltaRequest::METHOD => {
                self.reply::<SemanticTokensFullDeltaRequest>(req, Self::semantic_tokens_delta)
            }
            _ => Response::new_err(req.id, ErrorCode::MethodNotFound as i32, format!("unhandled: {}", req.method)),
        }
    }

    fn set_text(&mut self, uri: Url, text: String) {
        let path = path_of(&uri);
        let doc = Rc::new(Doc { path: path.clone(), uri, p: Parsed::new(text) });
        self.open.insert(key(&path), doc.clone());
        self.publish(&doc);
    }

    fn notification(&mut self, n: Notification) {
        match n.method.as_str() {
            DidOpenTextDocument::METHOD => {
                self.resolved.borrow_mut().clear();
                if let Ok(p) = serde_json::from_value::<DidOpenTextDocumentParams>(n.params) {
                    self.set_text(p.text_document.uri, p.text_document.text);
                }
            }
            DidChangeTextDocument::METHOD => {
                if let Ok(p) = serde_json::from_value::<DidChangeTextDocumentParams>(n.params) {
                    let uri = p.text_document.uri;
                    let mut text = self.open.get(&key(&path_of(&uri))).map(|d| d.p.src.clone()).unwrap_or_default();
                    for c in p.content_changes {
                        apply_change(&mut text, c.range, &c.text);
                    }
                    self.set_text(uri, text);
                }
            }
            DidSaveTextDocument::METHOD => {
                self.resolved.borrow_mut().clear();
                // an include created since the last check: drop its "cannot find" warning
                let docs: Vec<Rc<Doc>> = self.open.values().cloned().collect();
                for d in docs {
                    self.publish(&d);
                }
                if let Ok(p) = serde_json::from_value::<DidSaveTextDocumentParams>(n.params) {
                    self.compile(&path_of(&p.text_document.uri));
                }
            }
            DidCloseTextDocument::METHOD => {
                if let Ok(p) = serde_json::from_value::<DidCloseTextDocumentParams>(n.params) {
                    let k = key(&path_of(&p.text_document.uri));
                    self.open.remove(&k);
                    self.tokens.remove(&k);
                    self.notify::<PublishDiagnostics>(PublishDiagnosticsParams {
                        uri: p.text_document.uri,
                        diagnostics: vec![],
                        version: None,
                    });
                }
            }
            _ => {}
        }
    }
}

fn run(conn: Connection) -> Result<()> {
    let caps = ServerCapabilities {
        text_document_sync: Some(TextDocumentSyncCapability::Options(TextDocumentSyncOptions {
            open_close: Some(true),
            change: Some(TextDocumentSyncKind::INCREMENTAL),
            save: Some(TextDocumentSyncSaveOptions::SaveOptions(SaveOptions { include_text: Some(false) })),
            ..Default::default()
        })),
        completion_provider: Some(CompletionOptions { trigger_characters: Some(vec!["#".into()]), ..Default::default() }),
        hover_provider: Some(HoverProviderCapability::Simple(true)),
        definition_provider: Some(OneOf::Left(true)),
        references_provider: Some(OneOf::Left(true)),
        document_highlight_provider: Some(OneOf::Left(true)),
        inlay_hint_provider: Some(OneOf::Left(true)),
        folding_range_provider: Some(FoldingRangeProviderCapability::Simple(true)),
        rename_provider: Some(OneOf::Right(RenameOptions { prepare_provider: Some(true), work_done_progress_options: Default::default() })),
        document_symbol_provider: Some(OneOf::Left(true)),
        workspace_symbol_provider: Some(OneOf::Left(true)),
        semantic_tokens_provider: Some(SemanticTokensServerCapabilities::SemanticTokensOptions(SemanticTokensOptions {
            legend: SemanticTokensLegend {
                token_types: TOKEN_TYPES.to_vec(),
                token_modifiers: vec![SemanticTokenModifier::DEFAULT_LIBRARY],
            },
            full: Some(SemanticTokensFullOptions::Delta { delta: Some(true) }),
            ..Default::default()
        })),
        signature_help_provider: Some(SignatureHelpOptions {
            trigger_characters: Some(vec!["(".into(), ",".into()]),
            ..Default::default()
        }),
        ..Default::default()
    };
    let init: InitializeParams = serde_json::from_value(conn.initialize(serde_json::to_value(caps)?)?)?;
    let (compile_tx, compile_rx) = unbounded();
    let mut server = Server::new(&conn, init, compile_tx);
    loop {
        let msg = select! {
            recv(conn.receiver) -> msg => match msg { Ok(m) => m, Err(_) => break },
            recv(compile_rx) -> r => {
                if let Ok((gen, result)) = r {
                    server.compiled(gen, result);
                }
                continue;
            }
        };
        match msg {
            Message::Request(req) => {
                if conn.handle_shutdown(&req)? {
                    break;
                }
                let resp = server.request(req);
                conn.sender.send(Message::Response(resp))?;
            }
            Message::Notification(n) => server.notification(n),
            Message::Response(_) => {}
        }
    }
    server.stop_compile();
    Ok(())
}

fn main() -> Result<()> {
    if std::env::args().any(|a| a == "--version" || a == "-V") {
        println!("pawn-lsp {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let (conn, io) = Connection::stdio();
    run(conn)?;
    io.join()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(l1: u32, c1: u32, l2: u32, c2: u32) -> Option<Range> {
        Some(Range::new(Position::new(l1, c1), Position::new(l2, c2)))
    }

    #[test]
    fn param_names() {
        assert_eq!(param_name("playerid"), Some("playerid"));
        assert_eq!(param_name("const &Float:pos[3] = 0"), Some("pos"));
        assert_eq!(param_name("{Float, _}:value"), Some("value"));
        assert_eq!(param_name("len = sizeof (output)"), Some("len"));
        assert_eq!(param_name("..."), None);
        assert_eq!(param_name("OPEN_MP_TAGS:..."), None);
    }

    #[test]
    fn compile_targets() {
        let dir = std::env::temp_dir().join(format!("pawn-lsp-target-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (f, text) in [
            ("gamemodes/gm.pwn", "#include \"modules/player.pwn\"\n"),
            ("gamemodes/modules/player.pwn", ""),
            ("gamemodes/lone.inc", ""),
            ("filterscripts/fs.pwn", ""),
        ] {
            std::fs::create_dir_all(dir.join(f).parent().unwrap()).unwrap();
            std::fs::write(dir.join(f), text).unwrap();
        }
        let (conn, _client) = Connection::memory();
        let (tx, _rx) = unbounded();
        #[allow(deprecated)]
        let init = InitializeParams {
            root_uri: Url::from_file_path(&dir).ok(),
            initialization_options: Some(serde_json::json!({"mainFile": "gamemodes/gm.pwn", "compiler": {"path": "pawncc"}})),
            ..Default::default()
        };
        let s = Server::new(&conn, init, tx);
        let target = |f: &str| s.compile_target(&normalize(&dir.join(f))).map(|p| key(&p));
        let gm = Some(key(&normalize(&dir.join("gamemodes/gm.pwn"))));
        assert_eq!(target("gamemodes/modules/player.pwn"), gm);
        assert_eq!(target("gamemodes/gm.pwn"), gm);
        assert_eq!(target("gamemodes/lone.inc"), gm);
        assert_eq!(target("filterscripts/fs.pwn"), Some(key(&normalize(&dir.join("filterscripts/fs.pwn")))));
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn directive_words_skip_strings() {
        let p = Parsed::new("#define LABEL \"Helper\" Helper(\"x\\\"Helper\")\n".into());
        let s = p.src.find("Helper(").unwrap();
        assert_eq!(directive_words(&p, "Helper"), [(s, s + 6)]);
    }

    #[test]
    fn tag_colons() {
        let p = Parsed::new("switch (x) { case CMD_A, CMD_B: y = c ? R : 0; } new Text3D:t;".into());
        let at = |name: &str| p.tokens.iter().position(|t| &p.src[t.start..t.end] == name).unwrap();
        assert!(case_or_ternary(&p, at("CMD_B")));
        assert!(case_or_ternary(&p, at("R")));
        assert!(!case_or_ternary(&p, at("Text3D")));
    }

    #[test]
    fn token_diff() {
        let t = |n: u32| SemanticToken { delta_line: n, ..Default::default() };
        let (a, b, c, x) = (t(1), t(2), t(3), t(9));
        let e = token_edit(&[a, b, c], &[a, x, c]);
        assert_eq!((e.start, e.delete_count, e.data), (5, 5, Some(vec![x])));
        let e = token_edit(&[a, b], &[a, b, c]);
        assert_eq!((e.start, e.delete_count, e.data), (10, 0, Some(vec![c])));
        let e = token_edit(&[a, a], &[a]); // prefix and suffix must not overlap
        assert_eq!((e.start, e.delete_count, e.data), (5, 5, Some(vec![])));
    }

    #[test]
    fn incremental_changes() {
        let mut t = String::from("ab
äö x
last");
        apply_change(&mut t, r(1, 3, 1, 4), "yy"); // utf-16 columns after non-ASCII
        assert_eq!(t, "ab
äö yy
last");
        apply_change(&mut t, r(0, 2, 1, 0), ""); // join lines
        assert_eq!(t, "abäö yy
last");
        apply_change(&mut t, r(1, 4, 1, 4), "
new"); // append at end of last line
        assert_eq!(t, "abäö yy
last
new");
        apply_change(&mut t, r(0, 99, 9, 0), "!"); // clamped
        assert_eq!(t, "abäö yy!");
        apply_change(&mut t, None, "full");
        assert_eq!(t, "full");
        let mut t = String::from("ab\r\nc");
        apply_change(&mut t, r(0, 99, 0, 99), "!"); // clamped before \r\n
        assert_eq!(t, "ab!\r\nc");
    }
}
