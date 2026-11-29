import assert from 'node:assert/strict'
import { handleThemeCommand } from '../src/app/themeCommand'
import { createUiObservableState, readUiDomState, type UiStateSource } from '../src/app/uiControlState'

const values = new Map<string, string>()
const attrs = new Map<string, string>()
const events: unknown[] = []
const dataset: { theme?: string } = {}
Object.assign(globalThis, {
  localStorage: { getItem: (key: string) => values.get(key) ?? null, setItem: (key: string, value: string) => values.set(key, value) },
  CustomEvent: class { constructor(public type: string, public init: { detail: unknown }) {} },
  document: { documentElement: { dataset, setAttribute: (key: string, value: string) => { attrs.set(key, value); if (key === 'data-theme') dataset.theme = value }, removeAttribute: (key: string) => { attrs.delete(key); if (key === 'data-theme') delete dataset.theme } }, dispatchEvent: (event: unknown) => events.push(event), querySelector: () => null },
})
assert.equal(readUiDomState().theme, 'dark')
assert.deepEqual(handleThemeCommand('light'), { theme: 'light', changed: true })
assert.equal(values.get('cut.theme'), 'light')
assert.equal(attrs.get('data-theme'), 'light')
assert.equal(readUiDomState().theme, 'light')
const snapshot = createUiObservableState({
  revision: 1, layout: { workspaceMode: 'edit', leftCollapsed: false, leftTab: 'assets', findSurface: 'find-media', railCollapsed: false, railPinned: false, rightTab: 'properties' },
  generateTab: 'templates', wizardOpen: false, envOpen: false, envCategory: 'about', commentsOpen: false,
  activeDrawer: null, highlight: null, playheadMs: 0, selectedClipIds: [], exportRange: null, project: null, dom: readUiDomState(),
} as UiStateSource)
assert.equal(snapshot.theme, 'light')
assert.equal((events[0] as { type: string }).type, 'cut:theme-changed')
assert.deepEqual(handleThemeCommand('light'), { theme: 'light', changed: false })
assert.deepEqual(handleThemeCommand('dark'), { theme: 'dark', changed: true })
assert.equal(attrs.has('data-theme'), false)
assert.equal(values.get('cut.theme'), 'dark')
Object.assign(localStorage, { setItem: () => { throw new Error('storage unavailable') } })
assert.deepEqual(handleThemeCommand('light'), { theme: 'light', changed: true })
assert.equal(readUiDomState().theme, 'light', 'the active appearance is visible even when storage is unavailable')
assert.deepEqual(handleThemeCommand('light'), { theme: 'light', changed: false })
console.log('PASS theme command applies, persists and reports changes')
