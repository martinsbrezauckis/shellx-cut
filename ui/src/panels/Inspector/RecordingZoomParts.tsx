import type { RecordingZoomListResult } from '../../lib/client'
import type { ControlAnswer } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { List, Row } from '../../ds/containers'
import { Progress } from '../../ds/feedback'
import { zoomLabel } from './recordingZoomModel'

export function RecordingZoomList({ segments, selected, select }: {
  segments: RecordingZoomListResult['segments']
  selected: string
  select: (id: string) => void
}) {
  return (
    <div className="insp__group">
      <span className="insp__label" id="recording-zoom-list-label">Zoom segments</span>
      {/* Picking a zoom is reading: it works on a locked track, so the rows take no availability. */}
      <List label="Zoom segments" selection="single" className="insp__zoom-list" density="dense">
        {segments.map((segment) => (
          <Row
            key={segment.id}
            as="div"
            rowKey={segment.id}
            data-cut-recording-zoom-select={segment.id}
            selected={selected === segment.id}
            primary={zoomLabel(segment)}
            onChoose={() => select(segment.id)}
            onActivate={() => select(segment.id)}
          />
        ))}
      </List>
      {segments.length === 0 && <p className="insp__hint">No zooms yet. Add one at the playhead.</p>}
    </div>
  )
}

export function RecordingZoomRefresh({ stale, missingVideo = false, updating, progress, refresh, availability }: {
  stale: boolean
  missingVideo?: boolean
  /** The video is being rebuilt: the button shows its own work. */
  updating: boolean
  progress: number
  refresh: () => void
  availability: ControlAnswer
}) {
  return (
    <>
      {(stale || missingVideo) && (
        <div role="status" className="insp__group">
          <p className="insp__hint">{missingVideo
            ? 'The video file is missing. Update video rebuilds it.' : 'Changes are not in the video yet.'}</p>
          <Button data-cut-action="recording-zoom-refresh" busy={updating} availability={availability} onClick={refresh}>
            {updating ? 'Updating video…' : 'Update video'}
          </Button>
        </div>
      )}
      {updating && <Progress label="Updating video" value={Math.round(progress * 100)} />}
    </>
  )
}

export function RecordingZoomRedo({ confirm, setConfirm, redo, availability }: {
  confirm: boolean
  setConfirm: (confirm: boolean) => void
  redo: () => void
  availability: ControlAnswer
}) {
  return (
    <>
      <Button data-cut-action="recording-zoom-redo" availability={availability} onClick={() => setConfirm(true)}>Redo automatic zooms</Button>
      {confirm && (
        <div className="insp__group">
          <p className="insp__hint">Replace automatic zooms? Your own zooms stay.</p>
          <div className="insp__row">
            <Button data-cut-action="recording-zoom-redo-confirm" availability={availability} onClick={() => { setConfirm(false); redo() }}>
              Redo automatic zooms
            </Button>
            <Button data-cut-action="recording-zoom-redo-cancel" onClick={() => setConfirm(false)}>Cancel</Button>
          </div>
        </div>
      )}
    </>
  )
}
