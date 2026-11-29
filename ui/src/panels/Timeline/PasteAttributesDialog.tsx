// PasteAttributesDialog.tsx — the "Paste attributes…" checkbox dialog.
// Role: pick WHICH attribute categories of the copied clip to paste onto the
// selected clips, then dispatch ONE edit.paste_attributes call (a pure
// orchestrator server-side: auto-checkpoint + existing replay-safe sub-verbs).
// The dialog reports the verb's honest outcome inline (applied / skipped /
// failed) instead of closing blind. The shared Dialog draws it in the layer root
// (dimmed background, app inert, focus kept), so the timeline panel cannot clip it.
// Callers: panels/Timeline/index.tsx (context menu + Ctrl+Alt+V). Deps: lib/client callVerb, shared Dialog.

import { useState } from 'react'
import { Button, Checkbox } from '../../ds/controls'
import { Dialog } from '../../ds/overlays'
import { Notice } from '../../ds/feedback'
import { callVerb } from '../../lib/client'
import { messageWithNextStep } from '../../lib/jobFailureText'
import { useControl } from '../../lib/availability/Greying'
import { conditionsOf } from './clipMenuFacts'

type Category = 'grade' | 'transform' | 'speed' | 'volume' | 'effects'

const CATEGORIES: Array<{ key: Category; label: string; hint: string }> = [
  { key: 'grade', label: 'Color grade', hint: 'Contrast, brightness, saturation, gamma, temperature, LUT' },
  { key: 'transform', label: 'Transform & crop', hint: 'Position, scale, opacity and source crop' },
  { key: 'speed', label: 'Speed', hint: 'Playback speed factor' },
  { key: 'volume', label: 'Volume & fades', hint: 'Clip gain and fade in/out' },
  { key: 'effects', label: 'Effects & EQ', hint: 'The full effects list and audio EQ' },
]

/** The words of the outcomes (place text, not grey rules). */
export const PASTE_FAILED = 'The attributes could not be pasted. Try again.'
export const PASTE_PARTIAL = 'Some attributes were not pasted. Open Edit history to go back.'

interface PasteAttributesDialogProps {
  fromClip: string
  toClips: string[]
  onClose: () => void
}

export default function PasteAttributesDialog({ fromClip, toClips, onClose }: PasteAttributesDialogProps) {
  const [which, setWhich] = useState<Set<Category>>(new Set(['grade', 'transform', 'speed', 'volume', 'effects']))
  const [busy, setBusy] = useState(false)
  const [note, setNote] = useState<{ tone: 'warning' | 'info'; text: string } | null>(null)
  const apply = useControl('paste-attributes-apply', conditionsOf(which.size === 0 && 'timeline.paste-attributes-none'))

  const toggle = (c: Category) =>
    setWhich((w) => {
      const n = new Set(w)
      if (n.has(c)) n.delete(c)
      else n.add(c)
      return n
    })

  const run = async () => {
    if (which.size === 0 || busy) return
    setBusy(true)
    setNote(null)
    const r = await callVerb('edit.paste_attributes', {
      from_clip: fromClip,
      to_clips: toClips,
      which: [...which],
      rationale: `user paste attributes (${[...which].join('+')}) onto ${toClips.length} clip(s)`,
    }).catch(() => ({ ok: false as const, error: { message: 'Could not reach the program. Check the connection and try again.' } }))
    setBusy(false)
    if (!r.ok) {
      setNote({ tone: 'warning', text: messageWithNextStep(r.error, PASTE_FAILED) })
      return
    }
    const res = r.result as { status?: string; skipped?: string[] }
    if (res.status === 'failed') {
      setNote({ tone: 'warning', text: PASTE_PARTIAL })
      return
    }
    // success: surface what was left out (if anything), then close shortly.
    if (res.skipped && res.skipped.length > 0) {
      setNote({ tone: 'info', text: `Pasted. Left out: ${res.skipped.join('; ')}.` })
      window.setTimeout(onClose, 1600)
    } else {
      onClose()
    }
  }

  return (
    <Dialog
      size="sm"
      title="Paste attributes"
      description={<span data-cut-pa-summary="">{`Choose what to copy onto ${toClips.length} selected clip${toClips.length === 1 ? '' : 's'}.`}</span>}
      busy={busy}
      busyLabel="Pasting attributes"
      onClose={() => onClose()}
      closeProps={{ 'data-cut-pa-close': '' }}
      data-cut-paste-attributes=""
      data-cut-pa-source={fromClip}
      data-cut-pa-target-count={toClips.length}
      scrimProps={{ 'data-cut-pa-backdrop': '' }}
      footer={
        <>
          <Button variant="quiet" data-cut-pa-cancel="" onClick={onClose}>Cancel</Button>
          <Button variant="primary" data-cut-pa-apply="" data-cut-action="paste-attributes-apply" availability={apply} reasonPlace="inline" busy={busy} onClick={() => void run()}>
            {busy ? 'Pasting attributes' : 'Apply'}
          </Button>
        </>
      }
    >
      <div className="tl-pa__list">
        {CATEGORIES.map((c) => (
          <Checkbox
            key={c.key}
            data-cut-pa-check={c.key}
            label={c.label}
            hint={c.hint}
            checked={which.has(c.key)}
            onChange={() => toggle(c.key)}
          />
        ))}
      </div>
      {note && <Notice tone={note.tone}><span data-cut-pa-note="">{note.text}</span></Notice>}
    </Dialog>
  )
}
