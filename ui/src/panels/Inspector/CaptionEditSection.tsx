import { useState } from 'react'
import { callVerb } from '../../lib/client'
import { useControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { TextArea } from '../../ds/inputs'
import { failureText } from './inspectorFeedback'
import { TemporalRange } from '../../components/TemporalNavigation'

export interface CaptionEditSectionProps {
  clipId: string
  text: string
  rangeMs: [number, number]
  onSeek: (atMs: number) => void
}

/** Selected caption clip editor. Updates caption text in place via captions.set_text. */
export default function CaptionEditSection({ clipId, text, rangeMs, onSeek }: CaptionEditSectionProps) {
  const [draft, setDraft] = useState(text)
  const [note, setNote] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const trimmed = draft.trim()
  const dirty = trimmed.length > 0 && trimmed !== text.trim()
  const textAnswer = useControl('caption-edit-text')
  const saveAnswer = useControl('caption-save-text', { 'inspector.nothing-to-save-text': !dirty })
  const save = async () => {
    if (!dirty || busy) return
    setBusy(true)
    setNote(null)
    const r = await callVerb('captions.set_text', {
      clip: clipId,
      text: trimmed,
      rationale: 'inspector: edit caption text',
    })
    setBusy(false)
    if (r.ok) {
      setNote('Caption updated')
      document.dispatchEvent(new CustomEvent('cut:show-composed'))
    } else {
      setNote(failureText(r, 'The caption could not be updated. Try again.'))
    }
    setTimeout(() => setNote(null), 4000)
  }
  return (
    <div className="insp__group" data-cut-inspector-group="caption-edit">
      <div className="insp__group-title">Caption text</div>
      <div className="insp__field">
        <TextArea prose
          data-cut-caption-edit-text
          aria-label="Caption text"
          rows={2}
          value={draft}
          placeholder="Caption text…"
          availability={textAnswer}
          onChange={(e) => setDraft(e.target.value)}
          onSubmitKey={() => void save()}
        />
      </div>
      <div className="insp__row">
        <Button
          data-cut-action="caption-save-text"
          tooltip="Replace this caption's words."
          shortcut="Ctrl+Enter"
          busy={busy}
          availability={saveAnswer}
          onClick={() => void save()}
        >{busy ? 'Saving…' : 'Save text'}</Button>
        <TemporalRange
          rangeMs={rangeMs}
          separator=" – "
          className="insp__hint"
          data={{ 'data-cut-caption-edit-range': clipId }}
          tooltip="Seek to the start of this caption's exact timeline range"
          onActivate={onSeek}
        />
      </div>
      <p className="insp__hint">Edit the caption's words here. To style all captions, deselect the clip; to delete it, right-click it on the timeline.</p>
      {note && <p className="insp__hint" data-cut-caption-edit-note>{note}</p>}
    </div>
  )
}
