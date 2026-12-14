// Writes one SemVer version into package.json, Cargo.toml and Cargo.lock, so the VSIX and `pawn-lsp --version` agree.
// `node scripts/set-version.mjs 1.2.3` or `node scripts/set-version.mjs 1.2.3-pr.4.20261214103000`;
// `--check <version>` only validates.
import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

// https://semver.org/#is-there-a-suggested-regular-expression-regex-to-check-a-semver-string
const SEMVER =
  /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-((?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*)(?:\.(?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*))*))?(?:\+([0-9a-zA-Z-]+(?:\.[0-9a-zA-Z-]+)*))?$/;

const check = process.argv[2] === '--check';
const version = process.argv[check ? 3 : 2];
if (!version || !SEMVER.test(version)) {
  console.error(`not a SemVer version: ${version ?? '(none)'}`);
  process.exit(1);
}
if (check) {
  process.exit(0);
}

const ext = join(dirname(fileURLToPath(import.meta.url)), '..');
const repo = join(ext, '..', '..');

// all files are checked before any is written; \r?\n because Windows checkouts may have CRLF
const edits = [
  [join(ext, 'package.json'), /^(  "version": )"[^"]*"/m],
  // anywhere in [package] up to the next section header; arrays like keywords = [...] may come before it
  [join(repo, 'Cargo.toml'), /^(\[package\](?:(?!\r?\n\[)[\s\S])*?\r?\nversion = )"[^"]*"/m],
  [join(repo, 'Cargo.lock'), /(\r?\nname = "pawn-lsp"\r?\nversion = )"[^"]*"/],
].map(([file, pattern]) => {
  const text = readFileSync(file, 'utf8');
  if (!pattern.test(text)) {
    throw new Error(`no version found in ${file}`);
  }
  return [file, text.replace(pattern, `$1"${version}"`)];
});
for (const [file, text] of edits) {
  writeFileSync(file, text);
}
console.log(`version ${version}`);
