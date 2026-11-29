// The floating toolbar above the selected words: Cut, Ignore, Mute (or Add to reel in
// Highlight reel mode). It exists FOR a selection, so it is not drawn without one
// (GREYING.md P3 i). Its buttons keep the editor's selection: a press does not take focus.

import type { MouseEvent } from 'react'
import { useControl } from '../../lib/availability'
import { Button, IconButton } from '../../ds/controls'
import { Icon } from '../../icons'
import { fmtTc } from '../Review/shared'
import { reelAddConditions } from './transcriptAvailability'

export interface TranscriptCutToolbarProps {
  x: number
  y: number
  location: 'timeline' | 'source'
  count: number
  displayFromMs: number
  displayToMs: number
  reelMode: boolean
  /** The selection's file and the file the reel is locked to (null = empty tray). */
  selectionAsset: string
  reelAsset: string | null
  ignored: boolean
  muted: boolean
  onAddToReel: () => void
  onCut: () => void
  onIgnore: () => void
  onUnignore: () => void
  onMute: () => void
  onUnmute: () => void
  onClear: () => void
}

const keepSelection = (e: MouseEvent) => e.preventDefault()

export default function TranscriptCutToolbar(p: TranscriptCutToolbarProps) {
  const addToReel = useControl('add-to-reel', reelAddConditions({ reelAsset: p.reelAsset, selectionAsset: p.selectionAsset }))
  const words = `${p.count} word${p.count === 1 ? '' : 's'}`
  return (
    <div
      className="tx__cut-toolbar"
      style={{ left: p.x, top: p.y }}
      data-cut-toolbar=""
      {...(p.location === 'timeline' ? { 'data-cut-timeline-cutbar': '' } : {})}
    >
      {p.reelMode ? (
        <Button size="sm" data-cut-action="add-to-reel" availability={addToReel} onMouseDown={keepSelection} onClick={p.onAddToReel}>
          Add to reel
        </Button>
      ) : (
        <>
          {p.location === 'timeline' ? (
            <Button size="sm" data-cut-action="timeline-cut-words" onMouseDown={keepSelection} onClick={p.onCut}>Cut {words}</Button>
          ) : (
            <Button size="sm" data-cut-action="cut-words" onMouseDown={keepSelection} onClick={p.onCut}>Cut {words}</Button>
          )}
          {p.ignored ? (
            <Button size="sm" data-cut-action="unignore-words" tooltip="Use these words again in generated captions and reels" onMouseDown={keepSelection} onClick={p.onUnignore}>
              Unignore
            </Button>
          ) : (
            <Button size="sm" data-cut-action="ignore-words" tooltip="Hide these words from generated captions and reels without cutting or muting" onMouseDown={keepSelection} onClick={p.onIgnore}>
              Ignore
            </Button>
          )}
          {p.muted ? (
            <Button size="sm" data-cut-action="unmute-words" tooltip="Remove the silence over these words; other muted sections stay" onMouseDown={keepSelection} onClick={p.onUnmute}>
              Unmute
            </Button>
          ) : (
            <Button size="sm" data-cut-action="mute-words" tooltip="Silence these words in place; timing and sync stay unchanged" onMouseDown={keepSelection} onClick={p.onMute}>
              Mute
            </Button>
          )}
        </>
      )}
      <span className="tx__cut-tc">
        {p.location === 'timeline' ? 'Timeline ' : ''}{fmtTc(p.displayFromMs)} – {fmtTc(p.displayToMs)}
      </span>
      {p.location === 'timeline' ? (
        <IconButton size="xs" data-cut-action="timeline-clear-sel" label="Clear selected transcript words" tooltip="Clear selection" icon={<Icon name="close" size={14} />} onClick={p.onClear} />
      ) : (
        <IconButton size="xs" data-cut-action="clear-sel" label="Clear selected transcript words" tooltip="Clear selection" icon={<Icon name="close" size={14} />} onClick={p.onClear} />
      )}
    </div>
  )
}
