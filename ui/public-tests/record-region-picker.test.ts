// ui/public-tests/record-region-picker.test.ts — bounded region-picker model
// and rendered-UI contract. This proves the present source slice is honest:
// a full DOM picker exists for a future capability bridge, while the live
// recorder hides a capability which cannot yet work, while retaining a
// fail-closed repair for any stale persisted Region state.

import assert from 'node:assert/strict'
import { createElement } from 'react'
import { register } from 'node:module'
import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { renderToStaticMarkup } from 'react-dom/server'
import {
  fitRegionToDisplay,
  nudgeRegion,
  REGION_PICKER_UNAVAILABLE,
  type RegionPickerCapability,
} from '../src/panels/Record/regionPickerModel'
import { displayEntries, windowEntries, WINDOW_LABEL_LIMIT } from '../src/panels/Record/recordingSourceList'
import { flattenEntries } from '../src/ds/inputs/selectModel'

// `tsx` uses a classic JSX transform for this source-only renderer while the
// product build uses react-jsx. Supply that factory before loading the TSX
// components; their normal Vite runtime stays automatic.
// The picker brings its own style file; the test loads it as an empty module.
register('./lib/css-module-loader.mjs', import.meta.url)
;(globalThis as typeof globalThis & { React?: { createElement: typeof createElement } }).React = { createElement }
const regionModule = await import('../src/panels/Record/RegionPickerOverlay')
const sourceControlModule = await import('../src/panels/Record/RecordingSourceControl')
const RegionPickerOverlay = regionModule.RegionPickerOverlay ?? regionModule.default?.RegionPickerOverlay
const RecordingSourceControl = sourceControlModule.RecordingSourceControl ?? sourceControlModule.default?.RecordingSourceControl
assert.ok(RegionPickerOverlay, 'Region picker test renderer resolved its named component export')
assert.ok(RecordingSourceControl, 'source chooser test renderer resolved its named component export')


const display = { uiId: 'display-ui-a', label: 'Built-in display', width: 1920, height: 1080 }
const capability: Extract<RegionPickerCapability, { availability: 'available' }> = {
  availability: 'available',
  displays: [display],
  lastRegion: { displayUiId: display.uiId, rect: { x: 100, y: 80, width: 800, height: 600 } },
}

{
  // The picker is drawn inside the shared Dialog, whose layer mounts after the first paint, so a static render is
  // empty by design: the rendered contract (roles, ids, the greyed Use button) is proved in the browser test, and
  // this block holds the source contract of the same facts.
  const source = readFileSync(fileURLToPath(new URL('../src/panels/Record/RegionPickerOverlay.tsx', import.meta.url)), 'utf8')
  assert.match(source, /<Dialog[\s\S]*data-cut-rec-region-picker/, 'the focused picker is the shared Dialog with a stable root selector')
  assert.match(source, /data-cut-rec-region-state=\{selection \? 'selected' : 'no-selection'\}/, 'a last region is not silently reused as the active selection')
  assert.match(source, /data-cut-rec-region-no-selection/, 'the no-selection state tells the user what to do')
  assert.match(source, /data-cut-rec-region-display\b/, 'the display choice has a stable action identity')
  assert.match(source, /'data-cut-action': 'record-region-cancel'/, 'the header close of the Dialog carries data-cut-action="record-region-cancel"')
  assert.match(source, /data-cut-action="record-region-cancel-footer"/, 'the footer Cancel action is explicit')
  assert.match(source, /data-cut-action="record-region-use-last"/, 'the prior region is an explicit suggestion action')
  assert.match(source, /Arrow keys move the selection\. Hold Shift to move farther\. Enter uses it; Escape cancels\./, 'keyboard alternatives are visible')
  assert.match(source, /data-cut-action="record-region-use"/, 'the footer Use button carries data-cut-action="record-region-use"')
  assert.match(source, /useControl\('record-region-use', \{ 'record\.region-no-selection': !selection \|\| !display \}\)/, 'Use this region waits for a selection and says why')
  assert.doesNotMatch(source, /disabled=/, 'no native disabled attribute on the picker controls')
  assert.doesNotMatch(source, /z-index|zIndex/, 'the picker holds no stacking number: its layer is the Dialog\'s')
}

