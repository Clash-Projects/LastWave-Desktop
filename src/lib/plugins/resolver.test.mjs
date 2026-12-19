// Run with: node --test src/lib/plugins/resolver.test.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import { test } from 'node:test';

const src = stripTypeScriptTypes(readFileSync(new URL('./resolver.ts', import.meta.url), 'utf8')).replace(
  /export /g,
  ''
);
const { resolvePluginAssetUrl } = new Function(`${src}; return { resolvePluginAssetUrl };`)();

const external = { source: 'external', repo: 'someone/theme', commit: 'a'.repeat(40) };

test('external previews resolve into the plugin repo', () => {
  assert.equal(
    resolvePluginAssetUrl(external, 'previews/1.png'),
    `https://raw.githubusercontent.com/someone/theme/${'a'.repeat(40)}/previews/1.png`
  );
});

test('@official/ previews resolve into the registry repo only', () => {
  assert.equal(
    resolvePluginAssetUrl(external, '@official/previews/better-ui-lw.jpg'),
    'https://raw.githubusercontent.com/Clash-Projects/lastwave-plugins/main/previews/better-ui-lw.jpg'
  );
  assert.equal(
    resolvePluginAssetUrl(external, '@official/previews/better-ui-lw.jpg', true),
    'https://cdn.jsdelivr.net/gh/Clash-Projects/lastwave-plugins@main/previews/better-ui-lw.jpg'
  );
  assert.equal(resolvePluginAssetUrl(external, '@official/../secrets'), null);
  assert.equal(resolvePluginAssetUrl(external, '@official/'), null);
});
