import { useLayoutEffect, useRef, useState } from 'react'
import { callVerb } from '../../lib/client'
import { useControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { TextArea } from '../../ds/inputs'
import { failureText } from './inspectorFeedback'

export interface TitleEditSectionProps {
  clipId: string
  text: string
}

/** Selected title clip editor. Re-renders the placed title in place via title.update. */
export default function TitleEditSection({ clipId, text }: TitleEditSectionProps) {
  const [draft, setDraft] = useState(text)
  const pendingSave = useRef<TitleEditSectionProps | null>(null)
  useLayoutEffect(() => {
    // A save can finish after more typing. Consume its echo once so undo and redo still replace the draft.
    const saved = pendingSave.current
    pendingSave.current = null
    if (saved?.clipId !== clipId || saved.text !== text) setDraft(text)
  }, [clipId, text])
  const [note, setNote] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const trimmed = draft.trim()
  const dirty = trimmed.length > 0 && trimmed !== text.trim()
  // Inside the track-locked group both answers are the group's; otherwise the
  // text can be saved only once it is a real change.
  const textAnswer = useControl('title-edit-text')
  const saveAnswer = useControl('title-save-text', { 'inspector.nothing-to-save-text': !dirty })
  const save = async () => {
    if (!dirty || busy) return
    setBusy(true)
    setNote(null)
    pendingSave.current = { clipId, text: trimmed }
    const r = await callVerb('title.update', {
      clip: clipId,
      text: trimmed,
      rationale: 'inspector: edit title text',
    })
    setBusy(false)
    if (r.ok) {
      setNote('Title updated')
      document.dispatchEvent(new CustomEvent('cut:show-composed'))
    } else {
      pendingSave.current = null
      setNote(failureText(r, 'The title could not be updated. Try again.'))
    }
    setTimeout(() => setNote(null), 4000)
  }
  return (
    <div className="insp__group" data-cut-inspector-group="title-edit">
      <div className="insp__group-title">Title text</div>
      <div className="insp__field">
        <TextArea prose
          data-cut-title-edit-text
          aria-label="Title text"
          rows={2}
          value={draft}
          placeholder="Title text…"
          availability={textAnswer}
          onChange={(e) => setDraft(e.target.value)}
          onSubmitKey={() => void save()}
        />
      </div>
      <div className="insp__row">
        <Button
          data-cut-action="title-save-text"
          tooltip="Re-render this title with new words."
          shortcut="Ctrl+Enter"
          busy={busy}
          availability={saveAnswer}
          onClick={() => void save()}
        >{busy ? 'Saving…' : 'Save text'}</Button>
      </div>
      <p className="insp__hint">Edit the title's words here. Style the title in the Title tool.</p>
      {note && <p className="insp__hint" data-cut-title-edit-note>{note}</p>}
    </div>
  )
}
