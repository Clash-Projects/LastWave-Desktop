import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  resolveHotkeyCommand,
  SEEK_STEP_SEC,
  SEEK_STEP_SHIFT_SEC,
} from './hotkeyActions.ts';

function key(overrides) {
  return {
    key: '',
    code: '',
    ctrlKey: false,
    metaKey: false,
    altKey: false,
    shiftKey: false,
    defaultPrevented: false,
    repeat: false,
    ...overrides,
  };
}

test('Ctrl+Alt+P/N/B transport shortcuts work even while typing', () => {
  const opts = { isTyping: true, hasTrack: true, hasModalOpen: false };
  assert.deepEqual(resolveHotkeyCommand(key({ key: 'p', ctrlKey: true, altKey: true }), opts), { type: 'togglePlay' });
  assert.deepEqual(resolveHotkeyCommand(key({ key: 'n', ctrlKey: true, altKey: true }), opts), { type: 'next' });
  assert.deepEqual(resolveHotkeyCommand(key({ key: 'b', ctrlKey: true, altKey: true }), opts), { type: 'previous' });
  assert.equal(resolveHotkeyCommand(key({ key: 'n', ctrlKey: true, altKey: true, repeat: true }), opts), null);
});

test('Typing suppresses plain Space, arrows, M, and Q while preserving Ctrl+K/F and zoom', () => {
  const typingOpts = { isTyping: true, hasTrack: true, hasModalOpen: false };
  assert.equal(resolveHotkeyCommand(key({ key: ' ', code: 'Space' }), typingOpts), null);
  assert.equal(resolveHotkeyCommand(key({ key: 'ArrowRight' }), typingOpts), null);
  assert.equal(resolveHotkeyCommand(key({ key: 'm' }), typingOpts), null);
  assert.deepEqual(resolveHotkeyCommand(key({ key: 'k', ctrlKey: true }), typingOpts), { type: 'toggleCommandPalette' });
  assert.deepEqual(resolveHotkeyCommand(key({ key: '=', ctrlKey: true, code: 'Equal' }), typingOpts), { type: 'zoomIn' });
});

test('Ctrl/Cmd+Left/Right changes tracks once per press', () => {
  const opts = { isTyping: false, hasTrack: true, hasModalOpen: false };
  for (const modifier of [{ ctrlKey: true }, { metaKey: true }]) {
    for (const [arrow, command] of [['ArrowRight', 'next'], ['ArrowLeft', 'previous']]) {
      const event = key({ key: arrow, ...modifier });
      assert.deepEqual(resolveHotkeyCommand(event, opts), { type: command });
      assert.equal(resolveHotkeyCommand({ ...event, repeat: true }, opts), null);
      assert.equal(resolveHotkeyCommand({ ...event, shiftKey: true }, opts), null);
      assert.equal(resolveHotkeyCommand({ ...event, altKey: true }, opts), null);
      assert.equal(resolveHotkeyCommand({ ...event, defaultPrevented: true }, opts), null);
      assert.equal(resolveHotkeyCommand({ ...event, isComposing: true }, opts), null);
      assert.equal(resolveHotkeyCommand(event, { ...opts, isTyping: true }), null);
      assert.equal(resolveHotkeyCommand(event, { ...opts, hasModalOpen: true }), null);
    }
  }
});

test('Arrow seek scales between 5s normal and 15s Shift+Arrow while Alt+Arrow navigates history', () => {
  const opts = { isTyping: false, hasTrack: true, hasModalOpen: false };
  assert.deepEqual(resolveHotkeyCommand(key({ key: 'ArrowRight' }), opts), { type: 'seekBy', seconds: SEEK_STEP_SEC });
  assert.deepEqual(resolveHotkeyCommand(key({ key: 'ArrowRight', shiftKey: true }), opts), { type: 'seekBy', seconds: SEEK_STEP_SHIFT_SEC });
  assert.deepEqual(resolveHotkeyCommand(key({ key: 'ArrowLeft', shiftKey: true }), opts), { type: 'seekBy', seconds: -SEEK_STEP_SHIFT_SEC });
  assert.deepEqual(resolveHotkeyCommand(key({ key: 'ArrowLeft', altKey: true }), opts), { type: 'historyBack' });
});

test('F11 and Escape respect track presence and open modal dialogs', () => {
  assert.equal(resolveHotkeyCommand(key({ key: 'F11' }), { isTyping: false, hasTrack: false, hasModalOpen: false }), null);
  assert.deepEqual(resolveHotkeyCommand(key({ key: 'F11' }), { isTyping: true, hasTrack: true, hasModalOpen: false }), { type: 'toggleFullscreen' });
  assert.equal(resolveHotkeyCommand(key({ key: 'Escape' }), { isTyping: false, hasTrack: true, hasModalOpen: true }), null);
  assert.deepEqual(resolveHotkeyCommand(key({ key: 'Escape' }), { isTyping: false, hasTrack: true, hasModalOpen: false }), { type: 'escape' });
});

test('Shift+Delete resolves deleteLocalFiles command when not typing or in a modal', () => {
  const ready = { isTyping: false, hasTrack: true, hasModalOpen: false };
  assert.deepEqual(resolveHotkeyCommand(key({ key: 'Delete', shiftKey: true }), ready), { type: 'deleteLocalFiles' });
  assert.equal(resolveHotkeyCommand(key({ key: 'Delete', shiftKey: true }), { ...ready, isTyping: true }), null);
  assert.equal(resolveHotkeyCommand(key({ key: 'Delete', shiftKey: true }), { ...ready, hasModalOpen: true }), null);
});
