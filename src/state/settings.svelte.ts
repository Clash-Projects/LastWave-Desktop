import { parseKeyBindings, type KeyBindings } from '$src/ui/app_shell/keyBindings';
import type { SwipeAction } from '$src/ui/app_shell/swipeNavigation';
import { detectHostPlatform, type HostPlatform } from '$src/features/audio_output/platformAudio';
import { ipcInvoke, ipcInvokeOrThrow, isTauriRuntime } from '$src/lib/ipc';
import type { NowPlayingStyle } from './types';

export const THEME_MODES = [
  { value: 'dark', label: 'Midnight' },
  { value: 'light', label: 'Pearl' },
  { value: 'artwork', label: 'Artwork' },
  { value: 'custom', label: 'Custom' },
  { value: 'amoled', label: 'AMOLED' },
  { value: 'volt', label: 'LastWave Volt' },
] as const;

export type ThemeMode = (typeof THEME_MODES)[number]['value'];
export type AccentSource = 'custom' | 'lastwave' | 'system' | 'artwork';
export type HazeMaterial = 'automatic' | 'haze' | 'solid';
export type HazeIntensity = 'low' | 'medium' | 'high';
export type VideoLyricsScrim = 'off' | 'low' | 'medium' | 'high';
export type AmbientStyle = 'apple' | 'soft' | 'aurora' | 'wash' | 'mesh' | 'off';
export type MiniPlayerStyle = 'classic' | 'compact' | 'card' | 'ambient' | 'lyrics';
type LoudnessMode = 'off' | 'track' | 'album';

export const VIDEO_LYRICS_SCRIM_OPTIONS = [
  { value: 'off', label: 'Off', desc: 'Keep the video bright with no extra dark fade' },
  { value: 'low', label: 'Low', desc: 'Minimal edge darkening behind lyrics' },
  { value: 'medium', label: 'Medium', desc: 'Balanced readability (default)' },
  { value: 'high', label: 'High', desc: 'Stronger contrast for bright videos' },
] as const;

export const VIDEO_QUALITY_OPTIONS = [
  { value: 0, label: 'Auto (Highest)', desc: 'Always pick the highest resolution available' },
  { value: 2160, label: '2160p (4K)', desc: 'Ultra HD · steps down if unavailable' },
  { value: 1440, label: '1440p (2K)', desc: 'Quad HD · steps down if unavailable' },
  { value: 1080, label: '1080p (Full HD)', desc: 'Recommended · steps down if unavailable' },
  { value: 720, label: '720p (HD)', desc: 'Balanced · steps down if unavailable' },
  { value: 480, label: '480p (SD)', desc: 'Lighter bandwidth · steps down if unavailable' },
  { value: 360, label: '360p', desc: 'Data saver · lowest bandwidth' },
] as const;

function argbIntToHex(v: unknown): string | null {
  if (typeof v !== 'number' || !Number.isFinite(v)) return null;
  const rgb = (Math.trunc(v) >>> 0) & 0xffffff;
  return `#${rgb.toString(16).padStart(6, '0').toUpperCase()}`;
}

export function hexToArgbInt(hex: string): number {
  const clean = hex.replace('#', '').trim();
  const parsed = Number.parseInt(clean.slice(0, 6), 16);
  if (!Number.isFinite(parsed)) return 0xfff5f4f0;
  return 0xff000000 + parsed;
}

