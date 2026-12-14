import * as vscode from 'vscode';
import { LanguageClient, LanguageClientOptions, ServerOptions } from 'vscode-languageclient/node';
import { initializationOptions, RESTART_SETTINGS } from './config';
import { HEAD_LINES, isPawnInclude } from './incDetect';
import { findServer } from './server';

let client: LanguageClient | undefined;
let starting: Promise<void> | undefined;
let output: vscode.LogOutputChannel;

function workspaceRoot(): vscode.WorkspaceFolder | undefined {
  // pawn-lsp works on the first workspace folder, like it does in every other editor
  return vscode.workspace.workspaceFolders?.[0];
}

function readSettings() {
  const root = workspaceRoot();
  const c = vscode.workspace.getConfiguration('pawn', root?.uri);
  return {
    serverPath: c.get<string>('server.path', ''),
    settings: {
      includePaths: c.get<string[]>('includePaths', []),
      mainFile: c.get<string>('mainFile', ''),
      compilerPath: c.get<string>('compiler.path', ''),
      compilerArgs: c.get<string[]>('compiler.args', []),
      compilerMain: c.get<string>('compiler.main', ''),
    },
  };
}

async function start(context: vscode.ExtensionContext): Promise<void> {
  const root = workspaceRoot();
  const { serverPath, settings } = readSettings();
  const found = findServer({
    configured: serverPath,
    extensionPath: context.extensionPath,
    workspaceRoot: root?.uri.fsPath,
  });
  if (!('path' in found)) {
    output.error(`pawn-lsp not found. Tried:\n  ${found.tried.join('\n  ')}`);
    const where = serverPath.trim() ? `at "${serverPath}" (pawn.server.path)` : 'next to the extension, in PATH or in ~/.cargo/bin';
    const pick = await vscode.window.showErrorMessage(
      `PAWN: pawn-lsp was not found ${where}. Install it with \`cargo install --path .\` in the pawn-lsp repository or set pawn.server.path.`,
      'Open Settings',
      'Show Output',
    );
    if (pick === 'Open Settings') {
      void vscode.commands.executeCommand('workbench.action.openSettings', 'pawn.server.path');
    } else if (pick === 'Show Output') {
      output.show();
    }
    return;
  }
  output.info(`Starting ${found.path}`);
  const serverOptions: ServerOptions = {
    command: found.path,
    options: { cwd: root?.uri.fsPath },
  };
  const clientOptions: LanguageClientOptions = {
    documentSelector: [{ scheme: 'file', language: 'pawn' }],
    initializationOptions: initializationOptions(settings),
    outputChannel: output,
  };
  const c = new LanguageClient('pawn', 'PAWN Language Server', serverOptions, clientOptions);
  client = c;
  try {
    await c.start();
  } catch (e) {
    output.error(`pawn-lsp failed to start: ${e instanceof Error ? e.message : String(e)}`);
    client = undefined;
    void vscode.window.showErrorMessage('PAWN: pawn-lsp failed to start. See the output for details.', 'Show Output').then((p) => {
      if (p) {
        output.show();
      }
    });
  }
}

function ensureStarted(context: vscode.ExtensionContext): Promise<void> {
  starting ??= start(context);
  return starting;
}

async function restart(context: vscode.ExtensionContext): Promise<void> {
  await starting;
  const old = client;
  client = undefined;
  starting = undefined;
  if (old) {
    await old.stop().catch(() => undefined);
  }
  await ensureStarted(context);
}

/** Opens a plain-text `.inc` that reads like PAWN as PAWN; see incDetect.ts. */
function detectInclude(doc: vscode.TextDocument): void {
  if (doc.languageId !== 'plaintext' || doc.uri.scheme !== 'file' || !vscode.workspace.getConfiguration('pawn').get('detectIncludeFiles', true)) {
    return;
  }
  const head = doc.getText(new vscode.Range(0, 0, Math.min(doc.lineCount, HEAD_LINES), 0));
  if (isPawnInclude(doc.uri.fsPath, head)) {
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
    vscode.workspace.onDidChangeConfiguration((e) => {
      if (starting && RESTART_SETTINGS.some((s) => e.affectsConfiguration(s))) {
        void restart(context);
      }
    }),
  );
  vscode.workspace.textDocuments.forEach(detectInclude);

  // the server also answers workspace symbol searches, so start it in a PAWN project even before a file is opened
  const pawnOpen = vscode.workspace.textDocuments.some((d) => d.languageId === 'pawn');
  if (pawnOpen || (await vscode.workspace.findFiles('**/*.{pwn,pawn}', '**/node_modules/**', 1)).length) {
    await ensureStarted(context);
  }
}

export async function deactivate(): Promise<void> {
  await client?.stop();
}
