//! Drives the real binary over stdio like an editor would.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// Scratch folder of one test: unique, created fresh, removed even when the test panics.
struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Workspace {
        static N: AtomicU32 = AtomicU32::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
        let n = N.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("pawn-lsp-{name}-{}-{nanos}-{n}", std::process::id()));
        std::fs::create_dir(&p).unwrap(); // fails on a leftover instead of reusing it
        Workspace(p)
    }
}

impl std::ops::Deref for Workspace {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Client {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    notifications: Vec<Value>,
}

impl Client {
    fn send(&mut self, v: Value) {
        let s = v.to_string();
        write!(self.stdin, "Content-Length: {}\r\n\r\n{}", s.len(), s).unwrap();
        self.stdin.flush().unwrap();
    }
    fn read(&mut self) -> Value {
        let mut len = 0;
        loop {
            let mut line = String::new();
            self.stdout.read_line(&mut line).unwrap();
            let line = line.trim();
            if line.is_empty() {
                break;
            }
            if let Some(n) = line.strip_prefix("Content-Length: ") {
                len = n.parse().unwrap();
            }
        }
        let mut buf = vec![0; len];
        self.stdout.read_exact(&mut buf).unwrap();
        serde_json::from_slice(&buf).unwrap()
    }
    fn request(&mut self, id: i64, method: &str, params: Value) -> Value {
        self.call(id, method, params)["result"].clone()
    }
    /// Whole response, including `error`.
    fn call(&mut self, id: i64, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let m = self.read();
            if m.get("id") == Some(&json!(id)) {
                return m;
            }
            self.notifications.push(m);
        }
    }
    fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }
}