class SettingsStore {
  themeMode = $state<ThemeMode>('dark');
  amoled = $state(false);
  customThemeBase = $state('#1A2A44');
  accentColor = $state('#F5F4F0');
  accentSource = $state<AccentSource>('lastwave');
  hazeMaterial = $state<HazeMaterial>('automatic');
  hazeIntensity = $state<HazeIntensity>('medium');
  glassmorphism = $state(false);
  dynamicNowPlaying = $state(false);
  performanceMode = $state(false);
  ambientStyle = $state<AmbientStyle>('apple');
  nowPlayingStyle = $state<NowPlayingStyle>('fullBleed');
  nowPlayingLyricsVisible = $state(true);
  nowPlayingAutoHideSec = $state(3);
  miniPlayerStyle = $state<MiniPlayerStyle>('classic');
  /** Plugin theme may restyle the mini player; off keeps the app's own mini player look. */
  miniPlayerThemed = $state(false);
  /** Linux tiling compositor (Niri, Sway…): it manages windows, so no min/max/close buttons. */
  tilingWindowManager = $state(false);
  closeToTray = $state(true);
  appFont = $state('');
  uiScale = $state(1.0);
  /** What a two-finger swipe does, named by the way the fingers move. */
  swipeRight = $state<SwipeAction>('back');
  swipeLeft = $state<SwipeAction>('forward');
  keyBindings = $state.raw<KeyBindings>({});
  language = $state('system');
  reduceMotion = $state(false);
  private themeSave: Promise<void> | null = null;

  platform = $state<HostPlatform>(detectHostPlatform());
  qualityTier = $state<'auto' | 'high' | 'cdFlac' | 'hiRes96' | 'hiRes192' | 'atmos'>('hiRes192');
  losslessQuality = $state(27);
  downloadQuality = $state(27);
  audioCacheLimitMb = $state(1024);
  preferLossless = $state(true);
  jiosaavnEnabled = $state(true);
  loudnessMode = $state<LoudnessMode>('track');
  pendingLoudnessMode = $state<LoudnessMode | null>(null);
  loudnessError = $state<{ mode: LoudnessMode; stage: 'save' | 'apply' } | null>(null);
  private loudnessRevision = 0;
  exclusiveMode = $state(false);
  bitPerfectEnabled = $state(false);
  gaplessPlayback = $state(true);
  autoplaySimilar = $state(true);
  canvasEnabled = $state(true);
  musicVideoEnabled = $state(false);
  videoQuality = $state(1080);
  videoLyricsScrim = $state<VideoLyricsScrim>('medium');
  crossfadeEnabled = $state(false);
  crossfadeSeconds = $state(6);
  autoMixEnabled = $state(false);
  autoMixBars = $state(8);
  autoMixSpectral = $state(true);

  discordRpcEnabled = $state(true);
  smtcEnabled = $state(true);
  scrobbleEnabled = $state(true);
  scrobbleNowPlaying = $state(true);
  scrobblePercent = $state(0);
  primaryScrobbler = $state('');
  lastfmConfigured = $state(false);
  listenBrainzConnected = $state(false);
  listenBrainzUser = $state('');
  listenBrainzServer = $state('');
  libreFmConnected = $state(false);
  libreFmUser = $state('');
  libreFmServer = $state('');

  ytConnected = $state(false);
  ytAccountId = $state('');
  ytPageId = $state('');
  ytAccountName = $state('');
  ytAccountEmail = $state('');
  ytAccountAvatar = $state('');
  syncYtHistory = $state(true);
  /** Release the user chose "Don't show again" for (Flutter `ignoredUpdateVersion`). */
  ignoredUpdateVersion = $state('');
  syncYtLibrary = $state(true);
  podcastsEnabled = $state(true);

  displayName = $state('');
  jamDisplayName = $state('');
  profilePicturePath = $state('');
  profilePictureUrl = $state('');

  spotifyConnected = $state(false);
  spotifyUser = $state('');
  spotifyCanvasEnabled = $state(true);
  preferSpotifyCanvas = $state(false);
  recommendationSource = $state<'youtube' | 'spotify'>('youtube');

  lastfmConnected = $state(false);
  lastfmUser = $state('');

  downloadDir = $state('');
  downloadFolderTemplate = $state('flat');
  embedLyrics = $state(true);
  contributeLyrics = $state(true);
  embedArtwork = $state(true);

  addonsEnabled = $state(true);
  addonUrls = $state<string[]>([]);
  disabledAddonUrls = $state<string[]>([]);

  homeShelves = $state([
    { id: 'quick_picks', label: 'Quick Picks', visible: true },
    { id: 'recent_plays', label: 'Jump Back In', visible: true },
    { id: 'albums', label: 'New & Notable Albums', visible: true },
    { id: 'personal_mix', label: 'Personal Mixes', visible: true },
    { id: 'spotify_home', label: 'Spotify Picks', visible: true },
    { id: 'genres', label: 'Moods & Genres', visible: true },
  ]);

