import assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as path from 'node:path';
import { test } from 'node:test';
import * as oniguruma from 'vscode-oniguruma';
import * as textmate from 'vscode-textmate';

// out/test/unit -> editors/vscode
const root = path.resolve(__dirname, '..', '..', '..');

const registry = (async () => {
  const wasm = fs.readFileSync(require.resolve('vscode-oniguruma/release/onig.wasm'));
  await oniguruma.loadWASM(wasm.buffer.slice(wasm.byteOffset, wasm.byteOffset + wasm.byteLength) as ArrayBuffer);
  return new textmate.Registry({
    onigLib: Promise.resolve({
      createOnigScanner: (patterns: string[]) => new oniguruma.OnigScanner(patterns),
      createOnigString: (s: string) => new oniguruma.OnigString(s),
    }),
    loadGrammar: async () =>
      textmate.parseRawGrammar(fs.readFileSync(path.join(root, 'syntaxes', 'pawn.tmLanguage.json'), 'utf8'), 'pawn.tmLanguage.json'),
  });
})();

/** Scopes of every token, as `text: scope scope ...` per line. */
async function tokenize(source: string): Promise<{ text: string; scopes: string[] }[][]> {
  const grammar = (await (await registry).loadGrammar('source.pawn'))!;
  let stack = textmate.INITIAL;
  return source.split('\n').map((line) => {
    const r = grammar.tokenizeLine(line, stack);
    stack = r.ruleStack;
    return r.tokens.map((t) => ({ text: line.slice(t.startIndex, t.endIndex), scopes: t.scopes }));
  });
}

function scopesOf(lines: { text: string; scopes: string[] }[][], line: number, text: string): string[] {
  const token = lines[line].find((t) => t.text === text);
  assert.ok(token, `no token ${JSON.stringify(text)} in line ${line}: ${JSON.stringify(lines[line].map((t) => t.text))}`);
  return token.scopes;
}

test('a #define continues across lines ending in a backslash', async () => {
  const lines = await tokenize('#define FOO(%0) \\\n    Bar(%0, 1) \\\n    + 2\nnew x;');
  assert.ok(scopesOf(lines, 1, '%0').includes('variable.parameter.macro.pawn'));
  assert.ok(scopesOf(lines, 2, '2').includes('meta.preprocessor.macro.pawn'));
  assert.ok(!scopesOf(lines, 3, 'new').includes('meta.preprocessor.macro.pawn'));
});

test('a string continues across a line ending in a backslash and ends at its quote', async () => {
  const lines = await tokenize('new s[] = "abc \\\n def %d";\nnew t;');
  assert.ok(scopesOf(lines, 1, '%d').includes('string.quoted.double.pawn'));
  assert.ok(!scopesOf(lines, 1, ';').some((s) => s.startsWith('string')));
  assert.ok(!scopesOf(lines, 2, 'new').some((s) => s.startsWith('string')));
});

test('an unterminated string stops at the end of its line', async () => {
  for (const src of ['new s[] = "abc\nnew t;', 'new s[] = "abc\\\\\nnew t;']) {
    const lines = await tokenize(src);
    assert.ok(scopesOf(lines, 1, 'new').includes('storage.modifier.pawn'), src);
  }
});

test('tags, format specifiers, colour codes and raw strings', async () => {
  const lines = await tokenize('new Float:x = 1.0;\nprintf("{FF0000}%d", \\"C:\\dir\\");');
  assert.ok(scopesOf(lines, 0, 'Float').includes('entity.name.type.tag.pawn'));
  assert.ok(scopesOf(lines, 1, '{FF0000}').includes('constant.other.color.rgb-value.pawn'));
  assert.ok(scopesOf(lines, 1, '%d').includes('constant.other.placeholder.pawn'));
  assert.ok(scopesOf(lines, 1, 'printf').includes('entity.name.function.pawn'));
  assert.ok(lines[1].some((t) => t.scopes.includes('string.quoted.double.raw.pawn') && t.text.includes('\\dir')));
});

test('include paths, numeric escapes and numbers next to @', async () => {
  const lines = await tokenize('#include YSI_Coding/y_hooks // hooks\nnew s[] = "\\065;";\nnew var@1 = 0x10;');
  assert.ok(scopesOf(lines, 0, 'YSI_Coding/y_hooks').includes('string.unquoted.include.pawn'));
  assert.ok(lines[0].some((t) => t.text.includes('hooks') && t.scopes.includes('comment.line.double-slash.pawn')));
  assert.ok(scopesOf(lines, 1, '\\065;').includes('constant.character.escape.pawn'));
  assert.ok(!lines[2].some((t) => t.text === '1' && t.scopes.some((s) => s.startsWith('constant.numeric'))));
  assert.ok(scopesOf(lines, 2, '0x10').includes('constant.numeric.hex.pawn'));
});
