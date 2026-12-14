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
  // Windows allows quoted PATH entries: "C:\Program Files\pawn-lsp". Relative entries like `.` would be
  // resolved against the workspace the server starts in, so they are skipped.
  const dirs = (env.PATH ?? env.Path ?? '').split(path.delimiter).map((d) => d.replace(/^"(.*)"$/, '$1'));
  for (const dir of dirs.filter((d) => path.isAbsolute(d))) {
    const found = check(path.join(dir, BINARY));
    if (found) {
      return found;
    }
  }
  const cargoHome = env.CARGO_HOME || path.join(os.homedir(), '.cargo');
  return check(path.join(cargoHome, 'bin', BINARY)) ?? { tried };
}