  private persistHomeShelves() {
    this.saveStringPref(
      'lw_home_shelves',
      JSON.stringify(this.homeShelves.map(({ id, visible }) => ({ id, visible })))
    );
  }

  moveShelf(from: number, to: number) {
    if (to < 0 || to >= this.homeShelves.length) return;
    const copy = [...this.homeShelves];
    const [item] = copy.splice(from, 1);
    copy.splice(to, 0, item);
    this.homeShelves = copy;
    this.persistHomeShelves();
  }

  toggleShelf(id: string) {
    const shelf = this.homeShelves.find((s) => s.id === id);
    if (shelf) {
      shelf.visible = !shelf.visible;
      this.persistHomeShelves();
    }
  }

  selectTheme(mode: ThemeMode, customBase?: string) {
    if (mode === 'amoled') {
      this.themeMode = 'amoled';
      this.amoled = true;
    } else if (mode === 'dark') {
      this.themeMode = this.amoled ? 'amoled' : 'dark';
    } else {
      this.themeMode = mode;
    }
    if (customBase) this.customThemeBase = customBase;

    const persistedMode = mode === 'amoled' ? 'dark' : mode;
    const persistedAmoled = mode === 'amoled' ? true : mode === 'dark' ? this.amoled : false;

    this.themeSave = (this.themeSave ?? Promise.resolve()).then(async () => {
      if (customBase) {
        const value = hexToArgbInt(customBase);
        await ipcInvoke('prefs_set_int', { key: 'lw_custom_theme_base', value });
      }
      await ipcInvoke('prefs_set_string', { key: 'lw_theme_mode', value: persistedMode });
      await ipcInvoke('prefs_set_bool', { key: 'lw_amoled', value: persistedAmoled });
    });
  }

  setAmoled(enabled: boolean) {
    this.amoled = enabled;
    if (this.themeMode === 'dark' || this.themeMode === 'amoled') {
      this.themeMode = enabled ? 'amoled' : 'dark';
    }
    this.saveBoolPref('lw_amoled', enabled);
  }

  setAccentColor(hex: string) {
    this.accentColor = hex.toUpperCase();
    this.accentSource = 'custom';
    void ipcInvoke('prefs_set_int', { key: 'lw_accent', value: hexToArgbInt(hex) });
    this.saveStringPref('lw_accent_source', 'custom');
    this.saveStringPref('lw_accent_mode', 'custom');
  }

  async setLoudnessMode(mode: LoudnessMode) {
    if (this.pendingLoudnessMode) return;
    this.pendingLoudnessMode = mode;
    this.loudnessError = null;
    let stage: 'save' | 'apply' = 'save';
    try {
      // The player reads the persisted mode when applying audio preferences.
      if (mode !== this.loudnessMode) {
        await ipcInvokeOrThrow('prefs_set_string', { key: 'lw_loudness_mode', value: mode });
        this.loudnessRevision++;
        this.loudnessMode = mode;
      }
      stage = 'apply';
      await ipcInvokeOrThrow('player_apply_audio_prefs');
    } catch {
      this.loudnessError = { mode, stage };
    } finally {
      this.pendingLoudnessMode = null;
    }
  }

