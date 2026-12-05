import { useRef } from 'react'
import { Button } from '../../ds/controls'
import { Dialog } from '../../ds/overlays'
import type { RecordingResumeQuestionData } from './recordingPause'

export function RecordingResumeQuestion({ question, onChooseSource, onCameraOnly, onStop, onDismiss }: {
  question: RecordingResumeQuestionData
  onChooseSource: () => void
  onCameraOnly: () => void
  onStop: () => void
  onDismiss: () => void
}) {
  const chooseRef = useRef<HTMLButtonElement>(null)
  return (
    <Dialog
      role="alertdialog"
      title="Can’t resume recording"
      description={question.message}
      initialFocusRef={chooseRef}
      onClose={onDismiss}
      closeLabel="Keep recording paused"
      closeProps={{ 'data-cut-action': 'rec-resume-question', 'data-cut-part': 'close' }}
      data-cut-rec-resume-question=""
      footer={(
        <>
          {question.choices.includes('stop') && (
            <Button data-cut-action="record-resume-stop" onClick={onStop}>Stop and save</Button>
          )}
          {question.choices.includes('camera_only') && (
            <Button data-cut-action="record-resume-camera-only" onClick={onCameraOnly}>Continue with camera only</Button>
          )}
          {question.choices.includes('choose_another_source') && (
            <Button ref={chooseRef} variant="primary" data-cut-action="record-resume-choose-source" onClick={onChooseSource}>Choose another source</Button>
          )}
        </>
      )}
    />
  )
}
