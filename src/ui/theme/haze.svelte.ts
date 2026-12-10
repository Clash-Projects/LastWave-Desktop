import { renderGovernor } from '$src/app/renderGovernor.svelte';
import { pluginManager } from '$src/lib/plugins/pluginManager.svelte';
import { settingsStore } from '$src/state/settings.svelte';

export type LwHazeLevel = 'l0' | 'l1' | 'l2' | 'l3';

export const lwHazeSpecs: Record<LwHazeLevel, { blurSigma: number; darkAlpha: number; lightAlpha: number }> = {
  l0: { blurSigma: 0, darkAlpha: 1.0, lightAlpha: 1.0 },
  l1: { blurSigma: 12, darkAlpha: 0.88, lightAlpha: 0.9 },
  l2: { blurSigma: 20, darkAlpha: 0.82, lightAlpha: 0.88 },
  l3: { blurSigma: 28, darkAlpha: 0.86, lightAlpha: 0.94 },
};

export function resolveHazeBlur(level: LwHazeLevel, enableBlur = true): number {
  if (!enableBlur || level === 'l0') return 0;
  if (!pluginManager.safeMode && !pluginManager.allDisabled && pluginManager.activeThemeId) return 0;
  if (settingsStore.performanceMode) return 0;
  const anyGlass = settingsStore.glassmorphism || settingsStore.liquidGlass;
  // Linux GPU-safe translucency: pause expensive backdrop blur while unfocused/scrolling/hidden
  // and cap blur radius so software/low-end compositors stay smooth.
  if (settingsStore.platform === 'linux' && settingsStore.liquidGlass && !renderGovernor.live) {
    return 0;
  }
  // Glassmorphism / Liquid Glass always uses frosted glass blur over the cover stage unless Performance Mode disables glass.
  if (!anyGlass && settingsStore.hazeMaterial === 'solid') return 0;
  if (level === 'l1' && settingsStore.hazeIntensity === 'low' && !anyGlass && settingsStore.hazeMaterial !== 'haze') return 0;
  const intensityScale =
    settingsStore.hazeIntensity === 'low' ? 0.6 : settingsStore.hazeIntensity === 'high' ? 1.25 : 1.0;
  const computed = Math.round(lwHazeSpecs[level].blurSigma * intensityScale);
  if (settingsStore.platform === 'linux' && settingsStore.liquidGlass) {
    return Math.min(computed, 14);
  }
  return computed;
}
