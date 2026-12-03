import { settingsStore } from '$src/state/settings.svelte';
import { TRANSLATIONS } from './translations';

export function resolveUiLanguage(): string {
  const raw = settingsStore.language || 'system';
  const tag =
    raw === 'system'
      ? (typeof navigator !== 'undefined' && navigator.language ? navigator.language : 'en')
      : raw;
  const cleaned = tag.replace('_', '-');
  const lower = cleaned.toLowerCase();
  if (lower === 'zh' || lower.startsWith('zh-cn') || lower.startsWith('zh-hans') || lower.startsWith('zh-sg')) {
    return 'zh-CN';
  }
  if (TRANSLATIONS[cleaned]) return cleaned;
  const base = lower.split('-')[0];
  if (TRANSLATIONS[base]) return base;
  return 'en';
}

export function t(key: string, fallback?: string): string {
  const lang = resolveUiLanguage();
  return TRANSLATIONS[lang]?.[key] ?? TRANSLATIONS.en[key] ?? fallback ?? key;
}

export function tFmt(key: string, vars: Record<string, string>, fallback?: string): string {
  let text = t(key, fallback);
  for (const [k, v] of Object.entries(vars)) {
    text = text.replaceAll(`{${k}}`, v);
  }
  return text;
}

export function translateBrowseCategory(name: string): string {
  const key = `browseCategory_${name.trim().toLowerCase().replace(/[^a-z0-9]+/g, '_')}`;
  return t(key, name);
}
