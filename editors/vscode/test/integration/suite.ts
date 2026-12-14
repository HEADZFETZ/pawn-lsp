// Runs inside VS Code with the fixture folder open and pawn-lsp from server/.
import assert from 'node:assert/strict';
import * as vscode from 'vscode';
import { file, hoverAt, runSuite, waitFor } from './helpers';

const tests: [string, () => Promise<void>][] = [
  [
    '.pwn files are PAWN and the extension is active',
    async () => {
      const doc = await vscode.workspace.openTextDocument(file('gamemodes/gm.pwn'));
      await vscode.window.showTextDocument(doc);
      assert.equal(doc.languageId, 'pawn');
      const ext = vscode.extensions.all.find((e) => e.packageJSON.name === 'pawn-lsp');
      assert.ok(ext, 'extension is loaded');
      await waitFor('activation', () => (ext.isActive ? true : undefined));
    },
  ],
  [
    'hover shows the signature and doc comment from an include',
    async () => {
      const doc = await vscode.workspace.openTextDocument(file('gamemodes/gm.pwn'));
      const text = await hoverAt(doc, new vscode.Position(5, 13)); // UtilAdd
      assert.match(text, /UtilAdd\(a, b\)/);
      assert.match(text, /Sum of two values/);
    },
  ],
  [
    'go to definition jumps into the include',
    async () => {
      const doc = await vscode.workspace.openTextDocument(file('gamemodes/gm.pwn'));
      const defs = await waitFor('definition', async () => {
        const d = await vscode.commands.executeCommand<(vscode.Location | vscode.LocationLink)[]>(
          'vscode.executeDefinitionProvider',
          doc.uri,
          new vscode.Position(5, 13),
        );
        return d?.length ? d : undefined;
      });
      const uri = 'targetUri' in defs[0] ? defs[0].targetUri : defs[0].uri;
      assert.match(uri.fsPath.replace(/\\/g, '/'), /include\/util\.inc$/);
    },
  ],
  [
    'completion offers functions of includes and own stocks',
    async () => {
      const doc = await vscode.workspace.openTextDocument(file('gamemodes/gm.pwn'));
      const list = await vscode.commands.executeCommand<vscode.CompletionList>(
        'vscode.executeCompletionItemProvider',
        doc.uri,
        new vscode.Position(11, 4),
      );
      // both names are words of gm.pwn, so VS Code's word completion would offer them too: only the server says Function
      const fn = (name: string) =>
        list.items.some((i) => (typeof i.label === 'string' ? i.label : i.label.label) === name && i.kind === vscode.CompletionItemKind.Function);
      assert.ok(fn('UtilAdd'), 'UtilAdd from include/util.inc');
      assert.ok(fn('AddOne'), 'AddOne from the file itself');
    },
  ],
  [
    'semantic tokens come from the server',
    async () => {
      const doc = await vscode.workspace.openTextDocument(file('gamemodes/gm.pwn'));
      const tokens = await waitFor('semantic tokens', async () => {
        const t = await vscode.commands.executeCommand<vscode.SemanticTokens>('vscode.provideDocumentSemanticTokens', doc.uri);
        return t?.data.length ? t : undefined;
      });
      assert.ok(tokens.data.length > 0);
    },
  ],
  [
    'diagnostics are published for broken code',
    async () => {
      const doc = await vscode.workspace.openTextDocument(file('gamemodes/broken.pwn'));
      await vscode.window.showTextDocument(doc);
      const diags = await waitFor('diagnostics', () => {
        const d = vscode.languages.getDiagnostics(doc.uri);
        return d.length ? d : undefined;
      });
      assert.ok(diags.some((d) => /string/i.test(d.message)), diags.map((d) => d.message).join('; '));
    },
  ],
  [
    'a plain-text .inc that reads like PAWN becomes PAWN, others stay',
    async () => {
      const lib = await vscode.workspace.openTextDocument(file('misc/lib.inc'));
      await waitFor('language switch', () =>
        vscode.workspace.textDocuments.find((d) => d.uri.toString() === lib.uri.toString() && d.languageId === 'pawn'),
      );
      // switching it back by hand sticks
      const plain = await vscode.languages.setTextDocumentLanguage(lib, 'plaintext');
      await new Promise((r) => setTimeout(r, 500));
      assert.equal(vscode.workspace.textDocuments.find((d) => d.uri.toString() === plain.uri.toString())?.languageId, 'plaintext');
      const notes = await vscode.workspace.openTextDocument(file('misc/notes.inc'));
      await new Promise((r) => setTimeout(r, 500));
      assert.equal(vscode.workspace.textDocuments.find((d) => d.uri.toString() === notes.uri.toString())?.languageId, 'plaintext');
    },
  ],
  [
    'a server that never answers initialize does not block later starts',
    async () => {
      const hang = process.env.PAWN_TEST_HANG_SERVER;
      assert.ok(hang, 'runTests sets PAWN_TEST_HANG_SERVER');
      const cfg = () => vscode.workspace.getConfiguration('pawn');
      const doc = await vscode.workspace.openTextDocument(file('gamemodes/gm.pwn'));
      // replaced by the next restart before its timeout
      await cfg().update('server.path', hang, vscode.ConfigurationTarget.Global);
      await new Promise((r) => setTimeout(r, 500));
      await cfg().update('server.path', undefined, vscode.ConfigurationTarget.Global);
      assert.match(await hoverAt(doc, new vscode.Position(3, 8)), /AddOne\(value\)/);
      // given up after the start timeout (3 s in the tests)
      await cfg().update('server.path', hang, vscode.ConfigurationTarget.Global);
      await new Promise((r) => setTimeout(r, 4000));
      await cfg().update('server.path', undefined, vscode.ConfigurationTarget.Global);
      assert.match(await hoverAt(doc, new vscode.Position(3, 8)), /AddOne\(value\)/);
    },
  ],
  [
    'the server restarts on command and keeps answering',
    async () => {
      await vscode.commands.executeCommand('pawn.restartServer');
      const doc = await vscode.workspace.openTextDocument(file('gamemodes/gm.pwn'));
      assert.match(await hoverAt(doc, new vscode.Position(3, 8)), /AddOne\(value\)/);
    },
  ],
];

export function run(): Promise<void> {
  return runSuite(tests);
}
