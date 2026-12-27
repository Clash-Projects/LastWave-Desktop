<script module lang="ts">
  import type { Crop } from './shareClip';

  interface OwnImage {
    source: HTMLCanvasElement;
    url: string;
  }
  // shortcut: the picture is kept until the app closes, save it to disk if people want it back after a restart
  let kept: { image: OwnImage; crop: Crop } | null = null;
</script>

<script lang="ts">
  import { invoke } from '@tauri-apps/api/core';
  import { revealItemInDir } from '@tauri-apps/plugin-opener';
  import { onMount, untrack } from 'svelte';
  import { dismissDialogOnBackdrop } from '$src/app/accessibility';
  import { largerArtworkUrl, localArtworkUrl, ytimgSdUrl } from '$src/lib/artworkUrl';
  import { ipcInvoke } from '$src/lib/ipc';
  import { toPlayableTrack } from '$src/state/player.svelte';
  import { settingsStore } from '$src/state/settings.svelte';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import ColorPickerDialog from '$src/ui/components/ColorPickerDialog.svelte';
  import Select from '$src/ui/components/Select.svelte';
  import Switch from '$src/ui/components/Switch.svelte';
  import WaveSlider from '$src/ui/components/WaveSlider.svelte';
  import { waveTooltip } from '$src/ui/components/tooltip';
  import { accentFromPalette, paletteFromPixels, type ArtworkPalette } from '$src/ui/theme/artworkPalette';
  import { hexToRgb, hslToHex, isLightBase, rgbToHsl } from '$src/ui/theme/tokens';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import { renderGif, renderImage, renderVideo, type ClipJob } from './shareCardExport';
  import {
    BACKGROUNDS,
    CardRenderer,
    FONTS,
    KARAOKE_STYLES,
    LAYOUTS,
    RATIOS,
    type CardStyle,
  } from './shareCardRenderer';
  import { cardLine, clipFor, cropRect, MAX_CLIP_MS, type ShareRequest } from './shareClip';

  interface Props {
    request: ShareRequest;
    onClose: () => void;
  }

  let { request, onClose }: Props = $props();

  type Mode = 'video' | 'gif' | 'image';
  type ColorSlot = 'textColor' | 'highlight' | 'from' | 'to';

  const MODES = [
    { id: 'video', label: 'Video' },
    { id: 'gif', label: 'GIF' },
    { id: 'image', label: 'Image' },
  ] as const;
  const ALIGNS = [
    { id: 'left', label: 'Left' },
    { id: 'center', label: 'Center' },
    { id: 'right', label: 'Right' },
  ] as const;
  const GRADIENTS = [
    { label: 'Sunset', from: '#FF7A59', to: '#9B1D5A' },
    { label: 'Ocean', from: '#2B7DE9', to: '#0B2F6B' },
    { label: 'Forest', from: '#2E9E6B', to: '#0C3B2E' },
    { label: 'Violet', from: '#8E5CF0', to: '#2E1A6B' },
    { label: 'Candy', from: '#FF5FA2', to: '#6A5CFF' },
    { label: 'Ember', from: '#F5A623', to: '#B3261E' },
    { label: 'Paper', from: '#FAF6EE', to: '#E6DFD0' },
    { label: 'Black', from: '#1E1E1E', to: '#000000' },
  ];
  const HIGHLIGHTS = ['#FFFFFF', '#FFE14D', '#7CFF9B', '#6FD3FF', '#FF7AC6', '#FF8A5C'];
  const INK = '#1C1B19';
  const STORE_KEY = 'lw_lyric_card';
  const MAX_IMAGE_LINES = 12;
  const MAX_ZOOM = 5;
  const MAX_OWN_PX = 3200;

  const DEFAULTS: CardStyle = {
    ratio: 'story',
    layout: 'classic',
    background: 'canvas',
    from: '', // empty: the cover's own colours
    to: '',
    blur: 18,
    dim: 38,
    grain: false,
    font: 'app',
    textScale: 100,
    align: 'left',
    uppercase: false,
    textColor: '#FFFFFF',
    highlight: '#FFFFFF',
    karaoke: 'fill',
    sub: 'none',
    showCover: true,
    showTitle: true,
    watermark: true,
  };

  function loadSaved(): { style: CardStyle; high: boolean; fps: number; sound: boolean; mode: Mode } {
    const base = { style: DEFAULTS, high: true, fps: 30, sound: true, mode: 'video' as Mode };
    try {
      const saved = JSON.parse(localStorage.getItem(STORE_KEY) ?? '{}');
      return { ...base, ...saved, style: { ...DEFAULTS, ...saved.style } };
    } catch {
      return base;
    }
  }

  // The studio is mounted per share: the song may move on while it is open.
  const { track, synced, offsetMs } = untrack(() => request);
  const lines = untrack(() => $state.snapshot(request.lines));
  const saved = loadSaved();

  let dialogEl = $state<HTMLDialogElement | null>(null);
  let previewEl = $state<HTMLCanvasElement | null>(null);
  let listEl = $state<HTMLDivElement | null>(null);
  let style = $state<CardStyle>(saved.style);
  let mode = $state<Mode>(synced ? saved.mode : 'image');
  let high = $state(saved.high);
  let fps = $state(saved.fps);
  let sound = $state(saved.sound);
  let selected = $state<number[]>(untrack(() => [...request.selected].sort((a, b) => a - b)));

  let cover = $state.raw<HTMLImageElement | null>(null);
  let palette = $state.raw<ArtworkPalette | null>(null);
  interface Motion {
    label: string;
    blob: Blob;
    video: HTMLVideoElement;
  }
  let motions = $state.raw<Motion[]>([]);
  let motionLabel = $state('');
  let findingMotion = $state(true);
  let fontsReady = $state(0);
  let picking = $state<ColorSlot | null>(null);

  let own = $state.raw<OwnImage | null>(kept?.image ?? null);
  let crop = $state<Crop>({ ...(kept?.crop ?? { x: 0.5, y: 0.5, zoom: 1 }) });
  let fileEl = $state<HTMLInputElement | null>(null);
  let cropImgEl = $state<HTMLImageElement | null>(null);

  let progress = $state<number | null>(null);
  let job: AbortController | null = null;
  let error = $state('');
  let savedPath = $state('');
  let copied = $state('');

  let isClip = $derived(mode !== 'image');
  let first = $derived(selected[0]);
  let last = $derived(selected[selected.length - 1]);
  let clip = $derived(clipFor(lines, first, last, offsetMs));
  let shownIndices = $derived(
    isClip
      ? Array.from({ length: clip.last - clip.first + 1 }, (_, i) => clip.first + i)
      : selected.slice(0, MAX_IMAGE_LINES)
  );
  let clipSeconds = $derived(Math.round((clip.endMs - clip.startMs) / 1000));
  let motion = $derived(motions.find((m) => m.label === motionLabel) ?? motions[0] ?? null);
  let hasRomanized = $derived(lines.some((l) => l.romanized));
  let hasTranslation = $derived(lines.some((l) => l.translation));
  let subOptions = $derived([
    { id: 'none', label: 'Off' } as const,
    ...(hasRomanized ? [{ id: 'romanized', label: 'Romanised' } as const] : []),
    ...(hasTranslation ? [{ id: 'translation', label: 'Translation' } as const] : []),
  ]);
  let coverAccent = $derived(palette ? accentFromPalette(palette) : null);
  let coverGradient = $derived.by(() => {
    const [h, s, l] = rgbToHsl(...hexToRgb(palette?.vibrant ?? '#5B4B8A'));
    return {
      label: 'Cover colours',
      from: hslToHex(h, Math.min(0.85, Math.max(0.3, s)), Math.min(0.42, Math.max(0.28, l))),
      to: hslToHex(h, Math.min(0.7, Math.max(0.25, s)), Math.min(0.18, Math.max(0.08, l * 0.35))),
    };
  });
  let shownStyle = $derived<CardStyle>({
    ...style,
    from: style.from || coverGradient.from,
    to: style.to || coverGradient.to,
  });
  let song = $derived({
    title: track.title,
    artist: track.artist,
    durationMs: track.durationSec * 1000,
    cover,
    image: own ? { source: own.source, crop: { ...crop } } : null,
    palette: palette
      ? [palette.vibrant, palette.primary, palette.light, palette.darkMuted]
      : ['#8E5CF0', '#2B7DE9', '#FF7A59', '#0B2F6B'],
  });
  let renderer = $derived.by(() => {
    void fontsReady;
    return new CardRenderer(song, shownStyle, shownIndices.map((i) => cardLine(lines, i)), isClip);
  });

  let cardRatio = $derived(renderer.width / renderer.height);
  let cropBox = $derived(own ? cropRect(own.source.width, own.source.height, cardRatio, crop) : null);

  $effect(() => {
    if (own) kept = { image: own, crop: { ...crop } };
  });

  $effect(() => {
    const value = JSON.stringify({ style, high, fps, sound, ...(synced ? { mode } : {}) });
    try {
      localStorage.setItem(STORE_KEY, value);
    } catch {
      // Storage full or blocked: the look just isn't remembered.
    }
  });

  // Any change makes the last result out of date.
  $effect(() => {
    void [renderer, mode, high, fps, sound];
    savedPath = '';
    error = '';
    copied = '';
  });

  $effect(() => {
    void clip;
    previewStart = performance.now();
  });
  let previewStart = 0;

  function backdropNow(): HTMLVideoElement | null {
    return style.background === 'canvas' && motion && motion.video.readyState >= 2 ? motion.video : null;
  }

  function imageSongMs(): number {
    return synced && selected.length ? lines[first].startMs + offsetMs : 0;
  }

  function loadImage(url: string): Promise<HTMLImageElement | null> {
    return new Promise((resolve) => {
      if (!url) return resolve(null);
      const img = new Image();
      img.crossOrigin = 'anonymous'; // without it the exported card would be unreadable
      // YouTube answers a missing size with a 120px placeholder.
      img.onload = () => resolve(img.naturalWidth > 120 ? img : null);
      img.onerror = () => resolve(null);
      img.src = url;
    });
  }

  async function loadCover(raw: string): Promise<boolean> {
    for (const url of [largerArtworkUrl(raw, 1200), ytimgSdUrl(raw), localArtworkUrl(raw)]) {
      const img = await loadImage(url);
      if (!img) continue;
      cover = img;
      try {
        const c = document.createElement('canvas');
        c.width = c.height = 48;
        const ctx = c.getContext('2d', { willReadFrequently: true })!;
        ctx.drawImage(img, 0, 0, 48, 48);
        palette = paletteFromPixels(ctx.getImageData(0, 0, 48, 48).data);
      } catch {
        // Keeps the default colours.
      }
      return true;
    }
    return false;
  }

  onMount(() => {
    dialogEl?.showModal();
    dialogEl?.focus(); // not the first button, which would open its tooltip
    const picked = listEl?.querySelector<HTMLElement>('[aria-pressed="true"]');
    if (listEl && picked) listEl.scrollTop = picked.offsetTop - 60;
    let alive = true;

    void loadCover(track.artworkUrl).then(async () => {
      const official = await ipcInvoke<{ artworkUrl?: string } | null>('artwork_resolve_track', {
        title: track.title,
        artist: track.artist,
        album: track.album || null,
        verified: true,
      });
      if (alive && official?.artworkUrl) await loadCover(official.artworkUrl);
    });
    void document.fonts.load('700 64px "Space Grotesk"').then(() => (fontsReady += 1), () => {});

    async function addMotion(label: string, url: string | null | undefined) {
      if (!url) return false;
      const bytes = await ipcInvoke<ArrayBuffer>('share_canvas_bytes', { url });
      if (!alive || !bytes) return false;
      const blob = new Blob([bytes], { type: 'video/mp4' });
      const video = document.createElement('video');
      video.muted = true;
      video.loop = true;
      video.playsInline = true;
      video.onerror = () => (motions = motions.filter((m) => m.video !== video));
      video.src = URL.createObjectURL(blob);
      void video.play().catch(() => {});
      motions = [...motions, { label, blob, video }];
      return true;
    }
    const { title, artist, album } = track;
    const lookups = track.isPodcast
      ? []
      : [
          settingsStore.spotifyCanvasEnabled
            ? ipcInvoke<{ clip?: { url: string } | null }>('spotify_canvas', {
                title,
                artist,
                album: album || null,
                durationMs: Math.round(track.durationSec * 1000),
              }).then((r) => addMotion('Spotify Canvas', r?.clip?.url))
            : null,
          ipcInvoke<{ url: string; fallbackUrl?: string | null }>('artwork_lookup_animated', {
            title,
            artist,
            album: album || '',
          }).then(async (r) => (await addMotion('Motion cover', r?.url)) || addMotion('Motion cover', r?.fallbackUrl)),
        ];
    void Promise.allSettled(lookups).then(() => (findingMotion = false));

    let raf = 0;
    let lastDraw = 0;
    const tick = (now: number) => {
      raf = requestAnimationFrame(tick);
      if (progress !== null || !previewEl || now - lastDraw < 15) return;
      lastDraw = now;
      const k = 960 / Math.max(renderer.width, renderer.height);
      const w = Math.round(renderer.width * k);
      const h = Math.round(renderer.height * k);
      if (previewEl.width !== w) previewEl.width = w;
      if (previewEl.height !== h) previewEl.height = h;
      const ctx = previewEl.getContext('2d');
      if (!ctx) return;
      const t = isClip ? clip.startMs + (Math.max(0, now - previewStart) % (clip.endMs - clip.startMs)) : null;
      renderer.draw(ctx, t, backdropNow(), t === null ? imageSongMs() : t + offsetMs);
    };
    raf = requestAnimationFrame(tick);

    return () => {
      alive = false;
      job?.abort();
      cancelAnimationFrame(raf);
      for (const { video } of motions) {
        video.onerror = null;
        video.pause();
        URL.revokeObjectURL(video.src);
        video.removeAttribute('src');
        video.load();
      }
    };
  });

  /** The first line of a new selection, while its last line is still to be clicked. */
  let anchor = $state<number | null>(null);
  let dragFrom: number | null = null;
  let dragTo = 0;
  let dragStartY = 0;
  let dragY = 0;
  let dragged = false;

  function pickRange(a: number, b: number) {
    const from = Math.min(a, b);
    selected = Array.from({ length: Math.abs(a - b) + 1 }, (_, n) => from + n).filter((n) => lines[n].text.trim());
  }

  /** One click starts a new selection, the next one ends it. Ctrl adds or removes one line of an image. */
  function pickLine(e: MouseEvent, i: number) {
    if (dragged && e.detail > 0) return; // the end of a drag; detail is 0 for the keyboard
    if (!isClip && (e.ctrlKey || e.metaKey)) {
      const next = selected.includes(i) ? selected.filter((n) => n !== i) : [...selected, i].sort((a, b) => a - b);
      if (next.length) selected = next;
      anchor = null;
      return;
    }
    pickRange(anchor ?? i, i);
    anchor = anchor === null ? i : null;
  }

  function startDrag(e: PointerEvent, i: number) {
    dragged = false;
    if (e.pointerType !== 'mouse' || e.button !== 0) return;
    dragFrom = dragTo = i;
    dragStartY = dragY = e.clientY;
    requestAnimationFrame(dragStep);
  }

  function moveDrag(e: PointerEvent) {
    dragY = e.clientY;
    if (e.buttons === 0) dragFrom = null; // let go outside the window
  }

  /** Picks up to the line beside the pointer, and scrolls the list while it is held at an edge. */
  function dragStep() {
    if (dragFrom === null || !listEl) return;
    requestAnimationFrame(dragStep);
    if (!dragged && Math.abs(dragY - dragStartY) < 6) return;
    const box = listEl.getBoundingClientRect();
    const past = Math.min(0, dragY - box.top - 20) + Math.max(0, dragY - box.bottom + 20);
    if (past) listEl.scrollTop += Math.sign(past) * Math.min(12, Math.ceil(Math.abs(past) / 5));
    const y = Math.max(box.top + 8, Math.min(box.bottom - 8, dragY));
    const row = document.elementFromPoint(box.left + box.width / 2, y)?.closest<HTMLElement>('[data-line]');
    const i = Number(row?.dataset.line ?? dragTo);
    if (i === dragTo) return;
    dragged = true;
    dragTo = i;
    anchor = null;
    pickRange(dragFrom, i);
  }

  function pickGradient(g: { from: string; to: string }) {
    style.from = g.from;
    style.to = g.to;
    const light = Boolean(g.from) && isLightBase(g.from);
    if (light !== (style.textColor === INK)) {
      style.textColor = light ? INK : '#FFFFFF';
      style.highlight = light ? '#B3261E' : '#FFFFFF';
    }
  }

  function pickBackground(id: CardStyle['background']) {
    style.background = id;
    // Dark ink is only for the light gradients.
    if (id !== 'gradient' && style.textColor === INK) {
      style.textColor = '#FFFFFF';
      style.highlight = '#FFFFFF';
    }
  }

  async function openOwnImage(e: Event) {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    input.value = ''; // so the same file can be picked again
    if (!file) return;
    const url = URL.createObjectURL(file);
    const img = new Image();
    img.src = url;
    try {
      await img.decode();
      const k = Math.min(1, MAX_OWN_PX / Math.max(img.naturalWidth, img.naturalHeight));
      const source = document.createElement('canvas');
      source.width = Math.round(img.naturalWidth * k);
      source.height = Math.round(img.naturalHeight * k);
      if (!source.width || !source.height) throw new Error('empty picture');
      source.getContext('2d')!.drawImage(img, 0, 0, source.width, source.height);
      if (own) URL.revokeObjectURL(own.url);
      own = { source, url };
      crop = { x: 0.5, y: 0.5, zoom: 1 };
      pickBackground('image');
    } catch {
      URL.revokeObjectURL(url);
      error = 'Could not open that picture';
    }
  }

  function chooseBackground(id: CardStyle['background']) {
    if (id === 'image' && !own) fileEl?.click();
    else pickBackground(id);
  }

  let grab: { px: number; py: number; box: ReturnType<typeof cropRect>; resize: boolean } | null = null;

  function startCrop(e: PointerEvent) {
    if (!cropBox || e.button !== 0) return;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    const resize = (e.target as HTMLElement).classList.contains('share-crop-handle');
    grab = { px: e.clientX, py: e.clientY, box: cropBox, resize };
  }

  function placeCrop(x: number, y: number, w: number) {
    if (!own) return;
    const { width, height } = own.source;
    const full = Math.min(width, height * cardRatio);
    const zoom = Math.max(1, Math.min(MAX_ZOOM, full / w));
    // Back from the clamped box, so the box never sticks after being pushed past an edge.
    const r = cropRect(width, height, cardRatio, { x: (x + w / 2) / width, y: (y + w / cardRatio / 2) / height, zoom });
    crop = { x: (r.x + r.w / 2) / width, y: (r.y + r.h / 2) / height, zoom };
  }

  function moveCrop(e: PointerEvent) {
    if (!grab || !own || !cropImgEl) return;
    const { box } = grab;
    const perPx = own.source.width / cropImgEl.clientWidth;
    const dx = (e.clientX - grab.px) * perPx;
    const dy = (e.clientY - grab.py) * perPx;
    if (!grab.resize) return placeCrop(box.x + dx, box.y + dy, box.w);
    // The top left corner stays where it is.
    const room = Math.min(own.source.width - box.x, (own.source.height - box.y) * cardRatio);
    const least = Math.min(own.source.width, own.source.height * cardRatio) / MAX_ZOOM;
    placeCrop(box.x, box.y, Math.max(least, Math.min(room, box.w + Math.max(dx, dy * cardRatio))));
  }

  function nudgeCrop(e: KeyboardEvent) {
    const dx = Number(e.key === 'ArrowRight') - Number(e.key === 'ArrowLeft');
    const dy = Number(e.key === 'ArrowDown') - Number(e.key === 'ArrowUp');
    if (!cropBox || (!dx && !dy)) return;
    e.preventDefault();
    const step = cropBox.w * 0.05;
    placeCrop(cropBox.x + dx * step, cropBox.y + dy * step, cropBox.w);
  }

  function surprise() {
    const any = <T,>(list: readonly T[]): T => list[Math.floor(Math.random() * list.length)];
    pickBackground(any(BACKGROUNDS.filter((b) => b.id !== 'image' || own)).id);
    if (style.background === 'gradient') pickGradient(any(GRADIENTS));
    else style.highlight = any([...HIGHLIGHTS, coverAccent ?? '#FFFFFF']);
    style.layout = any(LAYOUTS).id;
    style.font = any(FONTS).id;
    style.karaoke = any(KARAOKE_STYLES).id;
    style.align = any(ALIGNS).id;
  }

  function applyColor(hex: string) {
    if (picking === 'from' || picking === 'to') {
      // Both ends become custom together, or the other one would keep following the cover.
      const { from, to } = shownStyle;
      style.from = from;
      style.to = to;
    }
    if (picking) style[picking] = hex;
    picking = null;
  }

  function freezeBackdrop(): HTMLCanvasElement | null {
    const video = backdropNow();
    if (!video) return null;
    const c = document.createElement('canvas');
    c.width = video.videoWidth;
    c.height = video.videoHeight;
    c.getContext('2d')?.drawImage(video, 0, 0);
    return c;
  }

  function showFrame(done: number, frame: HTMLCanvasElement) {
    progress = done;
    const ctx = previewEl?.getContext('2d');
    if (!previewEl || !ctx) return;
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.drawImage(frame, 0, 0, previewEl.width, previewEl.height);
  }

  async function render(signal: AbortSignal): Promise<Blob> {
    if (!isClip) return renderImage(renderer, backdropNow(), imageSongMs(), high);
    const useMotion = style.background === 'canvas' && motion;
    const work: ClipJob = {
      renderer,
      clip,
      offsetMs,
      motion: useMotion ? useMotion.blob : null,
      still: freezeBackdrop(),
      high,
      signal,
      onProgress: showFrame,
    };
    if (mode === 'gif') return renderGif(work);
    let pcm: ArrayBuffer | null = null;
    if (sound) {
      pcm = await invoke<ArrayBuffer>('share_clip_audio', {
        track: toPlayableTrack(track),
        startMs: clip.startMs + offsetMs,
        endMs: clip.endMs + offsetMs,
      }).catch((e) => {
        throw new Error(`${e}. Turn off song audio to save without sound.`);
      });
      signal.throwIfAborted();
    }
    return renderVideo(work, fps, pcm);
  }

  async function run(finish: (blob: Blob) => Promise<void>) {
    if (progress !== null) return;
    const controller = (job = new AbortController());
    progress = 0;
    error = savedPath = copied = '';
    try {
      const blob = await render(controller.signal);
      controller.signal.throwIfAborted();
      await finish(blob);
    } catch (e) {
      if (!controller.signal.aborted) error = e instanceof Error ? e.message : String(e);
    } finally {
      progress = null;
      previewStart = performance.now();
      if (job === controller) job = null;
    }
  }

  const save = () =>
    run(async (blob) => {
      const ext = mode === 'video' ? 'mp4' : mode === 'gif' ? 'gif' : 'png';
      savedPath = await invoke<string>('share_save_file', new Uint8Array(await blob.arrayBuffer()), {
        headers: { 'x-file-name': encodeURIComponent(`${track.artist} - ${track.title}.${ext}`) },
      });
    });

  const copyImage = () =>
    run(async (blob) => {
      await navigator.clipboard.write([new ClipboardItem({ 'image/png': blob })]);
      copied = 'Image copied';
    });

  async function copyText() {
    const quote = shownIndices.map((i) => lines[i].text.trim()).join('\n');
    try {
      await navigator.clipboard.writeText(`"${quote}" — ${track.artist} (${track.title})`);
      copied = 'Lyrics copied';
    } catch {
      error = 'Could not copy to clipboard';
    }
  }
