// Builds pawn-lsp in release mode and copies it to server/, where the extension looks first.
// `node scripts/bundle-server.mjs [<rust target triple>]`; without a triple the host is built.
import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync, chmodSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, '..', '..', '..');
const target = process.argv[2];

// cargo reports where the binary went; CARGO_TARGET_DIR, build.target-dir and build.target all move it
const args = ['build', '--release', '--locked', '--message-format=json-render-diagnostics', ...(target ? ['--target', target] : [])];
const messages = execFileSync('cargo', args, { cwd: repo, stdio: ['ignore', 'pipe', 'inherit'], maxBuffer: 64 * 1024 * 1024 })
  .toString()
  .split('\n')
  .filter((l) => l.startsWith('{'))
  .map((l) => JSON.parse(l));
const built = messages.find(
  (m) => m.reason === 'compiler-artifact' && m.target?.name === 'pawn-lsp' && m.target.kind?.includes('bin') && m.executable,
)?.executable;
if (!built) {
  throw new Error('cargo reported no pawn-lsp executable');
}

const exe = built.endsWith('.exe') ? 'pawn-lsp.exe' : 'pawn-lsp';
const dest = join(here, '..', 'server', exe);
mkdirSync(dirname(dest), { recursive: true });
copyFileSync(built, dest);
if (exe === 'pawn-lsp') {
  chmodSync(dest, 0o755);
}
console.log(`copied ${built} -> ${dest}`);
