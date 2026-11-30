<script lang="ts">
  import { featuresStore, type AutoEqEntry, type PeqFilter } from '$src/state/features.svelte';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import Input from '$src/ui/components/Input.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';

  const KIND_LABEL: Record<PeqFilter['kind'], string> = {
    peaking: 'Peak',
    lowShelf: 'Low shelf',
    highShelf: 'High shelf',
  };

  let query = $state('');
  let results = $state<AutoEqEntry[]>([]);
  let searching = $state(false);
  let applyingPath = $state<string | null>(null);
  let error = $state('');
  let showFilters = $state(false);
  let searchSeq = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;

  let trimmed = $derived(query.trim());

  function onQuery(value: string) {
    clearTimeout(timer);
    error = '';
    const q = value.trim();
    const seq = ++searchSeq;
    if (q.length < 2) {
      results = [];
      searching = false;
      return;
    }
    searching = true;
    timer = setTimeout(async () => {
      try {
        const hits = await featuresStore.searchAutoEq(q);
        if (seq === searchSeq) results = hits;
      } catch (e) {
        if (seq === searchSeq) {
          results = [];
          error = (e as Error).message;
        }
      } finally {
        if (seq === searchSeq) searching = false;
      }
    }, 250);
  }

  async function pick(entry: AutoEqEntry) {
    applyingPath = entry.path;
    error = '';
    try {
      await featuresStore.applyAutoEq(entry.path);
      query = '';
      results = [];
      showFilters = false;
    } catch (e) {
      error = (e as Error).message;
    } finally {
      applyingPath = null;
    }
  }

  function fmtHz(hz: number): string {
    return hz >= 1000 ? `${(hz / 1000).toFixed(hz >= 10_000 ? 1 : 2)} kHz` : `${Math.round(hz)} Hz`;
  }

  function fmtDb(db: number): string {
    return `${db > 0 ? '+' : ''}${db.toFixed(1)} dB`;
  }
</script>

<section>
  <div class="mb-2 text-[11px] font-semibold tracking-[0.6px] text-[var(--lw-text-tertiary)] uppercase">
    Headphone correction
  </div>

  {#if featuresStore.autoeq}
    {@const peq = featuresStore.autoeq}
    <div class="rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)]">
      <div class="flex items-center gap-3 p-3">
        <div
          class="flex h-9 w-9 shrink-0 items-center justify-center rounded-[10px] bg-[var(--lw-wash)] text-[var(--lw-accent-ink)]"
        >
          <WaveIcon name="headphones" size={17} />
        </div>
        <div class="min-w-0 flex-1">
          <div class="truncate text-[13px] font-semibold text-[var(--lw-text-primary)]">{peq.name}</div>
          <div class="truncate text-[11px] text-[var(--lw-text-secondary)]">AutoEq · measured by {peq.source}</div>
        </div>
        <Buttons variant="ghost" size="sm" class="!h-7 !px-2.5 !text-[11.5px]" onclick={() => featuresStore.clearAutoEq()}>
          Remove
        </Buttons>
      </div>

      <button
        type="button"
        onclick={() => (showFilters = !showFilters)}
        aria-expanded={showFilters}
        class="flex w-full cursor-pointer items-center justify-between border-t border-[var(--lw-divider)] px-3 py-2 text-[11.5px] text-[var(--lw-text-secondary)] hover:text-[var(--lw-text-primary)]"
      >
        <span>{peq.filters.length} parametric filters</span>
        <WaveIcon name={showFilters ? 'chevronUp' : 'chevronDown'} size={11} />
      </button>

      {#if showFilters}
        <div class="border-t border-[var(--lw-divider)] px-3 py-2">
          <div
            class="grid grid-cols-[1fr_auto_auto_auto] gap-x-3 gap-y-1 text-[11px] text-[var(--lw-text-primary)] tabular-nums"
          >
            <span class="text-[var(--lw-text-tertiary)]">Type</span>
            <span class="text-right text-[var(--lw-text-tertiary)]">Freq</span>
            <span class="text-right text-[var(--lw-text-tertiary)]">Gain</span>
            <span class="text-right text-[var(--lw-text-tertiary)]">Q</span>
            {#each peq.filters as f, i (i)}
              <span class="text-[var(--lw-text-secondary)]">{KIND_LABEL[f.kind]}</span>
              <span class="text-right">{fmtHz(f.freqHz)}</span>
              <span class="text-right">{fmtDb(f.gainDb)}</span>
              <span class="text-right">{f.q.toFixed(2)}</span>
            {/each}
          </div>
          <p class="mt-2 text-[10.5px] text-[var(--lw-text-tertiary)]">
            Headroom is set automatically so the correction can't clip.
          </p>
        </div>
      {/if}
    </div>
  {:else}
    <Input
      type="search"
      prefixIcon="search"
      placeholder="Search your headphones or earbuds"
      ariaLabel="Search AutoEq headphones"
      bind:value={query}
      oninput={onQuery}
    />

    {#if error}
      <p class="mt-2 text-[11.5px] text-[var(--lw-danger)]">{error}</p>
    {:else if searching}
      <p class="mt-2 text-[11.5px] text-[var(--lw-text-tertiary)]">Searching AutoEq…</p>
    {:else if trimmed.length >= 2 && results.length === 0}
      <p class="mt-2 text-[11.5px] text-[var(--lw-text-tertiary)]">No headphones match “{trimmed}”.</p>
    {:else if results.length === 0}
      <p class="mt-2 text-[11px] text-[var(--lw-text-tertiary)]">
        Correct your headphones' frequency response with measurements from AutoEq.
      </p>
    {/if}

    {#if results.length > 0}
      <ul
        class="lw-scroll mt-2 max-h-[232px] overflow-y-auto rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] py-1"
      >
        {#each results as entry (entry.path)}
          <li>
            <button
              type="button"
              disabled={applyingPath !== null}
              onclick={() => pick(entry)}
              class="flex w-full cursor-pointer items-center gap-2.5 px-3 py-1.5 text-left hover:bg-[var(--lw-wash-hover)] disabled:cursor-default"
            >
              <WaveIcon name="headphones" size={13} class="shrink-0 text-[var(--lw-text-tertiary)]" />
              <span class="min-w-0 flex-1">
                <span class="block truncate text-[12.5px] text-[var(--lw-text-primary)]">{entry.name}</span>
                <span class="block truncate text-[10.5px] text-[var(--lw-text-tertiary)]">{entry.source}</span>
              </span>
              {#if applyingPath === entry.path}
                <span class="shrink-0 text-[11px] text-[var(--lw-text-secondary)]">Applying…</span>
              {/if}
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  {/if}
</section>