#[test]
fn end_to_end() {
    let dir = Workspace::new("test");
    std::fs::create_dir_all(dir.join("include")).unwrap();
    std::fs::write(
        dir.join("include/a_test.inc"),
        "/// Sends a message.\nnative SendMsg(playerid, color, const msg[]);\n#define COLOR_RED 0xFF0000FF\n",
    )
    .unwrap();
    let main = dir.join("gm.pwn");
    let src = "#include <a_test>\n#include <missing>\n\nmain()\n{\n    new count = 1;\n    SendMsg(count, COLOR_RED, \"hi\");\n}\n";
    std::fs::write(&main, src).unwrap();
    let uri = url_of(&main);

    let mut c = spawn_client();

    let init = c.request(1, "initialize", json!({"capabilities": {}, "rootUri": url_of(&dir)}));
    assert_eq!(init["capabilities"]["hoverProvider"], json!(true));
    c.notify("initialized", json!({}));
    c.notify("textDocument/didOpen", json!({"textDocument": {"uri": uri, "languageId": "pawn", "version": 1, "text": src}}));

    let pos = |line: u32, character: u32| json!({"textDocument": {"uri": uri}, "position": {"line": line, "character": character}});

    // completion sees includes, locals and keywords
    let comp = c.request(2, "textDocument/completion", pos(6, 4));
    let labels = |comp: &Value| -> Vec<String> {
        comp["items"].as_array().unwrap().iter().map(|i| i["label"].as_str().unwrap().to_string()).collect()
    };
    let all = labels(&comp);
    for want in ["SendMsg", "COLOR_RED", "count", "main", "new"] {
        assert!(all.iter().any(|l| l == want), "{want} missing from {all:?}");
    }
    // cursor after "Se": list is filtered server-side
    let some = labels(&c.request(20, "textDocument/completion", pos(6, 6)));
    assert!(some.contains(&"SendMsg".to_string()) && !some.contains(&"COLOR_RED".to_string()), "{some:?}");

    // word inside a directive with no symbol behind it (`a_test` in #include)
    let hover = c.request(21, "textDocument/hover", pos(0, 12));
    assert!(hover.is_null(), "{hover}");

    // hover on native from include
    let hover = c.request(3, "textDocument/hover", pos(6, 6));
    let text = hover["contents"]["value"].as_str().unwrap();
    assert!(text.contains("native SendMsg(playerid, color, const msg[])"), "{text}");
    assert!(text.contains("Sends a message.") && text.contains("a_test.inc"), "{text}");

    // definition jumps into the include file
    let def = c.request(4, "textDocument/definition", pos(6, 6));
    assert!(def[0]["uri"].as_str().unwrap().ends_with("include/a_test.inc"), "{def}");
    assert_eq!(def[0]["range"]["start"]["line"], json!(1));

    // definition of a local
    let def = c.request(5, "textDocument/definition", pos(6, 13));
    assert_eq!(def[0]["range"]["start"], json!({"line": 5, "character": 8}));

    // signature help after the first comma
    let sig = c.request(6, "textDocument/signatureHelp", pos(6, 19));
    assert_eq!(sig["signatures"][0]["label"], json!("native SendMsg(playerid, color, const msg[])"));
    assert_eq!(sig["activeParameter"], json!(1));

    // references of local
    let refs = c.request(7, "textDocument/references", json!({"textDocument": {"uri": uri}, "position": {"line": 5, "character": 9}, "context": {"includeDeclaration": true}}));
    assert_eq!(refs.as_array().unwrap().len(), 2);
    let refs = c.request(17, "textDocument/references", json!({"textDocument": {"uri": uri}, "position": {"line": 5, "character": 9}, "context": {"includeDeclaration": false}}));
    assert_eq!(refs[0]["range"]["start"]["line"], json!(6), "{refs}");
    assert_eq!(refs.as_array().unwrap().len(), 1);
    let refs = c.request(18, "textDocument/references", json!({"textDocument": {"uri": uri}, "position": {"line": 6, "character": 6}, "context": {"includeDeclaration": false}}));
    assert_eq!(refs.as_array().unwrap().len(), 1, "{refs}"); // SendMsg: only the call, not the native

    let syms = c.request(8, "textDocument/documentSymbol", json!({"textDocument": {"uri": uri}}));
    assert_eq!(syms[0]["name"], json!("main"));

    // semantic tokens: [deltaLine, deltaStart, length, type, modifiers]
    // main=function, count=variable, SendMsg=function+defaultLibrary (native), COLOR_RED=macro
    let sem = c.request(10, "textDocument/semanticTokens/full", json!({"textDocument": {"uri": uri}}));
    assert_eq!(
        sem["data"],
        json!([3, 0, 4, 0, 0, 2, 8, 5, 4, 0, 1, 4, 7, 0, 1, 0, 8, 5, 4, 0, 0, 7, 9, 1, 0])
    );

    let hl = c.request(13, "textDocument/documentHighlight", pos(6, 13));
    let lines: Vec<u64> = hl.as_array().unwrap().iter().map(|h| h["range"]["start"]["line"].as_u64().unwrap()).collect();
    assert_eq!(lines, [5, 6], "{hl}");

    let hints = c.request(14, "textDocument/inlayHint", json!({"textDocument": {"uri": uri},
        "range": {"start": {"line": 0, "character": 0}, "end": {"line": 8, "character": 0}}}));
    let got: Vec<(u64, u64, &str)> = hints.as_array().unwrap().iter()
        .map(|h| (h["position"]["line"].as_u64().unwrap(), h["position"]["character"].as_u64().unwrap(), h["label"].as_str().unwrap()))
        .collect();
    assert_eq!(got, [(6, 12, "playerid:"), (6, 19, "color:"), (6, 30, "msg:")]);

    // main() body: `{` on line 4, `}` on line 7 stays visible
    let folds = c.request(15, "textDocument/foldingRange", json!({"textDocument": {"uri": uri}}));
    assert_eq!(folds, json!([{"startLine": 4, "endLine": 6, "kind": "region"}]));

    // an exact match comes first
    let ws = c.request(16, "workspace/symbol", json!({"query": "main"}));
    assert_eq!(ws[0]["name"], json!("main"), "{ws}");
    let ws = c.request(12, "workspace/symbol", json!({"query": "sndmsg"}));
    assert_eq!(ws[0]["name"], json!("SendMsg"), "{ws}");
    assert!(ws[0]["location"]["uri"].as_str().unwrap().ends_with("include/a_test.inc"));
    assert_eq!(ws.as_array().unwrap().len(), 1);

    // incremental edit, then a delta against the previous tokens: rename `count` -> `counter` in the call
    let id = sem["resultId"].as_str().unwrap().to_string();
    c.notify("textDocument/didChange", json!({"textDocument": {"uri": uri, "version": 2},
        "contentChanges": [{"range": {"start": {"line": 6, "character": 17}, "end": {"line": 6, "character": 17}}, "text": "er"}]}));
    let delta = c.request(11, "textDocument/semanticTokens/full/delta", json!({"textDocument": {"uri": uri}, "previousResultId": id}));
    // `counter` is unknown now: the call's token for it disappears, nothing else changes
    assert_eq!(delta["edits"], json!([{"start": 15, "deleteCount": 10, "data": [0, 17, 9, 1, 0]}]), "{delta}");

    // diagnostics: only the missing include
    let diag = c.notifications.iter().find(|n| n["method"] == "textDocument/publishDiagnostics").unwrap();
    let msgs: Vec<&str> = diag["params"]["diagnostics"].as_array().unwrap().iter().map(|d| d["message"].as_str().unwrap()).collect();
    assert_eq!(msgs, ["cannot find include file \"missing\""]);

    // the include appears, the file is saved: the warning goes away
    std::fs::write(dir.join("include/missing.inc"), "").unwrap();
    c.notify("textDocument/didSave", json!({"textDocument": {"uri": uri}}));
    c.request(19, "textDocument/documentSymbol", json!({"textDocument": {"uri": uri}}));
    let diag = c.notifications.iter().rev().find(|n| n["method"] == "textDocument/publishDiagnostics").unwrap();
    assert_eq!(diag["params"]["diagnostics"], json!([]), "{diag}");

    c.request(9, "shutdown", Value::Null);
    c.notify("exit", Value::Null);
    assert!(c.child.wait().unwrap().success());
}

