import { strict as assert } from 'node:assert'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { RecordingSettingsTabs } from '../src/panels/Record/RecordingSettingsTabs'
import { RecordingVideoTimerControl } from '../src/panels/Record/RecordingVideoTimerControl'

const html = renderToStaticMarkup(createElement(RecordingSettingsTabs, {
  pages: {
    camera: 'Camera fields',
    background: 'Background fields',
    timer: 'Timer fields',
    timing: 'Start, length & pause fields',
    quality: 'Quality fields',
  },
}))

const tabs = [...html.matchAll(/<button[^>]*role="tab"[^>]*>/g)].map(([tag]) => tag)
const panels = [...html.matchAll(/<div[^>]*role="tabpanel"[^>]*>/g)].map(([tag]) => tag)
assert.equal(tabs.length, 5)
assert.equal(panels.length, 5)
assert.deepEqual(tabs.map((tag) => tag.match(/data-cut-rec-settings-tab="([^"]+)"/)?.[1]),
  ['camera', 'background', 'timer', 'timing', 'quality'])
assert.match(tabs[0], /aria-selected="true"/)
assert.match(tabs[0], /tabindex="0"/)
assert.equal(tabs.slice(1).filter((tag) => tag.includes('aria-selected="false"')).length, 4)
assert.equal(panels.filter((tag) => tag.includes(' hidden=""')).length, 4)
for (const [index, tab] of tabs.entries()) {
  const panelId = tab.match(/aria-controls="([^"]+)"/)?.[1]
  assert.ok(panelId, 'every tab points to a panel')
  assert.ok(panels[index].includes(`id="${panelId}"`))
}
assert.ok(html.includes('Camera fields'))
assert.ok(html.includes('Quality fields'), 'inactive page content stays mounted so drafts survive tab changes')

const timerBase = {
  status: { state: 'not_started' as const, message: 'Starts with recording.' },
  recording: false,
  disabled: false,
  liveSupported: true,
  onTimerChange: () => {},
  onTimerControl: () => {},
}
const timerHtml = renderToStaticMarkup(createElement(RecordingVideoTimerControl, {
  ...timerBase, timer: { kind: 'elapsed' },
}))
assert.match(timerHtml, /data-cut-rec-video-timer-mode="elapsed"[^>]*aria-pressed="true"/)
assert.match(timerHtml, /Active on-video timer: Count up/)
assert.match(timerHtml, /Apply timer/)
assert.doesNotMatch(timerHtml, /data-cut-rec-scene=/, 'timer settings contain no scene cards')

const live = (overrides: Record<string, unknown>) => renderToStaticMarkup(createElement(RecordingVideoTimerControl, {
  ...timerBase, timer: { kind: 'elapsed' }, recording: true, ...overrides,
} as never))

// A recording whose engine cannot change the timer: one sentence replaces the buttons.
const fixed = live({ liveSupported: false })
assert.match(fixed, /The video timer is fixed for this recording\./)
assert.doesNotMatch(fixed, /data-cut-rec-video-timer-action=/, 'no live button is drawn when the timer is fixed')

// A timer that was off when the recording started: one sentence in place of the buttons.
const off = live({ timer: { kind: 'off' } })
assert.match(off, /The video timer was off when this recording started\./)
assert.doesNotMatch(off, /data-cut-rec-video-timer-action=/)

// Running: ONE flipping button, Pause (never Resume), beside Reset, Restart and End.
const running = live({ status: { state: 'running', message: 'Timer running.' } })
assert.match(running, /data-cut-action="record-video-timer-pause"[^>]*data-cut-rec-video-timer-action="pause"/)
assert.doesNotMatch(running, /data-cut-action="record-video-timer-resume"/, 'Resume is not drawn while the timer runs')
for (const id of ['reset', 'restart', 'end']) assert.match(running, new RegExp(`data-cut-action="record-video-timer-${id}"`))
assert.doesNotMatch(running, /aria-disabled="true"/, 'a running timer greys nothing')

// Paused: the same place shows Resume.
const paused = live({ status: { state: 'paused', message: 'Timer paused.' } })
assert.match(paused, /data-cut-action="record-video-timer-resume"[^>]*data-cut-rec-video-timer-action="resume"/)
assert.doesNotMatch(paused, /data-cut-action="record-video-timer-pause"/, 'Pause is not drawn while the timer is paused')

// Ended: Pause and End wait with the reason; Reset and Restart stay usable.
const ended = live({ status: { state: 'ended', message: 'Timer ended.' } })
assert.match(ended, /data-cut-action="record-video-timer-pause"[^>]*aria-disabled="true"[^>]*data-cut-availability-rule="record.timer-ended"/)
assert.match(ended, /data-cut-action="record-video-timer-end"[^>]*aria-disabled="true"/)
assert.doesNotMatch(ended, /data-cut-action="record-video-timer-reset"[^>]*aria-disabled/)

// Pause and resume on for the next recording: the tab is one sentence with its step.
const pausing = renderToStaticMarkup(createElement(RecordingVideoTimerControl, { ...timerBase, timer: { kind: 'elapsed' }, pauseOn: true }))
assert.match(pausing, /Turn off Pause and resume to use this\./)
assert.doesNotMatch(pausing, /data-cut-rec-video-timer-mode=/)

// A start or a save in progress holds the setup form with one line.
const saving = renderToStaticMarkup(createElement(RecordingVideoTimerControl, { ...timerBase, timer: { kind: 'elapsed' }, lock: 'saving' }))
assert.match(saving, /Wait for the recording to finish saving\./)
assert.match(saving, /data-cut-action="rec-video-timer-apply"[^>]*aria-disabled="true"/)

console.log('PASS Recording settings tabs and dedicated video timer contract')
