//! Optional: run `pawncc` on save and turn its output into diagnostics.

use serde::Deserialize;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CompilerCfg {
    /// pawncc executable
    pub path: String,
    /// extra arguments, e.g. ["-;+", "-(+", "-d3"]
    #[serde(default)]
    pub args: Vec<String>,
    /// file to compile (relative to the workspace root); default: the saved .pwn/.p file
    #[serde(default)]
    pub main: Option<String>,
}

pub struct CDiag {
    pub file: PathBuf,
    pub line_from: u32,
    pub line_to: u32,
    pub error: bool,
    pub msg: String,
}

/// A running compile that another thread can kill.
pub struct Running {
    pub child: Arc<Mutex<Child>>,
    dir: PathBuf,
    out: PathBuf,
    log: PathBuf,
}

/// Start pawncc; `tag` keeps files of overlapping runs apart.
pub fn spawn(cfg: &CompilerCfg, file: &Path, includes: &[PathBuf], tag: u64) -> Result<Running, String> {
    let dir = file.parent().unwrap_or(Path::new(".")).to_path_buf();
    let base = std::env::temp_dir().join(format!("pawn-lsp-{}-{tag}", std::process::id()));
    let (out, log) = (base.with_extension("amx"), base.with_extension("log"));
    // output goes to a file, not a pipe: nobody has to drain it while waiting
    let log_file = File::create(&log).map_err(|e| format!("pawn-lsp: {e}"))?;
    let child = Command::new(&cfg.path)
        .current_dir(&dir)
        .arg(file)
        .args(includes.iter().map(|p| format!("-i{}", p.display())))
        .arg(format!("-o{}", out.display()))
        .args(&cfg.args)
        .stdin(Stdio::null())
        .stdout(log_file.try_clone().map_err(|e| format!("pawn-lsp: {e}"))?)
        .stderr(log_file)
        .spawn()
        .map_err(|e| format!("pawn-lsp: cannot run compiler '{}': {e}", cfg.path))?;
    Ok(Running { child: Arc::new(Mutex::new(child)), dir, out, log })
}

impl Running {
    /// Wait for the compiler (or its kill), clean up, return diagnostics.
    pub fn wait(self) -> Vec<CDiag> {
        loop {
            match self.child.lock().unwrap().try_wait() {
                Ok(None) => {}
                _ => break,
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let text = std::fs::read(&self.log).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let _ = std::fs::remove_file(&self.out);
        let _ = std::fs::remove_file(&self.log);
        text.lines().filter_map(|l| parse_line(l, &self.dir)).collect()
    }
}

/// `path(12) : error 017: undefined symbol "x"` or `path(3 -- 5) : warning 203: ...`
pub fn parse_line(line: &str, dir: &Path) -> Option<CDiag> {
    let idx = line.find(") : ")?;
    let head = &line[..idx];
    let p = head.rfind('(')?;
    let mut nums = head[p + 1..].split("--").map(|s| s.trim().parse::<u32>());
    let from = nums.next()?.ok()?;
    let to = nums.next().and_then(Result::ok).unwrap_or(from);
    let msg = line[idx + 4..].trim();
    Some(CDiag {
        file: dir.join(head[..p].trim()),
        line_from: from.saturating_sub(1),
        line_to: to.max(from).saturating_sub(1),
        error: msg.starts_with("error") || msg.starts_with("fatal"),
        msg: msg.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pawncc_output() {
        let dir = Path::new("/gm");
        let d = parse_line(r#"/gm/x (1)/gm.pwn(12) : error 017: undefined symbol "foo""#, dir).unwrap();
        assert_eq!(d.file, Path::new("/gm/x (1)/gm.pwn"));
        assert_eq!((d.line_from, d.line_to, d.error), (11, 11, true));
        assert_eq!(d.msg, r#"error 017: undefined symbol "foo""#);
        let d = parse_line("inc.inc(3 -- 5) : warning 203: symbol is never used: \"a\"", dir).unwrap();
        assert_eq!(d.file, Path::new("/gm/inc.inc"));
        assert_eq!((d.line_from, d.line_to, d.error), (2, 4, false));
        assert!(!parse_line("a.inc(27) : user warning: legacy wrapper.", dir).unwrap().error);
        assert!(parse_line("a.pwn(1) : fatal error 100: cannot read", dir).unwrap().error);
        assert!(parse_line("Pawn compiler 3.10.10", dir).is_none());
        assert!(parse_line("1 Error.", dir).is_none());
    }
}
