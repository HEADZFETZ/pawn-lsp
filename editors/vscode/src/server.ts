import * as fs from 'fs';
import * as os from 'os';
import * as path from 'path';

export const BINARY = process.platform === 'win32' ? 'pawn-lsp.exe' : 'pawn-lsp';

function isFile(p: string): boolean {
  try {
    return fs.statSync(p).isFile();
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
  env?: NodeJS.ProcessEnv;
}

/**
 * The pawn-lsp executable to start: the configured path, the binary bundled in `server/`, `PATH`, then
 * `~/.cargo/bin` (where `cargo install` puts it; editors started from a desktop shortcut often lack it in `PATH`).
 * Returns the candidates that were tried when none exists.
 */
export function findServer(l: Lookup): { path: string } | { tried: string[] } {
  const env = l.env ?? process.env;
  const tried: string[] = [];
  const check = (p: string) => {
    tried.push(p);
    return isFile(p) ? { path: p } : undefined;
  };
  if (l.configured.trim()) {
    let p = expandHome(l.configured.trim());
    if (!path.isAbsolute(p) && l.workspaceRoot) {
      p = path.join(l.workspaceRoot, p);
    }
    return check(p) ?? { tried };
  }
  const bundled = check(path.join(l.extensionPath, 'server', BINARY));
  if (bundled) {
    return bundled;
  }
  for (const dir of (env.PATH ?? env.Path ?? '').split(path.delimiter).filter(Boolean)) {
    const found = check(path.join(dir, BINARY));
    if (found) {
      return found;
    }
  }
  const cargoHome = env.CARGO_HOME || path.join(os.homedir(), '.cargo');
  return check(path.join(cargoHome, 'bin', BINARY)) ?? { tried };
}
