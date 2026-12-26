<script lang="ts">
  import { settingsStore } from '$src/state/settings.svelte';
  import {
    bindKey, canBind, comboFor, comboLabel, comboOf, HOTKEY_ACTIONS, type HotkeyAction,
  } from '$src/ui/app_shell/keyBindings';
  import type { SwipeAction } from '$src/ui/app_shell/swipeNavigation';
  import Buttons from '$src/ui/components/Buttons.svelte';
  import Select from '$src/ui/components/Select.svelte';

  const SWIPE_OPTIONS: { value: SwipeAction; label: string }[] = [
    { value: 'back', label: 'Previous page' },
    { value: 'forward', label: 'Next page' },
    { value: 'previous', label: 'Previous track' },
    { value: 'next', label: 'Next track' },
    { value: 'none', label: 'Nothing' },
  ];

  let recording = $state<HotkeyAction | null>(null);
  let refused = $state('');
  let mac = $derived(settingsStore.platform === 'macos');

  function record(e: KeyboardEvent, action: HotkeyAction) {
    if (recording !== action) return;
    e.preventDefault();
    e.stopPropagation();
    if (e.key === 'Escape') {
      recording = null;
      return;
    }
    const combo = comboOf(e);
    if (!combo) return;
    if (!canBind(combo)) {
      refused = `${comboLabel(combo, mac)} can't be used. Try another key.`;
      return;
    }
    settingsStore.setKeyBindings(bindKey(settingsStore.keyBindings, action, combo));
    recording = null;
  }
</script>

{#snippet swipe(title: string, value: SwipeAction, onchange: (value: SwipeAction) => void)}
  <div class="settings-behaviour-row">
    <div class="min-w-0 flex-1">
      <div class="text-[13.5px] font-semibold">{title}</div>
      <div class="text-[12px] text-[var(--lw-text-secondary)]">Two fingers on the trackpad</div>
    </div>
    <div class="w-[220px] shrink-0">
      <Select expanded label={title} {value} options={SWIPE_OPTIONS} {onchange} />
    </div>
  </div>
{/snippet}

<div class="space-y-3">
  {@render swipe('Swipe right', settingsStore.swipeRight, (value) => {
    settingsStore.swipeRight = value;
    settingsStore.saveStringPref('lw_swipe_right', value);
  })}
  {@render swipe('Swipe left', settingsStore.swipeLeft, (value) => {
    settingsStore.swipeLeft = value;
    settingsStore.saveStringPref('lw_swipe_left', value);
  })}

  <div class="border-t border-[var(--lw-divider)] pt-3">
    <div class="flex items-center gap-3 pb-1">
      <div class="min-w-0 flex-1">
        <div class="text-[13.5px] font-semibold">Keyboard shortcuts</div>
        <div class="text-[12px] text-[var(--lw-text-secondary)]" aria-live="polite">
          {recording ? refused || 'Press the new keys, or Esc to cancel' : 'Select a shortcut to change it'}
        </div>
      </div>
      <Buttons
        variant="secondary"
        size="sm"
        disabled={Object.keys(settingsStore.keyBindings).length === 0}
        onclick={() => settingsStore.setKeyBindings({})}
      >Reset all</Buttons>
    </div>
    {#each HOTKEY_ACTIONS as action (action.id)}
      {@const combo = comboFor(action.id, settingsStore.keyBindings)}
      <div class="flex items-center gap-2 py-1">
        <span class="min-w-0 flex-1 truncate text-[13px]">{action.label}</span>
        {#if combo && recording !== action.id}
          <button
            type="button"
            class="cursor-pointer px-2 text-[12px] text-[var(--lw-text-tertiary)] hover:text-[var(--lw-text-primary)]"
            aria-label={`Turn off the shortcut for ${action.label}`}
            onclick={() => settingsStore.setKeyBindings(bindKey(settingsStore.keyBindings, action.id, ''))}
          >Turn off</button>
        {/if}
        <button
          type="button"
          class="min-w-[120px] cursor-pointer rounded-[8px] bg-[var(--lw-surface-raised)] px-3 py-1.5 text-center text-[12px] font-semibold hover:bg-[var(--lw-wash-hover)] {recording === action.id
            ? 'text-[var(--lw-accent-ink)]'
            : ''}"
          aria-label={`Shortcut for ${action.label}: ${comboLabel(combo, mac) || 'off'}`}
          onclick={(e) => {
            refused = '';
            recording = action.id;
            // The shell drops focus after a mouse click, and the key press has to land here.
            const button = e.currentTarget;
            setTimeout(() => button.focus());
          }}
          onkeydown={(e) => record(e, action.id)}
          onblur={(e) => {
            if (e.relatedTarget) recording = null;
          }}
        >{recording === action.id ? 'Press keys…' : comboLabel(combo, mac) || 'Off'}</button>
      </div>
    {/each}
  </div>
</div>
