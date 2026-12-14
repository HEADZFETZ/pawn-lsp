import * as cp from 'child_process';
import * as vscode from 'vscode';
import { LanguageClient, LanguageClientOptions, ServerOptions } from 'vscode-languageclient/node';
import { initializationOptions, RESTART_SETTINGS } from './config';
import { HEAD_LINES, isPawnInclude } from './incDetect';
import { compilerForWorkspace, findServer } from './server';

let client: LanguageClient | undefined;
/** Set once a PAWN file or project asked for the server; settings changes restart it only then. */
let wanted = false;
let disposed = false;
// start, restart and stop run one after another, so a server is never spawned while another one still stops
let queue: Promise<void> = Promise.resolve();
/** Gives up the start in progress: a server that never answers initialize must not hold the queue. */
let abortStart: ((why: string) => void) | undefined;
// the tests shorten it through the environment
const START_TIMEOUT_MS = Number(process.env.PAWN_LSP_START_TIMEOUT_MS) || 30_000;

function enqueue(op: () => Promise<void>): Promise<void> {
  queue = queue.then(op).catch((e) => output.error(`${e instanceof Error ? e.message : String(e)}`));
  return queue;
}
let output: vscode.LogOutputChannel;
/** `.inc` files this extension switched to PAWN; switching one back by hand is not undone. */
const switched = new Set<string>();

function workspaceRoot(): vscode.WorkspaceFolder | undefined {
  // pawn-lsp works on the first workspace folder, like it does in every other editor
  return vscode.workspace.workspaceFolders?.[0];
}

// settings.json is not checked against the schema: a mistyped value must not break the start, and the server drops
// all options when one of them has the wrong type
const str = (v: unknown): string => (typeof v === 'string' ? v : '');
const strings = (v: unknown): string[] => (Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : []);

function readSettings() {
  const root = workspaceRoot();
  const c = vscode.workspace.getConfiguration('pawn', root?.uri);
  return {
    serverPath: str(c.get('server.path')),
    settings: {
      includePaths: strings(c.get('includePaths')),
      mainFile: str(c.get('mainFile')),
      compilerPath: str(c.get('compiler.path')),
      compilerArgs: strings(c.get('compiler.args')),
      compilerMain: str(c.get('compiler.main')),
    },
  };
}

async function start(context: vscode.ExtensionContext): Promise<void> {
  if (disposed || client) {
    return;
  }
  const root = workspaceRoot();
  const { serverPath, settings } = readSettings();
  const trusted = vscode.workspace.isTrusted;
  const found = findServer({
    configured: serverPath,
    extensionPath: context.extensionPath,
    workspaceRoot: root?.uri.fsPath,
    trusted,
  });
  if ('untrusted' in found && found.untrusted) {
    output.warn(`pawn.server.path "${serverPath}" is relative to the workspace, which is not trusted: not started`);
    void vscode.window.showWarningMessage(
      'PAWN: pawn.server.path is relative to the workspace. pawn-lsp starts once you trust the workspace.',
    );
    return;
  }
  if (!('path' in found)) {
    output.error(`pawn-lsp not found. Tried:\n  ${found.tried.join('\n  ')}`);
    const where = serverPath.trim() ? `at "${serverPath}" (pawn.server.path)` : 'next to the extension, in PATH or in ~/.cargo/bin';
    // not awaited: the notification stays open until it is dismissed, and activation and restarts must not wait for it
    void vscode.window
      .showErrorMessage(
        `PAWN: pawn-lsp was not found ${where}. Install it with \`cargo install --path .\` in the pawn-lsp repository or set pawn.server.path.`,
        'Open Settings',
        'Show Output',
      )
      .then((pick) => {
        if (pick === 'Open Settings') {
          void vscode.commands.executeCommand('workbench.action.openSettings', 'pawn.server.path');
        } else if (pick === 'Show Output') {
          output.show();
        }
      });
    return;
  }
  const compilerPath = compilerForWorkspace(settings.compilerPath, trusted);
  if (settings.compilerPath.trim() && !compilerPath) {
    output.warn(`pawn.compiler.path "${settings.compilerPath}" may resolve inside the workspace, which is not trusted: compiler off`);
  } else if (compilerPath && compilerPath !== settings.compilerPath.trim()) {
    output.info(`pawn.compiler.path "${settings.compilerPath}" resolved to ${compilerPath} (workspace not trusted)`);
  }
  output.info(`Starting ${found.path}`);
  // spawned here and not by the client, so a start that hangs can be ended
  let child: cp.ChildProcess | undefined;
  let abandoned = false;
  const serverOptions: ServerOptions = () => {
    if (abandoned) {
      return Promise.reject(new Error('start abandoned'));
    }
    child = cp.spawn(found.path, [], { cwd: root?.uri.fsPath });
    return Promise.resolve(child);
  };
  const clientOptions: LanguageClientOptions = {
    documentSelector: [{ scheme: 'file', language: 'pawn' }],
    initializationOptions: initializationOptions({ ...settings, compilerPath: compilerPath ?? '' }),
    outputChannel: output,
  };
  const c = new LanguageClient('pawn', 'PAWN Language Server', serverOptions, clientOptions);
  let timer: NodeJS.Timeout | undefined;
  let aborted = false;
  const gaveUp = new Promise<string>((resolve) => {
    timer = setTimeout(() => resolve(`pawn-lsp did not answer initialize within ${START_TIMEOUT_MS / 1000} s`), START_TIMEOUT_MS);
    abortStart = (why) => {
      aborted = true;
      resolve(why);
    };
  });
  const started = c.start();
  started.catch(() => undefined);
  try {
    const why = await Promise.race([started.then(() => undefined), gaveUp]);
    if (why !== undefined) {
      throw new Error(why);
    }
    client = c;
  } catch (e) {
    abandoned = true;
    child?.kill();
    output.error(`pawn-lsp failed to start: ${e instanceof Error ? e.message : String(e)}`);
    if (!aborted) {
      void vscode.window.showErrorMessage('PAWN: pawn-lsp failed to start. See the output for details.', 'Show Output').then((p) => {
        if (p) {
          output.show();
        }
      });
    }
  } finally {
    clearTimeout(timer);
    abortStart = undefined;
  }
}

