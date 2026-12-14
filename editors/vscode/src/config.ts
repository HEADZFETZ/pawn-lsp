import * as path from 'path';

/** Settings as the extension reads them (`pawn.*`). */
export interface Settings {
  includePaths: string[];
  mainFile: string;
  compilerPath: string;
  compilerArgs: string[];
  compilerMain: string;
}

/**
 * pawn-lsp runs a compiler path with a slash relative to the workspace root (a bare name comes from PATH), so in an
 * untrusted workspace such a path could start a program the workspace brings along.
 */
export function isWorkspaceRelative(p: string): boolean {
  return !path.isAbsolute(p) && /[\\/]/.test(p);
}

/**
 * `initializationOptions` of pawn-lsp, see the README of the server. Empty settings are left out, and so is a
 * workspace-relative compiler while the workspace is not trusted.
 */
export function initializationOptions(s: Settings, trusted = true): Record<string, unknown> {
  const opts: Record<string, unknown> = {};
  const includePaths = s.includePaths.map((p) => p.trim()).filter(Boolean);
  if (includePaths.length) {
    opts.includePaths = includePaths;
  }
  if (s.mainFile.trim()) {
    opts.mainFile = s.mainFile.trim();
  }
  if (s.compilerPath.trim() && (trusted || !isWorkspaceRelative(s.compilerPath.trim()))) {
    const compiler: Record<string, unknown> = { path: s.compilerPath.trim(), args: s.compilerArgs };
    if (s.compilerMain.trim()) {
      compiler.main = s.compilerMain.trim();
    }
    opts.compiler = compiler;
  }
  return opts;
}

/** Settings whose change needs a new server: it reads them only on start. */
export const RESTART_SETTINGS = ['pawn.server.path', 'pawn.includePaths', 'pawn.mainFile', 'pawn.compiler'];
