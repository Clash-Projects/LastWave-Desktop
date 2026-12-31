<script lang="ts">
  import { settingsStore } from '$src/state/settings.svelte';
  import { comboFor, comboLabel, HOTKEY_ACTIONS } from '$src/ui/app_shell/keyBindings';
  import CommandBar from '$src/ui/components/CommandBar.svelte';

  let mac = $derived(settingsStore.platform === 'macos');
</script>

<div class="w-full space-y-4 px-6 py-4 md:px-8">
  <CommandBar title="Help & Support" subtitle="Keyboard shortcuts and community links" />
  <div class="rounded-[12px] border border-[var(--lw-outline)] bg-[var(--lw-surface)] p-5 text-[13px] text-[var(--lw-text-secondary)]">
    <ul class="space-y-2">
      {#each HOTKEY_ACTIONS as action (action.id)}
        <li>
          <strong class="text-[var(--lw-text-primary)]">{comboLabel(comboFor(action.id, settingsStore.keyBindings), mac) || 'Off'}</strong> — {action.label}
        </li>
      {/each}
      <li><strong class="text-[var(--lw-text-primary)]">Ctrl+Alt+P / N / B</strong> — Play, next and previous, including while typing</li>
      <li>Change these in Settings, under Swipes and shortcuts.</li>
    </ul>
  </div>
</div>
