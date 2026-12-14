import assert from 'node:assert/strict';
import { test } from 'node:test';
import { initializationOptions } from '../../src/config';

const empty = { includePaths: [], mainFile: '', compilerPath: '', compilerArgs: [], compilerMain: '' };

test('empty settings send no options, so the server detects everything itself', () => {
  assert.deepEqual(initializationOptions(empty), {});
});

test('settings map to the server initializationOptions', () => {
  assert.deepEqual(
    initializationOptions({
      includePaths: ['include', ' ', 'C:/samp/pawno/include'],
      mainFile: ' gamemodes/gm.pwn ',
      compilerPath: 'pawno/pawncc.exe',
      compilerArgs: ['-;+', '-d3'],
      compilerMain: 'gamemodes/gm.pwn',
    }),
    {
      includePaths: ['include', 'C:/samp/pawno/include'],
      mainFile: 'gamemodes/gm.pwn',
      compiler: { path: 'pawno/pawncc.exe', args: ['-;+', '-d3'], main: 'gamemodes/gm.pwn' },
    },
  );
});

test('compiler args and main without a compiler path keep the compiler off', () => {
  assert.deepEqual(initializationOptions({ ...empty, compilerArgs: ['-d3'], compilerMain: 'gm.pwn' }), {});
});
