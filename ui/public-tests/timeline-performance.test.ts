import { strict as assert } from 'node:assert'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { pxToMs } from '../src/panels/Timeline/layout'
import type { LaidItem } from '../src/panels/Timeline/layout'
import { buildTimelineVisibleRangeIndex } from '../src/panels/Timeline/timelineVisibleRangeIndex'

const uiRoot = resolve(import.meta.dirname, '..')

function longFormItems(trackCount: number, clipsPerTrack: number): LaidItem[] {
  const items: LaidItem[] = []
  for (let track = 0; track < trackCount; track += 1) {
    for (let clip = 0; clip < clipsPerTrack; clip += 1) {
      const startMs = clip * 4_000
      items.push({
        id: `t${track}-c${clip}`,
        kind: 'video',
        contentClass: 'video',
        trackId: `v${track}`,
        startMs,
        editorialStartMs: startMs,
        durMs: 4_000,
        label: `clip ${track}:${clip}`,
        asset: `asset-${track}`,
        srcInMs: startMs,
        srcOutMs: startMs + 4_000,
      })
    }
  }
  return items
}

// A two-second 240 Hz scroll input coalesced into 120 animation-frame updates,
// planned against the real visible-range index. 250 px/s enables the windowed
// thumbnail planner; a 1000 px lane shows four seconds, or one clip on each of
// the six tracks.
const trackCount = 6
const longForm = longFormItems(trackCount, 600)
const longFormIndex = buildTimelineVisibleRangeIndex(longForm)
const zoom = 5
const laneWidthPx = 1_000
let examinedEntries = 0
const ranges = Array.from({ length: 120 }, (_, index) => {
  const startMs = pxToMs(index * 1_000, zoom)
  const endMs = pxToMs(index * 1_000 + laneWidthPx, zoom)
  const visible = longFormIndex.query(startMs, endMs)
  examinedEntries += visible.examinedEntries
  return { startMs, endMs, visibleItems: visible.items.length, offscreenItems: longForm.length - visible.items.length }
})
assert.deepEqual(ranges[0], { startMs: 0, endMs: 4_000, visibleItems: 6, offscreenItems: 3_594 })
assert.deepEqual(ranges.at(-1), { startMs: 476_000, endMs: 480_000, visibleItems: 6, offscreenItems: 3_594 })
assert.equal(examinedEntries, 3_191, 'the index examines far fewer entries than a scan of 3600 items on each of 120 updates')

const rangeItems = [
  longFormItems(1, 1)[0],
  { ...longFormItems(1, 1)[0], id: 'long', startMs: 1_000, durMs: 12_000 },
  { ...longFormItems(1, 1)[0], id: 'before', startMs: 0, durMs: 500 },
  { ...longFormItems(1, 1)[0], id: 'after', startMs: 14_000, durMs: 4_000 },
]
const rangeIndex = buildTimelineVisibleRangeIndex(rangeItems)
for (const [startMs, endMs] of [[0, 1_000], [4_000, 5_000], [12_999, 14_000], [14_000, 15_000]]) {
  const expected = rangeItems.filter((item) => item.startMs + item.durMs > startMs && item.startMs < endMs).map((item) => item.id)
  assert.deepEqual(rangeIndex.query(startMs, endMs).items.map((item) => item.id), expected, `range ${startMs}-${endMs} preserves exact source-order intersections`)
}
assert.deepEqual(rangeIndex.query(4_000, 4_000), { items: [], examinedEntries: 0 })

const trackRow = readFileSync(resolve(uiRoot, 'src/panels/Timeline/TimelineTrackRow.tsx'), 'utf8')
const timeline = readFileSync(resolve(uiRoot, 'src/panels/Timeline/index.tsx'), 'utf8')
const windowedThumbnails = readFileSync(resolve(uiRoot, 'src/panels/Timeline/useWindowedThumbnails.ts'), 'utf8')
assert.match(trackRow, /const TimelineTrackRow = memo\(function TimelineTrackRow/, 'memo must own the track-row render')
assert.match(timeline, /const openTrackMenu = useCallback/, 'track-menu handler must retain identity across scroll state updates')
assert.match(timeline, /onOpenTrackMenu=\{openTrackMenu\}/, 'memoized rows must receive the stable track-menu handler')
assert.match(windowedThumbnails, /buildTimelineVisibleRangeIndex\(allItems\)/, 'thumbnail planning must index stable timeline geometry')
assert.match(windowedThumbnails, /visibleRangeIndex\.query\(viewLeftMs, viewRightMs\)\.items/, 'thumbnail planning must only inspect viewport intersections')

console.log('timeline performance probe passed')
