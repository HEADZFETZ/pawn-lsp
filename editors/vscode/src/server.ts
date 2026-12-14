import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';

export const BINARY = process.platform === 'win32' ? 'pawn-lsp.exe' : 'pawn-lsp';

/** A file that can be started: on Unix a pawn-lsp without the execute bit is skipped, so the next candidate gets a chance. */
function isExecutable(p: string): boolean {
  try {
    if (!fs.statSync(p).isFile()) {
      return false;
    }
    if (process.platform !== 'win32') {
      fs.accessSync(p, fs.constants.X_OK);
    }
    return true;
  } catch {
    return false;
  }
}

function expandHome(p: string): string {
  return p === '~' || p.startsWith('~/') || p.startsWith('~\\') ? path.join(os.homedir(), p.slice(1)) : p;
}

/**
 * Absolute PATH entries. Windows allows quoted ones: "C:\Program Files\pawn-lsp". Relative entries like `.` are
 * resolved against the working directory of whoever looks them up, which for pawn-lsp and pawncc is inside the
 * workspace, so they are skipped.
 */
function pathDirs(env: NodeJS.ProcessEnv): string[] {
  return (env.PATH ?? env.Path ?? '')
    .split(path.delimiter)
    .map((d) => d.replace(/^"(.*)"$/, '$1'))
    .filter((d) => path.isAbsolute(d));
}

/**
 * `pawn.compiler.path` as it may be passed to pawn-lsp, or undefined for no compiler. A trusted workspace gets it
 * unchanged. Otherwise the workspace must not be able to supply the program: pawn-lsp resolves a path with a slash
 * against the workspace root, and a bare name searched in PATH by pawncc's process could hit a relative entry like
 * `.` in the folder it compiles in. So such paths are refused and a bare name is looked up here, in absolute PATH
 * entries only.
 */
export function compilerForWorkspace(configured: string, trusted: boolean, env: NodeJS.ProcessEnv = process.env): string | undefined {
  const p = configured.trim();
  if (!p || trusted || path.isAbsolute(p)) {
    return p || undefined;
  }
  if (/[\\/]/.test(p)) {
    return undefined;
  }
  // like Rust's Command on Windows, which adds .exe to a name without extension
  const names = process.platform === 'win32' && !path.extname(p) ? [`${p}.exe`, p] : [p];
  for (const dir of pathDirs(env)) {
    for (const name of names) {
      if (isExecutable(path.join(dir, name))) {
        return path.join(dir, name);
      }
    }
  }
  return undefined;
}

export interface Lookup {
  /** `pawn.server.path` */
  configured: string;
  extensionPath: string;
  workspaceRoot?: string;
  /** `vscode.workspace.isTrusted`: an untrusted workspace must not supply the executable */
  trusted?: boolean;
  env?: NodeJS.ProcessEnv;
}

/**
 * The pawn-lsp executable to start: the configured path, the binary bundled in `server/`, `PATH`, then
 * `~/.cargo/bin` (where `cargo install` puts it; editors started from a desktop shortcut often lack it in `PATH`).
 * Returns the candidates that were tried when none exists.
 */
export function findServer(l: Lookup): { path: string } | { tried: string[]; untrusted?: string } {
  const env = l.env ?? process.env;
  const tried: string[] = [];
  const check = (p: string) => {
    tried.push(p);
    return isExecutable(p) ? { path: p } : undefined;
  };
  if (l.configured.trim()) {
    let p = expandHome(l.configured.trim());
    if (!path.isAbsolute(p) && l.workspaceRoot) {
      if (l.trusted === false) {
        return { tried, untrusted: p };
      }
      p = path.join(l.workspaceRoot, p);
    }
    return check(p) ?? { tried };
  }
  const bundled = check(path.join(l.extensionPath, 'server', BINARY));
  if (bundled) {
    return bundled;
  }
  for (const dir of pathDirs(env)) {
    const found = check(path.join(dir, BINARY));
    if (found) {
      return found;
    }
  }
  const cargoHome = env.CARGO_HOME || path.join(os.homedir(), '.cargo');
  return check(path.join(cargoHome, 'bin', BINARY)) ?? { tried };
}