{
  const sourceProps = {
    monitors: [
      { id: 'opaque-monitor-id-not-rendered', index: 1, name: 'Main display', width: 1920, height: 1080, primary: true },
      { id: 'opaque-monitor-id-not-rendered-2', index: 2, name: 'Presentation display', width: 2560, height: 1440, primary: false },
    ],
    monitorIdx: 1,
    windows: [{ id: 'opaque-window-id-not-rendered', title: 'Edit plan', app: 'ShellX Cut' }],
    windowTargetId: null,
    selectedWindowMissing: false,
    disabled: false,
    regionCapability: REGION_PICKER_UNAVAILABLE,
    onRefresh: () => {},
    onSourceKindChange: () => {},
    onMonitorChange: () => {},
    onWindowChange: () => {},
  } as const
  const displayHtml = renderToStaticMarkup(createElement(RecordingSourceControl, {
    ...sourceProps,
    sourceKind: 'display',
  }))
  assert.match(displayHtml, /data-cut-rec-source-kind="display"/, 'Display remains the current first-level source')
  assert.match(displayHtml, /data-cut-rec-source-kind-button="display"/, 'Display is available')
  assert.match(displayHtml, /data-cut-rec-source-kind-button="window"/, 'Window is available')
  assert.doesNotMatch(displayHtml, /data-cut-rec-source-kind-button="region"/, 'unavailable Region is not advertised as a dead control')
  // The list is Cut's own Select: closed, it draws only the chosen entry; the entries are read from their model.
  assert.match(displayHtml, /data-cut-rec-source="display"[^>]*data-cut-rec-monitor="1"/, 'the list carries its ids and the chosen display')
  assert.match(displayHtml, /data-cut-select-value="mon:1"/, 'the list shows the chosen display')
  assert.match(displayHtml, /Main display/, 'Display mode shows the chosen live display')
  assert.doesNotMatch(displayHtml, /<select/, 'no native list is drawn')
  assert.deepEqual(flattenEntries(displayEntries(sourceProps.monitors)).options.map((option) => option.value), ['mon:1', 'mon:2'], 'Display mode lists every live display')
  assert.match(flattenEntries(displayEntries(sourceProps.monitors)).options[1].label, /Presentation display/, 'the second display is named')
  assert.doesNotMatch(displayHtml, /Edit plan/, 'Display mode never mixes in application windows')
  assert.doesNotMatch(displayHtml, /opaque-monitor-id-not-rendered/, 'the UI contract never exposes a native monitor identity')

  const windowHtml = renderToStaticMarkup(createElement(RecordingSourceControl, {
    ...sourceProps,
    sourceKind: 'window',
  }))
  assert.match(windowHtml, /data-cut-rec-source-kind="window"/, 'Window selection has its own first-level state')
  assert.match(windowHtml, /Choose an application…/, 'Window mode starts with an explicit no-selection option')
  assert.deepEqual(flattenEntries(windowEntries(sourceProps.windows)).options.map((option) => [option.value, option.label]),
    [['', 'Choose an application…'], ['win:opaque-window-id-not-rendered', 'Edit plan — ShellX Cut']], 'Window mode lists live application windows')
  assert.doesNotMatch(windowHtml, /Main display/, 'Window mode never mixes in displays')
  assert.doesNotMatch(windowHtml, /mon:/, 'Window mode never carries a display value')
  const longTitle = 'A'.repeat(200)
  const [, longEntry] = flattenEntries(windowEntries([{ id: 'w9', title: longTitle, app: 'Browser' }])).options
  assert.ok(longEntry.label.length <= WINDOW_LABEL_LIMIT + 1 && longEntry.label.endsWith('— Browser'), 'a long title is cut and keeps the application')
  assert.equal(longEntry.props?.['aria-label'], `${longTitle} — Browser`, 'the whole title is the entry name')
  assert.equal(longEntry.title, `${longTitle} — Browser`, 'and its tooltip')

  const staleRegionHtml = renderToStaticMarkup(createElement(RecordingSourceControl, {
    ...sourceProps,
    sourceKind: 'region',
  }))
  assert.match(staleRegionHtml, /data-cut-rec-source-kind="display"/, 'a stale unavailable Region state repairs to the safe visible mode')
  assert.doesNotMatch(staleRegionHtml, /data-cut-rec-region-ready/, 'a stale state cannot expose the future picker path')

  const linuxPortalHtml = renderToStaticMarkup(createElement(RecordingSourceControl, {
    ...sourceProps,
    sourceKind: 'window',
    allowWindow: false,
    windowCaptureSupported: false,
    monitors: [],
    windows: [],
    windowTargetId: 'old-window-id',
    selectedWindowMissing: true,
  }))
  assert.match(linuxPortalHtml, /data-cut-rec-source-kind="display"/, 'a saved Window source renders as Display when Doctor refuses Window capture')
  assert.doesNotMatch(linuxPortalHtml, /data-cut-rec-source-kind-button="window"|Choose an application|data-cut-rec-window-missing/, 'unsupported Window has no dead choice or stale error')
  assert.match(linuxPortalHtml, /Choose what to share in the system picker when you start/, 'portal Display explains the next action')

  const emptySupportedWindows = renderToStaticMarkup(createElement(RecordingSourceControl, {
    ...sourceProps,
    sourceKind: 'window',
    windows: [],
  }))
  assert.match(emptySupportedWindows, /data-cut-rec-source-kind-button="window"/, 'a temporarily empty supported window list does not remove Window')
  assert.match(emptySupportedWindows, /Choose an application…/, 'supported Window retains an honest empty state')
}

{
  const fitted = fitRegionToDisplay({ x: 1_800, y: 900, width: 800, height: 500 }, display)
  assert.deepEqual(fitted, { x: 1_120, y: 580, width: 800, height: 500 }, 'oversize/off-edge input is contained inside its one display')
  const atEdge = nudgeRegion({ x: 0, y: 0, width: 400, height: 300 }, display, 'left')
  assert.deepEqual(atEdge, { x: 0, y: 0, width: 400, height: 300 }, 'arrow movement never crosses a display edge')
  const fast = nudgeRegion({ x: 100, y: 100, width: 400, height: 300 }, display, 'down', true)
  assert.deepEqual(fast, { x: 100, y: 120, width: 400, height: 300 }, 'Shift-arrow uses the documented faster nudge')
}

console.log('PASS recorder region-picker bounded UI and geometry contract')
