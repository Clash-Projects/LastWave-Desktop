import { ipcInvoke, isTauriRuntime } from '$src/lib/ipc';
import { pluginManager } from '$src/lib/plugins/pluginManager.svelte';
import { settingsStore, type ThemeMode } from '$src/state/settings.svelte';
import { applyWaveThemeToDocument } from '$src/ui/theme/fluentTheme';
import { WaveColors } from '$src/ui/theme/tokens';
import { resolveAccent } from './accent.svelte';
import { artworkPalette } from './artworkPalette.svelte';
import { ensureWebFontLoaded, fontFamilyFor, isWebFont } from './appFonts.svelte';

let windowMaterialDark: boolean | null = null;

if (typeof document !== 'undefined') {
  document.documentElement.dataset.platform = settingsStore.platform;
}

export function syncThemeDocument() {
  const accent = resolveAccent();
  const resolvedFont = settingsStore.appFont ? fontFamilyFor(settingsStore.appFont) : '';
  if (resolvedFont && isWebFont(resolvedFont)) {
    void ensureWebFontLoaded(resolvedFont);
  }
  const active = !pluginManager.safeMode && !pluginManager.allDisabled;
  const pluginTheme = active && Boolean(pluginManager.activeThemeId);
  const pluginOverride = active && Boolean(pluginManager.activeThemeId || pluginManager.activePaletteId);
  applyWaveThemeToDocument({
    mode: settingsStore.themeMode,
    customBase: settingsStore.customThemeBase,
    accent: accent.color || WaveColors.defaultAccent,
    glass: settingsStore.glassmorphism,
    fontFamily: resolvedFont,
    uiScale: settingsStore.uiScale,
    artworkColor: artworkPalette.base,
    hazeMaterial: settingsStore.hazeMaterial,
    hazeIntensity: settingsStore.hazeIntensity,
    performanceMode: settingsStore.performanceMode,
    pluginOverride,
    pluginTheme,
    platform: settingsStore.platform,
  });
  // Native Mica follows the rendered brightness (Flutter applyWindowMaterial); only on change.
  const dark = document.documentElement.dataset.theme !== 'light';
  if (dark !== windowMaterialDark && isTauriRuntime()) {
    windowMaterialDark = dark;
    void ipcInvoke('set_window_material', { dark }).catch(() => {});
  }
}

export function setThemeMode(mode: ThemeMode) {
  settingsStore.selectTheme(mode);
  syncThemeDocument();
}

export function setCustomBase(hex: string) {
  settingsStore.selectTheme('custom', hex);
  syncThemeDocument();
}
