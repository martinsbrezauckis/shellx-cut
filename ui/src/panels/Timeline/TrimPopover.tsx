// TrimPopover.tsx — the pro-trim popover: SLIP / SLIDE / ROLL steppers.
// Role: the discoverable human surface for the trim trio (edit.slip /
// edit.slide_edit / edit.roll). Frame-accurate stepper rows — each click
// dispatches ONE op (individually undoable, review-rail visible); the verb's
// honest refusal (no neighbor / no headroom / crossfaded cut) surfaces as an
// inline sentence instead of a silent no-op. Roll targets the cut at the CLIP'S
// RIGHT EDGE (clip end → next clip).
// Callers: panels/Timeline/index.tsx (clip context menu → "Trim…").
// Deps: lib/client callVerb, the shared Popover (modal) and Button.

import { useState } from 'react'
import { linkedTrimFailure, linkedTrimNotice } from './linkedTrimFeedback'
import { Button } from '../../ds/controls'
import { Notice } from '../../ds/feedback'
import { Popover } from '../../ds/overlays'
import { callVerb } from '../../lib/client'
import { messageWithNextStep } from '../../lib/jobFailureText'
import { Hint } from '../../components/Hint'

interface TrimPopoverProps {
  x: number
  y: number
  clipId: string
  trackId: string
  /** EDITORIAL end of the clip = the roll target cut (clip → next).
   * edit.roll keys at_ms on the engine's cumulative clip-duration-sum clock,
   * which diverges from the drawn (laid) end after an upstream crossfade —
   * the caller (openTrimPopover) supplies editorialStartMs + durMs. */
  clipEndMs: number
  fps: number
  onClose: () => void
}

/** Keep a fixed popover inside the window (8 px margin). Still used by the voiceover popover (wp12a), which sits in the same
 *  timeline and has not moved onto the shared popover yet; removed with it. */
export function clampPopover(el: HTMLElement, x: number, y: number): void {
  const margin = 8
  const rect = el.getBoundingClientRect()
  el.style.left = `${Math.max(margin, Math.min(x, window.innerWidth - rect.width - margin))}px`
  el.style.top = `${Math.max(margin, Math.min(y, window.innerHeight - rect.height - margin))}px`
}

type Kind = 'slip' | 'slide' | 'roll'

const STEPS = [-10, -1, 1, 10]
const unreachable = () => ({ ok: false as const, error: { message: 'Could not reach the program. Check the connection and try again.' } })

export default function TrimPopover({ x, y, clipId, trackId, clipEndMs, fps, onClose }: TrimPopoverProps) {
  const [note, setNote] = useState<string | null>(null)
  // The roll cut moves as we roll it — track the live seam position locally so
  // repeated clicks keep addressing the same (moved) cut.
  const [seamMs, setSeamMs] = useState(clipEndMs)
  const frame = Math.max(1, Math.round(1000 / (fps || 30)))

  const run = async (kind: Kind, frames: number) => {
    const by = frames * frame
    setNote(null)
    if (kind === 'slip') {
      const r = await callVerb('edit.slip', { linked: true, clip: clipId, by_ms: by, rationale: `user slip ${clipId} ${frames > 0 ? '+' : ''}${frames}f` }).catch(unreachable)
      if (!r.ok) setNote(linkedTrimFailure(r.error) ?? messageWithNextStep(r.error, 'The edit could not be applied.'))
      else setNote(linkedTrimNotice(r.result))
    } else if (kind === 'slide') {
      const r = await callVerb('edit.slide_edit', { linked: true, clip: clipId, by_ms: by, rationale: `user slide ${clipId} ${frames > 0 ? '+' : ''}${frames}f` }).catch(unreachable)
      if (!r.ok) setNote(linkedTrimFailure(r.error) ?? messageWithNextStep(r.error, 'The edit could not be applied.'))
      else setNote(linkedTrimNotice(r.result))
    } else {
      const r = await callVerb('edit.roll', { linked: true, track: trackId, at_ms: seamMs, by_ms: by, rationale: `user roll cut @ ${seamMs}ms ${frames > 0 ? '+' : ''}${frames}f` }).catch(unreachable)
      if (!r.ok) setNote(linkedTrimFailure(r.error) ?? messageWithNextStep(r.error, 'The edit could not be applied.'))
      else { setSeamMs((s) => s + by); setNote(linkedTrimNotice(r.result)) }
    }
  }

  const row = (kind: Kind, label: string, hint: string) => (
    <Hint as="div" className="tl-trimpop__row" data-cut-trim-row={kind} tip={hint}>
      <span className="tl-trimpop__label">{label}</span>
      <span className="tl-trimpop__btns">
        {STEPS.map((f) => (
          <Button
            key={f}
            size="sm"
            data-cut-trim-step={`${kind}:${f}`}
            tooltip={`${label} ${f > 0 ? '+' : ''}${f} frame${Math.abs(f) === 1 ? '' : 's'}`}
            onClick={() => void run(kind, f)}
          >
            {f > 0 ? `+${f}` : f}
          </Button>
        ))}
      </span>
    </Hint>
  )

  return (
    <Popover
      modal
      at={{ x, y }}
      size="md"
      title="Trim clip"
      description={`Frame steps at ${fps || 30} fps. Every click is one undoable edit.`}
      onClose={() => onClose()}
      data-cut-trim-popover=""
      backdropProps={{ 'data-cut-trim-backdrop': '' }}
      actions={<Button data-cut-trim-close="" onClick={onClose}>Done</Button>}
    >
      {row('slip', 'Slip', 'Shift WHICH source content plays — position and length stay')}
      {row('slide', 'Slide', 'Move this clip between its neighbors — they absorb the change')}
      {row('roll', 'Roll cut →', 'Move the cut between this clip and the NEXT one')}
      {note && <Notice tone="warning"><span data-cut-trim-note="">{note}</span></Notice>}
    </Popover>
  )
}
