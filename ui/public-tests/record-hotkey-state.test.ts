import assert from 'node:assert/strict'

import { createUiObservableState, type UiStateSource } from '../src/app/uiControlState'

function stateWith(extra: Partial<UiStateSource>) {
  return createUiObservableState({
    revision: 1,
    layout: {
      workspaceMode: 'edit', leftCollapsed: false, leftTab: 'assets', findSurface: 'find-media',
      railCollapsed: false, railPinned: false, rightTab: 'properties',
    },
    generateTab: 'templates', wizardOpen: false, envOpen: false, envCategory: 'about', commentsOpen: false,
    activeDrawer: null, highlight: null, playheadMs: 0, selectedClipIds: [], exportRange: null, project: null,
    dom: { activeReviewTab: null, rightBodyTab: null, rightBodyStatus: null, rightRecoverySelector: null, dialogs: [], aboutVersion: null, uiSourceContentManifestSha256: null },
    ...extra,
  } as unknown as UiStateSource)
}

// The recording shortcut state rides in ui.state, including why it failed.
assert.deepEqual(stateWith({}).record_hotkey, { state: 'unknown', scope: 'unknown', reason: null, problem: null })
assert.deepEqual(stateWith({
  recordHotkey: {
    schema: 'shellx-cut/record-hotkey-capability@1', state: 'unavailable', scope: 'focused_only',
    backend: 'native_global_shortcut', enabled: false, can_enable: false,
    reason: 'Global F9 could not be registered: already registered.',
  },
}).record_hotkey, {
  state: 'unavailable', scope: 'focused_only', reason: 'Global F9 could not be registered: already registered.',
  problem: { cause: 'Another program already uses F9.', next_step: 'Close that program or change its shortcut, then restart ShellX Cut.', detail: null },
})

// The shell's sentence reaches ui.state clean: no control characters, bounded, home paths cut to their last part; `problem.detail` likewise.
const dirty = stateWith({
  recordHotkey: {
    schema: 'shellx-cut/record-hotkey-capability@1', state: 'disabled', scope: 'focused_only', backend: 'gnome_custom_keybinding',
    enabled: false, can_enable: true,
    reason: `Global F9 is unavailable (cannot use /home/someone/.cache/cut/y.sock\nand \u001b[31m${'z'.repeat(500)}); F9 still works while ShellX Cut is focused.`,
  },
}).record_hotkey
assert.ok(dirty.reason && Array.from(dirty.reason).length <= 160 && !/[\u0000-\u001f]|someone/.test(dirty.reason), 'reason is clean and bounded')
assert.ok(dirty.problem?.detail && Array.from(dirty.problem.detail).length <= 160 && !/[\u0000-\u001f]|someone/.test(dirty.problem.detail), 'detail is clean and bounded')

console.log('record hotkey state: ok')
