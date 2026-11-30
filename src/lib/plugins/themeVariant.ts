// The active theme's variant (Spicetify-style colour scheme), picked from the Store.
// Kept apart from pluginManager so the plugin API can read it without an import cycle.

const STORE_KEY = 'lw_theme_variants';
const listeners = new Set<(variant: string | null) => void>();
let current: string | null = null;

function saved(): Record<string, string> {
  try {
    const raw = JSON.parse(localStorage.getItem(STORE_KEY) || '{}');
    return raw && typeof raw === 'object' ? raw : {};
  } catch {
    return {};
  }
}

/** Variant chosen for [themeId], or null when the user never picked one. */
export function savedVariantFor(themeId: string): string | null {
  const v = saved()[themeId];
  return typeof v === 'string' ? v : null;
}

export function saveVariantFor(themeId: string, variant: string) {
  localStorage.setItem(STORE_KEY, JSON.stringify({ ...saved(), [themeId]: variant }));
}

export function getThemeVariant(): string | null {
  return current;
}

/** Applies [variant] (null = none) to <html data-lw-theme-variant> and tells running theme scripts. */
export function setActiveThemeVariant(variant: string | null) {
  if (variant === current) return;
  current = variant;
  if (variant) document.documentElement.dataset.lwThemeVariant = variant;
  else delete document.documentElement.dataset.lwThemeVariant;
  for (const fn of listeners) {
    try {
      fn(variant);
    } catch {
      // Isolate theme script errors.
    }
  }
}

export function onThemeVariantChange(fn: (variant: string | null) => void): () => void {
  listeners.add(fn);
  return () => listeners.delete(fn);
}
