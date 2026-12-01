// Run with: node --test src/lib/plugins/version.test.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';

const src = stripTypeScriptTypes(readFileSync(new URL('./version.ts', import.meta.url), 'utf8'))
  .replace(/^import[^\n]*\n/m, 'const version = "3.0.0";\n')
  .replace(/export /g, '');
const { isVersionAtLeast, APP_VERSION } = new Function(`${src}; return { isVersionAtLeast, APP_VERSION };`)();

test('minAppVersion comparison', () => {
  assert.equal(APP_VERSION, '3.0.0');
  assert.ok(isVersionAtLeast('3.0.0', '3.0.0'));
  assert.ok(isVersionAtLeast('3.0.0', '2.6.0'));
  assert.ok(isVersionAtLeast('3.0.0', '3.0'));
  assert.ok(isVersionAtLeast('3.10.0', '3.9.9'));
  assert.ok(!isVersionAtLeast('3.0.0', '3.0.1'));
  assert.ok(!isVersionAtLeast('2.6.0', 'v3.0.0'));
  assert.ok(isVersionAtLeast('3.0.0', '3.0.0-beta'));
});
