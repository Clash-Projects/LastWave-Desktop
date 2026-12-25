<script module lang="ts">
  let statsSwrCache: {
    trackId: string | null;
    log: unknown;
    trackArt: Map<string, string>;
    artistArt: Map<string, string>;
    albumArt: Map<string, string>;
    genres: (string | null)[];
    fetchedAt: number;
  } | null = null;
</script>

<script lang="ts">
  import { splitArtistNames } from '$src/lib/artistNames';
  import { playTrackNow } from '$src/app/trackActions';
  import {
    PERIODS,
    WEEKDAY_NAMES,
    calendar,
    computeStats,
    dayKey,
    dayPhase,
    dayToDate,
    formatDuration,
    formatHour,
    formatHourShort,
    genreStats,
    indexLog,
    listeningPersona,
    percentDelta,
    OTHER_GENRE,
    tracksByPlays,
    type GenreStat,
    type PeriodId,
    type Persona,
    type PlayLog,
    type RankedItem,
    type TimelineBucket,
  } from '$src/features/stats/statsEngine';
  import { ipcInvoke, ipcListen, isTauriRuntime } from '$src/lib/ipc';
  import { libraryStore } from '$src/state/library.svelte';
  import { playerStore } from '$src/state/player.svelte';
  import type { Track } from '$src/state/types';
  import Artwork from '$src/ui/components/Artwork.svelte';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import Input from '$src/ui/components/Input.svelte';
  import { waveTooltip } from '$src/ui/components/tooltip';
  import type { Snippet } from 'svelte';
  import { goAlbum, goArtistByName } from '$src/ui/navigation/waveNav';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import type { WaveIconName } from '$src/ui/theme/WaveIcon.svelte';

  type StatsTab = 'overview' | 'tracks' | 'artists' | 'albums' | 'genres' | 'history';
  type SortKey = 'plays' | 'time' | 'recent' | 'name';

  const TABS: ReadonlyArray<{ id: StatsTab; label: string; icon: WaveIconName }> = [
    { id: 'overview', label: 'Overview', icon: 'stats' },
    { id: 'tracks', label: 'Top Tracks', icon: 'music' },
    { id: 'artists', label: 'Top Artists', icon: 'artist' },
    { id: 'albums', label: 'Top Albums', icon: 'album' },
    { id: 'genres', label: 'Genres', icon: 'genres' },
    { id: 'history', label: 'History', icon: 'history' },
  ];

  const SCOPE: Record<PeriodId, string> = {
    today: 'today',
    '7d': 'last 7 days',
    '30d': 'last 30 days',
    '90d': 'last 90 days',
    '365d': 'last 12 months',
    all: 'all time',
  };

  const PAGE = 50;
  const RANK_COLORS = ['#E0A030', '#C0C4CC', '#CD7F32'];

  // ---- data -------------------------------------------------------------------------------

  interface ArtworkSource {
    topTracks?: { name: string; artist: string; artworkUrl: string }[];
    topArtists?: { name: string; artworkUrl: string }[];
    topAlbums?: { name: string; artist: string; artworkUrl: string }[];
    recentPlays?: { title: string; artist: string; artworkUrl: string }[];
  }

  let log = $state.raw<PlayLog | null>((statsSwrCache?.log as PlayLog | null) ?? null);
  let loading = $state(false);
  let loadError = $state('');
  let refreshNonce = $state(0);
  let lastFetchedNonce = -1;
  let trackArt = $state.raw(statsSwrCache?.trackArt ?? new Map<string, string>());
  let artistArt = $state.raw(statsSwrCache?.artistArt ?? new Map<string, string>());
  let albumArt = $state.raw(statsSwrCache?.albumArt ?? new Map<string, string>());

  const trackKey = (name: string, artist: string) => `${name.toLowerCase()}|${artist.toLowerCase()}`;

  $effect(() => {
    const nonce = refreshNonce;
    const tid = playerStore.currentTrack?.id ?? null;
    if (!isTauriRuntime()) return;
    const fresh =
      statsSwrCache &&
      statsSwrCache.log &&
      statsSwrCache.trackId === tid &&
      nonce === lastFetchedNonce &&
      Date.now() - statsSwrCache.fetchedAt < 45_000;
    if (fresh) return;
    lastFetchedNonce = nonce;
    let cancelled = false;
    loading = !log;
    loadError = '';
    void ipcInvoke<PlayLog>('stats_play_log')
      .then((res) => {
        if (!cancelled && res) {
          log = res;
          statsSwrCache = {
            trackId: tid,
            log: res,
            trackArt,
            artistArt,
            albumArt,
            genres,
            fetchedAt: Date.now(),
          };
        }
      })
      .catch((err) => {
        if (!cancelled) loadError = String(err ?? 'Could not read the local play log.');
      })
      .finally(() => {
        if (!cancelled) loading = false;
      });
    // Cached artwork only (peek): no network lookups are made for statistics.
    void ipcInvoke<ArtworkSource>('stats_compute_listening', { period: 'allTime' }).then((res) => {
      if (cancelled || !res) return;
      const tracks = new Map<string, string>();
      for (const t of res.topTracks ?? []) if (t.artworkUrl) tracks.set(trackKey(t.name, t.artist), t.artworkUrl);
      for (const t of res.recentPlays ?? []) if (t.artworkUrl) tracks.set(trackKey(t.title, t.artist), t.artworkUrl);
      trackArt = tracks;
      artistArt = new Map((res.topArtists ?? []).filter((a) => a.artworkUrl).map((a) => [a.name.toLowerCase(), a.artworkUrl]));
      albumArt = new Map((res.topAlbums ?? []).filter((a) => a.artworkUrl).map((a) => [trackKey(a.name, a.artist), a.artworkUrl]));
      if (statsSwrCache) {
        statsSwrCache.trackArt = trackArt;
        statsSwrCache.artistArt = artistArt;
        statsSwrCache.albumArt = albumArt;
      }
    });
    return () => {
      cancelled = true;
    };
  });

  let period = $state<PeriodId>('30d');
  let tab = $state<StatsTab>('overview');
  let timelineMetric = $state<'plays' | 'time'>('time');

  let idx = $derived(log ? indexLog(log) : null);
  let stats = $derived(idx ? computeStats(idx, period) : null);
  let cal = $derived(idx ? calendar(idx) : []);
  let persona = $derived(stats ? listeningPersona(stats) : []);

  // ---- genres (Apple Music) ---------------------------------------------------------------
  // Apple Music genre of every song in the log, aligned with log.tracks: '' = Apple has none
  // (Other), null = not looked up yet. Cached ones arrive at once; the backend looks up the rest
  // in the background, most-played first, and pings `stats:genres` as they land.
  let genres = $state.raw<(string | null)[]>(statsSwrCache?.genres ?? []);
  let genreNonce = $state(0);
  $effect(() => {
    const current = log;
    void genreNonce;
    if (!current || !isTauriRuntime()) return;
    let cancelled = false;
    const order = tracksByPlays(current);
    void ipcInvoke<(string | null)[]>('stats_track_genres', {
      tracks: order.map((i) => [current.tracks[i][0], current.tracks[i][1]]),
    })
      .then((res) => {
        if (cancelled || !res) return;
        const next = new Array<string | null>(current.tracks.length).fill(null);
        order.forEach((ti, k) => (next[ti] = res[k] ?? null));
        genres = next;
        if (statsSwrCache) statsSwrCache.genres = next;
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  });
  $effect(() => {
    if (!isTauriRuntime()) return;
    let active = true;
    let off: (() => void) | undefined;
    let offCompanion: (() => void) | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    void ipcListen('stats:genres', () => {
      clearTimeout(timer);
      timer = setTimeout(() => (genreNonce += 1), 600);
    }).then((u) => {
      if (!active) {
        u?.();
        return;
      }
      off = u ?? undefined;
    });
    void ipcListen('companion-library-synced', () => (refreshNonce += 1)).then((u) => {
      if (!active) u?.();
      else offCompanion = u ?? undefined;
    });
    return () => {
      active = false;
      off?.();
      offCompanion?.();
      clearTimeout(timer);
    };
  });
  let genresReady = $derived(genres.length > 0);
  let genreData = $derived(idx && genresReady ? genreStats(idx, period, genres) : null);
  let genresPending = $derived(genres.reduce((n, g) => n + (g == null ? 1 : 0), 0));
  let trackIndex = $derived.by(() => {
    const m = new Map<string, number>();
    log?.tracks.forEach(([title, artist], i) => m.set(trackKey(title, artist), i));
    return m;
  });
  const genreOf = (item: RankedItem) => genres[trackIndex.get(trackKey(item.name, item.artist)) ?? -1] || OTHER_GENRE;
  /** The period's songs in a genre, most played first. */
  function genreSongs(g: GenreStat): RankedItem[] {
    return (stats?.topTracks ?? []).filter((item) => genreOf(item) === g.genre);
  }
  function genreCovers(g: GenreStat, n: number): string[] {
    const out: string[] = [];
    for (const item of genreSongs(g)) {
      const art = artFor(item, 'track');
      if (art && !out.includes(art)) out.push(art);
      if (out.length === n) break;
    }
    return out;
  }
  function playGenre(g: GenreStat) {
    const songs = genreSongs(g).slice(0, 100).map((item) => asPlayableTrack(item.name, item.artist, artFor(item, 'track'), item.album));
    if (songs.length) playTrackNow(songs[0], songs);
  }
  const PERSONA_ICONS: Record<Persona['id'], WaveIconName> = {
    'night-owl': 'moon',
    'early-bird': 'sun',
    explorer: 'compass',
    loyalist: 'heart',
    marathoner: 'headphones',
    'on-repeat': 'repeat',
    weekender: 'sparkles',
    'daily-ritual': 'activity',
    variety: 'shuffle',
    replayer: 'repeat',
  };
  const slug = (s: string) => s.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '');
  let hasPlays = $derived((log?.at.length ?? 0) > 0);

  // ---- helpers ----------------------------------------------------------------------------

  const nf = new Intl.NumberFormat();
  const pct = (v: number) => `${Math.round(v * 100)}%`;

  // Older plays predate stored artwork; borrow covers from tracks the app already knows.
  let knownArt = $derived.by(() => {
    const m = new Map<string, string>();
    for (const t of libraryStore.tracks) {
      if (!t.artworkUrl) continue;
      m.set(trackKey(t.title, t.artist), t.artworkUrl);
      if (t.album) m.set(`album:${trackKey(t.album, t.artist)}`, t.artworkUrl);
    }
    return m;
  });

  // Albums missing from the artwork cache borrow the cover of any played track on them.
  let albumTrackArt = $derived.by(() => {
    const m = new Map<string, string>();
    for (const [title, artist, album] of log?.tracks ?? []) {
      if (!album) continue;
      const key = trackKey(album, artist);
      if (m.has(key)) continue;
      const art = trackArtFor(title, artist);
      if (art) m.set(key, art);
    }
    return m;
  });

  function trackArtFor(title: string, artist: string): string {
    const key = trackKey(title, artist);
    return trackArt.get(key) ?? knownArt.get(key) ?? '';
  }

  function artFor(item: RankedItem, kind: 'track' | 'artist' | 'album'): string {
    if (kind === 'artist') return artistArt.get(item.name.toLowerCase()) ?? '';
    if (kind === 'album') {
      const key = trackKey(item.name, item.artist);
      return albumArt.get(key) ?? knownArt.get(`album:${key}`) ?? albumTrackArt.get(key) ?? '';
    }
    return trackArtFor(item.name, item.artist);
  }

  function playAt(i: number) {
    if (!log) return;
    const [title, artist, album] = log.tracks[log.track[i]];
    playTrackNow(asPlayableTrack(title, artist, trackArtFor(title, artist), album));
  }

  function asPlayableTrack(title: string, artist: string, artworkUrl: string, album = ''): Track {
    const existing = libraryStore.tracks.find(
      (t) => t.title.toLowerCase() === title.toLowerCase() && t.artist.toLowerCase() === artist.toLowerCase()
    );
    if (existing) return existing;
    return {
      id: `stat:${title}|${artist}`,
      videoId: '',
      title,
      artist,
      artists: splitArtistNames(artist),
      album,
      durationSec: 0,
      artworkUrl,
      accentColor: '#7c9bff',
      qualityTier: 'high',
      sampleRateHz: 48000,
      bitDepth: 16,
      codec: 'OPUS',
      bitrateKbps: 256,
    };
  }

  function openItem(item: RankedItem, kind: 'track' | 'artist' | 'album') {
    if (kind === 'artist') return goArtistByName(item.name);
    if (kind === 'album') {
      const match = libraryStore.albums.find(
        (a) => a.title.toLowerCase() === item.name.toLowerCase() && a.artist.toLowerCase().includes(item.artist.toLowerCase())
      );
      if (match) return goAlbum(match.id);
    }
    playTrackNow(asPlayableTrack(item.name, item.artist, artFor(item, kind), item.album));
  }

  function formatDay(day: number, opts: Intl.DateTimeFormatOptions = { month: 'short', day: 'numeric', year: 'numeric' }) {
    return dayToDate(day).toLocaleDateString(undefined, opts);
  }

  function relativeDay(day: number): string {
    if (!idx) return '';
    const diff = idx.todayDay - day;
    if (diff === 0) return 'Today';
    if (diff === 1) return 'Yesterday';
    if (diff < 7) return dayToDate(day).toLocaleDateString(undefined, { weekday: 'long' });
    return formatDay(day, { weekday: 'short', month: 'short', day: 'numeric', year: 'numeric' });
  }

  function relativeTime(atSec: number): string {
    const diff = Math.max(0, Date.now() / 1000 - atSec);
    if (diff < 60) return 'just now';
    if (diff < 3600) return `${Math.floor(diff / 60)}m ago`;
    if (diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
    const days = Math.floor(diff / 86400);
    if (days < 30) return `${days}d ago`;
    return new Date(atSec * 1000).toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' });
  }

  function clockTime(atSec: number) {
    return new Date(atSec * 1000).toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' });
  }

  function deltaChip(cur: number, prev: number | null | undefined) {
    const d = percentDelta(cur, prev);
    if (d == null || !stats?.prev) return null;
    return { text: `${d > 0 ? '+' : ''}${d}%`, up: d >= 0, title: `vs previous ${SCOPE[period].replace('last ', '')}` };
  }

  function rankChange(item: { rank: number; prevRank: number | null }): { text: string; tone: 'up' | 'down' | 'new' | 'same' } | null {
    if (!stats?.prev) return null;
    if (item.prevRank == null) return { text: 'NEW', tone: 'new' };
    const d = item.prevRank - item.rank;
    if (d > 0) return { text: `▲${d}`, tone: 'up' };
    if (d < 0) return { text: `▼${-d}`, tone: 'down' };
    return { text: '–', tone: 'same' };
  }

  // ---- overview derived -------------------------------------------------------------------

  let spanDays = $derived(stats ? stats.range.to - stats.range.from + 1 : 0);

  let timelineMax = $derived.by(() => {
    if (!stats) return 1;
    return Math.max(1, ...stats.timeline.buckets.map((b) => (timelineMetric === 'plays' ? b.plays : b.seconds)));
  });

  let timelineAvg = $derived.by(() => {
    if (!stats) return 0;
    const active = stats.timeline.buckets.filter((b) => b.plays > 0);
    if (!active.length) return 0;
    return active.reduce((s, b) => s + (timelineMetric === 'plays' ? b.plays : b.seconds), 0) / active.length;
  });

  const bucketValue = (b: TimelineBucket) => (timelineMetric === 'plays' ? b.plays : b.seconds);
  const bucketText = (b: TimelineBucket) =>
    `${b.title}: ${nf.format(b.plays)} ${b.plays === 1 ? 'play' : 'plays'} · ${formatDuration(b.seconds, true)}`;

  // Selected slice of time (timeline bar, calendar cell or heatmap cell) for the inspector.
  interface Selection {
    title: string;
    from: number;
    to: number;
    hour?: number;
    weekday?: number;
  }
  let selection = $state<Selection | null>(null);
  let inspectorEl = $state<HTMLElement | null>(null);

  $effect(() => {
    void period;
    selection = null;
  });

  function selectBucket(b: TimelineBucket) {
    if (!stats || b.plays === 0) return;
    const sel: Selection =
      stats.timeline.unit === 'hour'
        ? { title: `Today, ${b.title}`, from: stats.range.from, to: stats.range.to, hour: b.from }
        : { title: b.title, from: b.from, to: b.to };
    selection = selection && selection.title === sel.title ? null : sel;
  }

  function selectDay(day: number, plays: number) {
    if (!plays) return;
    const title = formatDay(day, { weekday: 'long', month: 'long', day: 'numeric', year: 'numeric' });
    selection = selection?.title === title ? null : { title, from: day, to: day };
    if (selection) queueMicrotask(() => inspectorEl?.scrollIntoView({ block: 'nearest', behavior: 'smooth' }));
  }

  function selectSlot(weekday: number, hour: number, plays: number) {
    if (!stats || !plays) return;
    const title = `${WEEKDAY_NAMES[weekday]}s, ${formatHour(hour)} · ${SCOPE[period]}`;
    selection = selection?.title === title ? null : { title, from: stats.range.from, to: stats.range.to, hour, weekday };
    if (selection) queueMicrotask(() => inspectorEl?.scrollIntoView({ block: 'nearest', behavior: 'smooth' }));
  }

  let inspector = $derived.by(() => {
    if (!selection || !idx || !log) return null;
    const sel = selection;
    const plays: number[] = [];
    let seconds = 0;
    // history covers the active period; a calendar day may lie outside it, so scan the log.
    for (let i = log.at.length - 1; i >= 0; i--) {
      const d = idx.day[i];
      if (d < sel.from) break;
      if (d > sel.to) continue;
      if (sel.hour != null && idx.hour[i] !== sel.hour) continue;
      if (sel.weekday != null && idx.weekday[i] !== sel.weekday) continue;
      plays.push(i);
      seconds += log.dur[i] > 0 ? log.dur[i] : 210;
    }
    const counts = new Map<number, number>();
    for (const i of plays) counts.set(log.track[i], (counts.get(log.track[i]) ?? 0) + 1);
    const top = [...counts.entries()].sort((a, b) => b[1] - a[1]).slice(0, 5);
    const artists = new Set<string>();
    for (const i of plays) for (const a of idx.trackArtists[log.track[i]]) artists.add(a);
    return { plays, seconds, top, artists: artists.size };
  });

  let heatMax = $derived(stats ? Math.max(1, ...stats.weekdayHour.flat()) : 1);
  let hourlyMax = $derived(stats ? Math.max(1, ...stats.hourly) : 1);
  let weekdayMax = $derived(stats ? Math.max(1, ...stats.weekdayTotals) : 1);
  let calMax = $derived(Math.max(1, ...cal.flat().map((c) => c.plays)));
  let calTotal = $derived(cal.flat().reduce((s, c) => s + c.plays, 0));
  let calActive = $derived(cal.flat().filter((c) => c.plays > 0).length);

  let calMonths = $derived.by(() => {
    const out: { col: number; label: string }[] = [];
    let last = -1;
    cal.forEach((col, i) => {
      const m = dayToDate(col[0].day).getMonth();
      if (m !== last) {
        // Skip a label that would collide with the previous one (partial first month).
        if (i < cal.length - 1 && (out.length === 0 || i - out[out.length - 1].col >= 3)) out.push({ col: i, label: dayToDate(col[0].day).toLocaleDateString(undefined, { month: 'short' }) });
        last = m;
      }
    });
    return out;
  });

  function calLevel(plays: number) {
    if (!plays) return 0;
    const r = plays / calMax;
    return r > 0.75 ? 4 : r > 0.45 ? 3 : r > 0.2 ? 2 : 1;
  }

  // ---- list tabs --------------------------------------------------------------------------

  let query = $state('');
  let sortKey = $state<SortKey>('plays');
  let limit = $state(PAGE);

  $effect(() => {
    void tab;
    void period;
    query = '';
    limit = PAGE;
  });

  let listItems = $derived.by(() => {
    if (!stats) return [] as RankedItem[];
    const source = tab === 'artists' ? stats.topArtists : tab === 'albums' ? stats.topAlbums : stats.topTracks;
    const q = query.trim().toLowerCase();
    const filtered = q
      ? source.filter((i) => i.name.toLowerCase().includes(q) || i.artist.toLowerCase().includes(q) || i.album.toLowerCase().includes(q))
      : source;
    if (sortKey === 'plays') return filtered;
    const sorted = [...filtered];
    if (sortKey === 'time') sorted.sort((a, b) => b.seconds - a.seconds);
    else if (sortKey === 'recent') sorted.sort((a, b) => b.lastAt - a.lastAt);
    else sorted.sort((a, b) => a.name.localeCompare(b.name));
    return sorted;
  });

  let listMax = $derived(Math.max(1, ...(stats ? (tab === 'artists' ? stats.topArtists : tab === 'albums' ? stats.topAlbums : stats.topTracks).slice(0, 1).map((i) => i.plays) : [1])));

  let historyGroups = $derived.by(() => {
    if (!stats || !log || !idx || tab !== 'history') return [];
    const q = query.trim().toLowerCase();
    const groups: { day: number; plays: number[]; seconds: number }[] = [];
    let shown = 0;
    for (const i of stats.history) {
      if (q) {
        const [t, a, al] = log.tracks[log.track[i]];
        if (!t.toLowerCase().includes(q) && !a.toLowerCase().includes(q) && !al.toLowerCase().includes(q)) continue;
      }
      if (shown >= limit * 4) break;
      shown++;
      const day = idx.day[i];
      let g = groups[groups.length - 1];
      if (!g || g.day !== day) {
        g = { day, plays: [], seconds: 0 };
        groups.push(g);
      }
      g.plays.push(i);
      g.seconds += log.dur[i] > 0 ? log.dur[i] : 210;
    }
    return groups;
  });

  let historyTotal = $derived.by(() => {
    if (!stats || !log || tab !== 'history') return 0;
    const q = query.trim().toLowerCase();
    if (!q) return stats.history.length;
    let n = 0;
    for (const i of stats.history) {
      const [t, a, al] = log.tracks[log.track[i]];
      if (t.toLowerCase().includes(q) || a.toLowerCase().includes(q) || al.toLowerCase().includes(q)) n++;
    }
    return n;
  });
  let historyShown = $derived(historyGroups.reduce((s, g) => s + g.plays.length, 0));
</script>

{#snippet card(title: string, icon: WaveIconName, note: string, body: Snippet, action?: Snippet)}
  <section data-lw="stats-card" data-card={slug(title)} class="stats-card rounded-[14px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] p-4">
    <div class="mb-3 flex flex-wrap items-center gap-x-2.5 gap-y-1">
      <span class="grid h-[26px] w-[26px] place-items-center rounded-[8px] bg-[var(--lw-accent-subtle)] text-[var(--lw-accent-ink)]">
        <WaveIcon name={icon} size={14} />
      </span>
      <h2 class="text-[14px] font-semibold">{title}</h2>
      {#if note}<span class="text-[11.5px] text-[var(--lw-text-tertiary)]">{note}</span>{/if}
      {#if action}<div class="ml-auto flex items-center gap-1.5">{@render action()}</div>{/if}
    </div>
    {@render body()}
  </section>
{/snippet}

{#snippet genreMosaic(g: GenreStat, size: number)}
  {@const covers = genreCovers(g, 4)}
  <span class="genre-mosaic" style:width="{size}px" style:height="{size}px" aria-hidden="true">
    {#if covers.length >= 4}
      {#each covers as src (src)}<img {src} alt="" loading="lazy" />{/each}
    {:else if covers.length}
      <img class="single" src={covers[0]} alt="" loading="lazy" />
    {:else}
      <span class="genre-glyph"><WaveIcon name={g.genre === OTHER_GENRE ? 'music' : 'genres'} size={Math.round(size * 0.4)} /></span>
    {/if}
  </span>
{/snippet}

{#snippet genreRow(g: GenreStat, compact: boolean, max: number)}
  <button
    type="button"
    data-lw="stats-genre"
    data-rank={g.rank}
    data-genre={g.genre}
    data-other={g.genre === OTHER_GENRE || undefined}
    onclick={() => playGenre(g)}
    use:waveTooltip={`Play ${g.genre} · ${nf.format(g.plays)} ${g.plays === 1 ? 'play' : 'plays'} · ${formatDuration(g.seconds)} · ${pct(g.share)} of plays`}
    class="genre-row group"
    class:compact
  >
    <span class="genre-rank tabular-nums">{g.genre === OTHER_GENRE ? '·' : g.rank}</span>
    {@render genreMosaic(g, compact ? 36 : 44)}
    <span class="min-w-0 flex-1">
      <span class="flex min-w-0 items-center gap-2">
        <span class="truncate text-[13.5px] font-semibold">{g.genre}</span>
        {#if g.genre !== OTHER_GENRE}{@render change(g)}{/if}
      </span>
      <span class="block truncate text-[11.5px] text-[var(--lw-text-secondary)]">
        {g.topArtists.length ? g.topArtists.join(', ') : `${nf.format(g.tracks)} ${g.tracks === 1 ? 'song' : 'songs'}`}
      </span>
      <span class="genre-track mt-1.5" aria-hidden="true">
        <span data-lw="stats-genre-bar" class="genre-fill" class:other={g.genre === OTHER_GENRE} style:width="{Math.max(2, (g.plays / Math.max(1, max)) * 100)}%"></span>
      </span>
    </span>
    {#if !compact}
      <span class="hidden w-[64px] shrink-0 text-right text-[11.5px] text-[var(--lw-text-tertiary)] tabular-nums sm:block">{nf.format(g.tracks)} {g.tracks === 1 ? 'song' : 'songs'}</span>
      <span class="hidden w-[70px] shrink-0 text-right text-[11.5px] text-[var(--lw-text-tertiary)] tabular-nums sm:block">{formatDuration(g.seconds)}</span>
    {/if}
    <span class="w-[46px] shrink-0 text-right text-[13px] font-semibold tabular-nums">{pct(g.share)}</span>
  </button>
{/snippet}

{#snippet change(item: { rank: number; prevRank: number | null })}
  {@const c = rankChange(item)}
  {#if c}
    <span
      class="rank-change tabular-nums"
      data-tone={c.tone}
      use:waveTooltip={c.tone === 'new' ? 'New entry this period' : c.tone === 'same' ? 'Same rank as previous period' : `Was #${item.prevRank}`}
    >{c.text}</span>
  {/if}
{/snippet}

{#snippet rankedRow(item: RankedItem, kind: 'track' | 'artist' | 'album', compact: boolean)}
  <button
    type="button"
    data-lw="stats-rank"
    data-rank={item.rank}
    data-kind={kind}
    onclick={() => openItem(item, kind)}
    class="group flex w-full cursor-pointer items-center gap-3 rounded-[10px] px-2 py-1.5 text-left transition-colors hover:bg-[var(--lw-wash-hover)]"
  >
    <span class="w-6 shrink-0 text-center text-[13px] font-bold tabular-nums" style:color={RANK_COLORS[item.rank - 1] ?? 'var(--lw-text-tertiary)'}>{item.rank}</span>
    {#if kind === 'artist'}
      <Artwork src={artFor(item, kind)} label={item.name} kind="artist" size={compact ? 36 : 42} circle />
    {:else}
      <Artwork src={artFor(item, kind)} label={item.name} artist={item.artist} kind={kind} size={compact ? 36 : 42} radius={8} />
    {/if}
    <div class="min-w-0 flex-1">
      <div class="flex min-w-0 items-center gap-2">
        <span class="truncate text-[13px] font-semibold">{item.name}</span>
        {@render change(item)}
      </div>
      {#if kind !== 'artist'}
        <div class="truncate text-[11.5px] text-[var(--lw-text-secondary)]">{item.artist}</div>
      {:else}
        <div class="truncate text-[11.5px] text-[var(--lw-text-secondary)]">{formatDuration(item.seconds, true)} listened</div>
      {/if}
      {#if !compact}
        <div class="mt-1 h-[4px] w-full max-w-[420px] overflow-hidden rounded-full bg-[var(--stats-empty)]">
          <div data-lw="stats-rank-bar" class="h-full rounded-full bg-[var(--lw-accent)]" style:width="{Math.max(2, (item.plays / listMax) * 100)}%"></div>
        </div>
      {/if}
    </div>
    {#if !compact}
      <span class="hidden w-[90px] shrink-0 text-right text-[11.5px] text-[var(--lw-text-tertiary)] md:block">{relativeTime(item.lastAt)}</span>
      <span class="hidden w-[70px] shrink-0 text-right text-[11.5px] text-[var(--lw-text-tertiary)] tabular-nums sm:block">{formatDuration(item.seconds)}</span>
      <span class="hidden w-[52px] shrink-0 text-right text-[11.5px] text-[var(--lw-text-tertiary)] tabular-nums sm:block">{pct(item.share)}</span>
    {/if}
    <span class="w-[68px] shrink-0 text-right text-[12px] font-semibold tabular-nums">
      {nf.format(item.plays)}<span class="ml-1 font-normal text-[var(--lw-text-tertiary)]">{item.plays === 1 ? 'play' : 'plays'}</span>
    </span>
  </button>
{/snippet}

{#snippet playRow(i: number, showDay: boolean)}
  {#if log}
    {@const [title, artist] = log.tracks[log.track[i]]}
    <button
      type="button"
      onclick={() => playAt(i)}
      class="flex w-full cursor-pointer items-center gap-3 rounded-[10px] px-2 py-1.5 text-left transition-colors hover:bg-[var(--lw-wash-hover)]"
    >
      <Artwork src={trackArtFor(title, artist)} label={title} artist={artist} kind="track" size={36} radius={8} />
      <div class="min-w-0 flex-1">
        <div class="truncate text-[13px] font-semibold">{title}</div>
        <div class="truncate text-[11.5px] text-[var(--lw-text-secondary)]">{artist}</div>
      </div>
      <span class="shrink-0 text-[11.5px] text-[var(--lw-text-tertiary)] tabular-nums">
        {showDay ? relativeTime(log.at[i]) : clockTime(log.at[i])}
      </span>
    </button>
  {/if}
{/snippet}

<div data-lw="stats-page" class="stats-root w-full space-y-5 px-6 pt-[22px] pb-12">
  <header class="flex flex-wrap items-end justify-between gap-3">
    <div class="min-w-0">
      <h1 class="text-[22px] font-bold tracking-[-0.4px] leading-[1.15]">Statistics</h1>
      {#if hasPlays && stats?.firstDayEver != null}
        <p class="mt-1 text-[12px] text-[var(--lw-text-tertiary)]">
          {nf.format(log?.at.length ?? 0)} plays since {formatDay(stats.firstDayEver)}
        </p>
      {/if}
    </div>

    <div class="flex flex-wrap items-center gap-2">
      <div class="flex flex-wrap items-center gap-0.5 rounded-full border border-[var(--lw-outline)] bg-[var(--lw-surface)] p-1" role="radiogroup" aria-label="Period">
        {#each PERIODS as p (p.id)}
          <button
            type="button"
            role="radio"
            aria-checked={period === p.id}
            onclick={() => (period = p.id)}
            class="cursor-pointer rounded-full px-3 py-1 text-[12px] font-semibold transition-colors {period === p.id
              ? 'bg-[var(--lw-accent)] text-[var(--lw-on-accent)]'
              : 'text-[var(--lw-text-secondary)] hover:text-[var(--lw-text-primary)]'}"
          >
            {p.label}
          </button>
        {/each}
      </div>
      <Buttons variant="ghost" size="sm" tooltip="Reload statistics" disabled={loading} onclick={() => (refreshNonce += 1)}>
        <WaveIcon name="refresh" size={14} class={loading ? 'animate-spin' : ''} />
      </Buttons>
    </div>
  </header>

  <div class="flex items-center gap-1 overflow-x-auto border-b border-[var(--lw-divider)]" role="tablist">
    {#each TABS as item (item.id)}
      {@const active = tab === item.id}
      <button
        type="button"
        role="tab"
        aria-selected={active}
        onclick={() => (tab = item.id)}
        class="mr-3 flex shrink-0 cursor-pointer items-center gap-1.5 border-b-2 px-0.5 py-2 text-[13.5px] transition-colors {active
          ? 'border-[var(--lw-accent)] font-semibold text-[var(--lw-text-primary)]'
          : 'border-transparent text-[var(--lw-text-secondary)] hover:text-[var(--lw-text-primary)]'}"
      >
        <WaveIcon name={item.icon} size={14} />
        {item.label}
      </button>
    {/each}
  </div>

  {#if loadError}
    <div class="rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] p-6 text-center text-[13px] text-[var(--lw-text-secondary)]">
      Could not read your local play history. <button type="button" class="cursor-pointer text-[var(--lw-accent-ink)] hover:underline" onclick={() => (refreshNonce += 1)}>Try again</button>
    </div>
  {:else if !log}
    <div class="grid grid-cols-2 gap-3 lg:grid-cols-4">
      {#each Array(8) as _, i (i)}<div class="lw-skeleton h-[104px] rounded-[14px]"></div>{/each}
    </div>
  {:else if !hasPlays}
    <div class="rounded-[14px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] px-6 py-14 text-center">
      <WaveIcon name="stats" size={34} class="mx-auto text-[var(--lw-accent-ink)]" />
      <div class="mt-3 text-[16px] font-semibold">No listening history yet</div>
      <p class="mx-auto mt-1 max-w-[420px] text-[12.5px] text-[var(--lw-text-secondary)]">
        Every song you play is logged on this device only. Come back after a few tracks to see your charts, habits and top lists.
      </p>
    </div>
  {:else if stats && tab === 'overview'}
    {@const t = stats.totals}
    {@const top = stats.topArtists[0]}
    <!-- Metric tiles -->
    <div class="grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-4">
      {@render tile('clock', 'Time listened', formatDuration(t.seconds), `${SCOPE[period]} · ${t.estimated ? 'incl. estimates' : 'actual track lengths'}`, deltaChip(t.seconds, stats.prevTotals?.seconds))}
      {@render tile('play', 'Plays', nf.format(t.plays), `${nf.format(t.tracks)} tracks · ${nf.format(t.artists)} artists · ${nf.format(t.albums)} albums`, deltaChip(t.plays, stats.prevTotals?.plays))}
      {@render tile('activity', 'Daily average', formatDuration(stats.avgSecondsPerActiveDay), `${t.activeDays} active ${t.activeDays === 1 ? 'day' : 'days'}${stats.prev ? ` of ${spanDays}` : ''}`, null)}
      {@render tile('sparkles', 'Streak', `${stats.currentStreak} ${stats.currentStreak === 1 ? 'day' : 'days'}`, stats.longestStreak.days > 0 ? (stats.longestStreak.days > stats.currentStreak ? `Best: ${stats.longestStreak.days} days, ended ${formatDay(stats.longestStreak.endDay, { month: 'short', day: 'numeric' })}` : 'Your best streak ever') : 'Play something today to start one', null)}
      {@render tile('compass', 'Discoveries', stats.prev ? nf.format(stats.newArtists.length) : nf.format(t.artists), stats.prev ? `new artists · ${nf.format(stats.newTracksCount)} new tracks` : 'artists heard in total', null)}
      {@render tile('headphones', 'Sessions', nf.format(stats.sessions.count), stats.sessions.count ? `avg ${formatDuration(stats.sessions.avgSeconds, true)} · longest ${formatDuration(stats.sessions.longest ? stats.sessions.longest.end - stats.sessions.longest.start : 0, true)}` : 'no sessions yet', deltaChip(stats.sessions.count, null))}
      {@render tile(stats.peakHour >= 6 && stats.peakHour < 18 ? 'sun' : 'moon', 'Peak hour', stats.peakHour < 0 ? '—' : formatHour(stats.peakHour), stats.peakHour < 0 ? 'no plays yet' : `${dayPhase(stats.peakHour)} listener · ${WEEKDAY_NAMES[stats.busiestWeekday]}s busiest`, null)}
      {@render tile('star', 'Loyalty', top ? pct(stats.topArtistShare) : '—', top ? `of artist plays go to ${top.name} · top 10: ${pct(stats.top10ArtistShare)}` : 'no artists yet', null)}
    </div>

    <!-- Listening personality: the traits behind the numbers -->
    {#if persona.length}
      {#snippet personaBody()}
        <div class="grid grid-cols-1 gap-2.5 sm:grid-cols-2 xl:grid-cols-4">
          {#each persona.slice(0, 4) as p, i (p.id)}
            <div data-lw="stats-persona" data-persona={p.id} data-lead={i === 0} class="persona rounded-[12px] px-3.5 py-3">
              <div class="flex items-center gap-2">
                <span class="grid h-[28px] w-[28px] place-items-center rounded-full bg-[var(--lw-accent-subtle)] text-[var(--lw-accent-ink)]">
                  <WaveIcon name={PERSONA_ICONS[p.id]} size={14} />
                </span>
                <span class="truncate text-[14px] font-bold">{p.title}</span>
              </div>
              <div class="mt-1.5 text-[11.5px] leading-[1.4] text-[var(--lw-text-secondary)]">{p.detail}</div>
              <div class="mt-2 h-[3px] overflow-hidden rounded-full bg-[var(--lw-wash-hover)]">
                <div data-lw="stats-persona-meter" class="h-full rounded-full bg-[var(--lw-accent)]" style:width="{Math.round(p.strength * 100)}%"></div>
              </div>
            </div>
          {/each}
        </div>
      {/snippet}
      {@render card('Your listening personality', 'sparkles', `${persona[0].title.toLowerCase()} at heart · ${SCOPE[period]}`, personaBody)}
    {/if}

    <!-- Activity timeline -->
    {#snippet timelineBody()}
      {#if stats}
        <div class="relative">
          <div class="flex h-[150px] items-end gap-[2px]" role="img" aria-label="Listening activity chart">
            {#if timelineAvg > 0}
              <div
                class="pointer-events-none absolute inset-x-0 border-t border-dashed border-[var(--lw-text-tertiary)] opacity-50"
                style:bottom="{(timelineAvg / timelineMax) * 150}px"
              >
                <span class="absolute right-0 -top-[15px] text-[10px] text-[var(--lw-text-tertiary)] tabular-nums">
                  avg {timelineMetric === 'plays' ? Math.round(timelineAvg) : formatDuration(timelineAvg)}
                </span>
              </div>
            {/if}
            {#each stats.timeline.buckets as b, i (i)}
              {@const v = bucketValue(b)}
              {@const selected = selection?.title === b.title || (selection?.hour === b.from && stats.timeline.unit === 'hour' && selection?.weekday == null)}
              <button
                type="button"
                class="bar-slot group flex h-full min-w-0 flex-1 cursor-pointer items-end"
                aria-label={bucketText(b)}
                use:waveTooltip={bucketText(b)}
                onclick={() => selectBucket(b)}
                disabled={b.plays === 0}
              >
                <span
                  data-lw="stats-bar"
                  class="bar w-full rounded-t-[4px]"
                  class:empty={b.plays === 0}
                  class:selected
                  class:today={stats.timeline.unit === 'day' && b.from === idx?.todayDay}
                  style:height="{b.plays === 0 ? 3 : Math.max(4, (v / timelineMax) * 150)}px"
                ></span>
              </button>
            {/each}
          </div>
          <div class="mt-1.5 flex gap-[2px]">
            {#each stats.timeline.buckets as b, i (i)}
              {@const n = stats.timeline.buckets.length}
              {@const step = n > 60 ? 8 : n > 30 ? 5 : n > 14 ? 3 : 1}
              <span class="min-w-0 flex-1 overflow-visible text-center text-[9.5px] whitespace-nowrap text-[var(--lw-text-tertiary)]">
                {stats.timeline.unit === 'hour' ? b.label : i % step === 0 || i === n - 1 ? b.label : ''}
              </span>
            {/each}
          </div>
        </div>
      {/if}
    {/snippet}
    {#snippet timelineAction()}
      <div class="flex items-center gap-0.5 rounded-full border border-[var(--lw-outline-soft)] p-0.5" role="radiogroup" aria-label="Chart metric">
        {#each [['time', 'Time'], ['plays', 'Plays']] as [id, label] (id)}
          <button
            type="button"
            role="radio"
            aria-checked={timelineMetric === id}
            onclick={() => (timelineMetric = id as 'plays' | 'time')}
            class="cursor-pointer rounded-full px-2.5 py-0.5 text-[11px] font-semibold {timelineMetric === id
              ? 'bg-[var(--lw-accent-subtle)] text-[var(--lw-accent-ink)]'
              : 'text-[var(--lw-text-tertiary)] hover:text-[var(--lw-text-primary)]'}">{label}</button>
        {/each}
      </div>
    {/snippet}
    {@render card(
      'Listening activity',
      'stats',
      `${{ hour: 'by hour', day: 'by day', week: 'by week', month: 'by month' }[stats.timeline.unit]} · click a bar to inspect`,
      timelineBody,
      timelineAction
    )}

    {#if selection && inspector}
      {@const ins = inspector}
      <section bind:this={inspectorEl} class="rounded-[14px] border border-[var(--lw-accent)]/40 bg-[var(--lw-surface)] p-4">
        <div class="mb-3 flex flex-wrap items-center gap-2">
          <WaveIcon name="search" size={14} class="text-[var(--lw-accent-ink)]" />
          <h2 class="text-[14px] font-semibold">{selection.title}</h2>
          <span class="text-[11.5px] text-[var(--lw-text-tertiary)]">
            {nf.format(ins.plays.length)} plays · {formatDuration(ins.seconds, true)} · {ins.artists} artists
          </span>
          <button type="button" class="ml-auto grid h-7 w-7 cursor-pointer place-items-center rounded-full hover:bg-[var(--lw-wash-hover)]" aria-label="Close" onclick={() => (selection = null)}>
            <WaveIcon name="close" size={12} />
          </button>
        </div>
        <div class="grid gap-4 lg:grid-cols-[1fr_1.4fr]">
          <div>
            <div class="mb-1.5 text-[11px] font-semibold tracking-wide text-[var(--lw-text-tertiary)] uppercase">Most played</div>
            {#each ins.top as [ti, count] (ti)}
              {@const [title, artist] = log.tracks[ti]}
              <div class="flex items-center gap-2.5 px-1 py-1">
                <Artwork src={trackArtFor(title, artist)} label={title} artist={artist} kind="track" size={30} radius={6} />
                <div class="min-w-0 flex-1">
                  <div class="truncate text-[12.5px] font-semibold">{title}</div>
                  <div class="truncate text-[11px] text-[var(--lw-text-secondary)]">{artist}</div>
                </div>
                <span class="text-[11.5px] text-[var(--lw-text-tertiary)] tabular-nums">×{count}</span>
              </div>
            {/each}
          </div>
          <div>
            <div class="mb-1.5 text-[11px] font-semibold tracking-wide text-[var(--lw-text-tertiary)] uppercase">Played</div>
            <div class="max-h-[260px] overflow-y-auto pr-1">
              {#each ins.plays.slice(0, 60) as i (i)}{@render playRow(i, selection.from !== selection.to)}{/each}
              {#if ins.plays.length > 60}
                <div class="px-2 pt-1 text-[11.5px] text-[var(--lw-text-tertiary)]">+{nf.format(ins.plays.length - 60)} more</div>
              {/if}
            </div>
          </div>
        </div>
      </section>
    {/if}

    <!-- Habits: weekday × hour heatmap and time of day -->
    <div class="grid gap-4 xl:grid-cols-[1.5fr_1fr]">
      {#snippet clockBody()}
        {#if stats}
          <div class="overflow-x-auto">
            <div class="min-w-[560px]">
              <div class="grid grid-cols-[34px_repeat(24,minmax(0,1fr))] gap-[3px]">
                {#each stats.weekdayHour as row, w (w)}
                  <span class="self-center text-[10px] text-[var(--lw-text-tertiary)]">{WEEKDAY_NAMES[w].slice(0, 3)}</span>
                  {#each row as plays, h (h)}
                    <button
                      type="button"
                      data-lw="stats-heat-cell"
                      class="heat-cell aspect-square cursor-pointer rounded-[3px]"
                      class:selected={selection?.weekday === w && selection?.hour === h}
                      style:--heat={plays ? 0.14 + 0.86 * Math.sqrt(plays / heatMax) : 0}
                      aria-label="{WEEKDAY_NAMES[w]} {formatHour(h)}: {plays} plays"
                      use:waveTooltip={`${WEEKDAY_NAMES[w]}, ${formatHour(h)} – ${plays} ${plays === 1 ? 'play' : 'plays'}`}
                      onclick={() => selectSlot(w, h, plays)}
                      disabled={!plays}
                    ></button>
                  {/each}
                {/each}
                <span></span>
                {#each Array(24) as _, h (h)}
                  <span class="text-center text-[9px] text-[var(--lw-text-tertiary)]">{h % 3 === 0 ? formatHourShort(h) : ''}</span>
                {/each}
              </div>
            </div>
          </div>
        {/if}
      {/snippet}
      {@render card('Listening clock', 'clock', `when you listen · ${SCOPE[period]}`, clockBody)}

      {#snippet dayBody()}
        {#if stats}
          <div class="flex h-[96px] items-end gap-[2px]" role="img" aria-label="Plays by hour of day">
            {#each stats.hourly as c, h (h)}
              <span
                class="hour-bar min-w-0 flex-1 rounded-t-[3px]"
                class:peak={h === stats.peakHour}
                style:height="{c ? Math.max(4, (c / hourlyMax) * 96) : 2}px"
                use:waveTooltip={`${formatHour(h)} – ${c} ${c === 1 ? 'play' : 'plays'}`}
              ></span>
            {/each}
          </div>
          <div class="mt-1 flex justify-between text-[9.5px] text-[var(--lw-text-tertiary)]">
            <span>12a</span><span>6a</span><span>12p</span><span>6p</span><span>11p</span>
          </div>
          <div class="mt-4 space-y-1.5">
            {#each stats.weekdayTotals as c, w (w)}
              <div class="flex items-center gap-2 text-[11px]">
                <span class="w-8 text-[var(--lw-text-tertiary)]">{WEEKDAY_NAMES[w].slice(0, 3)}</span>
                <div class="h-[7px] flex-1 overflow-hidden rounded-full bg-[var(--stats-empty)]">
                  <div class="h-full rounded-full bg-[var(--lw-accent)]" style:width="{(c / weekdayMax) * 100}%" style:opacity={w === stats.busiestWeekday ? 1 : 0.55}></div>
                </div>
                <span class="w-10 text-right text-[var(--lw-text-secondary)] tabular-nums">{nf.format(c)}</span>
              </div>
            {/each}
          </div>
        {/if}
      {/snippet}
      {@render card('Time of day', stats.peakHour >= 6 && stats.peakHour < 18 ? 'sun' : 'moon', stats.peakHour < 0 ? 'no plays yet' : `peaks at ${formatHour(stats.peakHour)}`, dayBody)}
    </div>

    <!-- Year calendar -->
    {#snippet calBody()}
      <div class="overflow-x-auto">
        <div class="relative min-w-[700px] pt-4">
          {#each calMonths as m (m.col)}
            <span class="absolute top-0 text-[10px] text-[var(--lw-text-tertiary)]" style:left="calc(28px + {m.col} * (100% - 28px) / {cal.length})">{m.label}</span>
          {/each}
          <div class="flex gap-[3px]">
            <div class="grid w-[25px] shrink-0 grid-rows-7 gap-[3px] text-[9.5px] text-[var(--lw-text-tertiary)]">
              <span></span><span>Mon</span><span></span><span>Wed</span><span></span><span>Fri</span><span></span>
            </div>
            {#each cal as col, c (c)}
              <div class="grid flex-1 grid-rows-7 gap-[3px]">
                {#each col as cell (cell.day)}
                  {#if cell.future}
                    <span class="aspect-square"></span>
                  {:else}
                    <button
                      type="button"
                      data-lw="stats-cal-cell"
                      class="cal-cell aspect-square cursor-pointer rounded-[2.5px]"
                      data-level={calLevel(cell.plays)}
                      class:today={cell.day === idx?.todayDay}
                      class:selected={selection?.from === cell.day && selection?.to === cell.day && selection?.hour == null}
                      aria-label="{dayKey(cell.day)}: {cell.plays} plays"
                      use:waveTooltip={`${formatDay(cell.day, { weekday: 'short', month: 'short', day: 'numeric', year: 'numeric' })} – ${cell.plays} ${cell.plays === 1 ? 'play' : 'plays'}`}
                      onclick={() => selectDay(cell.day, cell.plays)}
                      disabled={!cell.plays}
                    ></button>
                  {/if}
                {/each}
              </div>
            {/each}
          </div>
          <div class="mt-2 flex items-center justify-end gap-1 text-[10px] text-[var(--lw-text-tertiary)]">
            Less
            {#each [0, 1, 2, 3, 4] as l (l)}<span class="cal-cell h-[10px] w-[10px] rounded-[2px]" data-level={l}></span>{/each}
            More
          </div>
        </div>
      </div>
    {/snippet}
    {@render card('Past year', 'history', `${nf.format(calTotal)} plays on ${calActive} days · click a day to inspect`, calBody)}

    <!-- Highlights -->
    <div class="grid grid-cols-1 gap-3 sm:grid-cols-2 xl:grid-cols-4">
      {#if top}
        <button type="button" onclick={() => goArtistByName(top.name)} class="highlight group cursor-pointer text-left">
          <Artwork src={artFor(top, 'artist')} label={top.name} kind="artist" size={64} circle />
          <div class="min-w-0">
            <div class="hl-label">Top artist</div>
            <div class="truncate text-[15px] font-bold">{top.name}</div>
            <div class="text-[11.5px] text-[var(--lw-text-secondary)]">{nf.format(top.plays)} plays · {formatDuration(top.seconds, true)}</div>
          </div>
        </button>
      {/if}
      {#if stats.topTracks[0]}
        {@const tt = stats.topTracks[0]}
        <button type="button" onclick={() => openItem(tt, 'track')} class="highlight group cursor-pointer text-left">
          <Artwork src={artFor(tt, 'track')} label={tt.name} artist={tt.artist} kind="track" size={64} radius={10} />
          <div class="min-w-0">
            <div class="hl-label">Top track</div>
            <div class="truncate text-[15px] font-bold">{tt.name}</div>
            <div class="truncate text-[11.5px] text-[var(--lw-text-secondary)]">{tt.artist} · {nf.format(tt.plays)} plays</div>
          </div>
        </button>
      {/if}
      {#if stats.onRepeat}
        {@const r = stats.onRepeat}
        <div class="highlight">
          <span class="grid h-16 w-16 shrink-0 place-items-center rounded-[12px] bg-[var(--lw-accent-subtle)] text-[var(--lw-accent-ink)]"><WaveIcon name="repeat" size={26} /></span>
          <div class="min-w-0">
            <div class="hl-label">On repeat</div>
            <div class="truncate text-[15px] font-bold">{r.name}</div>
            <div class="truncate text-[11.5px] text-[var(--lw-text-secondary)]">{r.run}× in a row · {relativeDay(r.day)}</div>
          </div>
        </div>
      {/if}
      {#if stats.biggestDay}
        {@const b = stats.biggestDay}
        <button type="button" onclick={() => selectDay(b.day, b.plays)} class="highlight cursor-pointer text-left">
          <span class="grid h-16 w-16 shrink-0 place-items-center rounded-[12px] bg-[var(--lw-accent-subtle)] text-[var(--lw-accent-ink)]">
            <span class="text-[22px] leading-none font-bold">{dayToDate(b.day).getDate()}</span>
            <span class="-mt-3 text-[10px] font-semibold uppercase">{dayToDate(b.day).toLocaleDateString(undefined, { month: 'short' })}</span>
          </span>
          <div class="min-w-0">
            <div class="hl-label">Biggest day</div>
            <div class="truncate text-[15px] font-bold">{relativeDay(b.day)}</div>
            <div class="text-[11.5px] text-[var(--lw-text-secondary)]">{nf.format(b.plays)} plays · {formatDuration(b.seconds, true)}</div>
          </div>
        </button>
      {/if}
    </div>

    <!-- Top lists -->
    <div class="grid gap-4 xl:grid-cols-2">
      {#snippet tracksPreview()}
        {#if stats}<div class="space-y-0.5">{#each stats.topTracks.slice(0, 8) as item (item.key)}{@render rankedRow(item, 'track', true)}{/each}</div>{/if}
      {/snippet}
      {#snippet seeTracks()}<button type="button" onclick={() => (tab = 'tracks')} class="cursor-pointer text-[12px] font-medium text-[var(--lw-accent-ink)] hover:underline">See all {nf.format(stats?.topTracks.length ?? 0)}</button>{/snippet}
      {@render card('Top tracks', 'music', SCOPE[period], tracksPreview, seeTracks)}

      {#snippet artistsPreview()}
        {#if stats}<div class="space-y-0.5">{#each stats.topArtists.slice(0, 8) as item (item.key)}{@render rankedRow(item, 'artist', true)}{/each}</div>{/if}
      {/snippet}
      {#snippet seeArtists()}<button type="button" onclick={() => (tab = 'artists')} class="cursor-pointer text-[12px] font-medium text-[var(--lw-accent-ink)] hover:underline">See all {nf.format(stats?.topArtists.length ?? 0)}</button>{/snippet}
      {@render card('Top artists', 'artist', SCOPE[period], artistsPreview, seeArtists)}
    </div>

    {#if genreData && genreData.items.length > 0}
      {#snippet genresPreview()}
        {#if genreData}
          {@const max = Math.max(1, ...genreData.items.map((g) => g.plays))}
          <div class="grid gap-x-6 gap-y-0.5 lg:grid-cols-2">
            {#each genreData.items.slice(0, 6) as g (g.genre)}{@render genreRow(g, true, max)}{/each}
          </div>
        {/if}
      {/snippet}
      {#snippet seeGenres()}<button type="button" onclick={() => (tab = 'genres')} class="cursor-pointer text-[12px] font-medium text-[var(--lw-accent-ink)] hover:underline">See all {nf.format(genreData?.items.length ?? 0)}</button>{/snippet}
      {@render card('Top genres', 'genres', `${SCOPE[period]} · from Apple Music`, genresPreview, seeGenres)}
    {/if}

    {#if stats.topAlbums.length}
      {#snippet albumsPreview()}
        {#if stats}
          <div class="grid grid-cols-3 gap-3 sm:grid-cols-4 lg:grid-cols-6 2xl:grid-cols-8">
            {#each stats.topAlbums.slice(0, 8) as album, ai (album.key)}
              <button type="button" onclick={() => openItem(album, 'album')} class="min-w-0 cursor-pointer rounded-[12px] p-1.5 text-left transition-colors hover:bg-[var(--lw-wash-hover)] {ai >= 6 ? 'hidden 2xl:block' : ''}">
                <div class="relative">
                  <Artwork src={artFor(album, 'album')} label={album.name} artist={album.artist} kind="album" radius={10} shadow="lift" class="aspect-square w-full" />
                  <span class="absolute top-1.5 left-1.5 rounded-full bg-black/65 px-1.5 py-0.5 text-[10px] font-bold text-white tabular-nums">#{album.rank}</span>
                </div>
                <div class="mt-1.5 truncate text-[12.5px] font-semibold">{album.name}</div>
                <div class="truncate text-[11px] text-[var(--lw-text-secondary)]">{album.artist}</div>
                <div class="text-[10.5px] text-[var(--lw-text-tertiary)] tabular-nums">{nf.format(album.plays)} plays</div>
              </button>
            {/each}
          </div>
        {/if}
      {/snippet}
      {#snippet seeAlbums()}<button type="button" onclick={() => (tab = 'albums')} class="cursor-pointer text-[12px] font-medium text-[var(--lw-accent-ink)] hover:underline">See all {nf.format(stats?.topAlbums.length ?? 0)}</button>{/snippet}
      {@render card('Top albums', 'album', SCOPE[period], albumsPreview, seeAlbums)}
    {/if}

    <div class="grid gap-4 xl:grid-cols-2">
      {#if stats.prev}
        {#snippet discoveriesBody()}
          {#if stats && stats.newArtists.length}
            <div class="discover-grid">
              {#each stats.newArtists.slice(0, 18) as a (a.key)}
                <button type="button" onclick={() => goArtistByName(a.name)} class="discover-item group cursor-pointer" use:waveTooltip={a.name}>
                  <Artwork src={artFor(a, 'artist')} label={a.name} kind="artist" size={64} circle />
                  <span class="mt-2 w-full truncate text-center text-[12.5px] font-semibold">{a.name}</span>
                  <span class="text-[11px] text-[var(--lw-text-tertiary)] tabular-nums">{nf.format(a.plays)} {a.plays === 1 ? 'play' : 'plays'}</span>
                </button>
              {/each}
            </div>
            {#if stats.newArtists.length > 18}
              <div class="mt-2 text-[11.5px] text-[var(--lw-text-tertiary)]">+{stats.newArtists.length - 18} more first heard {SCOPE[period]}</div>
            {/if}
          {:else}
            <div class="py-6 text-center text-[12.5px] text-[var(--lw-text-tertiary)]">No new artists {SCOPE[period]}. Try a radio or genre mix.</div>
          {/if}
        {/snippet}
        {@render card('New discoveries', 'compass', `artists you first played ${SCOPE[period]}`, discoveriesBody)}
      {/if}

      {#snippet recentBody()}
        {#if stats}<div class="space-y-0.5">{#each stats.history.slice(0, 8) as i (i)}{@render playRow(i, true)}{/each}</div>{/if}
      {/snippet}
      {#snippet seeHistory()}<button type="button" onclick={() => (tab = 'history')} class="cursor-pointer text-[12px] font-medium text-[var(--lw-accent-ink)] hover:underline">Full history</button>{/snippet}
      {@render card('Recently played', 'history', '', recentBody, seeHistory)}
    </div>
  {:else if stats && tab === 'genres'}
    {#if !genreData}
      <div class="lw-skeleton h-[188px] rounded-[16px]"></div>
      <div class="space-y-2">{#each Array(6) as _, i (i)}<div class="lw-skeleton h-[60px] rounded-[12px]"></div>{/each}</div>
    {:else if genreData.totalPlays === 0}
      <div class="rounded-[14px] bg-[var(--lw-surface)] px-6 py-12 text-center text-[13px] text-[var(--lw-text-secondary)]">
        No plays {SCOPE[period]}. Pick a longer period to see your genres.
      </div>
    {:else if genreData.items.length === 0}
      <!-- Nothing answered yet: say so, instead of showing every song as Other. -->
      {@const known = log ? log.tracks.length - genresPending : 0}
      <section class="genre-hero" aria-live="polite">
        <span class="genre-mosaic grid h-[72px] w-[72px] place-items-center"><WaveIcon name="genres" size={30} /></span>
        <div class="min-w-0 flex-1">
          <div class="hl-label">Genres · from Apple Music</div>
          <h2 class="genre-hero-name">Finding your genres…</h2>
          <p class="mt-1 text-[13px] text-[var(--lw-text-secondary)] tabular-nums">
            {nf.format(known)} of {nf.format(log?.tracks.length ?? 0)} songs looked up. This fills in on its own in the background, most-played first.
          </p>
          <div class="genre-track mt-3" style:max-width="360px"><span class="genre-fill" style:width="{Math.max(2, (known / Math.max(1, log?.tracks.length ?? 1)) * 100)}%"></span></div>
        </div>
      </section>
    {:else}
      {@const real = genreData.items.filter((g) => g.genre !== OTHER_GENRE)}
      {@const lead = real[0]}
      {@const max = Math.max(1, ...genreData.items.map((g) => g.plays))}
      {#if lead}
        <section data-lw="stats-genre-hero" class="genre-hero">
          {@render genreMosaic(lead, 148)}
          <div class="min-w-0 flex-1">
            <div class="hl-label">Your top genre · {SCOPE[period]}</div>
            <h2 class="genre-hero-name">{lead.genre}</h2>
            <p class="mt-1 text-[13px] text-[var(--lw-text-secondary)] tabular-nums">
              {pct(lead.share)} of your plays · {nf.format(lead.plays)} plays · {formatDuration(lead.seconds)} · {nf.format(lead.tracks)} {lead.tracks === 1 ? 'song' : 'songs'}
            </p>
            {#if lead.topArtists.length}
              <p class="mt-0.5 truncate text-[12.5px] text-[var(--lw-text-tertiary)]">Mostly {lead.topArtists.join(', ')}</p>
            {/if}
            <div class="mt-3.5">
              <Buttons variant="primary" size="sm" onclick={() => playGenre(lead)}>
                <WaveIcon name="play" size={14} filled /> Play {lead.genre}
              </Buttons>
            </div>
          </div>
          <div class="genre-hero-facts">
            <div><span class="genre-fact-value tabular-nums">{nf.format(real.length)}</span><span class="genre-fact-label">{real.length === 1 ? 'genre' : 'genres'} heard</span></div>
            <div><span class="genre-fact-value tabular-nums">{pct(genreData.covered)}</span><span class="genre-fact-label">of plays matched</span></div>
            {#if real[1]}<div><span class="genre-fact-value truncate">{real[1].genre}</span><span class="genre-fact-label">runner-up · {pct(real[1].share)}</span></div>{/if}
          </div>
        </section>
      {/if}

      {#snippet allGenres()}
        <div class="space-y-0.5">{#each genreData?.items ?? [] as g (g.genre)}{@render genreRow(g, false, max)}{/each}</div>
      {/snippet}
      {@render card('All genres', 'genres', `${SCOPE[period]} · ${nf.format(real.length)} ${real.length === 1 ? 'genre' : 'genres'}`, allGenres)}

      <p class="flex flex-wrap items-center gap-x-1.5 text-[11.5px] text-[var(--lw-text-tertiary)]">
        <WaveIcon name="info" size={12} />
        Genres come from Apple Music. Songs Apple has no genre for are grouped under Other.
        {#if genresPending > 0}<span class="text-[var(--lw-text-secondary)]">Looking up {nf.format(genresPending)} more {genresPending === 1 ? 'song' : 'songs'} in the background…</span>{/if}
      </p>
    {/if}
  {:else if stats && (tab === 'tracks' || tab === 'artists' || tab === 'albums')}
    {@const kind = tab === 'tracks' ? 'track' : tab === 'artists' ? 'artist' : 'album'}
    {@const total = tab === 'tracks' ? stats.topTracks.length : tab === 'artists' ? stats.topArtists.length : stats.topAlbums.length}
    <div class="flex flex-wrap items-center gap-2">
      <div class="w-full max-w-[320px]">
        <Input type="search" bind:value={query} prefixIcon="search" placeholder="Filter {tab}…" ariaLabel="Filter {tab}" />
      </div>
      <div class="flex items-center gap-0.5 rounded-full border border-[var(--lw-outline-soft)] p-0.5" role="radiogroup" aria-label="Sort">
        {#each [['plays', 'Plays'], ['time', 'Time'], ['recent', 'Recent'], ['name', 'A–Z']] as [id, label] (id)}
          <button
            type="button"
            role="radio"
            aria-checked={sortKey === id}
            onclick={() => (sortKey = id as SortKey)}
            class="cursor-pointer rounded-full px-2.5 py-1 text-[11.5px] font-semibold {sortKey === id
              ? 'bg-[var(--lw-accent-subtle)] text-[var(--lw-accent-ink)]'
              : 'text-[var(--lw-text-tertiary)] hover:text-[var(--lw-text-primary)]'}">{label}</button>
        {/each}
      </div>
      <span class="ml-auto text-[12px] text-[var(--lw-text-tertiary)]">
        {query ? `${nf.format(listItems.length)} of ${nf.format(total)}` : nf.format(total)} {tab} · {SCOPE[period]}
      </span>
    </div>

    {#if listItems.length === 0}
      <div class="rounded-[14px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] py-12 text-center text-[12.5px] text-[var(--lw-text-tertiary)]">
        {query ? 'No matches.' : `Nothing played ${SCOPE[period]}.`}
      </div>
    {:else}
      <div class="rounded-[14px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] p-2">
        <div class="hidden items-center gap-3 px-2 pb-1.5 text-[10.5px] font-semibold tracking-wide text-[var(--lw-text-tertiary)] uppercase sm:flex">
          <span class="w-6 text-center">#</span>
          <span class="flex-1 {kind === 'artist' ? 'pl-[54px]' : 'pl-[54px]'}">{kind === 'track' ? 'Track' : kind === 'artist' ? 'Artist' : 'Album'}</span>
          <span class="hidden w-[90px] text-right md:block">Last played</span>
          <span class="w-[70px] text-right">Time</span>
          <span class="w-[52px] text-right">Share</span>
          <span class="w-[68px] text-right">Plays</span>
        </div>
        <div class="space-y-0.5">
          {#each listItems.slice(0, limit) as item (item.key)}{@render rankedRow(item, kind, false)}{/each}
        </div>
      </div>
      {#if listItems.length > limit}
        <div class="flex justify-center">
          <Buttons variant="secondary" onclick={() => (limit += PAGE)}>Show more ({nf.format(listItems.length - limit)} remaining)</Buttons>
        </div>
      {/if}
    {/if}
  {:else if stats && tab === 'history'}
    <div class="flex flex-wrap items-center gap-2">
      <div class="w-full max-w-[320px]">
        <Input type="search" bind:value={query} prefixIcon="search" placeholder="Search history…" ariaLabel="Search history" />
      </div>
      <span class="ml-auto text-[12px] text-[var(--lw-text-tertiary)]">{nf.format(historyTotal)} plays · {SCOPE[period]}</span>
    </div>
    {#if historyGroups.length === 0}
      <div class="rounded-[14px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] py-12 text-center text-[12.5px] text-[var(--lw-text-tertiary)]">
        {query ? 'No matches.' : `Nothing played ${SCOPE[period]}.`}
      </div>
    {:else}
      {#each historyGroups as g (g.day)}
        <section class="rounded-[14px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] p-2">
          <div class="flex items-baseline gap-2 px-2 pt-1 pb-1.5">
            <h2 class="text-[13.5px] font-semibold">{relativeDay(g.day)}</h2>
            <span class="text-[11.5px] text-[var(--lw-text-tertiary)]">{g.plays.length} plays · {formatDuration(g.seconds, true)}</span>
          </div>
          <div class="space-y-0.5">{#each g.plays as i (i)}{@render playRow(i, false)}{/each}</div>
        </section>
      {/each}
      {#if historyTotal > historyShown}
        <div class="flex justify-center">
          <Buttons variant="secondary" onclick={() => (limit += PAGE)}>Show more ({nf.format(historyTotal - historyShown)} remaining)</Buttons>
        </div>
      {/if}
    {/if}
  {/if}
</div>

{#snippet tile(icon: WaveIconName, title: string, value: string, sub: string, delta: { text: string; up: boolean; title: string } | null)}
  <div data-lw="stats-tile" data-tile={slug(title)} class="metric-tile rounded-[14px] border border-[var(--lw-outline-soft)] px-[18px] py-4">
    <div class="flex items-center gap-2.5">
      <span class="grid h-[26px] w-[26px] place-items-center rounded-[8px] bg-[var(--lw-accent-subtle)] text-[var(--lw-accent-ink)]"><WaveIcon name={icon} size={13} /></span>
      <span class="flex-1 text-[10px] font-semibold tracking-[0.08em] text-[var(--lw-text-tertiary)] uppercase">{title}</span>
      {#if delta}
        <span class="delta tabular-nums" data-up={delta.up} use:waveTooltip={delta.title}>{delta.text}</span>
      {/if}
    </div>
    <div data-lw="stats-tile-value" class="mt-3 truncate text-[28px] leading-[1.1] font-bold tracking-[-0.5px] tabular-nums">{value}</div>
    <div class="mt-1 truncate text-[11.5px] text-[var(--lw-text-secondary)]" title={sub}>{sub}</div>
  </div>
{/snippet}

<style>
  .persona {
    background: color-mix(in srgb, var(--lw-accent) 6%, var(--lw-wash-hover));
  }
  .persona[data-lead='true'] {
    background: linear-gradient(135deg, color-mix(in srgb, var(--lw-accent) 18%, transparent), color-mix(in srgb, var(--lw-accent) 5%, transparent));
  }

  .metric-tile {
    background: linear-gradient(135deg, color-mix(in srgb, var(--lw-accent) 7%, var(--lw-surface)), var(--lw-surface));
  }

  .delta {
    border-radius: 999px;
    padding: 2px 7px;
    font-size: 10px;
    font-weight: 700;
    background: color-mix(in srgb, var(--lw-text-tertiary) 14%, transparent);
    color: var(--lw-text-secondary);
  }
  .delta[data-up='true'] {
    background: color-mix(in srgb, var(--lw-accent) 16%, transparent);
    color: var(--lw-accent-ink);
  }

  .rank-change {
    flex-shrink: 0;
    font-size: 9.5px;
    font-weight: 700;
    color: var(--lw-text-tertiary);
  }
  .rank-change[data-tone='up'] {
    color: var(--lw-success, #3ddc84);
  }
  .rank-change[data-tone='down'] {
    color: var(--lw-danger, #ff5d6c);
  }
  .rank-change[data-tone='new'] {
    border-radius: 4px;
    padding: 0 4px;
    background: var(--lw-accent-subtle);
    color: var(--lw-accent-ink);
  }


  .bar {
    display: block;
    background: color-mix(in srgb, var(--lw-accent) var(--bar-mix, 52%), transparent);
    transition: background-color 120ms ease, height 240ms var(--ease-wave);
  }
  .bar.empty {
    background: var(--stats-empty);
  }
  .bar.today,
  .bar-slot:hover .bar:not(.empty),
  .bar.selected {
    background: var(--lw-accent);
  }
  .bar.selected {
    box-shadow: 0 0 0 1.5px var(--lw-text-primary);
  }
  .bar-slot:disabled {
    cursor: default;
  }

  /* Empty days, hours and bar tracks stay visible as faint dots. */
  .stats-root {
    --stats-empty: color-mix(in srgb, var(--lw-text-primary) 9%, transparent);
  }

  /* Light accents wash out on white: give bars and heat cells more weight there. */
  :global(:root[data-theme='light']) .stats-root {
    --bar-mix: 72%;
    --stats-empty: color-mix(in srgb, var(--lw-text-primary) 8%, transparent);
  }

  /* Outlines are gone app-wide, so cards separate from the page with depth instead. */
  .stats-root :global([data-lw='stats-card']),
  .metric-tile,
  .highlight {
    border-radius: 16px;
    box-shadow:
      inset 0 1px 0 color-mix(in srgb, var(--lw-text-primary) 6%, transparent),
      0 10px 28px -16px rgba(0, 0, 0, 0.55);
  }

  .discover-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(104px, 1fr));
    gap: 6px;
  }
  .discover-item {
    display: flex;
    min-width: 0;
    flex-direction: column;
    align-items: center;
    border-radius: 12px;
    padding: 12px 6px 10px;
    transition: background-color 120ms ease;
  }
  .discover-item:hover {
    background: var(--lw-wash-hover);
  }

  .hour-bar {
    display: block;
    background: color-mix(in srgb, var(--lw-accent) calc(var(--bar-mix, 52%) - 7%), transparent);
  }
  .hour-bar.peak {
    background: var(--lw-accent);
  }

  .heat-cell {
    background: color-mix(in srgb, var(--lw-accent) calc(var(--heat) * 100%), var(--stats-empty));
  }
  .heat-cell:disabled {
    cursor: default;
  }
  .heat-cell:not(:disabled):hover,
  .heat-cell.selected {
    outline: 1.5px solid var(--lw-text-primary);
    outline-offset: -1px;
  }

  .cal-cell {
    background: var(--stats-empty);
  }
  .cal-cell[data-level='1'] {
    background: color-mix(in srgb, var(--lw-accent) 30%, var(--stats-empty));
  }
  .cal-cell[data-level='2'] {
    background: color-mix(in srgb, var(--lw-accent) 52%, var(--stats-empty));
  }
  .cal-cell[data-level='3'] {
    background: color-mix(in srgb, var(--lw-accent) 76%, var(--stats-empty));
  }
  .cal-cell[data-level='4'] {
    background: var(--lw-accent);
  }
  button.cal-cell:disabled {
    cursor: default;
  }
  button.cal-cell.today {
    outline: 1px solid var(--lw-text-secondary);
    outline-offset: -1px;
  }
  button.cal-cell:not(:disabled):hover,
  button.cal-cell.selected {
    outline: 1.5px solid var(--lw-text-primary);
    outline-offset: -1px;
  }

  .highlight {
    display: flex;
    align-items: center;
    gap: 14px;
    min-width: 0;
    border-radius: 14px;
    border: 1px solid var(--lw-outline-soft);
    background: linear-gradient(135deg, color-mix(in srgb, var(--lw-accent) 10%, var(--lw-surface)), var(--lw-surface));
    padding: 14px;
    contain: layout style paint;
    transition: background-color 120ms ease;
  }
  button.highlight:hover {
    background: color-mix(in srgb, var(--lw-accent) 14%, var(--lw-surface));
  }
  .hl-label {
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--lw-accent-ink);
  }

  /* ── Genres ── */
  .genre-row {
    display: flex;
    width: 100%;
    min-width: 0;
    align-items: center;
    gap: 12px;
    padding: 8px;
    border-radius: 12px;
    text-align: left;
    cursor: pointer;
    transition: background-color 120ms ease;
  }
  .genre-row.compact {
    gap: 10px;
    padding: 6px 8px;
  }
  .genre-row:hover {
    background: var(--lw-wash-hover);
  }
  .genre-rank {
    width: 18px;
    flex: none;
    text-align: center;
    font-size: 12.5px;
    font-weight: 700;
    color: var(--lw-text-tertiary);
  }
  .genre-row[data-rank='1'] .genre-rank {
    color: var(--lw-accent-ink);
  }
  .genre-mosaic {
    display: grid;
    flex: none;
    grid-template-columns: 1fr 1fr;
    overflow: hidden;
    border-radius: 9px;
    background: var(--stats-empty);
    box-shadow: 0 1px 2px rgba(0, 0, 0, 0.18);
  }
  .genre-mosaic img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .genre-mosaic img.single {
    grid-column: 1 / -1;
    grid-row: 1 / -1;
  }
  .genre-glyph {
    display: grid;
    grid-column: 1 / -1;
    place-items: center;
    color: var(--lw-text-tertiary);
  }
  /* Single-hue magnitude bars: 4px rail with rounded data ends. Other is neutral so it never
     reads as a favourite. */
  .genre-track {
    display: block;
    height: 4px;
    max-width: 420px;
    overflow: hidden;
    border-radius: 999px;
    background: var(--stats-empty);
  }
  .genre-fill {
    display: block;
    height: 100%;
    border-radius: 999px;
    background: var(--lw-accent);
    transition: width 260ms var(--ease-wave, ease);
  }
  .genre-fill.other {
    background: color-mix(in srgb, var(--lw-text-tertiary) 55%, transparent);
  }
  .genre-hero {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 22px;
    padding: 22px;
    border-radius: 16px;
    border: 1px solid var(--lw-outline-soft);
    background:
      radial-gradient(120% 140% at 0% 0%, color-mix(in srgb, var(--lw-accent) 16%, transparent), transparent 60%),
      var(--lw-surface);
    box-shadow:
      inset 0 1px 0 color-mix(in srgb, var(--lw-text-primary) 6%, transparent),
      0 10px 28px -16px rgba(0, 0, 0, 0.55);
  }
  .genre-hero :global(.genre-mosaic) {
    border-radius: 14px;
    box-shadow: var(--lw-shadow-artwork, 0 12px 28px -12px rgba(0, 0, 0, 0.6));
  }
  .genre-hero-name {
    margin-top: 2px;
    font-size: round(nearest, clamp(26px, 3.4cqw, 36px), var(--lw-px-step, 1px));
    font-weight: 800;
    letter-spacing: -0.8px;
    line-height: 1.08;
  }
  .genre-hero-facts {
    display: grid;
    min-width: 180px;
    gap: 12px;
    padding-left: 22px;
    border-left: 1px solid var(--lw-divider);
  }
  .genre-hero-facts > div {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .genre-fact-value {
    font-size: 20px;
    font-weight: 750;
    letter-spacing: -0.4px;
    line-height: 1.15;
  }
  .genre-fact-label {
    font-size: 11px;
    color: var(--lw-text-tertiary);
  }

  @media (prefers-reduced-motion: reduce) {
    .bar,
    .genre-fill {
      transition: none;
    }
  }
</style>
