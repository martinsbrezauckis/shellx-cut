import assert from 'node:assert/strict'
import { test } from 'node:test'
import { readFileSync } from 'node:fs'
import { clipSelectionCue } from '../src/panels/Timeline/clipSelectionCue.ts'

test('selection cue names the selected state and the ruler seek route', () => {
  assert.match(clipSelectionCue(true), /Selected clip/)
  assert.match(clipSelectionCue(false), /Click to select/)
  for (const selected of [true, false]) assert.match(clipSelectionCue(selected), /ruler above tracks to move the playhead/)
})

test('normal and sub-frame clips expose selection to the debug path', () => {
  const source = readFileSync(new URL('../src/panels/Timeline/ClipView.tsx', import.meta.url), 'utf8')
  assert.equal((source.match(/data-cut-clip-selected=\{selected \? 'true' : 'false'\}/g) ?? []).length, 2)
  assert.equal((source.match(/selectionCue/g) ?? []).length >= 5, true)
})
