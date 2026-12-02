<script lang="ts">
  import { clampSubmenu, dismissFlyout } from '$src/app/accessibility';
  import {
    featuresStore,
    LYRICS_ANIMATION_OPTIONS,
    LYRICS_PROVIDERS,
    LYRICS_TEXT_SCALES,
    LYRICS_TRANSLATION_OPTIONS,
    lyricsSourceToProviderId,
  } from '$src/state/features.svelte';
  import { playerStore } from '$src/state/player.svelte';
  import { musicVideoStore } from '$src/state/musicVideo.svelte';
  import { settingsStore, VIDEO_QUALITY_OPTIONS } from '$src/state/settings.svelte';
  import { formatVideoQualityLabel } from '$src/state/videoQuality';
  import { waveTooltip } from '$src/ui/components/tooltip';
  import LyricsShareCard from '$src/ui/lyrics/LyricsShareCard.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';
  import { immersiveState } from './immersive.svelte';
  import { NOW_PLAYING_STYLES } from './nowPlayingStyle';

  interface Props {
    showAmbientToggle?: boolean;
    ambientEnabled?: boolean;
    onToggleAmbient?: () => void;
    lyricsVisible?: boolean;
    onToggleLyrics?: () => void;
    focusMode?: boolean;
    onToggleFocus?: () => void;
  }

  let {
    showAmbientToggle = true,
    ambientEnabled = true,
    onToggleAmbient,
    lyricsVisible = true,
    onToggleLyrics,
    focusMode = false,
    onToggleFocus,
  }: Props = $props();

  type SubmenuKey = 'source' | 'romanisation' | 'translation' | 'textSize' | 'animation' | 'videoQuality' | null;

  let open = $state(false);
  let activeSubmenu = $state<SubmenuKey>(null);
  let hoverTimer: ReturnType<typeof setTimeout> | null = null;
  let closeSubTimer: ReturnType<typeof setTimeout> | null = null;

  let track = $derived(playerStore.currentTrack);
  let offsetMs = $derived(track ? featuresStore.getLyricsOffset(track.id) : 0);

  let resolvedSource = $derived(
    track ? featuresStore.lyricsByTrack[track.id]?.provider || '' : ''
  );
  let effectiveProviderId = $derived(
    (resolvedSource ? lyricsSourceToProviderId(resolvedSource) : null) ??
      featuresStore.getEffectiveProviderId(track?.id)
  );
  let providerLabel = $derived(
    resolvedSource ||
      (LYRICS_PROVIDERS.find((p) => p.id === effectiveProviderId)?.label ?? 'Auto')
  );
  let shareLines = $state<string[] | null>(null);
  let translationLabel = $derived(
    LYRICS_TRANSLATION_OPTIONS.find((t) => t.id === featuresStore.lyricsTranslationLang)?.label ?? 'Off'
  );
  let textScaleLabel = $derived(
    LYRICS_TEXT_SCALES.reduce((best, cur) =>
      Math.abs(cur.scale - featuresStore.lyricsFontScale) < Math.abs(best.scale - featuresStore.lyricsFontScale)
        ? cur
        : best
    ).label
  );
  let animationLabel = $derived(
    LYRICS_ANIMATION_OPTIONS.find((a) => a.id === featuresStore.lyricsAnimation)?.label ?? 'Apple Fluid'
  );

  function clearTimers() {
    if (hoverTimer) {
      clearTimeout(hoverTimer);
      hoverTimer = null;
    }
    if (closeSubTimer) {
      clearTimeout(closeSubTimer);
      closeSubTimer = null;
    }
  }

  function hoverSubmenu(key: Exclude<SubmenuKey, null>) {
    if (closeSubTimer) {
      clearTimeout(closeSubTimer);
      closeSubTimer = null;
    }
    if (activeSubmenu === key) return;
    if (hoverTimer) clearTimeout(hoverTimer);
    hoverTimer = setTimeout(() => {
      activeSubmenu = key;
    }, activeSubmenu !== null ? 300 : 180);
  }

  function openSubmenuNow(key: Exclude<SubmenuKey, null>) {
    clearTimers();
    activeSubmenu = activeSubmenu === key ? null : key;
  }

  function scheduleCloseSubmenu() {
    if (hoverTimer) {
      clearTimeout(hoverTimer);
      hoverTimer = null;
    }
    if (!activeSubmenu) return;
    if (closeSubTimer) clearTimeout(closeSubTimer);
    closeSubTimer = setTimeout(() => {
      activeSubmenu = null;
    }, 340);
  }

  function toggleMenu() {
    open = !open;
    if (!open) {
      clearTimers();
      activeSubmenu = null;
    }
    immersiveState.setMenuOpen(open);
  }

  function closeMenu() {
    clearTimers();
    open = false;
    activeSubmenu = null;
    immersiveState.setMenuOpen(false);
  }

  function formatOffset(ms: number): string {
    if (ms === 0) return '0.0s';
    const sign = ms > 0 ? '+' : '-';
    return `${sign}${(Math.abs(ms) / 1000).toFixed(1)}s`;
  }

  function selectStyle(styleId: (typeof NOW_PLAYING_STYLES)[number]['id']) {
    settingsStore.nowPlayingStyle = styleId;
    settingsStore.saveStringPref('lw_now_playing_style', styleId);
  }

  function changeProvider(providerId: string | null) {
    if (track) {
      featuresStore.selectTrackLyricsProvider(track, providerId);
    } else if (providerId !== null) {
      featuresStore.setDefaultLyricsProvider(providerId);
    }
    closeMenu();
  }

  function openShareSongCard() {
    if (!track) return;
    const doc = featuresStore.getLyrics(track.id);
    if (!doc || doc.lines.length === 0) return;
    shareLines = doc.lines.slice(0, 8).map((l) => l.text).filter(Boolean);
    closeMenu();
  }
