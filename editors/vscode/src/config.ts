/** Settings as the extension reads them (`pawn.*`). */
export interface Settings {
  includePaths: string[];
  mainFile: string;
  compilerPath: string;
  compilerArgs: string[];
  compilerMain: string;
}

/**
 * `initializationOptions` of pawn-lsp, see the README of the server. Empty settings are left out. In an untrusted
 * workspace the compiler path must come from `compilerForWorkspace` first.
 */
export function initializationOptions(s: Settings): Record<string, unknown> {
  const opts: Record<string, unknown> = {};
  const includePaths = s.includePaths.map((p) => p.trim()).filter(Boolean);
  if (includePaths.length) {
    opts.includePaths = includePaths;
  }
  if (s.mainFile.trim()) {
    opts.mainFile = s.mainFile.trim();
  }
  if (s.compilerPath.trim()) {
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
