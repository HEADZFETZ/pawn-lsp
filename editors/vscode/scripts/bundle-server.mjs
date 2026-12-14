// Builds pawn-lsp in release mode and copies it to server/, where the extension looks first.
// `node scripts/bundle-server.mjs [<rust target triple>]`; without a triple the host is built.
import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync, chmodSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, '..', '..', '..');
const target = process.argv[2];
const windows = target ? target.includes('windows') : process.platform === 'win32';
const exe = windows ? 'pawn-lsp.exe' : 'pawn-lsp';

const args = ['build', '--release', '--locked', ...(target ? ['--target', target] : [])];
execFileSync('cargo', args, { cwd: repo, stdio: 'inherit' });

const targetDir = process.env.CARGO_TARGET_DIR ? resolve(repo, process.env.CARGO_TARGET_DIR) : join(repo, 'target');
const built = join(targetDir, ...(target ? [target] : []), 'release', exe);
const dest = join(here, '..', 'server', exe);
mkdirSync(dirname(dest), { recursive: true });
copyFileSync(built, dest);
if (!windows) {
  chmodSync(dest, 0o755);
}
console.log(`copied ${built} -> ${dest}`);