async function stop(): Promise<void> {
  const c = client;
  client = undefined;
  await c?.stop().catch(() => undefined);
}

function ensureStarted(context: vscode.ExtensionContext): Promise<void> {
  if (wanted) {
    return queue;
  }
  wanted = true;
  return enqueue(() => start(context));
}

function restart(context: vscode.ExtensionContext): Promise<void> {
  wanted = true;
  // a start that is still waiting for the server is replaced right away instead of after its timeout
  abortStart?.('replaced by a restart');
  return enqueue(async () => {
    await stop();
    await start(context);
  });
}

/** Opens a plain-text `.inc` that reads like PAWN as PAWN; see incDetect.ts. */
function detectInclude(doc: vscode.TextDocument): void {
  const key = doc.uri.toString();
  if (
    doc.languageId !== 'plaintext' ||
    doc.uri.scheme !== 'file' ||
    switched.has(key) ||
    !vscode.workspace.getConfiguration('pawn').get('detectIncludeFiles', true)
  ) {
    return;
  }
  const head = doc.getText(new vscode.Range(0, 0, Math.min(doc.lineCount, HEAD_LINES), 0));
  if (isPawnInclude(doc.uri.fsPath, head)) {
    switched.add(key);
    void vscode.languages.setTextDocumentLanguage(doc, 'pawn');
  }
}

export async function activate(context: vscode.ExtensionContext): Promise<void> {
  output = vscode.window.createOutputChannel('PAWN LSP', { log: true });
  context.subscriptions.push(
    output,
    vscode.commands.registerCommand('pawn.restartServer', () => restart(context)),
    vscode.commands.registerCommand('pawn.showOutput', () => output.show()),
    vscode.workspace.onDidOpenTextDocument((doc) => {
      detectInclude(doc);
      if (doc.languageId === 'pawn') {
        void ensureStarted(context);
      }
    }),
    // a server or compiler path relative to the workspace may be used once the workspace is trusted
    vscode.workspace.onDidGrantWorkspaceTrust(() => {
      if (wanted) {
        void restart(context);
      }
    }),
    vscode.workspace.onDidChangeConfiguration((e) => {
      if (wanted && RESTART_SETTINGS.some((s) => e.affectsConfiguration(s))) {
        void restart(context);
      }
    }),
  );
  vscode.workspace.textDocuments.forEach(detectInclude);

  // the server also answers workspace symbol searches, so start it in a PAWN project even before a file is opened
  // no exclude argument: an explicit one would replace files.exclude, and this also runs in unrelated workspaces
  // (activation on plain-text files for the .inc detection)
  const pawnOpen = vscode.workspace.textDocuments.some((d) => d.languageId === 'pawn');
  if (pawnOpen || (vscode.workspace.workspaceFolders?.length && (await vscode.workspace.findFiles('**/*.{pwn,pawn}', undefined, 1)).length)) {
    await ensureStarted(context);
  }
}

export function deactivate(): Promise<void> {
  disposed = true;
  abortStart?.('extension deactivated');
  return enqueue(stop);
}
