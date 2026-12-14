// Shared by the integration suites; runs inside VS Code.
import * as vscode from 'vscode';

export const root = () => vscode.workspace.workspaceFolders![0].uri;
export const file = (rel: string) => vscode.Uri.joinPath(root(), ...rel.split('/'));

export async function waitFor<T>(what: string, probe: () => Thenable<T | undefined> | T | undefined, timeoutMs = 20000): Promise<T> {
  const end = Date.now() + timeoutMs;
  for (;;) {
    const v = await probe();
    if (v !== undefined) {
      return v;
    }
    if (Date.now() > end) {
      throw new Error(`timed out waiting for ${what}`);
    }
    await new Promise((r) => setTimeout(r, 200));
  }
}

export function hoverText(hovers: vscode.Hover[]): string {
  return hovers
    .flatMap((h) => h.contents)
    .map((c) => (typeof c === 'string' ? c : c.value))
    .join('\n');
}

export async function hoverAt(doc: vscode.TextDocument, pos: vscode.Position): Promise<string> {
  return waitFor('hover', async () => {
    const h = await vscode.commands.executeCommand<vscode.Hover[]>('vscode.executeHoverProvider', doc.uri, pos);
    const text = hoverText(h ?? []);
    return text ? text : undefined;
  });
}

export async function runSuite(tests: [string, () => Promise<void>][]): Promise<void> {
  const failed: string[] = [];
  for (const [name, fn] of tests) {
    try {
      await fn();
      console.log(`  ok   ${name}`);
    } catch (e) {
      failed.push(name);
      console.error(`  FAIL ${name}\n${e instanceof Error ? e.stack : String(e)}`);
    }
  }
  console.log(`${tests.length - failed.length}/${tests.length} passed`);
  if (failed.length) {
    throw new Error(`${failed.length} integration test(s) failed`);
  }
}
