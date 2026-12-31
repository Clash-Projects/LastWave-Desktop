import { untrack } from 'svelte';
import { ipcInvoke, isTauriRuntime } from '$src/lib/ipc';
import { featuresStore } from '$src/state/features.svelte';
import { APP_VERSION, isVersionAtLeast } from './version';
import { installLastWaveApi, playExternalQueue } from './api';
import { BUILTIN_PLUGINS } from './builtins';
import {
  normalizeAuthorObject,
  normalizePreviews,
  resolvePluginAssetUrl,
  type AssetSourceRef,
} from './resolver';
import { loadSavedPluginRecords, savePluginRecords } from './storage';
import {
  applyPaletteCss,
  applySnippetsCss,
  applyThemeCss,
  extractPaletteSwatch,
  parsePaletteTokens,
} from './themeLoader';
import type {
  ExternalTrack,
  HydratedPluginDetails,
  MarketplacePluginEntry,
  PluginManifest,
  PluginRecord,
  PluginScriptAPI,
  PluginSource,
  PluginType,
  PluginVariant,
} from './types';
import { saveVariantFor, savedVariantFor, setActiveThemeVariant } from './themeVariant';
import { uiSlots } from './uiSlots.svelte';

const VALID_TYPES = new Set<PluginType>(['palette', 'theme', 'snippet', 'widget']);
const SUPPORTED_API_VERSION = 1;
const AUTO_UPDATE_KEY = 'lw_plugins_auto_update';
const REGISTRY_PRIMARY_URL =
  'https://raw.githubusercontent.com/Clash-Projects/lastwave-plugins/main/registry.json';
const REGISTRY_FALLBACK_URL =
  'https://cdn.jsdelivr.net/gh/Clash-Projects/lastwave-plugins@main/registry.json';

interface DiskPluginEntry {
  manifest: PluginManifest;
  enabled: boolean;
  content: string;
  scriptContent?: string;
}

interface DiskPluginsState {
  safeMode: boolean;
  disabledAll: boolean;
  pluginsDir: string;
  plugins: DiskPluginEntry[];
}

function defaultEntryFor(type: PluginType): string {
  if (type === 'palette') return 'colors.json';
  if (type === 'theme') return 'theme.css';
  if (type === 'snippet') return 'snippet.css';
  return 'widget.js';
}