</script>

<div class="flex items-center gap-1.5" onmousedown={(e) => { if ((e.target as HTMLElement | null)?.closest('button')) e.preventDefault(); }}>
  {#if musicVideoStore.hasVideo}
    <button
      type="button"
      onclick={() => musicVideoStore.toggleVideo()}
      aria-pressed={musicVideoStore.enabled}
      use:waveTooltip={musicVideoStore.enabled ? 'Switch to cover art' : 'Watch music video'}
      aria-label={musicVideoStore.enabled ? 'Switch to cover art' : 'Watch music video'}
      class="np-quick-btn"
      data-active={musicVideoStore.enabled}
    >
      <WaveIcon name="video" size={15} />
    </button>
  {/if}
  <button
    type="button"
    onclick={() => immersiveState.toggleImmersive()}
    aria-pressed={immersiveState.isImmersive}
    use:waveTooltip={immersiveState.isImmersive ? 'Exit fullscreen (F11)' : 'Fullscreen (F11)'}
    aria-label={immersiveState.isImmersive ? 'Exit fullscreen' : 'Fullscreen'}
    class="np-quick-btn mr-0.5"
    data-active={immersiveState.isImmersive}
  >
    <WaveIcon name={immersiveState.isImmersive ? 'miniContract' : 'expand'} size={15} />
  </button>

  <div class="relative" use:dismissFlyout={{ open, close: closeMenu }}>
    <button
      type="button"
      onclick={toggleMenu}
      class="np-more-btn"
      use:waveTooltip={'More options'}
      aria-label="More options"
      aria-expanded={open}
      aria-controls="lw-now-playing-options"
    >
      <WaveIcon name="more" size={15} />
    </button>

    <div
      id="lw-now-playing-options"
      data-open={open}
      inert={!open}
      class="lw-popover lw-has-cascade now-playing-flyout absolute top-9 right-0 z-40 w-[300px]"
    >
      <!-- 1. Timing Offset Row (stays open while tapping) -->
      {#if track}
        <div
          role="presentation"
          onpointerenter={scheduleCloseSubmenu}
          class="flex items-center justify-between gap-2 px-3 pt-1 pb-1"
        >
          <div>
            <div class="text-[13px] font-semibold text-[var(--lw-text-primary)]">Lyrics offset</div>
          </div>
          <div class="flex items-center gap-0.5 rounded-[10px] border border-white/12 bg-white/8 p-[3px] tabular-nums">
            <button
              type="button"
              onclick={() => featuresStore.adjustLyricsOffset(track.id, -500)}
              class="flex h-8 w-8 cursor-pointer items-center justify-center rounded-[7px] text-[var(--lw-text-secondary)] hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-text-primary)]"
              use:waveTooltip={'-0.5s'}
            ><WaveIcon name="remove" size={11} /></button>
            <span class="min-w-[42px] text-center text-[12px] font-semibold {offsetMs !== 0 ? 'text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-primary)]'}">
              {formatOffset(offsetMs)}
            </span>
            <button
              type="button"
              onclick={() => featuresStore.adjustLyricsOffset(track.id, 500)}
              class="flex h-8 w-8 cursor-pointer items-center justify-center rounded-[7px] text-[var(--lw-text-secondary)] hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-text-primary)]"
              use:waveTooltip={'+0.5s'}
            ><WaveIcon name="plus" size={11} /></button>
            {#if offsetMs !== 0}
              <button
                type="button"
                onclick={() => featuresStore.resetLyricsOffset(track.id)}
                class="flex h-6 w-6 cursor-pointer items-center justify-center rounded-[7px] text-[var(--lw-text-secondary)] hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-text-primary)]"
                use:waveTooltip={'Reset to 0.0s'}
              >
                <WaveIcon name="clear" size={11} />
              </button>
            {/if}
          </div>
        </div>
        <div class="lw-menu-sep"></div>
      {/if}

      <!-- 2. Cascading Second-Panel Submenus (matches _CascadingSubmenuRow in now_playing_overflow_menu.dart) -->
      <!-- Lyrics source -->
      <div
        role="presentation"
        class="relative"
        onpointerenter={() => hoverSubmenu('source')}
        onpointerleave={scheduleCloseSubmenu}
      >
        <button
          type="button"
          data-highlighted={activeSubmenu === 'source'}
          onclick={() => openSubmenuNow('source')}
          class="lw-menu-row"
        >
          <WaveIcon name="lyrics" size={15} class={effectiveProviderId !== 'auto' ? 'text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-secondary)]'} />
          <span class="min-w-0 flex-1 truncate font-medium">Lyrics source</span>
          <span class="max-w-[116px] truncate text-[12px] {effectiveProviderId !== 'auto' ? 'font-semibold text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-tertiary)]'}">{providerLabel}</span>
          <WaveIcon name="chevronRight" size={12} class="text-[var(--lw-text-tertiary)]" />
        </button>

        {#if activeSubmenu === 'source'}
          <div
            role="menu"
            tabindex="-1"
            use:clampSubmenu
            onpointerenter={clearTimers}
            onpointerleave={scheduleCloseSubmenu}
            class="absolute top-[-4px] right-full z-50 w-[240px] pr-2.5"
          >
            <div class="now-playing-flyout">
              <div class="flyout-scroll max-h-[352px] overflow-y-auto">
                {#each LYRICS_PROVIDERS as p (p.id)}
                  {@const active = effectiveProviderId === p.id}
                  <button
                    type="button"
                    onclick={() => changeProvider(p.id)}
                    class="lw-menu-row"
                  >
                    <span class="flex w-[13px] shrink-0 items-center justify-center text-[var(--lw-accent-ink)]">
                      {#if active}<WaveIcon name="check" size={12} />{/if}
                    </span>
                    <span class="min-w-0 flex-1 truncate">{p.label}</span>
                  </button>
                {/each}
                <div class="lw-menu-sep"></div>
                <button
                  type="button"
                  onclick={() => changeProvider(null)}
                  class="lw-menu-row"
                >
                  <WaveIcon name="refresh" size={13} />
                  <span class="min-w-0 flex-1 truncate">Try another source</span>
                </button>
              </div>
            </div>
          </div>
        {/if}
      </div>

      <!-- Romanisation -->
      <div
        role="presentation"
        class="relative"
        onpointerenter={() => hoverSubmenu('romanisation')}
        onpointerleave={scheduleCloseSubmenu}
      >
        <button
          type="button"
          data-highlighted={activeSubmenu === 'romanisation'}
          onclick={() => openSubmenuNow('romanisation')}
          class="lw-menu-row"
        >
          <WaveIcon name="readingMode" size={15} class={featuresStore.showRomanized ? 'text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-secondary)]'} />
          <span class="min-w-0 flex-1 truncate font-medium">Romanisation</span>
          <span class="text-[12px] {featuresStore.showRomanized ? 'font-semibold text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-tertiary)]'}">{featuresStore.showRomanized ? 'On' : 'Off'}</span>
          <WaveIcon name="chevronRight" size={12} class="text-[var(--lw-text-tertiary)]" />
        </button>

        {#if activeSubmenu === 'romanisation'}
          <div
            role="menu"
            tabindex="-1"
            use:clampSubmenu
            onpointerenter={clearTimers}
            onpointerleave={scheduleCloseSubmenu}
            class="absolute top-[-4px] right-full z-50 w-[184px] pr-2.5"
          >
            <div class="now-playing-flyout">
              <button
                type="button"
                onclick={() => {
                  featuresStore.setLyricsRomanized(false);
                  closeMenu();
                }}
                class="lw-menu-row"
              >
                <span class="flex w-[13px] shrink-0 items-center justify-center text-[var(--lw-accent-ink)]">
                  {#if !featuresStore.showRomanized}<WaveIcon name="check" size={12} />{/if}
                </span>
                <span class="min-w-0 flex-1 truncate">Off</span>
              </button>
              <button
                type="button"
                onclick={() => {
                  featuresStore.setLyricsRomanized(true);
                  closeMenu();
                }}
                class="lw-menu-row"
              >
                <span class="flex w-[13px] shrink-0 items-center justify-center text-[var(--lw-accent-ink)]">
                  {#if featuresStore.showRomanized}<WaveIcon name="check" size={12} />{/if}
                </span>
                <span class="min-w-0 flex-1 truncate">On</span>
              </button>
            </div>
          </div>
        {/if}
      </div>

      <!-- Translation -->
      <div
        role="presentation"
        class="relative"
        onpointerenter={() => hoverSubmenu('translation')}
        onpointerleave={scheduleCloseSubmenu}
      >
        <button
          type="button"
          data-highlighted={activeSubmenu === 'translation'}
          onclick={() => openSubmenuNow('translation')}
          class="lw-menu-row"
        >
          <WaveIcon name="localeLanguage" size={15} class={featuresStore.lyricsTranslationLang !== 'off' ? 'text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-secondary)]'} />
          <span class="min-w-0 flex-1 truncate font-medium">Translation</span>
          <span class="text-[12px] {featuresStore.lyricsTranslationLang !== 'off' ? 'font-semibold text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-tertiary)]'}">{translationLabel}</span>
          <WaveIcon name="chevronRight" size={12} class="text-[var(--lw-text-tertiary)]" />
        </button>

        {#if activeSubmenu === 'translation'}
          <div
            role="menu"
            tabindex="-1"
            use:clampSubmenu
            onpointerenter={clearTimers}
            onpointerleave={scheduleCloseSubmenu}
            class="absolute top-[-4px] right-full z-50 w-[208px] pr-2.5"
          >
            <div class="now-playing-flyout">
              <div class="flyout-scroll max-h-[332px] overflow-y-auto">
                {#each LYRICS_TRANSLATION_OPTIONS as opt (opt.id)}
                  <button
                    type="button"
                    onclick={() => {
                      featuresStore.setLyricsTranslationLang(opt.id);
                      closeMenu();
                    }}
                    class="lw-menu-row"
                  >
                    <span class="flex w-[13px] shrink-0 items-center justify-center text-[var(--lw-accent-ink)]">
                      {#if featuresStore.lyricsTranslationLang === opt.id}<WaveIcon name="check" size={12} />{/if}
                    </span>
                    <span class="min-w-0 flex-1 truncate">{opt.label}</span>
                  </button>
                {/each}
              </div>
            </div>
          </div>
        {/if}
      </div>

      <!-- Text size -->
      <div
        role="presentation"
        class="relative"
        onpointerenter={() => hoverSubmenu('textSize')}
        onpointerleave={scheduleCloseSubmenu}
      >
        <button
          type="button"
          data-highlighted={activeSubmenu === 'textSize'}
          onclick={() => openSubmenuNow('textSize')}
          class="lw-menu-row"
        >
          <WaveIcon name="fontSize" size={15} class={Math.abs(featuresStore.lyricsFontScale - 1.0) > 0.05 ? 'text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-secondary)]'} />
          <span class="min-w-0 flex-1 truncate font-medium">Text size</span>
          <span class="text-[12px] {Math.abs(featuresStore.lyricsFontScale - 1.0) > 0.05 ? 'font-semibold text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-tertiary)]'}">{textScaleLabel}</span>
          <WaveIcon name="chevronRight" size={12} class="text-[var(--lw-text-tertiary)]" />
        </button>

        {#if activeSubmenu === 'textSize'}
          <div
            role="menu"
            tabindex="-1"
            use:clampSubmenu
            onpointerenter={clearTimers}
            onpointerleave={scheduleCloseSubmenu}
            class="absolute top-[-4px] right-full z-50 w-[196px] pr-2.5"
          >
            <div class="now-playing-flyout">
              {#each LYRICS_TEXT_SCALES as item (item.scale)}
                <button
                  type="button"
                  onclick={() => {
                    featuresStore.setLyricsTextScale(item.scale);
                    closeMenu();
                  }}
                  class="lw-menu-row"
                >
                  <span class="flex w-[13px] shrink-0 items-center justify-center text-[var(--lw-accent-ink)]">
                    {#if Math.abs(featuresStore.lyricsFontScale - item.scale) < 0.05}<WaveIcon name="check" size={12} />{/if}
                  </span>
                  <span class="min-w-0 flex-1 truncate">{item.label}</span>
                </button>
              {/each}
            </div>
          </div>
        {/if}
      </div>

      <!-- Animation style -->
      <div
        role="presentation"
        class="relative"
        onpointerenter={() => hoverSubmenu('animation')}
        onpointerleave={scheduleCloseSubmenu}
      >
        <button
          type="button"
          data-highlighted={activeSubmenu === 'animation'}
          onclick={() => openSubmenuNow('animation')}
          class="lw-menu-row"
        >
          <WaveIcon name="brush" size={15} class="text-[var(--lw-text-secondary)]" />
          <span class="min-w-0 flex-1 truncate font-medium">Animation style</span>
          <span class="text-[12px] text-[var(--lw-text-tertiary)]">{animationLabel}</span>
          <WaveIcon name="chevronRight" size={12} class="text-[var(--lw-text-tertiary)]" />
        </button>

        {#if activeSubmenu === 'animation'}
          <div
            role="menu"
            tabindex="-1"
            use:clampSubmenu
            onpointerenter={clearTimers}
            onpointerleave={scheduleCloseSubmenu}
            class="absolute top-[-4px] right-full z-50 w-[216px] pr-2.5"
          >
            <div class="now-playing-flyout max-h-[340px] overflow-y-auto">
              {#each LYRICS_ANIMATION_OPTIONS as anim (anim.id)}
                <button
                  type="button"
                  onclick={() => {
                    featuresStore.setLyricsAnimation(anim.id);
                    closeMenu();
                  }}
                  class="lw-menu-row"
                >
                  <span class="flex w-[13px] shrink-0 items-center justify-center text-[var(--lw-accent-ink)]">
                    {#if featuresStore.lyricsAnimation === anim.id}<WaveIcon name="check" size={12} />{/if}
                  </span>
                  <span class="min-w-0 flex-1 truncate">{anim.label}</span>
                </button>
              {/each}
            </div>
          </div>
        {/if}
      </div>

      <div class="lw-menu-sep"></div>

      <!-- 3. View & Mode Toggles -->
      {#if onToggleLyrics}
        <button
          type="button"
          onpointerenter={scheduleCloseSubmenu}
          onclick={() => onToggleLyrics?.()}
          class="lw-menu-row"
        >
          <WaveIcon name="lyrics" size={15} class={lyricsVisible ? 'text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-secondary)]'} />
          <span class="min-w-0 flex-1 truncate font-medium">Lyrics</span>
          <span class="text-[12px] {lyricsVisible ? 'font-semibold text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-tertiary)]'}">{lyricsVisible ? 'Visible' : 'Hidden'}</span>
        </button>
      {/if}

      {#if onToggleFocus}
        <button
          type="button"
          onpointerenter={scheduleCloseSubmenu}
          onclick={() => onToggleFocus?.()}
          class="lw-menu-row"
        >
          <WaveIcon name={focusMode ? 'miniContract' : 'expand'} size={15} class={focusMode ? 'text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-secondary)]'} />
          <span class="min-w-0 flex-1 truncate font-medium">Focus on lyrics</span>
          <span class="text-[12px] {focusMode ? 'font-semibold text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-tertiary)]'}">{focusMode ? 'On' : 'Off'}</span>
        </button>
      {/if}

      {#if showAmbientToggle && onToggleAmbient}
        <button
          type="button"
          onpointerenter={scheduleCloseSubmenu}
          onclick={() => onToggleAmbient?.()}
          class="lw-menu-row"
        >
          <WaveIcon name="visualizer" size={15} class={ambientEnabled ? 'text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-secondary)]'} />
          <span class="min-w-0 flex-1 truncate font-medium">Ambient</span>
          <span class="text-[12px] {ambientEnabled ? 'font-semibold text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-tertiary)]'}">{ambientEnabled ? 'On' : 'Off'}</span>
        </button>
      {/if}

      <button
        type="button"
        onpointerenter={scheduleCloseSubmenu}
        onclick={() => {
          const next = !settingsStore.canvasEnabled;
          settingsStore.canvasEnabled = next;
          settingsStore.saveBoolPref('lw_canvas_enabled', next);
        }}
        class="lw-menu-row"
      >
        <WaveIcon name="sparkles" size={15} class={settingsStore.canvasEnabled ? 'text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-secondary)]'} />
        <span class="min-w-0 flex-1 truncate font-medium">Animated artwork</span>
        <span class="text-[12px] {settingsStore.canvasEnabled ? 'font-semibold text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-tertiary)]'}">{settingsStore.canvasEnabled ? 'On' : 'Off'}</span>
      </button>

      <button
        type="button"
        onpointerenter={scheduleCloseSubmenu}
        disabled={settingsStore.musicVideoEnabled && musicVideoStore.resolved && !musicVideoStore.hasVideo}
        onclick={() => musicVideoStore.toggleVideo()}
        class="lw-menu-row disabled:cursor-default disabled:opacity-50"
      >
        <WaveIcon name="video" size={15} class={musicVideoStore.enabled && musicVideoStore.hasVideo ? 'text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-secondary)]'} />
        <span class="min-w-0 flex-1 truncate font-medium">Music video</span>
        <span class="text-[12px] {musicVideoStore.enabled && musicVideoStore.hasVideo ? 'font-semibold text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-tertiary)]'}">
          {#if settingsStore.musicVideoEnabled && musicVideoStore.loading && !musicVideoStore.resolved}
            Searching…
          {:else if settingsStore.musicVideoEnabled && musicVideoStore.resolved && !musicVideoStore.hasVideo}
            Not found
          {:else}
            {musicVideoStore.enabled ? 'On' : 'Off'}
          {/if}
        </span>
      </button>

      <!-- Video quality -->
      <div
        role="presentation"
        class="relative"
        onpointerenter={() => hoverSubmenu('videoQuality')}
        onpointerleave={scheduleCloseSubmenu}
      >
        <button
          type="button"
          data-highlighted={activeSubmenu === 'videoQuality'}
          onclick={() => openSubmenuNow('videoQuality')}
          class="lw-menu-row"
        >
          <WaveIcon name="gauge" size={15} class={musicVideoStore.selectedHeight !== null ? 'text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-secondary)]'} />
          <span class="min-w-0 flex-1 truncate font-medium">Video quality</span>
          <span class="max-w-[116px] truncate text-[12px] {musicVideoStore.selectedHeight !== null ? 'font-semibold text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-tertiary)]'}">
            {musicVideoStore.hasVideo ? musicVideoStore.activeQualityLabel : formatVideoQualityLabel(settingsStore.videoQuality)}
          </span>
          <WaveIcon name="chevronRight" size={12} class="text-[var(--lw-text-tertiary)]" />
        </button>

        {#if activeSubmenu === 'videoQuality'}
          <div
            role="menu"
            tabindex="-1"
            use:clampSubmenu
            onpointerenter={clearTimers}
            onpointerleave={scheduleCloseSubmenu}
            class="absolute top-[-4px] right-full z-50 w-[224px] pr-2.5"
          >
            <div class="now-playing-flyout">
              <div class="flyout-scroll max-h-[340px] overflow-y-auto">
                {#if musicVideoStore.hasVideo}
                  <button
                    type="button"
                    onclick={() => {
                      musicVideoStore.selectQuality(null);
                      closeMenu();
                    }}
                    class="lw-menu-row"
                  >
                    <span class="flex w-[13px] shrink-0 items-center justify-center text-[var(--lw-accent-ink)]">
                      {#if musicVideoStore.selectedHeight === null}<WaveIcon name="check" size={12} />{/if}
                    </span>
                    <span class="min-w-0 flex-1 truncate">Auto ({formatVideoQualityLabel(settingsStore.videoQuality)})</span>
                  </button>
                  <div class="lw-menu-sep"></div>
                  {#each musicVideoStore.streams as stream (stream.url)}
                    {@const active = musicVideoStore.selectedHeight !== null && musicVideoStore.activeStream?.height === stream.height}
                    <button
                      type="button"
                      onclick={() => {
                        musicVideoStore.selectQuality(stream.height);
                        closeMenu();
                      }}
                      class="lw-menu-row"
                    >
                      <span class="flex w-[13px] shrink-0 items-center justify-center text-[var(--lw-accent-ink)]">
                        {#if active}<WaveIcon name="check" size={12} />{/if}
                      </span>
                      <span class="min-w-0 flex-1 truncate">{formatVideoQualityLabel(stream.height)}</span>
                    </button>
                  {/each}
                {:else}
                  {#each VIDEO_QUALITY_OPTIONS as opt (opt.value)}
                    {@const active = settingsStore.videoQuality === opt.value}
                    <button
                      type="button"
                      onclick={() => {
                        settingsStore.videoQuality = opt.value;
                        settingsStore.saveIntPref('lw_video_quality', opt.value);
                        closeMenu();
                      }}
                      class="lw-menu-row"
                    >
                      <span class="flex w-[13px] shrink-0 items-center justify-center text-[var(--lw-accent-ink)]">
                        {#if active}<WaveIcon name="check" size={12} />{/if}
                      </span>
                      <span class="min-w-0 flex-1 truncate">{opt.label}</span>
                    </button>
                  {/each}
                {/if}
              </div>
            </div>
          </div>
        {/if}
      </div>

      <button
        type="button"
        onpointerenter={scheduleCloseSubmenu}
        onclick={() => {
          closeMenu();
          immersiveState.toggleImmersive();
        }}
        class="lw-menu-row"
      >
        <WaveIcon name={immersiveState.isImmersive ? 'miniContract' : 'expand'} size={15} class={immersiveState.isImmersive ? 'text-[var(--lw-accent-ink)]' : 'text-[var(--lw-text-secondary)]'} />
        <span class="min-w-0 flex-1 truncate font-medium">Fullscreen</span>
        <span class="lw-menu-hint">F11</span>
      </button>

      {#if track && featuresStore.getLyrics(track.id)?.lines.length}
        <button
          type="button"
          onpointerenter={scheduleCloseSubmenu}
          onclick={openShareSongCard}
          class="lw-menu-row"
        >
          <WaveIcon name="share" size={15} class="text-[var(--lw-text-secondary)]" />
          <span class="min-w-0 flex-1 truncate font-medium">Share song card</span>
        </button>
      {/if}

      <div class="lw-menu-sep"></div>

      <!-- 4. Inline NOW PLAYING STYLE segmented control -->
      <div
        role="presentation"
        onpointerenter={scheduleCloseSubmenu}
        class="px-2.5 pt-0.5 pb-1"
      >
        <div class="mb-1 text-[10px] font-bold tracking-[0.8px] text-[var(--lw-text-tertiary)] uppercase">
          NOW PLAYING STYLE
        </div>
        <div class="grid grid-cols-3 gap-0.5 rounded-[8px] border border-white/10 bg-white/8 p-[3px]">
          {#each NOW_PLAYING_STYLES as style (style.id)}
            {@const selected = settingsStore.nowPlayingStyle === style.id}
            <button
              type="button"
              onclick={() => selectStyle(style.id)}
              class="cursor-pointer rounded-[6px] py-1.5 text-center text-[11.5px] transition {selected
                ? 'border border-[var(--lw-accent)]/50 bg-white/16 font-semibold text-[var(--lw-text-primary)]'
                : 'border border-transparent font-normal text-[var(--lw-text-secondary)] hover:text-[var(--lw-text-primary)]'}"
            >
              {style.label}
            </button>
          {/each}
        </div>
      </div>
    </div>
  </div>
</div>

<LyricsShareCard
  open={shareLines !== null}
  lines={shareLines ?? []}
  onClose={() => (shareLines = null)}
/>

<style>
  /* Matches _QuickActionButton & _CircularIconButton in now_playing_overflow_menu.dart */
  .np-quick-btn {
    display: flex;
    width: 32px;
    height: 32px;
    align-items: center;
    justify-content: center;
    border-radius: 10px;
    border: 1px solid rgba(255, 255, 255, 0.12);
    background: rgba(255, 255, 255, 0.06);
    color: var(--lw-text-secondary);
    cursor: pointer;
    backdrop-filter: blur(16px);
    -webkit-backdrop-filter: blur(16px);
    transition:
      background-color 110ms var(--ease-native),
      border-color 110ms var(--ease-native),
      color 110ms var(--ease-native);
  }

  .np-quick-btn:hover {
    background: rgba(255, 255, 255, 0.12);
    color: var(--lw-text-primary);
  }

  .np-quick-btn[data-active="true"] {
    border-color: color-mix(in srgb, var(--lw-accent) 45%, transparent);
    background: color-mix(in srgb, var(--lw-accent) 16%, transparent);
    color: var(--lw-accent-ink);
  }

  .np-more-btn {
    display: flex;
    width: 32px;
    height: 32px;
    align-items: center;
    justify-content: center;
    border-radius: 999px;
    border: 1px solid rgba(255, 255, 255, 0.14);
    background: rgba(255, 255, 255, 0.08);
    color: var(--lw-text-secondary);
    cursor: pointer;
    backdrop-filter: blur(16px);
    -webkit-backdrop-filter: blur(16px);
    transition:
      background-color 110ms var(--ease-native),
      color 110ms var(--ease-native);
  }

  .np-more-btn:hover {
    background: rgba(255, 255, 255, 0.16);
    color: var(--lw-text-primary);
  }

  .now-playing-flyout {
    box-sizing: border-box;
    border-radius: var(--lw-radius-menu, 8px);
    padding: 4px;
    border: 1px solid transparent;
    color: var(--lw-text-primary);
    scrollbar-width: none;
  }

  .now-playing-flyout :global(.lw-menu-row) {
    min-height: 27px;
    padding: 4px 10px 4px 11px;
  }

  .now-playing-flyout :global(.lw-menu-sep) {
    margin: 3px 0;
  }

  .now-playing-flyout:not(.lw-has-cascade) {
    background: rgba(18, 18, 22, 0.94);
    border-color: rgba(255, 255, 255, 0.14);
    box-shadow: var(--lw-shadow-flyout);
    backdrop-filter: blur(30px) saturate(1.2);
    -webkit-backdrop-filter: blur(30px) saturate(1.2);
  }

  /* Paint the root flyout's blur on ::before so it doesn't create a backdrop root that blocks nested submenus. */
  .now-playing-flyout.lw-has-cascade::before {
    content: "";
    position: absolute;
    inset: -1px;
    z-index: -1;
    border-radius: inherit;
    pointer-events: none;
    background: rgba(18, 18, 22, 0.94);
    border: 1px solid rgba(255, 255, 255, 0.14);
    box-shadow: var(--lw-shadow-flyout);
    backdrop-filter: blur(30px) saturate(1.2);
    -webkit-backdrop-filter: blur(30px) saturate(1.2);
  }

  .now-playing-flyout::-webkit-scrollbar,
  .flyout-scroll::-webkit-scrollbar {
    display: none;
  }

  .flyout-scroll {
    scrollbar-width: none;
  }

  :global(:root[data-theme="light"]) .now-playing-flyout:not(.lw-has-cascade),
  :global(:root[data-theme="light"]) .now-playing-flyout.lw-has-cascade::before {
    background: rgba(246, 246, 249, 0.95);
    border-color: rgba(0, 0, 0, 0.10);
  }
</style>
