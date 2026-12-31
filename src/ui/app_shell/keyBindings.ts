import type { HotkeyCommand, HotkeyEventLike } from './hotkeyActions';

export type HotkeyAction =
  | 'togglePlay' | 'next' | 'previous' | 'seekForward' | 'seekBack' | 'toggleMute'
  | 'toggleQueue' | 'focusSearch' | 'toggleCommandPalette' | 'toggleFullscreen'
  | 'historyBack' | 'historyForward';

/** Shortcuts the listener changed; an empty string turns an action's shortcut off. */
export type KeyBindings = Partial<Record<HotkeyAction, string>>;

/** `keys` is the built-in shortcut, with Ctrl standing for Cmd on macOS. */
export const HOTKEY_ACTIONS: { id: HotkeyAction; label: string; keys: string }[] = [
  { id: 'togglePlay', label: 'Play / Pause', keys: 'Space' },
  { id: 'next', label: 'Next track', keys: 'Ctrl+ArrowRight' },
  { id: 'previous', label: 'Previous track', keys: 'Ctrl+ArrowLeft' },
  { id: 'seekForward', label: 'Skip forward', keys: 'ArrowRight' },
  { id: 'seekBack', label: 'Skip back', keys: 'ArrowLeft' },
  { id: 'toggleMute', label: 'Mute', keys: 'M' },
  { id: 'toggleQueue', label: 'Queue panel', keys: 'Q' },
  { id: 'toggleFullscreen', label: 'Full screen player', keys: 'F11' },
  { id: 'focusSearch', label: 'Search', keys: 'Ctrl+F' },
  { id: 'toggleCommandPalette', label: 'Command palette', keys: 'Ctrl+K' },
  { id: 'historyBack', label: 'Previous page', keys: 'Alt+ArrowLeft' },
  { id: 'historyForward', label: 'Next page', keys: 'Alt+ArrowRight' },
];

const MODIFIERS = new Set(['Control', 'Shift', 'Alt', 'Meta', 'AltGraph', 'Dead', 'Process', 'Unidentified']);
// Needed for typing, closing menus and moving between controls.
const RESERVED = /^(?:(?:Shift\+)?(?:Tab|Enter|Escape|Backspace|Delete)|Ctrl\+[ACVXZY])$/;

/** "Ctrl+Shift+K" for a key press, or '' while only modifiers are down. */
export function comboOf(e: HotkeyEventLike): string {
  if (MODIFIERS.has(e.key)) return '';
  // Alt changes the typed character on macOS, so letters are read from the physical key there.
  const letter = e.altKey ? /^Key([A-Z])$/.exec(e.code)?.[1] : undefined;
  const key = e.code === 'Space' ? 'Space' : letter ?? (e.key.length === 1 ? e.key.toUpperCase() : e.key);
  return [e.ctrlKey || e.metaKey ? 'Ctrl' : '', e.altKey ? 'Alt' : '', e.shiftKey ? 'Shift' : '', key]
    .filter(Boolean)
    .join('+');
}

export function canBind(combo: string): boolean {
  return Boolean(combo) && !RESERVED.test(combo);
}

export function comboLabel(combo: string, mac: boolean): string {
  return combo
    .replace('Ctrl+', mac ? 'Cmd+' : 'Ctrl+')
    .replace('ArrowLeft', '←')
    .replace('ArrowRight', '→')
    .replace('ArrowUp', '↑')
    .replace('ArrowDown', '↓');
}

/** The shortcut that runs an action now; '' when off or when another action took it over. */
export function comboFor(action: HotkeyAction, bindings: KeyBindings): string {
  const own = bindings[action];
  if (own !== undefined) return own;
  const keys = HOTKEY_ACTIONS.find((item) => item.id === action)?.keys ?? '';
  return Object.values(bindings).includes(keys) ? '' : keys;
}

/** Gives an action a shortcut, taking it from any other changed action that had it. */
export function bindKey(bindings: KeyBindings, action: HotkeyAction, combo: string): KeyBindings {
  const next: KeyBindings = { ...bindings };
  for (const item of HOTKEY_ACTIONS) {
    if (combo && next[item.id] === combo) next[item.id] = '';
  }
  next[action] = combo;
  return next;
}

export function parseKeyBindings(raw: string): KeyBindings {
  try {
    const saved = JSON.parse(raw) as Record<string, unknown> | null;
    return Object.fromEntries(
      HOTKEY_ACTIONS.map(({ id }) => [id, saved?.[id]]).filter(
        ([, combo]) => combo === '' || (typeof combo === 'string' && canBind(combo)),
      ),
    );
  } catch {
    return {};
  }
}

export function actionOf(command: HotkeyCommand): HotkeyAction | null {
  if (command.type === 'seekBy') return command.seconds > 0 ? 'seekForward' : 'seekBack';
  return HOTKEY_ACTIONS.find((item) => item.id === command.type)?.id ?? null;
}
