// Runs inside VS Code in Restricted Mode: a workspace copy of the fixture with an executable tools/pawn-lsp, and
// `pawn.server.path: tools/pawn-lsp` in the user settings (see runTests.ts).
import assert from 'node:assert/strict';
import * as vscode from 'vscode';
import { file, hoverAt, hoverText, runSuite } from './helpers';

const tests: [string, () => Promise<void>][] = [
  [
    'the workspace is untrusted and PAWN files still get the language',
    async () => {
      assert.equal(vscode.workspace.isTrusted, false);
      const doc = await vscode.workspace.openTextDocument(file('gamemodes/gm.pwn'));
      await vscode.window.showTextDocument(doc);
      assert.equal(doc.languageId, 'pawn');
    },
  ],
  [
    'a pawn.server.path relative to the untrusted workspace is not started',
    async () => {
      const doc = await vscode.workspace.openTextDocument(file('gamemodes/gm.pwn'));
      // the trusted suite gets a hover within a second or two; give a started server more than enough time
      await new Promise((r) => setTimeout(r, 8000));
      const h = await vscode.commands.executeCommand<vscode.Hover[]>('vscode.executeHoverProvider', doc.uri, new vscode.Position(3, 8));
      assert.equal(hoverText(h ?? []), '', 'no server answered');
    },
  ],
  [
    'an absolute pawn.server.path from the user settings still starts in Restricted Mode',
    async () => {
      const server = process.env.PAWN_TEST_SERVER;
      assert.ok(server, 'runTests sets PAWN_TEST_SERVER');
      await vscode.workspace.getConfiguration('pawn').update('server.path', server, vscode.ConfigurationTarget.Global);
      const doc = await vscode.workspace.openTextDocument(file('gamemodes/gm.pwn'));
      assert.match(await hoverAt(doc, new vscode.Position(3, 8)), /AddOne\(value\)/);
    },
  ],
];

export function run(): Promise<void> {
  return runSuite(tests);
}
