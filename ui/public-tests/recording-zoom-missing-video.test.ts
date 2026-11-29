import { test } from 'node:test'
import assert from 'node:assert/strict'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { RecordingZoomRefresh } from '../src/panels/Inspector/RecordingZoomParts'

test('missing video offers rebuild even when the zoom plan is not stale', () => {
  const html = renderToStaticMarkup(createElement(RecordingZoomRefresh, {
    stale: false, missingVideo: true, updating: false, progress: 0, refresh() {}, availability: { state: 'ready' },
  }))
  assert.match(html, /The video file is missing\. Update video rebuilds it\./)
  assert.match(html, /data-cut-action="recording-zoom-refresh"[^>]*>.*Update video/)
  assert.doesNotMatch(html, /Changes are not in the video yet/)
})
