import { useRef } from 'react'
import { MediaPlayer } from '../../ds/containers'
import { Button } from '../../ds/controls'
import { timecode } from '../Timeline/layout'
import { useReleasedMediaRef } from './mediaElementRelease'
import { useEditorMediaElement } from '../../lib/useEditorMediaElement'
import { publishUserActionMessage } from '../../lib/userActionFeedback'

export interface PreviewExactReviewState {
  url: string
  path: string
  rangeMs: [number, number]
  projectOrigin?: string
}

interface PreviewExactReviewProps {
  exact: PreviewExactReviewState
  exactNote: string | null
  saveBusy: boolean
  onSave: () => void
  onExit: () => void
}

export default function PreviewExactReview({
  exact,
  exactNote,
  saveBusy,
  onSave,
  onExit,
}: PreviewExactReviewProps) {
  const exactVideoRef = useRef<HTMLVideoElement>(null)
  const releasedExactVideoRef = useReleasedMediaRef(exactVideoRef)
  const exactSrc = useEditorMediaElement(exactVideoRef, exact.url, message => {
    publishUserActionMessage(message, { source: 'exact-review', code: 'media_connection_failed' })
  })
  return (
    <div className="pv-exact" data-cut-exact>
      <MediaPlayer className="pv-exact-player" label="Exact preview" failure="This section could not play. Go back to live and render it again.">
        <video ref={releasedExactVideoRef} className="pv-exact-video" src={exactSrc} autoPlay playsInline data-cut-exact-video />
      </MediaPlayer>
      <div className="pv-exact-bar">
        <span className="pv-chip pv-exact-chip" data-cut-exact-chip>
          EXACT · {timecode(exact.rangeMs[0])}–{timecode(exact.rangeMs[1])}
        </span>
        {exactNote && <span className="pv-snap-note" data-cut-exact-note>{exactNote}</span>}
        <Button
          size="sm"
          className="pv-exact-save"
          data-cut-action="save-section"
          tooltip="Save this rendered section to Assets as a reusable clip (shorts / highlights)"
          busy={saveBusy}
          onClick={onSave}
        >
          {saveBusy ? 'Saving' : 'Save to Assets'}
        </Button>
        <Button
          size="sm"
          data-cut-action="exit-exact"
          tooltip="Return to the live composite preview"
          onClick={onExit}
        >
          ← Back to live
        </Button>
      </div>
    </div>
  )
}
