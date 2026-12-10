<script lang="ts">
  import { onMount, untrack } from 'svelte';
  import AuthGate from '$src/app/AuthGate.svelte';
  import { attachWindowLifecycle } from '$src/app/windowLifecycle';
  import { lyricsPlausibleDuration } from '$src/features/lyrics/lyricAdapter';
  import { ipcInvoke, ipcListen, isTauriRuntime } from '$src/lib/ipc';
  import { pluginManager } from '$src/lib/plugins/pluginManager.svelte';
  import {
    featuresStore,
    lyricsSourceToProviderId,
  } from '$src/state/features.svelte';
  import { libraryStore } from '$src/state/library.svelte';
  import { playerStore } from '$src/state/player.svelte';
  import { settingsStore } from '$src/state/settings.svelte';
  import AppShell from '$src/ui/app_shell/AppShell.svelte';
  import { attachWaveHotkeys } from '$src/ui/app_shell/waveHotkeys';
  import { artworkPalette } from './artworkPalette.svelte';
  import { syncThemeDocument } from './themeController.svelte';

  interface BackendYtConnection {
    accountId?: string;
    activePageId?: string;
    connected?: boolean;
    accountName?: string;
    profileEmail?: string;
    photoUrl?: string;
  }

  function applyYtConnection(conn: BackendYtConnection | null) {
    if (!conn) return;
    settingsStore.ytAccountId = conn.accountId || '';
    settingsStore.ytPageId = conn.activePageId || '';
    libraryStore.setYtIdentity(settingsStore.ytAccountId, settingsStore.ytPageId);
    settingsStore.ytConnected = Boolean(conn.connected);
    settingsStore.ytAccountName = conn.accountName || '';
    settingsStore.ytAccountEmail = conn.profileEmail || '';
    if (!conn.connected) {
      settingsStore.ytAccountAvatar = '';
    } else if (conn.photoUrl) {
      settingsStore.ytAccountAvatar = conn.photoUrl;
    }
  }

  $effect(() => {
    void settingsStore.themeMode;
    void settingsStore.amoled;
    void settingsStore.customThemeBase;
    void settingsStore.accentColor;
    void settingsStore.accentSource;
    void settingsStore.glassmorphism;
    void settingsStore.liquidGlass;
    void settingsStore.hazeMaterial;
    void settingsStore.hazeIntensity;
    void settingsStore.performanceMode;
    void settingsStore.platform;
    void settingsStore.appFont;
    void settingsStore.uiScale;
    void artworkPalette.accent;
    void artworkPalette.base;
    void pluginManager.activeThemeId;
    void pluginManager.activePaletteId;
    void pluginManager.safeMode;
    void pluginManager.allDisabled;
    syncThemeDocument();
  });

  $effect(() => {
    artworkPalette.load(playerStore.currentTrack?.artworkUrl ?? '');
  });

  $effect(() => {
    document.documentElement.toggleAttribute('data-reduced-motion', settingsStore.reduceMotion);
  });

  $effect(() => {
    const track = playerStore.currentTrack;
    const title = track?.title?.trim() || '';
    const artist = track?.artist?.trim() || '';
    if (title && artist) {
      document.title = `${title} - ${artist}`;
    } else {
      document.title = title || artist || 'LastWave';
    }
  });

  $effect(() => {
    const current = playerStore.currentTrack;
    if (current) {
      untrack(() => {
        void (async () => {
          await featuresStore.fetchLyricsForTrack(current);
          // Next 5 queued songs, one at a time, so a skip shows lyrics at once; stops when the song changes.
          const { queue, currentIndex } = playerStore;
          for (const next of queue.slice(currentIndex + 1, currentIndex + 6)) {
            if (playerStore.currentTrack?.id !== current.id) break;
            await featuresStore.fetchLyricsForTrack(next, { silent: true });
          }
        })();
      });
    }
  });

  // Re-validate or re-fetch lyrics when live playback duration arrives after initial 0s buffering
  $effect(() => {
    const current = playerStore.currentTrack;
    const durSec = Math.round(playerStore.durationSec);
    if (!current || durSec <= 0) return;
    const fetchedDur = featuresStore.lyricsFetchedDurationSec[current.id];
    if (fetchedDur === undefined || fetchedDur > 0) return;
    const doc = featuresStore.lyricsByTrack[current.id];
    const resolvedProv = doc?.provider ? lyricsSourceToProviderId(doc.provider) : null;
    const isYtFallbackOnAuto =
      featuresStore.getEffectiveProviderId(current.id) === 'auto' &&
      (resolvedProv === 'youtube_captions' || resolvedProv === 'youtube_music');
    const needsRefetch =
      !doc ||
      (!doc.isInstrumental && doc.lines.length === 0) ||
      !doc.synced ||
      isYtFallbackOnAuto ||
      (doc.synced && !lyricsPlausibleDuration(doc.lines, durSec));
    untrack(() => {
      if (needsRefetch) {
        void featuresStore.fetchLyricsForTrack(current, {
          forceRefresh: true,
          durationOverrideSec: durSec,
        });
      } else {
        featuresStore.lyricsFetchedDurationSec = {
          ...featuresStore.lyricsFetchedDurationSec,
          [current.id]: durSec,
        };
      }
    });
  });

  onMount(() => {
    let mounted = true;
    pluginManager.init();
    void libraryStore.loadSearchHistory();
    let disconnectPlayer: (() => void) | undefined;
    let unlistenYt: (() => void) | undefined;
    let unlistenSync: (() => void) | undefined;
    let unlistenCompanion: (() => void) | undefined;
    let unlistenQuota: (() => void) | undefined;

    playerStore.connectBackend().then((fn) => {
      if (!mounted) {
        fn?.();
        return;
      }
      disconnectPlayer = fn;
    });

    if (isTauriRuntime()) {
      void settingsStore.loadFromBackend().then((all) => {
        featuresStore.hydrateFromPrefs(all);
        playerStore.hydrateFromPrefs(all);
        const systemLocale = typeof navigator !== 'undefined' ? navigator.language : null;
        void ipcInvoke('language_set', {
          tag: settingsStore.language || 'system',
          systemLocale,
        }).catch(() => {});
      });
      void ipcInvoke<BackendYtConnection>('yt_get_connection').then((conn) => {
        applyYtConnection(conn);
        if (conn?.connected) {
          void ipcInvoke<{ name?: string; handle?: string; email?: string; photoUrl?: string }>(
            'yt_fetch_account_info',
            { forceRefresh: false }
          ).then((acc) => {
            if (acc?.name) settingsStore.ytAccountName = acc.name;
            if (acc?.email) settingsStore.ytAccountEmail = acc.email;
            if (acc?.photoUrl) settingsStore.ytAccountAvatar = acc.photoUrl;
          });
        }
        void libraryStore.loadLocalStorage();
        if (conn?.connected) {
          void libraryStore.loadYtLikedSongs();
        } else {
          libraryStore.clearYtLikedSongs();
        }
        void libraryStore.loadHomeFeed(Boolean(conn?.connected));
      });
      void ipcInvoke<boolean>('spotify_connected').then((ok) => {
        if (typeof ok === 'boolean') settingsStore.spotifyConnected = ok;
      });
      void featuresStore.connectBackend();
      void ipcListen<BackendYtConnection>('yt-connection-changed', (conn) => {
        applyYtConnection(conn);
        void libraryStore.loadHomeFeed(Boolean(conn?.connected));
        void libraryStore.loadLocalStorage();
        if (conn?.connected) {
          void libraryStore.loadYtLikedSongs(true);
        } else {
          libraryStore.clearYtLikedSongs();
        }
      }).then((fn) => {
        if (!mounted) {
          fn?.();
          return;
        }
        unlistenYt = fn ?? undefined;
      });
      void ipcListen<boolean>('yt-library-synced', () => {
        void libraryStore.loadLocalStorage();
        if (settingsStore.ytConnected) {
          void libraryStore.loadYtLikedSongs();
        }
      }).then((fn) => {
        if (!mounted) {
          fn?.();
          return;
        }
        unlistenSync = fn ?? undefined;
      });
      void ipcListen('companion-library-synced', () => {
        void libraryStore.loadLocalStorage();
      }).then((fn) => {
        if (!mounted) fn?.();
        else unlistenCompanion = fn ?? undefined;
      });
      void ipcListen<string>('addon:quota', (msg) => {
        featuresStore.showToast(
          {
            title: 'Addon quota reached',
            subtitle: msg || 'Daily addon quota reached — falling back to YouTube.',
            severity: 'warning',
          },
          6500,
        );
      }).then((fn) => {
        if (!mounted) {
          fn?.();
          return;
        }
        unlistenQuota = fn ?? undefined;
      });
    }

    const detachKeys = attachWaveHotkeys();
    const detachLife = attachWindowLifecycle();
    return () => {
      mounted = false;
      disconnectPlayer?.();
      unlistenYt?.();
      unlistenSync?.();
      unlistenCompanion?.();
      unlistenQuota?.();
      detachKeys();
      detachLife();
    };
  });
</script>

<AuthGate>
  <AppShell />
</AuthGate>