  async loadFromBackend(): Promise<Record<string, unknown> | null> {
    if (!isTauriRuntime()) return null;
    const loudnessRevision = this.loudnessRevision;
    const [all, lastfm, perfPref] = await Promise.all([
      ipcInvoke<Record<string, unknown>>('prefs_get_all_settings'),
      ipcInvoke<{ status?: string; username?: string }>('lastfm_auth_state'),
      ipcInvoke<boolean | null>('prefs_get', { key: 'lw_performance_mode' }),
    ]);
    if (all) {
      if (typeof all.displayName === 'string') this.displayName = all.displayName;
      if (typeof all.jamDisplayName === 'string') this.jamDisplayName = all.jamDisplayName;
      if (typeof all.profilePicturePath === 'string') {
        this.profilePicturePath = all.profilePicturePath;
      }
      if (typeof all.profilePictureDataUrl === 'string' && all.profilePictureDataUrl) {
        this.profilePictureUrl = all.profilePictureDataUrl;
      }
      if (typeof all.amoled === 'boolean') this.amoled = all.amoled;
      if (!this.themeSave) {
        const mode = THEME_MODES.find((theme) => theme.value === all.themeMode)?.value ?? 'dark';
        this.themeMode = mode === 'dark' && all.amoled === true ? 'amoled' : mode;
        const customHex = argbIntToHex(all.customThemeBase);
        if (customHex) this.customThemeBase = customHex;
      }
      const accentHex = argbIntToHex(all.accentColor);
      if (accentHex) this.accentColor = accentHex;
      if (typeof all.accentSource === 'string') {
        const s = all.accentSource as AccentSource;
        if (s === 'custom' || s === 'lastwave' || s === 'system' || s === 'artwork') {
          this.accentSource = s;
        }
      }
      if (typeof all.glassmorphism === 'boolean') this.glassmorphism = all.glassmorphism;
      if (typeof all.dynamicNowPlaying === 'boolean') this.dynamicNowPlaying = all.dynamicNowPlaying;
      if (typeof all.closeToTray === 'boolean') this.closeToTray = all.closeToTray;
      if (typeof all.appFont === 'string') this.appFont = all.appFont;
      if (typeof all.languageTag === 'string' && all.languageTag) this.language = all.languageTag;
      if (typeof all.uiScale === 'number' && all.uiScale > 0) this.uiScale = all.uiScale;
      if (typeof all.swipeRight === 'string' && all.swipeRight) this.swipeRight = all.swipeRight as SwipeAction;
      if (typeof all.swipeLeft === 'string' && all.swipeLeft) this.swipeLeft = all.swipeLeft as SwipeAction;
      if (typeof all.keyBindings === 'string') this.keyBindings = parseKeyBindings(all.keyBindings);
      if (typeof all.nowPlayingStyle === 'string') {
        const nps = all.nowPlayingStyle as NowPlayingStyle;
        if (nps === 'fullBleed' || nps === 'minimal' || nps === 'standard') {
          this.nowPlayingStyle = nps;
        }
      }
      if (typeof all.nowPlayingLyricsVisible === 'boolean') {
        this.nowPlayingLyricsVisible = all.nowPlayingLyricsVisible;
      }
      if (typeof all.nowPlayingAutoHideSec === 'number') {
        this.nowPlayingAutoHideSec = all.nowPlayingAutoHideSec;
      }
      if (typeof all.miniPlayerThemed === 'boolean') this.miniPlayerThemed = all.miniPlayerThemed;
      if (typeof all.tilingWindowManager === 'boolean') this.tilingWindowManager = all.tilingWindowManager;
      if (typeof all.miniPlayerStyle === 'string') {
        const ms = all.miniPlayerStyle as MiniPlayerStyle;
        if (ms === 'classic' || ms === 'compact' || ms === 'card' || ms === 'ambient' || ms === 'lyrics') {
          this.miniPlayerStyle = ms;
        }
      }
      const lm = all.loudnessMode;
      if (loudnessRevision === this.loudnessRevision && (lm === 'off' || lm === 'track' || lm === 'album')) {
        this.loudnessMode = lm;
      }
      if (typeof all.wasapiExclusive === 'boolean') this.exclusiveMode = all.wasapiExclusive;
      if (typeof all.bitPerfect === 'boolean') this.bitPerfectEnabled = all.bitPerfect;
      if (typeof all.preferLossless === 'boolean') this.preferLossless = all.preferLossless;
      if (typeof all.jiosaavnEnabled === 'boolean') this.jiosaavnEnabled = all.jiosaavnEnabled;
      if (typeof all.losslessQuality === 'number') {
        const q = all.losslessQuality;
        this.losslessQuality = q;
        this.qualityTier =
          q >= 28 ? 'atmos' : q >= 27 ? 'hiRes192' : q >= 7 ? 'hiRes96' : q >= 6 ? 'cdFlac' : 'high';
      }
      if (typeof all.downloadQuality === 'number') this.downloadQuality = all.downloadQuality;
      if (typeof all.audioCacheLimitMb === 'number') {
        this.audioCacheLimitMb = Math.min(32768, Math.max(256, Math.round(all.audioCacheLimitMb)));
      }
      if (typeof all.downloadDir === 'string') this.downloadDir = all.downloadDir;
      if (typeof all.downloadLyrics === 'boolean') this.embedLyrics = all.downloadLyrics;
      if (typeof all.contributeLyrics === 'boolean') this.contributeLyrics = all.contributeLyrics;
      if (typeof all.downloadStructure === 'string' && all.downloadStructure) {
        this.downloadFolderTemplate = all.downloadStructure;
      }
      if (typeof all.autoplaySimilar === 'boolean') this.autoplaySimilar = all.autoplaySimilar;
      if (typeof all.canvasEnabled === 'boolean') this.canvasEnabled = all.canvasEnabled;
      if (typeof all.musicVideoEnabled === 'boolean') this.musicVideoEnabled = all.musicVideoEnabled;
      if (typeof all.videoQuality === 'number') {
        const vq = all.videoQuality;
        if ([0, 2160, 1440, 1080, 720, 480, 360].includes(vq)) {
          this.videoQuality = vq;
        }
      }
      if (typeof all.videoLyricsScrim === 'string') {
        const vls = all.videoLyricsScrim as VideoLyricsScrim;
        if (vls === 'off' || vls === 'low' || vls === 'medium' || vls === 'high') {
          this.videoLyricsScrim = vls;
        }
      }
      if (typeof all.crossfadeEnabled === 'boolean') this.crossfadeEnabled = all.crossfadeEnabled;
      if (typeof all.crossfadeSeconds === 'number') this.crossfadeSeconds = all.crossfadeSeconds;
      if (typeof all.autoMixEnabled === 'boolean') this.autoMixEnabled = all.autoMixEnabled;
      if (typeof all.autoMixBars === 'number') this.autoMixBars = all.autoMixBars === 16 ? 16 : 8;
      if (typeof all.autoMixSpectral === 'boolean') this.autoMixSpectral = all.autoMixSpectral;
      if (typeof all.discordRichPresence === 'boolean') {
        this.discordRpcEnabled = all.discordRichPresence;
      }
      if (typeof all.macosNowPlaying === 'boolean') this.smtcEnabled = all.macosNowPlaying;
      if (typeof all.scrobblerEnabled === 'boolean') this.scrobbleEnabled = all.scrobblerEnabled;
      if (typeof all.scrobbleNowPlaying === 'boolean') this.scrobbleNowPlaying = all.scrobbleNowPlaying;
      if (typeof all.scrobblePercent === 'number') this.scrobblePercent = all.scrobblePercent;
      if (typeof all.primaryScrobbler === 'string') this.primaryScrobbler = all.primaryScrobbler;
      if (typeof all.lastFmConfigured === 'boolean') this.lastfmConfigured = all.lastFmConfigured;
      if (typeof all.listenBrainzConnected === 'boolean') {
        this.listenBrainzConnected = all.listenBrainzConnected;
      }
      if (typeof all.listenBrainzUser === 'string') this.listenBrainzUser = all.listenBrainzUser;
      if (typeof all.listenBrainzServer === 'string') this.listenBrainzServer = all.listenBrainzServer;
      if (typeof all.libreFmConnected === 'boolean') {
        this.libreFmConnected = all.libreFmConnected;
      }
      if (typeof all.libreFmUser === 'string') this.libreFmUser = all.libreFmUser;
      if (typeof all.libreFmServer === 'string') this.libreFmServer = all.libreFmServer;
      if (typeof all.podcastsEnabled === 'boolean') this.podcastsEnabled = all.podcastsEnabled;
      if (typeof all.syncYtLibrary === 'boolean') this.syncYtLibrary = all.syncYtLibrary;
      if (typeof all.syncYtHistory === 'boolean') this.syncYtHistory = all.syncYtHistory;
      if (typeof all.ignoredUpdateVersion === 'string') this.ignoredUpdateVersion = all.ignoredUpdateVersion;
      if (typeof all.spotifyCanvasEnabled === 'boolean') this.spotifyCanvasEnabled = all.spotifyCanvasEnabled;
      if (typeof all.preferSpotifyCanvas === 'boolean') this.preferSpotifyCanvas = all.preferSpotifyCanvas;
      if (all.recommendationSource === 'spotify' || all.recommendationSource === 'youtube') {
        this.recommendationSource = all.recommendationSource;
      }
      if (all.hazeMaterial === 'automatic' || all.hazeMaterial === 'haze' || all.hazeMaterial === 'solid') {
        this.hazeMaterial = all.hazeMaterial;
      }
      if (all.hazeIntensity === 'low' || all.hazeIntensity === 'medium' || all.hazeIntensity === 'high') {
        this.hazeIntensity = all.hazeIntensity;
      }
      if (
        all.ambientStyle === 'apple' ||
        all.ambientStyle === 'soft' ||
        all.ambientStyle === 'aurora' ||
        all.ambientStyle === 'wash' ||
        all.ambientStyle === 'mesh' ||
        all.ambientStyle === 'off'
      ) {
        this.ambientStyle = all.ambientStyle;
      }
      if (typeof all.addonsEnabled === 'boolean') this.addonsEnabled = all.addonsEnabled;
      if (Array.isArray(all.addonUrls)) {
        this.addonUrls = all.addonUrls.filter((u): u is string => typeof u === 'string');
      }
      if (Array.isArray(all.disabledAddonUrls)) {
        this.disabledAddonUrls = all.disabledAddonUrls.filter((u): u is string => typeof u === 'string');
      }
    }
    if (lastfm) {
      this.lastfmConnected = Boolean(lastfm.username) && lastfm.status === 'signedIn';
      this.lastfmUser = lastfm.username || '';
    }
    const reduceMot = await ipcInvoke<boolean | null>('prefs_get', { key: 'lw_reduce_motion' }).catch(
      () => null
    );
    if (typeof reduceMot === 'boolean') this.reduceMotion = reduceMot;
    const savedShelvesRaw = await ipcInvoke<string | null>('prefs_get', {
      key: 'lw_home_shelves',
    }).catch(() => null);
    if (typeof savedShelvesRaw === 'string' && savedShelvesRaw) {
      try {
        const parsed = JSON.parse(savedShelvesRaw) as Array<{ id?: unknown; visible?: unknown }>;
        if (Array.isArray(parsed)) {
          const byId = new Map(this.homeShelves.map((s) => [s.id, s]));
          const next: typeof this.homeShelves = [];
          const seen = new Set<string>();
          for (const entry of parsed) {
            if (typeof entry?.id !== 'string' || seen.has(entry.id)) continue;
            const def = byId.get(entry.id);
            if (!def) continue;
            seen.add(entry.id);
            next.push({
              ...def,
              visible: typeof entry.visible === 'boolean' ? entry.visible : def.visible,
            });
          }
          for (const def of this.homeShelves) {
            if (!seen.has(def.id)) next.push(def);
          }
          this.homeShelves = next;
        }
      } catch {
        // Ignore malformed saved home shelf layout
      }
    }
    this.performanceMode = perfPref === true;
    return all ?? null;
  }

  saveBoolPref(key: string, value: boolean) {
    void ipcInvoke('prefs_set_bool', { key, value });
  }

  saveIntPref(key: string, value: number) {
    void ipcInvoke('prefs_set_int', { key, value: Math.round(value) });
  }

  saveDoublePref(key: string, value: number) {
    void ipcInvoke('prefs_set_double', { key, value });
  }

  setKeyBindings(bindings: KeyBindings) {
    this.keyBindings = bindings;
    this.saveStringPref('lw_key_bindings', JSON.stringify(bindings));
  }

  saveStringPref(key: string, value: string) {
    void ipcInvoke('prefs_set_string', { key, value });
  }
}

export const settingsStore = new SettingsStore();
