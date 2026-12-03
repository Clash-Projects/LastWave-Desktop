import { version } from '../../../package.json';

/** The running LastWave version (package.json is bumped with every release, like tauri.conf.json). */
export const APP_VERSION: string = version;

/** True when `current` is at least `min` ("3.0", "v3.0.1" and "3.0.0-beta" are all understood). */
export function isVersionAtLeast(current: string, min: string): boolean {
  const parts = (v: string) =>
    v.trim().replace(/^v/i, '').split(/[.+-]/).slice(0, 3).map((p) => Number.parseInt(p, 10) || 0);
  const a = parts(current);
  const b = parts(min);
  for (let i = 0; i < 3; i++) {
    const d = (a[i] ?? 0) - (b[i] ?? 0);
    if (d !== 0) return d > 0;
  }
  return true;
}
