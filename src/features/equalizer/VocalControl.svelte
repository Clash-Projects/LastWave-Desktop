<script lang="ts">
  import { featuresStore } from '$src/state/features.svelte';
  import WaveSlider from '$src/ui/components/WaveSlider.svelte';

  const MODES = [
    { level: -100, label: 'Instrumental' },
    { level: 0, label: 'Off' },
    { level: 100, label: 'Vocals only' },
  ];

  let level = $derived(featuresStore.vocals);
  let status = $derived(
    level === 0 ? 'Off' : level < 0 ? `Vocals lowered ${-level}%` : `Music lowered ${level}%`
  );
</script>

<section class="rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] px-3 py-2.5">
  <div class="flex items-baseline justify-between gap-2">
    <h3 class="text-[12.5px] font-semibold">Vocals</h3>
    <span class="text-[11px] text-[var(--lw-text-secondary)] tabular-nums">{status}</span>
  </div>
  <div class="mt-2 grid grid-cols-3 gap-1">
    {#each MODES as mode (mode.level)}
      <button
        type="button"
        aria-pressed={level === mode.level}
        onclick={() => featuresStore.setVocals(mode.level)}
        class="cursor-pointer rounded-[8px] py-1.5 text-[11.5px] font-semibold {level === mode.level
          ? 'bg-[var(--lw-accent-soft)] text-[var(--lw-accent-ink)]'
          : 'text-[var(--lw-text-secondary)] hover:text-[var(--lw-text-primary)]'}"
      >{mode.label}</button>
    {/each}
  </div>
  <WaveSlider
    class="mt-2"
    value={level}
    min={-100}
    max={100}
    step={5}
    label="Vocals: left for instrumental, right for vocals only"
    valuetext={status}
    onchange={(value) => featuresStore.setVocals(value)}
  />
  <p class="mt-1.5 text-[11px] text-[var(--lw-text-tertiary)]">
    Works in real time and can't remove everything. Mono and live recordings change the least cleanly.
  </p>
</section>
