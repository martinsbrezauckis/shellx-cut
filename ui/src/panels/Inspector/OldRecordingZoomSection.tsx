import { useEffect, useState } from 'react'
import InspectorSection from '../../components/inspector/InspectorSection'
import { callVerb } from '../../lib/client'
import { userVerbFailureMessage } from '../../lib/userActionFeedback'
import { useControl } from '../../lib/availability'
import { Button } from '../../ds/controls'

export function OldRecordingZoomSection({
  clip,
  revision,
}: {
  clip: string
  revision?: string | null
}) {
  const [busy, setBusy] = useState(false)
  const [errorText, setErrorText] = useState<string | null>(null)
  const editableAnswer = useControl('recording-make-editable')

  useEffect(() => {
    setErrorText(null)
  }, [clip, revision])

  const makeEditable = () => {
    setBusy(true)
    setErrorText(null)
    callVerb('screen_record.make_editable', { clip })
      .then((reply) => {
        setBusy(false)
        if (!reply.ok) {
          setErrorText(
            userVerbFailureMessage(reply, 'This recording could not be made editable. Try again.')
              ?? 'This recording could not be made editable. Try again.',
          )
        }
      })
      .catch(() => {
        setBusy(false)
        setErrorText('This recording could not be made editable. Try again.')
      })
  }

  return (
    <InspectorSection title="Zoom" sectionKey="recording-zoom">
      <div className="insp__group">
        <p className="insp__hint">
          Turn this earlier recording into editable zooms and camera. The original video stays.
        </p>
        <div className="insp__row">
          <Button
            data-cut-action="recording-make-editable"
            busy={busy}
            availability={editableAnswer}
            onClick={makeEditable}
          >
            {busy ? 'Making editable…' : 'Make editable'}
          </Button>
        </div>
        {errorText && (
          <p role="alert" className="insp__hint insp__hint--error" data-cut-status="recording-make-editable-error">{errorText}</p>
        )}
      </div>
    </InspectorSection>
  )
}
