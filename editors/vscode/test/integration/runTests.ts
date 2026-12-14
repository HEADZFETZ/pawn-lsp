import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';
import { runTests } from '@vscode/test-electron';
import { BINARY } from '../../src/server';

// out/test/integration -> editors/vscode
const extensionRoot = path.resolve(__dirname, '..', '..', '..');

async function main(): Promise<void> {
  if (!fs.existsSync(path.join(extensionRoot, 'server', BINARY))) {
    throw new Error(`server/${BINARY} is missing: run \`pnpm run server\` first`);
  }
  const userData = fs.mkdtempSync(path.join(os.tmpdir(), 'pawn-vscode-user-'));
  try {
    await runTests({
      version: process.env.VSCODE_VERSION || 'stable',
      extensionDevelopmentPath: extensionRoot,
      extensionTestsPath: path.join(__dirname, 'suite'),
      launchArgs: [path.join(extensionRoot, 'test', 'fixture'), '--disable-extensions', '--user-data-dir', userData],
      extensionTestsEnv: {
        // the hanging-server test should not wait 30 s
        PAWN_LSP_START_TIMEOUT_MS: '3000',
        // node without arguments reads a script from stdin until EOF: a server that never answers initialize
        PAWN_TEST_HANG_SERVER: process.execPath,
      },
    });
  } finally {
    // VS Code may still hold files of the profile for a moment after exit (Windows)
    try {
      fs.rmSync(userData, { recursive: true, force: true, maxRetries: 5, retryDelay: 500 });
    } catch (e) {
      console.warn(`could not remove ${userData}: ${e instanceof Error ? e.message : String(e)}`);
    }
  }
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