function normalizeVariants(raw: unknown): PluginVariant[] | undefined {
  if (!Array.isArray(raw)) return undefined;
  const out: PluginVariant[] = [];
  for (const v of raw) {
    if (!v || typeof v !== 'object') continue;
    const { id, name, swatch } = v as Record<string, unknown>;
    if (typeof id !== 'string' || !/^[a-z0-9-]{1,40}$/i.test(id) || out.some((o) => o.id === id)) continue;
    out.push({
      id,
      name: typeof name === 'string' && name.trim() ? name.trim().slice(0, 40) : id,
      swatch:
        Array.isArray(swatch) && swatch.length >= 3 && swatch.every((c) => typeof c === 'string' && /^#[0-9a-f]{3,8}$/i.test(c))
          ? (swatch.slice(0, 3) as [string, string, string])
          : undefined,
    });
  }
  return out.length > 1 ? out : undefined;
}

function normalizeManifest(raw: Partial<PluginManifest> & { type?: string }): PluginManifest | null {
  if (!raw || typeof raw !== 'object') return null;
  if (!raw.id || !raw.name || !raw.type || !VALID_TYPES.has(raw.type as PluginType)) {
    return null;
  }
  const type = raw.type as PluginType;
  const previews = normalizePreviews(raw);

  return {
    id: String(raw.id),
    name: String(raw.name),
    version: String(raw.version || '1.0.0'),
    apiVersion: typeof raw.apiVersion === 'number' ? raw.apiVersion : 1,
    minAppVersion: raw.minAppVersion ? String(raw.minAppVersion) : undefined,
    author: normalizeAuthorObject(raw.author),
    description: String(raw.description || ''),
    type,
    entry: String(raw.entry || raw.css || defaultEntryFor(type)),
    script: raw.script ? String(raw.script) : undefined,
    tags: Array.isArray(raw.tags) ? raw.tags.map((t) => String(t).trim()).filter(Boolean) : [],
    previews,
    updatedAt: raw.updatedAt ? String(raw.updatedAt) : undefined,
    source: raw.source === 'external' ? 'external' : raw.source === 'official' ? 'official' : undefined,
    path: raw.path ? String(raw.path) : undefined,
    repo: raw.repo ? String(raw.repo) : undefined,
    commit: raw.commit ? String(raw.commit) : undefined,
    subpath: raw.subpath ? String(raw.subpath) : undefined,
    swatch: raw.swatch,
    variants: raw.type === 'theme' ? normalizeVariants(raw.variants) : undefined,
    sourceUrl: raw.sourceUrl,
  };
}

function normalizeMarketplaceEntry(raw: Partial<MarketplacePluginEntry> & Record<string, unknown>): MarketplacePluginEntry | null {
  if (!raw || typeof raw !== 'object') return null;
  if (!raw.id || !raw.name || !raw.type || !VALID_TYPES.has(raw.type as PluginType)) {
    return null;
  }
  const type = raw.type as PluginType;
  const source: PluginSource = raw.source === 'external' || (raw.repo && raw.commit) ? 'external' : 'official';
  return {
    id: String(raw.id),
    name: String(raw.name),
    type,
    source,
    version: String(raw.version || '1.0.0'),
    apiVersion: typeof raw.apiVersion === 'number' ? raw.apiVersion : 1,
    minAppVersion: raw.minAppVersion ? String(raw.minAppVersion) : undefined,
    author: normalizeAuthorObject(raw.author as PluginManifest['author']),
    description: String(raw.description || ''),
    tags: Array.isArray(raw.tags) ? raw.tags.map((t) => String(t).trim()).filter(Boolean) : [],
    previews: normalizePreviews(raw),
    updatedAt: typeof raw.updatedAt === 'string' && raw.updatedAt ? raw.updatedAt : '2026-11-27',
    featured: Boolean(raw.featured),
    staffPick: Boolean(raw.staffPick),
    pin: typeof raw.pin === 'number' && raw.pin >= 1 ? Math.floor(raw.pin) : undefined,
    stars: typeof raw.stars === 'number' && Number.isFinite(raw.stars) ? Math.max(0, Math.floor(raw.stars)) : 0,
    path: typeof raw.path === 'string' ? raw.path : undefined,
    entry: typeof raw.entry === 'string' ? raw.entry : undefined,
    repo: typeof raw.repo === 'string' ? raw.repo : undefined,
    commit: typeof raw.commit === 'string' ? raw.commit : undefined,
    subpath: typeof raw.subpath === 'string' ? raw.subpath : '',
    swatch: Array.isArray(raw.swatch) && raw.swatch.length >= 3 ? (raw.swatch.slice(0, 3) as [string, string, string]) : undefined,
    variants: type === 'theme' ? normalizeVariants(raw.variants) : undefined,
  };
}

export interface PluginConflict {
  id: string;
  kind: 'snippet' | 'theme-snippet';
  pluginIds: [string, string];
  pluginNames: [string, string];
  detail: string;
}

function extractCssRuleProps(css: string): Map<string, string> {
  const map = new Map<string, string>();
  const clean = css.replace(/\/\*[\s\S]*?\*\//g, '');
  const blockRe = /([^{}]+)\{([^{}]+)\}/g;
  let m: RegExpExecArray | null;
  while ((m = blockRe.exec(clean)) !== null) {
    const selectors = m[1]
      .split(',')
      .map((s) => s.trim().replace(/\s+/g, ' '))
      .filter(Boolean);
    const decls = m[2].split(';');
    for (const d of decls) {
      const idx = d.indexOf(':');
      if (idx <= 0) continue;
      const prop = d.slice(0, idx).trim().toLowerCase();
      const val = d.slice(idx + 1).trim();
      if (!prop || !val) continue;
      for (const sel of selectors) {
        map.set(`${sel}::${prop}`, val);
      }
    }
  }
  return map;
}

// Bind source access to this execution, even if a later version has the same plugin id.
function createScriptApi(signal: AbortSignal): PluginScriptAPI {
  const api = window.LastWave!;
  const player = Object.freeze({
    ...api.player,
    playExternal: (track: ExternalTrack) => playExternalQueue(signal, [track]),
    playQueue: (tracks: readonly ExternalTrack[], startIndex?: number) => playExternalQueue(signal, tracks, startIndex),
  });
  return Object.freeze({ ...api, player });
}

class PluginManager {
  plugins = $state<PluginRecord[]>([]);
  marketplace = $state<MarketplacePluginEntry[]>([]);
  marketplaceLoading = $state(false);
  marketplaceError = $state<string | null>(null);
  detailsCache = $state<Record<string, HydratedPluginDetails>>({});
  safeMode = $state(false);
  allDisabled = $state(false);
  pluginsDir = $state('');
  activePaletteId = $state<string | null>(null);
  activeThemeId = $state<string | null>(null);
  /** Variant of the active theme (null when it has none); mirrors themeVariant.ts for the UI. */
  activeThemeVariant = $state<string | null>(null);
  autoUpdatePlugins = $state(
    typeof localStorage !== 'undefined' ? localStorage.getItem(AUTO_UPDATE_KEY) !== 'false' : true
  );
  updatingAll = $state(false);
  private initialized = false;
  private scriptCleanups = new Map<string, () => void>();
  private pendingDetails = new Map<string, Promise<HydratedPluginDetails>>();

  availableUpdates = $derived.by(() => {
    const marketById = new Map(this.marketplace.map((m) => [m.id, m]));
    const out: Array<{ record: PluginRecord; marketEntry: MarketplacePluginEntry }> = [];
    for (const rec of this.plugins) {
      if (rec.builtin) continue;
      const entry = marketById.get(rec.manifest.id);
      if (!entry) continue;
      const versionChanged = entry.version !== rec.manifest.version;
      const commitChanged = Boolean(entry.commit && rec.manifest.commit && entry.commit !== rec.manifest.commit);
      if (versionChanged || commitChanged) {
        out.push({ record: rec, marketEntry: entry });
      }
    }
    return out;
  });

  conflicts = $derived.by<PluginConflict[]>(() => {
    if (this.safeMode || this.allDisabled) return [];
    const out: PluginConflict[] = [];
    const activeSnippets = this.plugins.filter(
      (p) => p.manifest.type === 'snippet' && p.enabled && Boolean(p.cssCode)
    );
    const activeTheme = this.plugins.find(
      (p) => p.manifest.type === 'theme' && p.enabled && Boolean(p.cssCode)
    );

    const snippetMaps = activeSnippets.map((s) => ({
      rec: s,
      props: extractCssRuleProps(s.cssCode || ''),
    }));

    for (let i = 0; i < snippetMaps.length; i++) {
      for (let j = i + 1; j < snippetMaps.length; j++) {
        const a = snippetMaps[i];
        const b = snippetMaps[j];
        const overlapping: string[] = [];
        for (const [key, valA] of a.props) {
          const valB = b.props.get(key);
          if (valB !== undefined && valB !== valA) {
            overlapping.push(key.replace('::', ' → '));
            if (overlapping.length >= 2) break;
          }
        }
        if (overlapping.length > 0) {
          out.push({
            id: `snippet:${a.rec.manifest.id}:${b.rec.manifest.id}`,
            kind: 'snippet',
            pluginIds: [a.rec.manifest.id, b.rec.manifest.id],
            pluginNames: [a.rec.manifest.name, b.rec.manifest.name],
            detail: overlapping.join(', '),
          });
        }
      }
    }

    if (activeTheme && activeTheme.cssCode) {
      const themeProps = extractCssRuleProps(activeTheme.cssCode);
      for (const s of snippetMaps) {
        const overlapping: string[] = [];
        for (const [key, valS] of s.props) {
          const valT = themeProps.get(key);
          if (valT !== undefined && valT !== valS) {
            overlapping.push(key.replace('::', ' → '));
            if (overlapping.length >= 2) break;
          }
        }
        if (overlapping.length > 0) {
          out.push({
            id: `theme-snippet:${activeTheme.manifest.id}:${s.rec.manifest.id}`,
            kind: 'theme-snippet',
            pluginIds: [activeTheme.manifest.id, s.rec.manifest.id],
            pluginNames: [activeTheme.manifest.name, s.rec.manifest.name],
            detail: overlapping.join(', '),
          });
        }
      }
    }

    return out;
  });

  activeWidgets = $derived(
    this.safeMode || this.allDisabled
      ? []
      : this.plugins.filter(
          (p) =>
            p.manifest.type === 'widget' &&
            p.enabled &&
            p.manifest.apiVersion === SUPPORTED_API_VERSION &&
            Boolean(p.sourceCode)
        )
  );

  async init() {
    if (this.initialized) return;
    this.initialized = true;
    installLastWaveApi();

    const byId = new Map<string, PluginRecord>();
    for (const b of BUILTIN_PLUGINS) byId.set(b.manifest.id, { ...b });

    if (isTauriRuntime()) {
      const disk = await ipcInvoke<DiskPluginsState>('plugins_state');
      if (disk) {
        this.safeMode = Boolean(disk.safeMode);
        this.allDisabled = Boolean(disk.disabledAll);
        this.pluginsDir = disk.pluginsDir || '';
        for (const item of disk.plugins ?? []) {
          const manifest = normalizeManifest(item.manifest);
          if (!manifest) continue;
          const isCss = manifest.type !== 'widget';
          if (manifest.type === 'palette' && !manifest.swatch) {
            manifest.swatch = extractPaletteSwatch(item.content);
          }
          byId.set(manifest.id, {
            manifest,
            enabled: Boolean(item.enabled),
            builtin: false,
            cssCode: isCss ? item.content : undefined,
            sourceCode: isCss ? undefined : item.content,
            scriptCode: item.scriptContent ?? undefined,
            error:
              manifest.apiVersion !== SUPPORTED_API_VERSION
                ? `Incompatible apiVersion ${manifest.apiVersion} (requires ${SUPPORTED_API_VERSION})`
                : null,
          });
        }
      }
    }

    const saved = loadSavedPluginRecords().filter(
      (r) => !r.builtin && VALID_TYPES.has(r.manifest?.type)
    );
    for (const s of saved) {
      const existing = byId.get(s.manifest.id);
      if (existing) {
        // A stale WebView registry must never reactivate a script disabled on disk.
        existing.enabled = existing.enabled && s.enabled;
      } else if (!isTauriRuntime()) {
        const manifest = normalizeManifest(s.manifest);
        if (manifest) byId.set(manifest.id, { ...s, manifest });
      }
    }

    this.plugins = Array.from(byId.values());
    savePluginRecords(this.plugins);
    this.reapplyActiveMods();
    void this.checkAndAutoUpdate();
  }

  setAutoUpdate(enabled: boolean) {
    this.autoUpdatePlugins = enabled;
    if (typeof localStorage !== 'undefined') {
      localStorage.setItem(AUTO_UPDATE_KEY, enabled ? 'true' : 'false');
    }
  }

  async checkAndAutoUpdate() {
    await this.fetchMarketplace();
    if (this.autoUpdatePlugins && this.availableUpdates.length > 0) {
      await this.updateAllPlugins(true);
    }
  }

  async updateAllPlugins(silent = false) {
    const updates = [...this.availableUpdates];
    if (updates.length === 0 || this.updatingAll) return;
    this.updatingAll = true;
    let updated = 0;
    try {
      for (const { marketEntry } of updates) {
        try {
          await this.installFromRegistry(marketEntry, silent);
          updated++;
        } catch {
          // Continue updating remaining plugins
        }
      }
      if (updated > 0 && !silent) {
        featuresStore.showToast({
          title: `Updated ${updated} ${updated === 1 ? 'plugin' : 'plugins'}`,
          severity: 'success',
        });
      }
    } finally {
      this.updatingAll = false;
    }
  }

  private checkCompatibility(rec: PluginRecord): boolean {
    if (rec.manifest.apiVersion !== SUPPORTED_API_VERSION) {
      const msg = `${rec.manifest.name} requires apiVersion ${rec.manifest.apiVersion} (app supports ${SUPPORTED_API_VERSION})`;
      rec.error = msg;
      rec.enabled = false;
      featuresStore.showToast({
        title: 'Incompatible plugin',
        subtitle: msg,
        severity: 'warning',
      });
      return false;
    }
    const minApp = rec.manifest.minAppVersion;
    if (minApp && !isVersionAtLeast(APP_VERSION, minApp)) {
      const msg = `${rec.manifest.name} needs LastWave ${minApp} or newer (this is ${APP_VERSION})`;
      // checkCompatibility runs on every sync: warn once, not on each pass.
      if (rec.error !== msg) {
        featuresStore.showToast({ title: 'Update LastWave to use this plugin', subtitle: msg, severity: 'warning' });
      }
      rec.error = msg;
      rec.enabled = false;
      return false;
    }
    rec.error = null;
    return true;
  }

  private stopPluginScript(id: string) {
    const cleanup = this.scriptCleanups.get(id);
    if (cleanup) {
      try {
        untrack(cleanup);
      } catch {
        // Ignore plugin teardown errors
      }
      this.scriptCleanups.delete(id);
    }
    uiSlots.clearForPlugin(id);
  }

  private syncPluginScripts() {
    if (this.safeMode || this.allDisabled) {
      for (const id of [...this.scriptCleanups.keys()]) {
        this.stopPluginScript(id);
      }
      return;
    }

    const activeIds = new Set<string>();
    for (const p of this.plugins) {
      if (p.enabled && p.scriptCode && this.checkCompatibility(p)) {
        activeIds.add(p.manifest.id);
      }
    }

    for (const id of [...this.scriptCleanups.keys()]) {
      if (!activeIds.has(id)) {
        this.stopPluginScript(id);
      }
    }

    for (const p of this.plugins) {
      const id = p.manifest.id;
      if (!activeIds.has(id) || this.scriptCleanups.has(id) || !p.scriptCode) continue;
      const lifetime = new AbortController();
      try {
        const fn = new Function('LastWave', 'pluginId', p.scriptCode);
        // Untracked: script start-up reads app state and must not become a dependency of whatever
        // effect triggered this sync.
        const maybeCleanup = untrack(() => fn(createScriptApi(lifetime.signal), id));
        this.scriptCleanups.set(id, () => {
          lifetime.abort();
          if (typeof maybeCleanup === 'function') maybeCleanup();
        });
      } catch (err) {
        lifetime.abort();
        console.error('[LastWave] Plugin script execution error:', id, err);
        p.error = err instanceof Error ? err.message : 'Theme script execution failed';
        // Drop anything it registered before failing so the native UI comes back instead of a half-built one.
        uiSlots.clearForPlugin(id);
        featuresStore.showToast(
          {
            title: `${p.manifest.name} script failed`,
            subtitle: 'Its custom views were disabled; the theme colours still apply.',
            severity: 'warning',
            // Reloads only the webview; playback lives in the Rust backend and keeps going.
            actionLabel: 'Reload interface',
            onAction: () => window.location.reload(),
          },
          10000
        );
      }
    }
  }

  private reapplyActiveMods() {
    if (this.safeMode || this.allDisabled) {
      this.activePaletteId = null;
      this.activeThemeId = null;
      applyPaletteCss(null);
      applyThemeCss(null);
      applySnippetsCss([]);
      this.syncThemeVariant();
      this.syncPluginScripts();
      return;
    }

    const palette = this.plugins.find(
      (p) => p.manifest.type === 'palette' && p.enabled && this.checkCompatibility(p)
    );
    this.activePaletteId = palette?.manifest.id ?? null;
    applyPaletteCss(palette?.cssCode ?? null);

    const theme = this.plugins.find(
      (p) => p.manifest.type === 'theme' && p.enabled && this.checkCompatibility(p)
    );
    this.activeThemeId = theme?.manifest.id ?? null;
    applyThemeCss(theme?.cssCode ?? null);
    // Before scripts start, so a theme reads its variant on its first run.
    this.syncThemeVariant();

    this.syncSnippets();
    this.syncPluginScripts();
  }

  private syncSnippets() {
    if (this.safeMode || this.allDisabled) {
      applySnippetsCss([]);
      return;
    }
    const cssList = this.plugins
      .filter(
        (p) =>
          p.manifest.type === 'snippet' &&
          p.enabled &&
          p.cssCode &&
          p.manifest.apiVersion === SUPPORTED_API_VERSION
      )
      .map((p) => p.cssCode!);
    applySnippetsCss(cssList);
  }

  async setAllDisabled(disabled: boolean) {
    this.allDisabled = disabled;
    if (disabled) this.syncPluginScripts();
    if (isTauriRuntime()) {
      await ipcInvoke('plugins_set_all_disabled', { disabled });
    }
    this.reapplyActiveMods();
    featuresStore.showToast({
      title: disabled ? 'All plugins disabled' : 'Plugins re-enabled',
      severity: disabled ? 'warning' : 'success',
    });
  }

  activatePalette(id: string | null) {
    if (id) {
      const target = this.plugins.find((p) => p.manifest.id === id && p.manifest.type === 'palette');
      if (!target || !this.checkCompatibility(target)) return;
    }
    this.activePaletteId = id;
    for (const rec of this.plugins) {
      if (rec.manifest.type === 'palette') {
        const next = rec.manifest.id === id;
        if (rec.enabled !== next) {
          rec.enabled = next;
          if (!next) this.stopPluginScript(rec.manifest.id);
          if (!rec.builtin && isTauriRuntime()) {
            void ipcInvoke('plugins_set_enabled', { id: rec.manifest.id, enabled: next });
          }
        }
      }
    }
    const target = this.plugins.find((p) => p.manifest.id === id && p.manifest.type === 'palette');
    applyPaletteCss(this.safeMode || this.allDisabled ? null : (target?.cssCode ?? null));
    savePluginRecords(this.plugins);
  }

  activateTheme(id: string | null) {
    if (id) {
      const target = this.plugins.find((p) => p.manifest.id === id && p.manifest.type === 'theme');
      if (!target || !this.checkCompatibility(target)) return;
    }
    this.activeThemeId = id;
    for (const rec of this.plugins) {
      if (rec.manifest.type === 'theme') {
        const next = rec.manifest.id === id;
        if (rec.enabled !== next) {
          rec.enabled = next;
          if (!rec.builtin && isTauriRuntime()) {
            void ipcInvoke('plugins_set_enabled', { id: rec.manifest.id, enabled: next });
          }
        }
      }
    }
    const target = this.plugins.find((p) => p.manifest.id === id && p.manifest.type === 'theme');
    applyThemeCss(this.safeMode || this.allDisabled ? null : (target?.cssCode ?? null));
    this.syncThemeVariant();
    this.syncPluginScripts();
    savePluginRecords(this.plugins);
  }

  /** Saved variant of the active theme, else its first one; null when it has no variants. */
  private syncThemeVariant() {
    const theme =
      this.activeThemeId && !this.safeMode && !this.allDisabled
        ? this.plugins.find((p) => p.manifest.id === this.activeThemeId)
        : undefined;
    const variants = theme?.manifest.variants;
    let next: string | null = null;
    if (theme && variants?.length) {
      const saved = savedVariantFor(theme.manifest.id);
      next = variants.some((v) => v.id === saved) ? saved : variants[0].id;
    }
    this.activeThemeVariant = next;
    setActiveThemeVariant(next);
  }

  /** Store variant chip: remember [variantId] for [themeId] and make that theme active with it. */
  useThemeVariant(themeId: string, variantId: string) {
    saveVariantFor(themeId, variantId);
    if (this.activeThemeId === themeId) this.syncThemeVariant();
    else this.activateTheme(themeId);
  }

  async togglePlugin(id: string) {
    const rec = this.plugins.find((p) => p.manifest.id === id);
    if (!rec) return;

    if (!rec.enabled && !this.checkCompatibility(rec)) {
      return;
    }

    if (rec.manifest.type === 'palette') {
      this.activatePalette(rec.enabled ? null : id);
      return;
    }
    if (rec.manifest.type === 'theme') {
      this.activateTheme(rec.enabled ? null : id);
      return;
    }

    rec.enabled = !rec.enabled;
    if (!rec.enabled) this.stopPluginScript(id);
    else if (rec.scriptCode) this.syncPluginScripts();
    if (!rec.builtin && isTauriRuntime()) {
      await ipcInvoke('plugins_set_enabled', { id, enabled: rec.enabled });
    }
    if (rec.manifest.type === 'snippet') {
      this.syncSnippets();
    }
    savePluginRecords(this.plugins);
  }

  async installPlugin(manifestInput: PluginManifest, payload: { cssCode?: string; sourceCode?: string; scriptCode?: string }) {
    const manifest = normalizeManifest(manifestInput);
    if (!manifest) {
      throw new Error('Invalid plugin manifest: only palette, theme, snippet, and widget are supported.');
    }
    if (manifest.apiVersion !== SUPPORTED_API_VERSION) {
      throw new Error(
        `Plugin "${manifest.name}" uses apiVersion ${manifest.apiVersion}, but LastWave supports apiVersion ${SUPPORTED_API_VERSION}.`
      );
    }

    const content = manifest.type === 'widget' ? payload.sourceCode ?? '' : payload.cssCode ?? '';
    if (manifest.type === 'palette' && !manifest.swatch) {
      manifest.swatch = extractPaletteSwatch(content);
    }

    if (isTauriRuntime()) {
      await ipcInvoke('plugins_install', {
        manifest,
        content,
        scriptContent: payload.scriptCode ?? null,
      });
    }

    // An update (same id already installed) keeps the user's on/off choice; only a fresh install
    // switches on. Updates used to enable + activate, so a silent auto-update of another theme
    // replaced the active one (e.g. Retro "stopping" shortly after launch).
    const previous = this.plugins.find((p) => p.manifest.id === manifest.id);
    const enabled = previous ? previous.enabled : true;
    const record: PluginRecord = {
      manifest,
      enabled,
      builtin: false,
      cssCode: manifest.type !== 'widget' ? content : undefined,
      sourceCode: manifest.type === 'widget' ? content : undefined,
      scriptCode: payload.scriptCode,
      error: null,
    };
    // Updating a running plugin: tear down the old script so the new code actually runs now
    // (syncPluginScripts skips ids that already have a cleanup registered).
    this.stopPluginScript(manifest.id);
    this.plugins = [record, ...this.plugins.filter((p) => p.manifest.id !== manifest.id)];
    // Re-published under another type (e.g. a theme that became a palette): clear the old slot,
    // or its CSS stays applied there next to the new one.
    if (previous && previous.manifest.type !== manifest.type) {
      if (this.activeThemeId === manifest.id) {
        this.activeThemeId = null;
        applyThemeCss(null);
        this.syncThemeVariant();
      }
      if (this.activePaletteId === manifest.id) {
        this.activePaletteId = null;
        applyPaletteCss(null);
      }
      if (previous.manifest.type === 'snippet') this.syncSnippets();
    }
    if (manifest.type === 'palette') {
      if (enabled) this.activatePalette(manifest.id);
    } else if (manifest.type === 'theme') {
      if (enabled) this.activateTheme(manifest.id);
    } else if (manifest.type === 'snippet') {
      this.syncSnippets();
    }
    savePluginRecords(this.plugins);
  }

  async uninstallPlugin(id: string) {
    const rec = this.plugins.find((p) => p.manifest.id === id);
    if (!rec || rec.builtin) return;
    if (rec.manifest.type === 'palette' && this.activePaletteId === id) this.activatePalette(null);
    else if (rec.manifest.type === 'theme' && this.activeThemeId === id) this.activateTheme(null);
    rec.enabled = false;
    this.stopPluginScript(id);
    if (isTauriRuntime()) {
      await ipcInvoke('plugins_uninstall', { id });
    }
    this.plugins = this.plugins.filter((p) => p.manifest.id !== id);
    if (rec.manifest.type === 'snippet') this.syncSnippets();
    savePluginRecords(this.plugins);
  }

  private async fetchRemoteText(url: string): Promise<string> {
    if (isTauriRuntime()) {
      const text = await ipcInvoke<string>('plugins_fetch_remote_text', { url });
      if (typeof text === 'string') return text;
    }
    const resp = await fetch(url);
    if (!resp.ok) throw new Error(`HTTP ${resp.status} for ${url}`);
    return await resp.text();
  }

  /** `version` busts the CDN cache: right after a release, raw.githubusercontent's ~5 min cache
      served the old manifest.json with the new CSS, so an update installed as the old version. */
  private async fetchAssetText(ref: AssetSourceRef, relativePath: string, version?: string): Promise<string> {
    const bust = (url: string | null) => (url && version ? `${url}?v=${encodeURIComponent(version)}` : url);
    const primary = bust(resolvePluginAssetUrl(ref, relativePath, false));
    if (!primary) throw new Error(`Invalid asset path: ${relativePath}`);
    try {
      return await this.fetchRemoteText(primary);
    } catch {
      const fallback = bust(resolvePluginAssetUrl(ref, relativePath, true));
      if (!fallback || fallback === primary) throw new Error(`Failed to fetch ${primary}`);
      return await this.fetchRemoteText(fallback);
    }
  }

  async fetchMarketplace() {
    this.marketplaceLoading = true;
    this.marketplaceError = null;
    try {
      let data: { plugins?: Array<Partial<MarketplacePluginEntry> & Record<string, unknown>> } | null = null;
      if (isTauriRuntime()) {
        data = await ipcInvoke<{ plugins?: Array<Partial<MarketplacePluginEntry> & Record<string, unknown>> }>(
          'plugins_fetch_registry'
        );
      }
      if (!data) {
        for (const url of [REGISTRY_PRIMARY_URL, REGISTRY_FALLBACK_URL]) {
          try {
            const resp = await fetch(url);
            if (resp.ok) {
              data = (await resp.json()) as {
                plugins?: Array<Partial<MarketplacePluginEntry> & Record<string, unknown>>;
              };
              break;
            }
          } catch {
            // Try CDN fallback.
          }
        }
      }
      if (!data || !Array.isArray(data.plugins)) {
        throw new Error('Could not load Clash-Projects/lastwave-plugins registry');
      }
      this.marketplace = data.plugins
        .map((p) => normalizeMarketplaceEntry(p))
        .filter((p): p is MarketplacePluginEntry => p !== null);
    } catch (err) {
      this.marketplaceError = err instanceof Error ? err.message : 'Failed to load marketplace';
    } finally {
      this.marketplaceLoading = false;
    }
  }

  hydratePluginDetails(item: MarketplacePluginEntry | PluginRecord): Promise<HydratedPluginDetails> {
    const isMarket = !('manifest' in item);
    const id = isMarket ? item.id : item.manifest.id;
    const key = isMarket ? `${id}@${item.commit || item.version}` : `${id}@${item.manifest.commit || item.manifest.version}`;
    const existing = this.detailsCache[key];
    if (existing && !existing.loading && (existing.manifest || existing.readme || existing.paletteTokens)) {
      return Promise.resolve(existing);
    }

    const pending = this.pendingDetails.get(key);
    if (pending) return pending;

    const request = this.loadPluginDetails(item, key).finally(() => {
      this.pendingDetails.delete(key);
    });
    this.pendingDetails.set(key, request);
    return request;
  }

  private async loadPluginDetails(
    item: MarketplacePluginEntry | PluginRecord,
    key: string
  ): Promise<HydratedPluginDetails> {
    const isMarket = !('manifest' in item);
    const initialTokens = !isMarket && item.cssCode ? parsePaletteTokens(item.cssCode) : undefined;
    this.detailsCache = {
      ...this.detailsCache,
      [key]: { loading: true, paletteTokens: initialTokens },
    };

    const ref: AssetSourceRef = isMarket
      ? {
          source: item.source,
          path: item.path,
          repo: item.repo,
          commit: item.commit,
          subpath: item.subpath,
        }
      : {
          source: item.manifest.source,
          path: item.manifest.path,
          repo: item.manifest.repo,
          commit: item.manifest.commit,
          subpath: item.manifest.subpath,
        };

    const canFetchRemote = Boolean(
      (ref.source === 'official' && ref.path) || (ref.source === 'external' && ref.repo && ref.commit)
    );

    if (!canFetchRemote) {
      const localResult: HydratedPluginDetails = {
        manifest: isMarket ? undefined : item.manifest,
        paletteTokens: initialTokens,
        loading: false,
      };
      this.detailsCache = { ...this.detailsCache, [key]: localResult };
      return localResult;
    }

    try {
      const manifestPromise = this.fetchAssetText(ref, 'manifest.json')
        .then((txt) => normalizeManifest(JSON.parse(txt) as Partial<PluginManifest>))
        .catch(() => null);
      const readmePromise = this.fetchAssetText(ref, 'README.md').catch(() => undefined);

      const [hydratedManifest, readme] = await Promise.all([manifestPromise, readmePromise]);
      let paletteTokens = initialTokens;
      const pluginType = isMarket ? item.type : item.manifest.type;
      const entryFile = hydratedManifest?.entry || (isMarket ? item.entry : item.manifest.entry) || defaultEntryFor(pluginType);

      if (!paletteTokens && pluginType === 'palette') {
        try {
          const entryRaw = await this.fetchAssetText(ref, entryFile);
          paletteTokens = parsePaletteTokens(entryRaw);
        } catch {
          // Ignore optional palette preview token fetch failures.
        }
      }

      const details: HydratedPluginDetails = {
        manifest: hydratedManifest ?? (isMarket ? undefined : item.manifest),
        readme,
        paletteTokens,
        loading: false,
      };
      this.detailsCache = { ...this.detailsCache, [key]: details };
      return details;
    } catch (err) {
      const failed: HydratedPluginDetails = {
        paletteTokens: initialTokens,
        loading: false,
        error: err instanceof Error ? err.message : 'Failed to load plugin metadata',
      };
      this.detailsCache = { ...this.detailsCache, [key]: failed };
      return failed;
    }
  }

  async installFromRegistry(entry: MarketplacePluginEntry, silent = false) {
    if (entry.apiVersion !== SUPPORTED_API_VERSION) {
      if (!silent) featuresStore.showToast({
        title: 'Incompatible plugin',
        subtitle: `${entry.name} requires apiVersion ${entry.apiVersion}`,
        severity: 'warning',
      });
      return;
    }
    // Don't install something that would only be switched straight off again.
    if (entry.minAppVersion && !isVersionAtLeast(APP_VERSION, entry.minAppVersion)) {
      if (!silent) featuresStore.showToast({
        title: 'Update LastWave to use this plugin',
        subtitle: `${entry.name} needs LastWave ${entry.minAppVersion} or newer (this is ${APP_VERSION})`,
        severity: 'warning',
      });
      return;
    }

    const ref: AssetSourceRef = {
      source: entry.source,
      path: entry.path,
      repo: entry.repo,
      commit: entry.commit,
      subpath: entry.subpath,
    };

    const v = entry.commit || entry.version;
    const manifestText = await this.fetchAssetText(ref, 'manifest.json', v);
    const rawManifest = JSON.parse(manifestText) as Partial<PluginManifest>;
    const manifestUrl = resolvePluginAssetUrl(ref, 'manifest.json') ?? undefined;
    const normalizedPreviews = normalizePreviews({
      previews: rawManifest.previews?.length ? rawManifest.previews : entry.previews,
      preview: rawManifest.preview,
    });

    const manifest = normalizeManifest({
      ...rawManifest,
      author: rawManifest.author ?? entry.author,
      tags: rawManifest.tags?.length ? rawManifest.tags : entry.tags,
      previews: normalizedPreviews,
      updatedAt: rawManifest.updatedAt ?? entry.updatedAt,
      // Updates are detected against the registry's version; keeping the plugin's own
      // manifest.json version here meant any mismatch counted as "outdated" forever, so it
      // was reinstalled (with an "Installed …" toast) on every launch.
      version: entry.version || rawManifest.version,
      source: entry.source,
      path: entry.path,
      repo: entry.repo,
      commit: entry.commit,
      subpath: entry.subpath,
      swatch: rawManifest.swatch ?? entry.swatch,
      sourceUrl: manifestUrl,
    });
    if (!manifest) throw new Error('Invalid plugin manifest in registry');

    const entryText = await this.fetchAssetText(ref, manifest.entry || entry.entry || defaultEntryFor(manifest.type), v);
    const scriptText = manifest.script ? await this.fetchAssetText(ref, manifest.script, v) : undefined;
    await this.installPlugin(
      manifest,
      manifest.type === 'widget'
        ? { sourceCode: entryText, scriptCode: scriptText }
        : { cssCode: entryText, scriptCode: scriptText }
    );
    if (!silent) {
      featuresStore.showToast({
        title: `Installed ${manifest.name}`,
        subtitle: `v${manifest.version} activated`,
        severity: 'success',
      });
    }
  }

  private async resolveLatestCommitSha(owner: string, repo: string): Promise<string> {
    try {
      const apiRaw = await this.fetchRemoteText(
        `https://api.github.com/repos/${owner}/${repo}/commits?per_page=1`
      );
      const commits = JSON.parse(apiRaw) as Array<{ sha?: string }>;
      const sha = commits?.[0]?.sha;
      if (sha && /^[0-9a-f]{40}$/i.test(sha)) return sha.toLowerCase();
    } catch {
      // Fallback to default branch resolution via GitHub API repo metadata or main.
    }
    try {
      const repoRaw = await this.fetchRemoteText(`https://api.github.com/repos/${owner}/${repo}`);
      const info = JSON.parse(repoRaw) as { default_branch?: string };
      if (info.default_branch) return info.default_branch;
    } catch {
      // Fallback to main.
    }
    return 'main';
  }

  async installFromUrl(input: string) {
    const clean = input.trim();
    if (!clean) throw new Error('Enter owner/repo, owner/repo@commit, or a manifest.json URL');

    let manifestUrl: string;
    let sourceRef: AssetSourceRef | undefined;

    if (clean.startsWith('https://')) {
      if (clean.endsWith('/manifest.json')) {
        manifestUrl = clean;
      } else if (clean.includes('github.com/')) {
        const parts = clean.replace(/^https:\/\/github\.com\//, '').replace(/\/+$/, '').split('/');
        if (parts.length < 2) throw new Error('Invalid GitHub repository URL');
        const [owner, repo, maybeTree, maybeRef, ...rest] = parts;
        const commit =
          maybeTree === 'tree' && maybeRef ? maybeRef : await this.resolveLatestCommitSha(owner, repo);
        const subpath = maybeTree === 'tree' && rest.length > 0 ? rest.join('/') : '';
        sourceRef = { source: 'external', repo: `${owner}/${repo}`, commit, subpath };
        manifestUrl = resolvePluginAssetUrl(sourceRef, 'manifest.json')!;
      } else {
        manifestUrl = `${clean.replace(/\/+$/, '')}/manifest.json`;
      }
    } else {
      const [repoAndSub, explicitRef] = clean.replace(/^\/+|\/+$/g, '').split('@');
      const parts = repoAndSub.split('/').filter(Boolean);
      if (parts.length < 2) throw new Error('Use owner/repo, owner/repo@commit, or an https:// URL');
      const [owner, repo, ...sub] = parts;
      const subpath = sub.join('/');
      const commit = explicitRef?.trim() || (await this.resolveLatestCommitSha(owner, repo));
      sourceRef = { source: 'external', repo: `${owner}/${repo}`, commit, subpath };
      manifestUrl = resolvePluginAssetUrl(sourceRef, 'manifest.json')!;
    }

    const manifestText = await this.fetchRemoteText(manifestUrl);
    const rawManifest = JSON.parse(manifestText) as Partial<PluginManifest>;
    const manifest = normalizeManifest({
      ...rawManifest,
      source: sourceRef ? 'external' : rawManifest.source,
      repo: sourceRef?.repo ?? rawManifest.repo,
      commit: sourceRef?.commit ?? rawManifest.commit,
      subpath: sourceRef?.subpath ?? rawManifest.subpath,
      sourceUrl: manifestUrl,
    });
    if (!manifest) throw new Error('Remote manifest.json is invalid or unsupported');

    const baseUrl = manifestUrl.slice(0, manifestUrl.lastIndexOf('/'));
    const entryText = await this.fetchRemoteText(`${baseUrl}/${manifest.entry}`);
    const scriptText = manifest.script ? await this.fetchRemoteText(`${baseUrl}/${manifest.script}`) : undefined;
    await this.installPlugin(
      manifest,
      manifest.type === 'widget'
        ? { sourceCode: entryText, scriptCode: scriptText }
        : { cssCode: entryText, scriptCode: scriptText }
    );
    const authorLabel = normalizeAuthorObject(manifest.author).name;
    featuresStore.showToast({
      title: `Installed ${manifest.name}`,
      subtitle: `Loaded from ${authorLabel}`,
      severity: 'success',
    });
  }

  async installFromLocalFiles(
    inputFiles: FileList | File[],
    overrides?: { name?: string; type?: PluginType }
  ) {
    const files = Array.from(inputFiles);
    if (files.length === 0) throw new Error('Select a plugin folder or file');

    const byName = new Map<string, File>();
    for (const file of files) {
      const rel = ((file as File & { webkitRelativePath?: string }).webkitRelativePath || file.name)
        .replace(/\\/g, '/');
      byName.set(file.name.toLowerCase(), file);
      byName.set(rel.toLowerCase(), file);
      const parts = rel.split('/');
      if (parts.length > 1) {
        byName.set(parts.slice(1).join('/').toLowerCase(), file);
      }
    }

    const manifestFile = byName.get('manifest.json');
    if (manifestFile) {
      const rawManifest = JSON.parse(await manifestFile.text()) as Partial<PluginManifest>;
      const provisionalType: PluginType = VALID_TYPES.has(rawManifest.type as PluginType)
        ? (rawManifest.type as PluginType)
        : (overrides?.type ?? 'theme');
      const entryName = (rawManifest.entry || rawManifest.css || defaultEntryFor(provisionalType))
        .replace(/^\.\//, '')
        .toLowerCase();
      const entryFile =
        byName.get(entryName) ??
        byName.get(entryName.split('/').pop() || '') ??
        files.find((f) => f.name.toLowerCase() !== 'manifest.json');

      if (!entryFile) {
        throw new Error(`Missing entry file "${entryName}" beside manifest.json`);
      }

      const content = await entryFile.text();
      const manifest = normalizeManifest({
        ...rawManifest,
        name: overrides?.name?.trim() || rawManifest.name,
        source: undefined,
        sourceUrl: 'Local Install',
      });
      if (!manifest) throw new Error('Invalid local manifest.json');

      let scriptCode: string | undefined;
      if (manifest.script) {
        const scriptName = manifest.script.replace(/^\.\//, '').toLowerCase();
        const scriptFile =
          byName.get(scriptName) ??
          byName.get(scriptName.split('/').pop() || '');
        if (scriptFile) {
          scriptCode = await scriptFile.text();
        }
      }

      await this.installPlugin(
        manifest,
        manifest.type === 'widget'
          ? { sourceCode: content, scriptCode }
          : { cssCode: content, scriptCode }
      );
      featuresStore.showToast({
        title: `Installed ${manifest.name}`,
        subtitle: 'Loaded from local disk',
        severity: 'success',
      });
      return;
    }

    const primaryFile =
      files.find((f) => /\.(css|json|js)$/i.test(f.name)) ?? files[0];
    const ext = primaryFile.name.split('.').pop()?.toLowerCase() || '';
    const inferredType: PluginType =
      overrides?.type ??
      (ext === 'js'
        ? 'widget'
        : ext === 'json'
          ? 'palette'
          : 'theme');

    const baseSlug = primaryFile.name
      .replace(/\.[^.]+$/, '')
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, '-')
      .replace(/^-+|-+$/g, '') || `local-${inferredType}`;

    const displayName =
      overrides?.name?.trim() ||
      primaryFile.name.replace(/\.[^.]+$/, '').replace(/[-_]+/g, ' ');

    const content = await primaryFile.text();
    if (inferredType === 'palette') {
      JSON.parse(content);
    }

    const manifest: PluginManifest = {
      id: `local-${baseSlug}`,
      name: displayName,
      version: '1.0.0',
      apiVersion: SUPPORTED_API_VERSION,
      author: { name: 'Local', github: 'local' },
      description: `Local ${inferredType} loaded from ${primaryFile.name}`,
      type: inferredType,
      entry: primaryFile.name,
      updatedAt: new Date().toISOString().slice(0, 10),
      sourceUrl: 'Local Install',
    };

    await this.installPlugin(
      manifest,
      manifest.type === 'widget' ? { sourceCode: content } : { cssCode: content }
    );
    featuresStore.showToast({
      title: `Installed ${manifest.name}`,
      subtitle: 'Loaded from local disk',
      severity: 'success',
    });
  }
}

export function computePluginRank(
  plugin: Pick<MarketplacePluginEntry, 'staffPick' | 'updatedAt' | 'source' | 'previews' | 'stars'> & { pin?: number }
): number {
  let score = 0;
  // Pinned entries come first in registry order: each pin step (1000) outweighs any organic score (max ~123).
  if (plugin.pin) score += (100 - Math.min(plugin.pin, 99)) * 1000;
  if (plugin.staffPick) score += 50;
  if (plugin.updatedAt) {
    const parsed = Date.parse(plugin.updatedAt);
    const daysSince = Number.isFinite(parsed) ? Math.max(0, (Date.now() - parsed) / 86_400_000) : 999;
    score += Math.max(0, 30 - daysSince);
  }
  if (plugin.source === 'official') score += 10;
  if ((plugin.previews?.length ?? 0) >= 3) score += 8;
  score += Math.min(25, (plugin.stars ?? 0) * 0.5);
  return score;
}

export const pluginManager = new PluginManager();
