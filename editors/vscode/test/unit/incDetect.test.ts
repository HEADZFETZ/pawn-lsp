import assert from 'node:assert/strict';
import { test } from 'node:test';
import { isPawnInclude } from '../../src/incDetect';

test('includes in PAWN project folders are PAWN whatever they contain', () => {
  assert.ok(isPawnInclude('/srv/samp/pawno/include/a_samp.inc', ''));
  assert.ok(isPawnInclude('C:\\samp\\gamemodes\\modules\\player.inc', ''));
  assert.ok(isPawnInclude('/x/dependencies/YSI/y_hooks.INC', ''));
});

test('includes elsewhere are PAWN only when they read like PAWN', () => {
  assert.ok(isPawnInclude('/x/lib/util.inc', 'stock Float:Dist(Float:x)\n{\n}\n'));
  assert.ok(isPawnInclude('/x/lib/util.inc', '// comment\n  native SetTimer(const name[], interval, bool:repeat);\n'));
  assert.ok(isPawnInclude('/x/lib/util.inc', '#include <open.mp>\n'));
  assert.ok(isPawnInclude('/x/lib/util.inc', '#tryinclude "a_samp"\n'));
  assert.ok(isPawnInclude('/x/lib/util.inc', 'new Float:health;\n'));
});

test('other languages that use .inc stay as they are', () => {
  assert.ok(!isPawnInclude('/x/lib/util.inc', 'new value;\nenum { A }\n'));
  assert.ok(!isPawnInclude('/x/lib/util.inc', '<?php\nstock foo(\n'));
  assert.ok(!isPawnInclude('/x/lib/macros.inc', '#macro push2 a, b\npublic main(\n'));
  assert.ok(!isPawnInclude('/x/lib/util.inc', '/* public foo( in a comment line that does not start with it */'));
  assert.ok(!isPawnInclude('/x/lib/util.inc', 'stock\nfoo(\n'), 'a declaration does not span lines');
});

test('only .inc files are switched', () => {
  assert.ok(!isPawnInclude('/x/gamemodes/readme.txt', 'native Foo();'));
});