fn spawn_client() -> Client {
    let mut child = Command::new(env!("CARGO_BIN_EXE_pawn-lsp"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdin = child.stdin.take().unwrap();
    let stdout = BufReader::new(child.stdout.take().unwrap());
    Client { child, stdin, stdout, notifications: vec![] }
}

/// A module opened on its own sees the gamemode that includes it (found via open.mp config.json).
#[test]
fn module_sees_main_file() {
    let dir = Workspace::new("main");
    std::fs::create_dir_all(dir.join("gamemodes")).unwrap();
    std::fs::create_dir_all(dir.join("include")).unwrap();
    std::fs::write(dir.join("config.json"), r#"{"pawn": {"main_scripts": ["gm 1"]}}"#).unwrap();
    std::fs::write(dir.join("include/lib.inc"), "native LibCall();
").unwrap();
    std::fs::write(dir.join("gamemodes/gm.pwn"), "#include <lib>
new gMoney[100];
#include \"mod.inc\"
").unwrap();
    let module = dir.join("gamemodes/mod.inc");
    let src = "stock GiveMoney(playerid) { gMoney[playerid]++; LibCall(); }
";
    std::fs::write(&module, src).unwrap();
    let uri = url_of(&module);

    let mut c = spawn_client();
    c.request(1, "initialize", json!({"capabilities": {}, "rootUri": url_of(&dir)}));
    c.notify("initialized", json!({}));
    c.notify("textDocument/didOpen", json!({"textDocument": {"uri": uri, "languageId": "pawn", "version": 1, "text": src}}));
    let def = c.request(2, "textDocument/definition", json!({"textDocument": {"uri": uri}, "position": {"line": 0, "character": 30}}));
    assert!(def[0]["uri"].as_str().unwrap().ends_with("gamemodes/gm.pwn"), "{def}");
    let hover = c.request(3, "textDocument/hover", json!({"textDocument": {"uri": uri}, "position": {"line": 0, "character": 50}}));
    assert!(hover["contents"]["value"].as_str().unwrap().contains("native LibCall()"), "{hover}");
    c.request(4, "shutdown", Value::Null);
    c.notify("exit", Value::Null);
    assert!(c.child.wait().unwrap().success());
}

#[test]
fn rename_is_guarded() {
    let dir = Workspace::new("rename");
    std::fs::create_dir_all(dir.join("include")).unwrap();
    std::fs::write(dir.join("include/lib.inc"), "native LibCall();\n").unwrap();
    let main = dir.join("gm.pwn");
    let src = "#include <lib>\n\
        #define CALL_HELPER Helper(1)\n\
        #if defined Helper\n\
        #endif\n\
        forward OnTimer();\n\
        public OnTimer() { Helper(2); }\n\
        stock Helper(value) { new tmp = value; return tmp + gGlobal; }\n\
        new gGlobal;\n\
        main() { CALL_HELPER; LibCall(); }\n\
        @Tick() {}\n";
    std::fs::write(&main, src).unwrap();
    let uri = url_of(&main);
    let mut c = spawn_client();
    c.request(1, "initialize", json!({"capabilities": {}, "rootUri": url_of(&dir)}));
    c.notify("initialized", json!({}));
    c.notify("textDocument/didOpen", json!({"textDocument": {"uri": uri, "languageId": "pawn", "version": 1, "text": src}}));
    let at = |line: u32, character: u32, new: &str| {
        json!({"textDocument": {"uri": uri}, "position": {"line": line, "character": character}, "newName": new})
    };
    let edits = |r: &Value| -> Vec<(u64, u64)> {
        let mut v: Vec<(u64, u64)> = r["result"]["changes"][&uri].as_array().unwrap().iter()
            .map(|e| (e["range"]["start"]["line"].as_u64().unwrap(), e["range"]["start"]["character"].as_u64().unwrap()))
            .collect();
        v.sort();
        v
    };
    let error = |r: &Value| r["error"]["message"].as_str().unwrap_or("").to_string();

    // function: code and preprocessor lines, plus a warning about the macro hits
    let r = c.call(2, "textDocument/rename", at(6, 8, "Assist"));
    assert_eq!(edits(&r), [(1, 20), (2, 12), (5, 19), (6, 6)], "{r}");
    let warn = c.notifications.iter().find(|n| n["method"] == "window/showMessage").expect("macro warning");
    assert!(warn["params"]["message"].as_str().unwrap().contains("2 in gm.pwn"), "{warn}");

    assert!(error(&c.call(3, "textDocument/rename", at(5, 9, "OnTick"))).contains("public"));
    assert!(error(&c.call(4, "textDocument/rename", at(8, 25, "Call"))).contains("native"));
    assert!(error(&c.call(12, "textDocument/rename", at(8, 1, "start"))).contains("entry point"));
    assert!(error(&c.call(13, "textDocument/rename", at(9, 1, "Tick"))).contains("public"));
    assert!(error(&c.call(5, "textDocument/prepareRename", at(6, 23, ""))).contains("not declared")); // `new`
    assert!(error(&c.call(6, "textDocument/rename", at(6, 8, "1abc"))).contains("not a valid"));
    // locals: clash with a later local of the same scope, or with a global
    assert!(error(&c.call(7, "textDocument/rename", at(6, 15, "tmp"))).contains("already exists"));
    assert!(error(&c.call(8, "textDocument/rename", at(6, 27, "gGlobal"))).contains("already exists"));
    let r = c.call(9, "textDocument/rename", at(6, 27, "copy"));
    assert_eq!(edits(&r), [(6, 26), (6, 46)], "{r}");
    // global: a local of that name where the global is used would capture it
    assert!(error(&c.call(14, "textDocument/rename", at(7, 5, "tmp"))).contains("is a local"));
    assert!(error(&c.call(15, "textDocument/rename", at(7, 5, "value"))).contains("is a local"));
    let r = c.call(16, "textDocument/rename", at(7, 5, "gTotal"));
    assert_eq!(edits(&r), [(6, 52), (7, 4)], "{r}");
    let r = c.call(10, "textDocument/prepareRename", at(6, 27, ""));
    assert_eq!(r["result"]["start"], json!({"line": 6, "character": 26}), "{r}");

    c.request(11, "shutdown", Value::Null);
    c.notify("exit", Value::Null);
    assert!(c.child.wait().unwrap().success());
}

/// Rename stays inside the program of the file and leaves vendored includes alone.
#[test]
fn rename_stays_in_program() {
    let dir = Workspace::new("programs");
    for d in ["gamemodes", "filterscripts", "pawno/include"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    std::fs::write(dir.join("pawno/include/vendor.inc"), "stock VendorHelper() {}\n").unwrap();
    let gm_src = "#include <vendor>\nstock Helper() {}\nmain() { Helper(); VendorHelper(); }\n";
    let fs_src = "stock Helper() {}\nstock Other() { Helper(); }\n";
    let (gm, fs) = (dir.join("gamemodes/gm.pwn"), dir.join("filterscripts/fs.pwn"));
    std::fs::write(&gm, gm_src).unwrap();
    std::fs::write(&fs, fs_src).unwrap();
    let (gm_uri, fs_uri) = (url_of(&gm), url_of(&fs));
    let mut c = spawn_client();
    c.request(1, "initialize", json!({"capabilities": {}, "rootUri": url_of(&dir)}));
    c.notify("initialized", json!({}));
    for (uri, text) in [(&gm_uri, gm_src), (&fs_uri, fs_src)] {
        c.notify("textDocument/didOpen", json!({"textDocument": {"uri": uri, "languageId": "pawn", "version": 1, "text": text}}));
    }
    let at = |line: u32, character: u32, new: &str| {
        json!({"textDocument": {"uri": gm_uri}, "position": {"line": line, "character": character}, "newName": new})
    };

    // fs.pwn has its own Helper and an Other: neither is part of the gamemode
    let r = c.call(2, "textDocument/rename", at(1, 7, "Other"));
    let changes = r["result"]["changes"].as_object().unwrap_or_else(|| panic!("{r}"));
    assert_eq!(changes.keys().collect::<Vec<_>>(), [&gm_uri], "{r}");
    assert_eq!(changes[&gm_uri].as_array().unwrap().len(), 2, "{r}");

    let r = c.call(3, "textDocument/rename", at(2, 21, "Mine"));
    assert!(r["error"]["message"].as_str().unwrap_or("").contains("library include vendor.inc"), "{r}");

    c.request(4, "shutdown", Value::Null);
    c.notify("exit", Value::Null);
    assert!(c.child.wait().unwrap().success());
}

fn url_of(p: &std::path::Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    if s.starts_with('/') {
        format!("file://{s}")
    } else {
        format!("file:///{s}")
    }
}
