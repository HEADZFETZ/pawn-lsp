import assert from 'node:assert/strict';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import { test } from 'node:test';
import { BINARY, compilerForWorkspace, findServer } from '../../src/server';

function scratch(): string {
  return fs.mkdtempSync(path.join(os.tmpdir(), 'pawn-vscode-'));
}

/** An empty executable: the lookup skips files without the execute bit on Unix. */
function touch(p: string): string {
  fs.mkdirSync(path.dirname(p), { recursive: true });
  fs.writeFileSync(p, '', { mode: 0o755 });
  return p;
}

const noPath = { PATH: '', CARGO_HOME: path.join(os.tmpdir(), 'pawn-vscode-no-cargo') };

test('the bundled binary wins over PATH', (t) => {
  const dir = scratch();
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const bundled = touch(path.join(dir, 'ext', 'server', BINARY));
  touch(path.join(dir, 'bin', BINARY));
  const r = findServer({ configured: '', extensionPath: path.join(dir, 'ext'), env: { ...noPath, PATH: path.join(dir, 'bin') } });
  assert.deepEqual(r, { path: bundled });
});

test('PATH, then ~/.cargo/bin', (t) => {
  const dir = scratch();
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const inPath = touch(path.join(dir, 'bin', BINARY));
  const env = { ...noPath, PATH: ['/does/not/exist', path.join(dir, 'bin')].join(path.delimiter) };
  assert.deepEqual(findServer({ configured: '', extensionPath: path.join(dir, 'ext'), env }), { path: inPath });
  const cargo = touch(path.join(dir, 'cargo', 'bin', BINARY));
  assert.deepEqual(
    findServer({ configured: '', extensionPath: path.join(dir, 'ext'), env: { PATH: '', CARGO_HOME: path.join(dir, 'cargo') } }),
    { path: cargo },
  );
});

test('a configured path is relative to the workspace and has no fallback', (t) => {
  const dir = scratch();
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  touch(path.join(dir, 'ext', 'server', BINARY));
  const own = touch(path.join(dir, 'ws', 'tools', BINARY));
  const base = { extensionPath: path.join(dir, 'ext'), workspaceRoot: path.join(dir, 'ws'), env: noPath };
  assert.deepEqual(findServer({ ...base, configured: `tools/${BINARY}` }), { path: own });
  assert.deepEqual(findServer({ ...base, configured: 'missing' }), { tried: [path.join(dir, 'ws', 'missing')] });
});

test('quoted PATH entries are found', (t) => {
  const dir = scratch();
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const inPath = touch(path.join(dir, 'with space', BINARY));
  const env = { ...noPath, PATH: `"${path.join(dir, 'with space')}"` };
  assert.deepEqual(findServer({ configured: '', extensionPath: path.join(dir, 'ext'), env }), { path: inPath });
});

test('a pawn-lsp without the execute bit is skipped', { skip: process.platform === 'win32' && 'no execute bit on Windows' }, (t) => {
  const dir = scratch();
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  fs.chmodSync(touch(path.join(dir, 'ext', 'server', BINARY)), 0o644);
  const inPath = touch(path.join(dir, 'bin', BINARY));
  const env = { ...noPath, PATH: path.join(dir, 'bin') };
  assert.deepEqual(findServer({ configured: '', extensionPath: path.join(dir, 'ext'), env }), { path: inPath });
});

test('an untrusted workspace cannot supply the server through a relative pawn.server.path', (t) => {
  const dir = scratch();
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  touch(path.join(dir, 'ws', 'tools', BINARY));
  const base = { extensionPath: path.join(dir, 'ext'), workspaceRoot: path.join(dir, 'ws'), env: noPath, trusted: false };
  assert.deepEqual(findServer({ ...base, configured: `tools/${BINARY}` }), { tried: [], untrusted: `tools/${BINARY}` });
  const abs = touch(path.join(dir, 'own', BINARY));
  assert.deepEqual(findServer({ ...base, configured: abs }), { path: abs });
});

test('relative PATH entries are skipped: they would resolve inside the workspace', (t) => {
  const dir = scratch();
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const r = findServer({ configured: '', extensionPath: path.join(dir, 'ext'), env: { ...noPath, PATH: ['.', 'bin'].join(path.delimiter) } });
  assert.ok('tried' in r && !r.tried.some((p) => !path.isAbsolute(p)), JSON.stringify(r));
});

test('an untrusted workspace cannot supply the compiler', (t) => {
  const dir = scratch();
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const exe = process.platform === 'win32' ? 'pawncc.exe' : 'pawncc';
  const inPath = touch(path.join(dir, 'bin', exe));
  const env = { PATH: ['.', path.join(dir, 'bin')].join(path.delimiter) };
  // trusted: unchanged, pawn-lsp resolves it as before
  assert.equal(compilerForWorkspace('pawno/pawncc.exe', true, env), 'pawno/pawncc.exe');
  assert.equal(compilerForWorkspace('pawncc', true, env), 'pawncc');
  // untrusted: a path relative to the workspace is refused, a bare name becomes an absolute PATH hit
  assert.equal(compilerForWorkspace('pawno/pawncc.exe', false, env), undefined);
  assert.equal(compilerForWorkspace('pawncc', false, env), inPath);
  assert.equal(compilerForWorkspace('pawncc', false, { PATH: '.' }), undefined);
  assert.equal(compilerForWorkspace(inPath, false, env), inPath);
  assert.equal(compilerForWorkspace(' ', false, env), undefined);
});
