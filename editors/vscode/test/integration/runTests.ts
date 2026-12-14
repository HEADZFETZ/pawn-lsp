import * as cp from 'node:child_process';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import { downloadAndUnzipVSCode, runTests } from '@vscode/test-electron';
import { BINARY } from '../../src/server';

// out/test/integration -> editors/vscode
const extensionRoot = path.resolve(__dirname, '..', '..', '..');
const fixture = path.join(extensionRoot, 'test', 'fixture');
const server = path.join(extensionRoot, 'server', BINARY);

function scratch(name: string): string {
  return fs.mkdtempSync(path.join(os.tmpdir(), `pawn-vscode-${name}-`));
}

function remove(dir: string): void {
  // VS Code may still hold files of the profile for a moment after exit (Windows)
  try {
    fs.rmSync(dir, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 });
  } catch (e) {
    console.warn(`could not remove ${dir}: ${e instanceof Error ? e.message : String(e)}`);
  }
}

/** The fixture in a trusted workspace (test-electron always passes --disable-workspace-trust). */
async function trusted(vscodeExecutablePath: string): Promise<void> {
  const userData = scratch('user');
  try {
    await runTests({
      vscodeExecutablePath,
      extensionDevelopmentPath: extensionRoot,
      extensionTestsPath: path.join(__dirname, 'suite'),
      launchArgs: [fixture, '--disable-extensions', '--user-data-dir', userData],
      extensionTestsEnv: {
        // the hanging-server test should not wait 30 s
        PAWN_LSP_START_TIMEOUT_MS: '3000',
        // node without arguments reads a script from stdin until EOF: a server that never answers initialize
        PAWN_TEST_HANG_SERVER: process.execPath,
      },
    });
  } finally {
    remove(userData);
  }
}

/**
 * A copy of the fixture in Restricted Mode, with an executable tools/pawn-lsp in it and a relative
 * `pawn.server.path` pointing there in the user settings. Started without test-electron's runTests, which cannot
 * leave workspace trust on.
 */
function untrusted(vscodeExecutablePath: string): void {
  const workspace = scratch('untrusted');
  const userData = scratch('user');
  const extensions = scratch('extensions');
  try {
    fs.cpSync(fixture, workspace, { recursive: true });
    fs.mkdirSync(path.join(workspace, 'tools'));
    fs.copyFileSync(server, path.join(workspace, 'tools', BINARY));
    fs.chmodSync(path.join(workspace, 'tools', BINARY), 0o755);
    fs.mkdirSync(path.join(userData, 'User'), { recursive: true });
    fs.writeFileSync(
      path.join(userData, 'User', 'settings.json'),
      JSON.stringify({
        'security.workspace.trust.enabled': true,
        'security.workspace.trust.startupPrompt': 'never',
        'pawn.server.path': `tools/${BINARY}`,
      }),
    );
    const args = [
      workspace,
      '--disable-extensions',
      '--user-data-dir',
      userData,
      '--extensions-dir',
      extensions,
      // the rest of what runTests passes, without --disable-workspace-trust
      '--no-sandbox',
      '--disable-gpu-sandbox',
      '--disable-updates',
      '--skip-welcome',
      '--skip-release-notes',
      '--no-cached-data',
      `--extensionTestsPath=${path.join(__dirname, 'untrusted')}`,
      `--extensionDevelopmentPath=${extensionRoot}`,
    ];
    const env: NodeJS.ProcessEnv = { ...process.env, PAWN_TEST_SERVER: server };
    delete env.ELECTRON_RUN_AS_NODE;
    const r = cp.spawnSync(vscodeExecutablePath, args, { env, stdio: 'inherit' });
    if (r.error || r.status !== 0) {
      throw new Error(`Restricted Mode tests failed: ${r.error?.message ?? `exit code ${r.status}`}`);
    }
  } finally {
    [workspace, userData, extensions].forEach(remove);
  }
}

async function main(): Promise<void> {
  if (!fs.existsSync(server)) {
    throw new Error(`server/${BINARY} is missing: run \`pnpm run server\` first`);
  }
  const vscodeExecutablePath = await downloadAndUnzipVSCode(process.env.VSCODE_VERSION || 'stable');
  await trusted(vscodeExecutablePath);
  untrusted(vscodeExecutablePath);
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
