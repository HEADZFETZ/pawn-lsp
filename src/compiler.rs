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
    /// private folder of this run: log and .amx
    tmp: PathBuf,
}

/// Start pawncc; `tag` keeps files of overlapping runs apart.
pub fn spawn(cfg: &CompilerCfg, file: &Path, includes: &[PathBuf], tag: u64) -> Result<Running, String> {
    let dir = file.parent().unwrap_or(Path::new(".")).to_path_buf();
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    let tmp = std::env::temp_dir().join(format!("pawn-lsp-{}-{tag}-{nanos}", std::process::id()));
    // created here, owner-only: nobody else can have planted a link where the log is opened
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(&tmp).map_err(|e| format!("pawn-lsp: {e}"))?;
    let out = tmp.join("out.amx");
    let started = File::create(tmp.join("compile.log")).and_then(|log_file| {
        // output goes to a file, not a pipe: nobody has to drain it while waiting
        Command::new(&cfg.path)
            .current_dir(&dir)
            .arg(file)
            .args(includes.iter().map(|p| format!("-i{}", p.display())))
            .arg(format!("-o{}", out.display()))
            .args(cfg.args.iter().filter(|a| kept(a)))
            .stdin(Stdio::null())
            .stdout(log_file.try_clone()?)
            .stderr(log_file)
            .spawn()
    });
    match started {
        Ok(child) => Ok(Running { child: Arc::new(Mutex::new(child)), dir, tmp }),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&tmp);
            Err(format!("pawn-lsp: cannot run compiler '{}': {e}", cfg.path))
        }
    }
}

/// `-o`/`-e` (also `/o`, `/e`) would send the .amx or the error list somewhere the server does not read or clean up,
/// maybe over the real build output.
fn kept(arg: &str) -> bool {
    !matches!(arg.as_bytes(), [b'-' | b'/', b'o' | b'e', ..])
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
        let text = std::fs::read(self.tmp.join("compile.log")).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
        let _ = std::fs::remove_dir_all(&self.tmp);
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
    fn drops_output_args() {
        assert!(!kept("-oC:/build/gm.amx") && !kept("-eerrors.txt") && !kept("/ogm") && !kept("/e"));
        assert!(kept("-;+") && kept("-O1") && kept("-d3") && kept("-(+"));
    }

    #[test]
    fn failed_start_leaves_no_files() {
        let cfg = CompilerCfg { path: "pawn-lsp-no-such-compiler".into(), args: vec![], main: None };
        let tag = u64::MAX - u64::from(std::process::id());
        assert!(spawn(&cfg, Path::new("gm.pwn"), &[], tag).is_err());
        let prefix = format!("pawn-lsp-{}-{tag}-", std::process::id());
        let left = std::fs::read_dir(std::env::temp_dir()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with(&prefix));
        assert!(!left);
    }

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
