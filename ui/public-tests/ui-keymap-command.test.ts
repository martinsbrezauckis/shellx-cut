import assert from 'node:assert/strict'
import { handleKeymapCommand } from '../src/app/keymapCommand'
import { createUiObservableState, type UiStateSource } from '../src/app/uiControlState'
const values = new Map<string, string>()
Object.assign(globalThis, {
  localStorage: { getItem: (key: string) => values.get(key) ?? null, setItem: (key: string, value: string) => values.set(key, value), removeItem: (key: string) => values.delete(key) },
  CustomEvent: class { constructor(public type: string) {} },
  document: { dispatchEvent: () => true },
})
const read = () => handleKeymapCommand({ operation: 'read' })
assert.equal(read().ok, true)
const initial = read().data as { actions: Array<{ id: string; binding: string; default_binding: string; changed: boolean }>; active_profile: null }
assert.equal(initial.active_profile, null)
assert.equal(initial.actions.length, 24) // 24 since Duplicate clip (Ctrl+D) joined the editor keys
values.set('cut.keymap', JSON.stringify({ 'timeline.split': 'S' }))
const legacy = (read().data as { actions: Array<{ id: string; changed: boolean; overridden: boolean }> }).actions.find((a) => a.id === 'timeline.split')
assert.equal(legacy?.changed, false)
assert.equal(legacy?.overridden, true)
assert.equal(handleKeymapCommand({ operation: 'reset', action: 'timeline.split' }).changed, true, 'reset removes an explicit default override')
values.set('cut.keymap', JSON.stringify({ 'timeline.snap': 'S' }))
assert.equal(handleKeymapCommand({ operation: 'bind', action: 'timeline.split', binding: 'S' }).changed, false, 'an existing binding is a no-op even if another action conflicts')
values.delete('cut.keymap')
assert.equal(initial.actions.find((a) => a.id === 'timeline.split')?.binding, 'S')
assert.equal(handleKeymapCommand({ operation: 'bind', action: 'timeline.split', binding: 'X' }).ok, true)
assert.equal(handleKeymapCommand({ operation: 'bind', action: 'timeline.split', binding: 'X' }).changed, false)
assert.equal(handleKeymapCommand({ operation: 'bind', action: 'timeline.snap', binding: 'X' }).ok, false)
assert.equal(handleKeymapCommand({ operation: 'bind', action: 'timeline.snap', binding: 'F9' }).ok, false)
assert.equal(handleKeymapCommand({ operation: 'bind', action: 'timeline.snap', binding: 'bad+key' }).ok, false)
for (const args of [
  { operation: 'bind', action: 'missing', binding: 'X' },
  { operation: 'bind', action: 'timeline.snap', binding: 'Enter' },
  { operation: 'preset', preset: 'missing' },
  { operation: 'invalid' },
  { operation: 'read', action: 'timeline.split' },
  { operation: 'import', profile: '{' },
]) {
  const refusal = handleKeymapCommand(args)
  assert.equal(refusal.ok, false)
  assert.ok(refusal.message && refusal.suggested_action)
}
const before = values.get('cut.keymap')
const badProfile = handleKeymapCommand({ operation: 'import', profile: JSON.stringify({ schema: 'shellx-cut/keymap@1', bindings: { 'timeline.split': 'bad+key', unknown: 'X' } }) })
assert.equal(badProfile.ok, false)
assert.equal((badProfile.data as { issues: string[] }).issues.length, 2)
assert.equal(values.get('cut.keymap'), before)
assert.equal(handleKeymapCommand({ operation: 'import', profile: ' '.repeat(65537) }).ok, false)
const exported = handleKeymapCommand({ operation: 'export' }).data as { profile: string }
assert.equal(JSON.parse(exported.profile).bindings['timeline.split'], 'X')
assert.equal(handleKeymapCommand({ operation: 'reset', action: 'timeline.split' }).ok, true)
assert.equal(handleKeymapCommand({ operation: 'import', profile: exported.profile }).ok, true)
assert.equal((read().data as typeof initial).actions.find((a) => a.id === 'timeline.split')?.binding, 'X')
assert.equal(handleKeymapCommand({ operation: 'reset_all' }).ok, true)
assert.equal(handleKeymapCommand({ operation: 'preset', preset: 'resolve' }).ok, true)
assert.equal(handleKeymapCommand({ operation: 'clear', action: 'timeline.split' }).changed, true)
const state = createUiObservableState({ revision: 1, layout: { workspaceMode: 'edit', leftCollapsed: false, leftTab: 'assets', findSurface: 'find-media', railCollapsed: false, railPinned: false, rightTab: 'properties' }, generateTab: 'templates', wizardOpen: false, envOpen: false, envCategory: 'about', commentsOpen: false, activeDrawer: null, highlight: null, playheadMs: 0, selectedClipIds: [], exportRange: null, project: null, dom: { theme: 'dark', activeReviewTab: null, rightBodyTab: null, rightBodyStatus: null, rightRecoverySelector: null, dialogs: [], aboutVersion: null, uiSourceContentManifestSha256: null, previewMediaProblem: null, previewView: null } } as UiStateSource)
assert.equal(state.keymap.changed_count, 1)
assert.equal(state.keymap.active_profile, null)
assert.equal((read().data as typeof initial).actions.find((a) => a.id === 'timeline.split')?.binding, '')
assert.equal(handleKeymapCommand({ operation: 'clear', action: 'timeline.split' }).changed, false)
const cleared = (handleKeymapCommand({ operation: 'export' }).data as { profile: string }).profile
assert.equal(handleKeymapCommand({ operation: 'reset_all' }).ok, true)
assert.equal(handleKeymapCommand({ operation: 'import', profile: cleared }).ok, true)
assert.equal((read().data as typeof initial).actions.find((a) => a.id === 'timeline.split')?.binding, '')
values.clear()
Object.assign(localStorage, { setItem: () => { throw new Error('unavailable') }, removeItem: () => { throw new Error('unavailable') } })
assert.equal(handleKeymapCommand({ operation: 'reset_all' }).ok, false, 'unavailable shortcut storage is reported')
assert.equal(handleKeymapCommand({ operation: 'bind', action: 'timeline.split', binding: 'X' }).ok, false)
// Codes and the returned row (coordinator's addition at the merge).
values.clear()
Object.assign(localStorage, { setItem: (key: string, value: string) => values.set(key, value), removeItem: (key: string) => values.delete(key) })
assert.equal(handleKeymapCommand({ operation: 'bind', action: 'missing', binding: 'X' }).code, 'not_found')
assert.equal(handleKeymapCommand({ operation: 'bind', action: 'timeline.snap', binding: 'S' }).code, 'conflict')
assert.equal(handleKeymapCommand({ operation: 'bind', action: 'timeline.snap', binding: 'bad+key' }).code, 'invalid_args')
const bound = handleKeymapCommand({ operation: 'bind', action: 'timeline.split', binding: 'X' })
assert.equal((bound.data as { action: { id: string; binding: string; conflict: boolean } }).action.binding, 'X')
// Another action takes the freed default; a reset of the first restores it into a visible conflict.
assert.equal(handleKeymapCommand({ operation: 'bind', action: 'timeline.snap', binding: 'S' }).ok, true)
const resetIntoConflict = handleKeymapCommand({ operation: 'reset', action: 'timeline.split' })
assert.equal(resetIntoConflict.ok, true)
assert.equal(resetIntoConflict.changed, true)
assert.deepEqual((({ id, binding, conflict }) => ({ id, binding, conflict }))((resetIntoConflict.data as { action: { id: string; binding: string; conflict: boolean } }).action), { id: 'timeline.split', binding: 'S', conflict: true })
assert.equal((handleKeymapCommand({ operation: 'clear', action: 'timeline.snap' }).data as { action: { conflict: boolean; binding: string } }).action.binding, '')
console.log('PASS shortcut commands')
