import { useState } from 'react'
import { Button } from '../../ds/controls'
import { Dialog } from '../../ds/overlays'
import { humanFailureMessage, missingVideoToolsMessage } from '../../lib/userActionFeedback'
import { FRAME_DETAIL_LIMIT, type PreviewFrameFailure } from './PreviewPoster'

export function PreviewFrameError({ failure }: { failure: PreviewFrameFailure }) {
  const [detailsOpen, setDetailsOpen] = useState(false)
  const setup = missingVideoToolsMessage({ ok: false, error: failure.error })
  const sentence = humanFailureMessage(setup ? { message: setup } : failure.error, 'The frame request failed.')
  return (
    <div className="pv-frame-error pv-frame-error--response" data-cut-preview-frame-error role="alert"
      data-cut-preview-media-problem="frame" data-cut-frame-status={failure.status ?? 'network'}
      data-cut-frame-code={failure.error.code.slice(0, FRAME_DETAIL_LIMIT)} data-cut-frame-message={failure.error.message.slice(0, FRAME_DETAIL_LIMIT)} data-cut-frame-cause={failure.error.cause?.slice(0, FRAME_DETAIL_LIMIT)} data-cut-frame-next-step={failure.error.suggested_action?.slice(0, FRAME_DETAIL_LIMIT)}
      data-cut-frame-url={failure.url.slice(0, FRAME_DETAIL_LIMIT)}>
      <div className="pv-offline__copy">
        <strong data-cut-preview-media-problem-title>Frame unavailable.</strong>
      </div>
      <Button size="sm" data-cut-action="preview-frame-details" onClick={() => setDetailsOpen(true)}>Details</Button>
      {detailsOpen && <Dialog className="pv-frame-details" title="Preview frame details" size="sm" onClose={() => setDetailsOpen(false)}>
        <p data-cut-preview-media-problem-detail>{sentence}</p>
      </Dialog>}
    </div>
  )
}
