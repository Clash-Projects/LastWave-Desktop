import { actionOf, comboOf, HOTKEY_ACTIONS, type HotkeyAction, type KeyBindings } from './keyBindings.ts';

export const SEEK_STEP_SEC = 5;
export const SEEK_STEP_SHIFT_SEC = 15;

export interface HotkeyEventLike {
  key: string;
  code: string;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
  defaultPrevented: boolean;
  repeat?: boolean;
  isComposing?: boolean;
}

export type HotkeyCommand =
  | { type: 'togglePlay' }
  | { type: 'next' }
  | { type: 'previous' }
  | { type: 'toggleCommandPalette' }
  | { type: 'focusSearch' }
  | { type: 'zoomIn' }
  | { type: 'zoomOut' }
  | { type: 'resetZoom' }
  | { type: 'toggleFullscreen' }
  | { type: 'escape' }
  | { type: 'historyBack' }
  | { type: 'historyForward' }
  | { type: 'seekBy'; seconds: number }
  | { type: 'toggleMute' }
  | { type: 'toggleQueue' };

interface HotkeyOptions {
  isTyping: boolean;
  hasTrack: boolean;
  hasModalOpen: boolean;
}

function commandFor(action: HotkeyAction, e: HotkeyEventLike, options: HotkeyOptions): HotkeyCommand | null {
  if (options.isTyping && !e.ctrlKey && !e.metaKey && !e.altKey) return null;
  if (options.hasModalOpen && action !== 'toggleCommandPalette') return null;
  if (action === 'seekForward') return { type: 'seekBy', seconds: SEEK_STEP_SEC };
  if (action === 'seekBack') return { type: 'seekBy', seconds: -SEEK_STEP_SEC };
  if (e.repeat || (!options.hasTrack && (action === 'togglePlay' || action === 'toggleFullscreen'))) return null;
  return { type: action };
}

/**
 * Resolves a keyboard event into a deterministic app hotkey command.
 * Returns null when the key should pass through to focused controls or text inputs.
 */
export function resolveHotkeyCommand(
  e: HotkeyEventLike,
  options: HotkeyOptions,
  bindings: KeyBindings = {},
): HotkeyCommand | null {
  if (e.defaultPrevented || e.isComposing) return null;
  const combo = comboOf(e);
  const changed = combo && HOTKEY_ACTIONS.find((item) => bindings[item.id] === combo);
  if (changed) return commandFor(changed.id, e, options);

  const command = resolveDefault(e, options);
  const action = command && actionOf(command);
  return action && bindings[action] !== undefined ? null : command;
}

function resolveDefault(e: HotkeyEventLike, options: HotkeyOptions): HotkeyCommand | null {
  const lower = e.key.toLowerCase();

  // Ctrl+Alt+P/N/B transport works even while typing in inputs.
  if (e.ctrlKey && e.altKey && !e.metaKey) {
    if (e.repeat) return null;
    if (lower === 'p') return { type: 'togglePlay' };
    if (lower === 'n') return { type: 'next' };
    if (lower === 'b') return { type: 'previous' };
    return null;
  }

  // Palette, search focus, and UI zoom shortcuts work across the shell.
  if ((e.ctrlKey || e.metaKey) && !e.altKey) {
    if (!e.shiftKey && (e.key === 'ArrowRight' || e.key === 'ArrowLeft')) {
      if (options.isTyping || options.hasModalOpen || e.repeat) return null;
      return { type: e.key === 'ArrowRight' ? 'next' : 'previous' };
    }
    if (!e.shiftKey && lower === 'k') return { type: 'toggleCommandPalette' };
    if (!e.shiftKey && lower === 'f') return { type: 'focusSearch' };
    if (e.key === '+' || e.key === '=' || e.code === 'Equal' || e.code === 'NumpadAdd') {
      return { type: 'zoomIn' };
    }
    if (!e.shiftKey && (e.key === '-' || e.key === '_' || e.code === 'Minus' || e.code === 'NumpadSubtract')) {
      return { type: 'zoomOut' };
    }
    if (!e.shiftKey && (e.key === '0' || e.code === 'Digit0' || e.code === 'Numpad0')) {
      return { type: 'resetZoom' };
    }
    return null;
  }

  if (e.key === 'Escape' && !e.ctrlKey && !e.altKey && !e.metaKey) {
    if (options.hasModalOpen || e.repeat) return null;
    return { type: 'escape' };
  }

  if (e.key === 'F11' && !e.ctrlKey && !e.altKey && !e.metaKey) {
    if (e.repeat || !options.hasTrack) return null;
    return { type: 'toggleFullscreen' };
  }

  if (options.isTyping) return null;

  if (e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey) {
    if (e.key === 'ArrowRight') return { type: 'historyForward' };
    if (e.key === 'ArrowLeft') return { type: 'historyBack' };
    return null;
  }

  if (e.ctrlKey || e.metaKey || e.altKey) return null;

  if (e.code === 'Space') {
    return options.hasTrack ? { type: 'togglePlay' } : null;
  }
  if (e.key === 'ArrowRight') {
    return { type: 'seekBy', seconds: e.shiftKey ? SEEK_STEP_SHIFT_SEC : SEEK_STEP_SEC };
  }
  if (e.key === 'ArrowLeft') {
    return { type: 'seekBy', seconds: -(e.shiftKey ? SEEK_STEP_SHIFT_SEC : SEEK_STEP_SEC) };
  }
  if (!e.shiftKey && lower === 'm') return { type: 'toggleMute' };
  if (!e.shiftKey && lower === 'q') return { type: 'toggleQueue' };

  return null;
}
