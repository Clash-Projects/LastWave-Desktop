import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
import { test } from 'node:test';
import { TRANSLATIONS } from '../../core/l10n/translations.ts';
import { NAV_DESTINATIONS } from '../navigation/destinations.ts';

// Resolve Vite's aliases in Node and supply only the preference read by the translator.
const hooks = registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier === '$src/state/settings.svelte') {
      return { shortCircuit: true, url: 'data:text/javascript,export const settingsStore = {}' };
    }
    if (specifier.startsWith('$src/')) {
      return nextResolve(new URL('../../' + specifier.slice(5) + '.ts', import.meta.url).href, context);
    }
    return nextResolve(specifier === './translations' ? './translations.ts' : specifier, context);
  },
});
const { settingsStore } = await import('$src/state/settings.svelte');
const { resolveUiLanguage, t } = await import('$src/core/l10n/appLocalizations.svelte');
const { searchSettings, sectionDisplayLabel } = await import('./settingsSearch.ts');
hooks.deregister();

test('changing the language updates navigation and settings without reloading', () => {
  for (const [language, home, settings, general, picker] of [
    ['vi', 'Trang chủ', 'Cài đặt', 'Chung', 'Ngôn ngữ'],
    ['ja', 'ホーム', '設定', '一般', '言語'],
    ['ru', 'Главная', 'Настройки', 'Общие', 'Язык'],
    ['it', 'Home', 'Impostazioni', 'Generali', 'Lingua'],
    ['en', 'Home', 'Settings', 'General', 'Language'],
  ]) {
    settingsStore.language = language;
    assert.deepEqual(
      [t('navHome'), t('navSettings'), sectionDisplayLabel('general'), t('settingsLanguage')],
      [home, settings, general, picker],
      language
    );
  }
});

test('every language offered in Settings has labels for the built-in navigation', () => {
  for (const language of ['en', 'tr', 'zh-CN', 'ru', 'pt-BR', 'es', 'id', 'hi', 'de', 'fr', 'it', 'ja', 'ko', 'ar', 'vi']) {
    settingsStore.language = language;
    assert.equal(resolveUiLanguage(), language);
    for (const { labelKey } of NAV_DESTINATIONS) {
      assert.ok(TRANSLATIONS[language]?.[labelKey], language + ': ' + labelKey);
    }
  }
});

test('settings search finds the localized language control by its label or English keyword', () => {
  settingsStore.language = 'vi-VN';
  for (const query of ['ngôn ngữ', 'language']) {
    const [hit] = searchSettings(query);
    assert.equal(hit?.id, 'general.language');
    assert.equal(hit.title, 'Ngôn ngữ');
    assert.equal(sectionDisplayLabel(hit.section), 'Chung');
  }
});

test('section lookup handles the Last.fm section and preserves English fallbacks', () => {
  settingsStore.language = 'ja';
  assert.equal(sectionDisplayLabel('lastfm'), 'スクロブラー');
  settingsStore.language = 'unknown';
  assert.equal(sectionDisplayLabel('lastfm'), 'Scrobbler');
  assert.equal(sectionDisplayLabel('general'), 'General');
  assert.equal(t('navSettings'), 'Settings');
});
