<script lang="ts">
  import { onDestroy } from 'svelte';
  import { EQ_PRESETS, MAX_USER_PRESETS, featuresStore } from '$src/state/features.svelte';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import Input from '$src/ui/components/Input.svelte';
  import WaveIcon from '$src/ui/theme/WaveIcon.svelte';

  const builtIns = Object.keys(EQ_PRESETS);

  let saving = $state(false);
  let name = $state('');
  let busy = $state(false);
  let error = $state('');
  let pendingDelete = $state<string | null>(null);
  let deleteTimer: ReturnType<typeof setTimeout> | undefined;

  let userCount = $derived(featuresStore.userPresets.length);
  let full = $derived(userCount >= MAX_USER_PRESETS);
  let overwriting = $derived(
    featuresStore.userPresets.some((p) => p.name.toLowerCase() === name.trim().toLowerCase())
  );
  let canSave = $derived(!busy && name.trim().length > 0 && (!full || overwriting));

  function isActive(preset: string): boolean {
    return featuresStore.eqEnabled && featuresStore.eqPreset.toLowerCase() === preset.toLowerCase();
  }

  function startSave() {
    error = '';
    const current = featuresStore.eqPreset;
    name = featuresStore.userPresets.some((p) => p.name === current) ? current : '';
    saving = true;
  }

  async function save() {
    if (!canSave) return;
    busy = true;
    error = '';
    try {
      await featuresStore.saveUserPreset(name);
      saving = false;
      name = '';
    } catch (e) {
      error = (e as Error).message;
    } finally {
      busy = false;
    }
  }

  function keydown(e: KeyboardEvent) {
    if (e.key === 'Enter') {
      e.preventDefault();
      void save();
    } else if (e.key === 'Escape') {
      saving = false;
    }
  }

  // Deleting takes two clicks so a stray click can't lose a preset.
  function askDelete(preset: string) {
    clearTimeout(deleteTimer);
    pendingDelete = preset;
    deleteTimer = setTimeout(() => (pendingDelete = null), 3000);
  }

  function confirmDelete(preset: string) {
    clearTimeout(deleteTimer);
    pendingDelete = null;
    featuresStore.deleteUserPreset(preset);
  }

  onDestroy(() => clearTimeout(deleteTimer));
</script>

<section>
  <div class="mb-2 flex items-center justify-between">
    <span class="text-[11px] font-semibold tracking-[0.6px] text-[var(--lw-text-tertiary)] uppercase">Presets</span>
    {#if !saving}
      <button
        type="button"
        onclick={startSave}
        class="flex cursor-pointer items-center gap-1 rounded-[6px] px-1.5 py-0.5 text-[11.5px] font-medium text-[var(--lw-text-secondary)] hover:bg-[var(--lw-wash-hover)] hover:text-[var(--lw-text-primary)]"
      >
        <WaveIcon name="plus" size={11} />
        Save current
      </button>
    {/if}
  </div>

  {#if saving}
    <div class="mb-3 rounded-[12px] border border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] p-3">
      <div class="flex items-center gap-2">
        <div class="min-w-0 flex-1">
          <Input
            bind:value={name}
            placeholder="Preset name"
            ariaLabel="Preset name"
            autofocus
            onkeydown={keydown}
          />
        </div>
        <Buttons variant="primary" size="sm" disabled={!canSave} onclick={save}>
          {overwriting ? 'Replace' : 'Save'}
        </Buttons>
        <Buttons variant="ghost" size="sm" onclick={() => (saving = false)}>Cancel</Buttons>
      </div>
      {#if error}
        <p class="mt-2 text-[11.5px] text-[var(--lw-danger)]">{error}</p>
      {:else if full && !overwriting}
        <p class="mt-2 text-[11.5px] text-[var(--lw-text-secondary)]">
          You've saved {MAX_USER_PRESETS} presets. Delete one, or use an existing name to replace it.
        </p>
      {:else if overwriting}
        <p class="mt-2 text-[11.5px] text-[var(--lw-text-secondary)]">Replaces your saved “{name.trim()}”.</p>
      {:else}
        <p class="mt-2 text-[11.5px] text-[var(--lw-text-tertiary)]">
          Saves the current 15 bands. {MAX_USER_PRESETS - userCount} of {MAX_USER_PRESETS} slots left.
        </p>
      {/if}
    </div>
  {/if}

  {#if userCount > 0}
    <div class="mb-1.5 text-[11px] text-[var(--lw-text-secondary)]">
      Mine <span class="text-[var(--lw-text-tertiary)] tabular-nums">· {userCount}/{MAX_USER_PRESETS}</span>
    </div>
    <div class="mb-3 flex flex-wrap gap-1.5">
      {#each featuresStore.userPresets as preset (preset.name)}
        {@const active = isActive(preset.name)}
        <div
          class="inline-flex h-7 items-center rounded-full border text-[11.5px] transition-colors {active
            ? 'border-transparent bg-[var(--lw-accent)] font-semibold text-[var(--lw-on-accent)]'
            : 'border-[var(--lw-outline-soft)] bg-[var(--lw-surface)] text-[var(--lw-text-secondary)] hover:text-[var(--lw-text-primary)]'}"
        >
          <button
            type="button"
            aria-pressed={active}
            onclick={() => featuresStore.applyEqPreset(preset.name)}
            class="h-full cursor-pointer rounded-l-full pr-1 pl-2.5"
          >
            {preset.name}
          </button>
          {#if pendingDelete === preset.name}
            <button
              type="button"
              onclick={() => confirmDelete(preset.name)}
              class="mr-1 h-5 cursor-pointer rounded-full bg-[var(--lw-danger)] px-2 text-[10.5px] font-semibold text-white"
            >
              Delete
            </button>
          {:else}
            <button
              type="button"
              aria-label={`Delete preset ${preset.name}`}
              onclick={() => askDelete(preset.name)}
              class="mr-1 flex h-5 w-5 cursor-pointer items-center justify-center rounded-full opacity-60 hover:bg-[var(--lw-wash-hover)] hover:opacity-100"
            >
              <WaveIcon name="close" size={8} />
            </button>
          {/if}
        </div>
      {/each}
    </div>
    <div class="mb-1.5 text-[11px] text-[var(--lw-text-secondary)]">Built-in</div>
  {/if}

  <div class="flex flex-wrap gap-1.5">
    {#each builtIns as preset (preset)}
      <Buttons
        variant="chip"
        size="sm"
        active={isActive(preset)}
        class="!h-7 !px-2.5 !text-[11.5px]"
        onclick={() => featuresStore.applyEqPreset(preset)}
      >
        {preset}
      </Buttons>
    {/each}
  </div>
</section>