</script>

{#snippet chips(label: string, options: ReadonlyArray<{ id: string; label: string }>, value: string, pick: (id: never) => void)}
  <div class="share-row">
    <span class="share-label">{label}</span>
    <div role="radiogroup" aria-label={label} class="flex flex-wrap gap-1">
      {#each options as o (o.id)}
        <button
          type="button"
          role="radio"
          aria-checked={o.id === value}
          class="share-chip"
          onclick={() => pick(o.id as never)}>{o.label}</button
        >
      {/each}
    </div>
  </div>
{/snippet}

{#snippet slider(label: string, value: number, min: number, max: number, set: (v: number) => void)}
  <div class="share-row">
    <span class="share-label">{label}</span>
    <div class="flex min-w-0 flex-1 items-center gap-3">
      <WaveSlider {label} {value} {min} {max} valuetext={`${value}%`} oninput={set} />
      <span class="w-9 shrink-0 text-right text-[12px] tabular-nums text-[var(--lw-text-tertiary)]">{value}%</span>
    </div>
  </div>
{/snippet}

{#snippet toggle(label: string, value: boolean, set: (v: boolean) => void)}
  <div class="flex items-center justify-between gap-2 py-1">
    <span class="text-[13px] text-[var(--lw-text-secondary)]">{label}</span>
    <Switch {label} checked={value} onchange={set} />
  </div>
{/snippet}

{#snippet swatch(label: string, background: string, active: boolean, pick: () => void)}
  <button
    type="button"
    aria-label={label}
    aria-pressed={active}
    use:waveTooltip={label}
    onclick={pick}
    class="share-swatch"
    style:background
  ></button>
{/snippet}

{#snippet customColor(label: string, slot: ColorSlot)}
  <button
    type="button"
    aria-label={label}
    use:waveTooltip={label}
    onclick={() => (picking = slot)}
    class="share-swatch flex items-center justify-center"
    style:background={shownStyle[slot]}
  >
    <WaveIcon name="edit" size={11} class={isLightBase(shownStyle[slot]) ? 'text-black' : 'text-white'} />
  </button>
{/snippet}

<svelte:window
  onpointermove={moveDrag}
  onpointerup={() => (dragFrom = null)}
  onpointercancel={() => (dragFrom = null)}
/>

<dialog
  bind:this={dialogEl}
  tabindex="-1"
  closedby={progress === null ? 'any' : 'none'}
  use:dismissDialogOnBackdrop={() => progress === null && onClose()}
  onclose={(e) => e.target === dialogEl && onClose()}
  aria-labelledby="share-lyric-title"
  class="w-[min(1040px,calc(100vw-32px))] !max-w-none outline-none text-[var(--lw-text-primary)]"
>
  <div class="share-studio">
    <!-- Preview -->
    <div class="share-preview">
      <canvas
        bind:this={previewEl}
        aria-label="Card preview"
        class="max-h-full min-h-0 max-w-full rounded-[12px] object-contain shadow-[var(--lw-shadow-flyout)]"
      ></canvas>
    </div>

    <!-- Controls -->
    <div class="flex min-h-0 min-w-0 flex-col">
      <div class="flex items-center justify-between gap-3 px-5 pt-5 pb-3">
        <h2 id="share-lyric-title" class="text-[18px] font-semibold">Share lyrics</h2>
        <div class="flex items-center gap-1">
          <button type="button" class="share-icon" aria-label="Surprise me" use:waveTooltip={'Surprise me'} onclick={surprise}>
            <WaveIcon name="sparkles" size={15} />
          </button>
          <button
            type="button"
            class="share-icon"
            aria-label="Reset the look"
            use:waveTooltip={'Reset the look'}
            onclick={() => (style = { ...DEFAULTS })}
          >
            <WaveIcon name="reset" size={15} />
          </button>
          <button type="button" class="share-icon" aria-label="Close" use:waveTooltip={'Close'} onclick={onClose}>
            <WaveIcon name="close" size={15} />
          </button>
        </div>
      </div>

      <div class="lw-scroll min-h-0 flex-1 overflow-y-auto px-5 pb-4" inert={progress !== null}>
        {@render chips('Share as', synced ? MODES : MODES.slice(2), mode, (id: Mode) => (mode = id))}
        {#if !synced}
          <p class="share-hint">These lyrics have no timing, so only an image is possible.</p>
        {/if}
        {@render chips('Size', RATIOS, style.ratio, (id: CardStyle['ratio']) => (style.ratio = id))}
        {@render chips('Layout', LAYOUTS, style.layout, (id: CardStyle['layout']) => (style.layout = id))}

        <h3 class="share-heading">Lines</h3>
        <p class="share-hint !mt-0 mb-2" aria-live="polite">
          {#if anchor !== null}
            Now click the last line.
          {:else if !isClip}
            {shownIndices.length} of up to {MAX_IMAGE_LINES} lines. Click the first line, then the last, or drag. Ctrl+click
            adds or removes one line.
          {:else if clip.last < last}
            {clipSeconds} s. Clips stop at {MAX_CLIP_MS / 1000} s, so {last - clip.last === 1
              ? 'the last line is'
              : `the last ${last - clip.last} lines are`} left out.
          {:else}
            {clipSeconds} s of up to {MAX_CLIP_MS / 1000} s. Click the first line, then the last, or drag.
          {/if}
        </p>
        <div bind:this={listEl} class="lw-scroll share-lines">
          {#each lines as line, i (i)}
            {#if line.text.trim()}
              {@const on = shownIndices.includes(i)}
              <button
                type="button"
                aria-pressed={on}
                class="share-line"
                data-line={i}
                onpointerdown={(e) => startDrag(e, i)}
                onclick={(e) => pickLine(e, i)}>{line.text}</button
              >
            {/if}
          {/each}
        </div>

        <h3 class="share-heading">Background</h3>
        {@render chips('Type', BACKGROUNDS, style.background, chooseBackground)}
        <input bind:this={fileEl} type="file" accept="image/*" class="hidden" onchange={(e) => void openOwnImage(e)} />
        {#if style.background === 'canvas'}
          {#if motions.length > 1}
            {@render chips(
              'Canvas',
              motions.map((m) => ({ id: m.label, label: m.label })),
              motion?.label ?? '',
              (id: string) => (motionLabel = id)
            )}
          {:else if motions.length === 0}
            <p class="share-hint">{findingMotion ? 'Looking for a Canvas…' : 'This song has no Canvas, so the cover is used.'}</p>
          {/if}
        {:else if style.background === 'gradient'}
          <div class="share-row">
            <span class="share-label">Colours</span>
            <div class="flex flex-wrap items-center gap-2">
              {@render swatch(
                coverGradient.label,
                `linear-gradient(135deg, ${coverGradient.from}, ${coverGradient.to})`,
                !style.from,
                () => pickGradient({ from: '', to: '' })
              )}
              {#each GRADIENTS as g (g.label)}
                {@render swatch(
                  g.label,
                  `linear-gradient(135deg, ${g.from}, ${g.to})`,
                  style.from === g.from && style.to === g.to,
                  () => pickGradient(g)
                )}
              {/each}
              {@render customColor('Pick the first colour', 'from')}
              {@render customColor('Pick the second colour', 'to')}
            </div>
          </div>
        {/if}
        {#if style.background === 'image'}
          {#if own && cropBox}
            <p class="share-hint mb-2">Drag the box to choose the part that shows. Pull its corner to resize it.</p>
            <div class="share-crop">
              <img bind:this={cropImgEl} src={own.url} alt="" draggable="false" />
              <button
                type="button"
                class="share-crop-box"
                aria-label="Part of the picture that shows. Move it with the arrow keys."
                style:left="{(cropBox.x / own.source.width) * 100}%"
                style:top="{(cropBox.y / own.source.height) * 100}%"
                style:width="{(cropBox.w / own.source.width) * 100}%"
                style:height="{(cropBox.h / own.source.height) * 100}%"
                onpointerdown={startCrop}
                onpointermove={moveCrop}
                onlostpointercapture={() => (grab = null)}
                onkeydown={nudgeCrop}
              >
                <span class="share-crop-handle"></span>
              </button>
            </div>
            {@render slider('Zoom', Math.round(crop.zoom * 100), 100, MAX_ZOOM * 100, (v) => (crop.zoom = v / 100))}
          {:else}
            <p class="share-hint">No picture chosen, so the cover is used.</p>
          {/if}
          <div class="mt-1 mb-2">
            <Buttons variant="secondary" size="sm" onclick={() => fileEl?.click()}>
              {own ? 'Change picture' : 'Choose picture'}
            </Buttons>
          </div>
        {/if}
        {#if style.background !== 'aurora' && style.background !== 'gradient'}
          {@render slider('Blur', style.blur, 0, 100, (v) => (style.blur = v))}
        {/if}
        {@render slider('Darken', style.dim, 0, 100, (v) => (style.dim = v))}

        <h3 class="share-heading">Text</h3>
        {#if isClip}
          {@render chips('Karaoke', KARAOKE_STYLES, style.karaoke, (id: CardStyle['karaoke']) => (style.karaoke = id))}
        {/if}
        <div class="share-row">
          <span class="share-label">Font</span>
          <Select
            label="Font"
            value={style.font}
            options={FONTS.map((f) => ({ value: f.id as string, label: f.label, fontFamily: f.stack }))}
            onchange={(id) => (style.font = id as CardStyle['font'])}
          />
        </div>
        {@render slider('Text size', style.textScale, 50, 170, (v) => (style.textScale = v))}
        {@render chips('Align', ALIGNS, style.align, (id: CardStyle['align']) => (style.align = id))}
        {#if isClip}
          <div class="share-row">
            <span class="share-label">Sung words</span>
            <div class="flex flex-wrap items-center gap-2">
              {#each coverAccent ? [...HIGHLIGHTS, coverAccent] : HIGHLIGHTS as c (c)}
                {@render swatch(c === coverAccent ? 'From the cover' : c, c, style.highlight === c, () => (style.highlight = c))}
              {/each}
              {@render customColor('Pick a colour', 'highlight')}
            </div>
          </div>
        {/if}
        <div class="share-row">
          <span class="share-label">Text colour</span>
          <div class="flex flex-wrap items-center gap-2">
            {#each ['#FFFFFF', INK] as c (c)}
              {@render swatch(c === INK ? 'Dark' : 'White', c, style.textColor === c, () => (style.textColor = c))}
            {/each}
            {@render customColor('Pick a colour', 'textColor')}
          </div>
        </div>
        {#if subOptions.length > 1}
          {@render chips('Second line', subOptions, style.sub, (id: CardStyle['sub']) => (style.sub = id))}
        {/if}

        <h3 class="share-heading">Details</h3>
        <div class="grid grid-cols-2 gap-x-6">
          {@render toggle('Cover art', style.showCover, (v) => (style.showCover = v))}
          {@render toggle('Song name', style.showTitle, (v) => (style.showTitle = v))}
          {@render toggle('Capital letters', style.uppercase, (v) => (style.uppercase = v))}
          {@render toggle('Film grain', style.grain, (v) => (style.grain = v))}
          {@render toggle('LastWave mark', style.watermark, (v) => (style.watermark = v))}
          {@render toggle('High quality', high, (v) => (high = v))}
          {#if mode === 'video'}
            {@render toggle('Song audio', sound, (v) => (sound = v))}
            {@render toggle('60 fps', fps === 60, (v) => (fps = v ? 60 : 30))}
          {/if}
        </div>
      </div>

      <div class="border-t border-[var(--lw-divider)] px-5 py-3.5">
        <div class="mb-2 min-h-[18px] text-[12.5px]" role="status">
          {#if progress !== null}
            <div class="h-1.5 overflow-hidden rounded-full bg-[var(--lw-outline)]">
              <div class="h-full rounded-full bg-[var(--lw-accent)]" style:width="{Math.round(progress * 100)}%"></div>
            </div>
          {:else if error}
            <span class="text-[var(--lw-danger)]">{error}</span>
          {:else if savedPath}
            Saved to Downloads.
            <button
              type="button"
              class="cursor-pointer font-semibold text-[var(--lw-accent-ink)] hover:underline"
              onclick={() => void revealItemInDir(savedPath).catch(() => (error = 'Could not open the folder'))}
              >Show in folder</button
            >
          {:else if copied}
            {copied}
          {:else if mode === 'gif'}
            <span class="text-[var(--lw-text-tertiary)]">GIFs have no sound, and long ones get big.</span>
          {/if}
        </div>
        <div class="flex items-center justify-between gap-2">
          <div class="flex items-center gap-1">
            <Buttons variant="ghost" size="sm" disabled={progress !== null} onclick={() => void copyText()}>Copy text</Buttons>
            {#if !isClip}
              <Buttons variant="ghost" size="sm" disabled={progress !== null} onclick={() => void copyImage()}>Copy image</Buttons>
            {/if}
          </div>
          {#if progress !== null}
            <Buttons variant="secondary" size="sm" onclick={() => job?.abort()}>Stop ({Math.round(progress * 100)}%)</Buttons>
          {:else}
            <Buttons variant="primary" size="sm" onclick={() => void save()}>
              Save {mode === 'video' ? 'video' : mode === 'gif' ? 'GIF' : 'image'}
            </Buttons>
          {/if}
        </div>
      </div>
    </div>
  </div>
</dialog>

{#if picking}
  <ColorPickerDialog
    open
    title="Pick a colour"
    initialColor={shownStyle[picking]}
    onClose={() => (picking = null)}
    onApply={applyColor}
  />
{/if}

<style>
  .share-studio {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 480px);
    height: min(760px, calc(100vh - 50px));
  }
  .share-preview {
    display: flex;
    min-width: 0;
    min-height: 0;
    align-items: center;
    justify-content: center;
    padding: 24px;
    background: color-mix(in srgb, var(--lw-text-primary) 5%, transparent);
  }
  @media (max-width: 860px) {
    .share-studio {
      grid-template-columns: minmax(0, 1fr);
      grid-template-rows: 38% minmax(0, 1fr);
    }
    .share-preview {
      padding: 14px;
    }
  }
  .share-heading {
    margin: 18px 0 6px;
    font-size: 13px;
    font-weight: 600;
  }
  .share-row {
    display: flex;
    min-height: 36px;
    align-items: center;
    gap: 12px;
    padding-block: 4px;
  }
  .share-label {
    width: 84px;
    flex: none;
    font-size: 13px;
    color: var(--lw-text-secondary);
  }
  .share-hint {
    margin-top: 4px;
    font-size: 12px;
    color: var(--lw-text-tertiary);
  }
  .share-chip {
    cursor: pointer;
    border: 1px solid var(--lw-outline-soft);
    border-radius: 999px;
    padding: 5px 11px;
    font-size: 12.5px;
    color: var(--lw-text-secondary);
  }
  .share-chip:hover {
    background: var(--lw-wash-hover);
    color: var(--lw-text-primary);
  }
  .share-chip[aria-checked='true'] {
    border-color: transparent;
    background: var(--lw-accent);
    color: var(--lw-on-accent);
    font-weight: 600;
  }
  .share-swatch {
    width: 26px;
    height: 26px;
    cursor: pointer;
    border: 1px solid rgba(128, 128, 128, 0.4);
    border-radius: 999px;
  }
  .share-swatch[aria-pressed='true'] {
    outline: 2px solid var(--lw-accent);
    outline-offset: 2px;
  }
  .share-icon {
    display: flex;
    width: 30px;
    height: 30px;
    cursor: pointer;
    align-items: center;
    justify-content: center;
    border-radius: 8px;
    color: var(--lw-text-secondary);
  }
  .share-icon:hover {
    background: var(--lw-wash-hover);
    color: var(--lw-text-primary);
  }
  .share-crop {
    position: relative;
    width: fit-content;
    margin-inline: auto;
    overflow: hidden;
    border-radius: 8px;
    user-select: none;
  }
  .share-crop img {
    display: block;
    max-width: 100%;
    max-height: 240px;
  }
  .share-crop-box {
    position: absolute;
    cursor: move;
    touch-action: none;
    border: 2px solid #fff;
    box-shadow: 0 0 0 9999px rgba(0, 0, 0, 0.55);
  }
  .share-crop-box:focus-visible {
    border-color: var(--lw-accent);
  }
  .share-crop-handle {
    position: absolute;
    right: 0;
    bottom: 0;
    width: 18px;
    height: 18px;
    cursor: nwse-resize;
    border-top-left-radius: 6px;
    background: #fff;
  }
  .share-lines {
    position: relative;
    max-height: 190px;
    overflow-y: auto;
    border: 1px solid var(--lw-outline-soft);
    border-radius: 10px;
    padding: 4px;
  }
  .share-line {
    display: block;
    width: 100%;
    cursor: pointer;
    border-radius: 6px;
    padding: 5px 9px;
    text-align: start;
    font-size: 13px;
    color: var(--lw-text-tertiary);
  }
  .share-line:hover {
    background: var(--lw-wash-hover);
  }
  .share-line[aria-pressed='true'] {
    background: var(--lw-accent-subtle);
    color: var(--lw-text-primary);
    font-weight: 500;
  }
  .share-chip:focus-visible,
  .share-swatch:focus-visible,
  .share-icon:focus-visible,
  .share-line:focus-visible {
    outline: 2px solid var(--lw-focus-ring);
    outline-offset: 2px;
  }
</style>
