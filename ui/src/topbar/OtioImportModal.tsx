import { displayMediaPath } from '../lib/mediaPath'
import { Icon } from '../icons'
import { Button } from '../ds/controls/index'
import { Dialog } from '../ds/overlays/index'
import { Notice } from '../ds/feedback/index'
import { useControl } from '../lib/availability'
import './otio-import.css'
import { Hint } from '../components/Hint'

export interface OtioTrackPreview {
  name: string
  kind: 'video' | 'audio' | string
  clips: number
  gaps: number
  duration_ms: number
}

export interface OtioImportPreview {
  status: 'preview'
  projectOrigin?: string
  path: string
  source_hash: string
  name: string
  tracks: OtioTrackPreview[]
  track_count: number
  clips: number
  gaps: number
  media_references: number
  media_available: number
  media_missing: number
  missing_clips: number
  missing_sources: string[]
  source_format?: { width: number; height: number; fps: number } | null
  format_policy: 'preserve_project'
}

interface OtioImportModalProps {
  preview: OtioImportPreview
  busy: boolean
  error: string | null
  onCancel: () => void
  onConfirm: () => void
}

function fileTail(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path
}

function duration(ms: number): string {
  const seconds = Math.max(0, Math.round(ms / 1000))
  const minutes = Math.floor(seconds / 60)
  return `${minutes}:${String(seconds % 60).padStart(2, '0')}`
}

export default function OtioImportModal({ preview, busy, error, onCancel, onConfirm }: OtioImportModalProps) {
  // The import is one call and cannot be stopped half way: Cancel and Close grey with one sentence, shown in the
  // footer while it runs. Replace timeline is the control that started the work and shows its own busy state.
  const leave = useControl('otio-cancel', { 'topbar.otio-importing': busy })
  const leaveClose = useControl('otio-close', { 'topbar.otio-importing': busy })
  const format = preview.source_format
    ? `${preview.source_format.width}x${preview.source_format.height} @ ${preview.source_format.fps} fps`
    : 'Not declared'
  return (
    <Dialog
      title="Import timeline"
      className="otio-modal"
      data-cut-otio-import
      busy={busy}
      busyLabel={leave.state !== 'ready' ? leave.reason : undefined}
      meta="One undoable timeline operation"
      closeLabel="Close"
      closeProps={{ 'data-cut-otio-close': '' }}
      closeAvailability={busy ? leaveClose : undefined}
      onClose={() => onCancel()}
      footer={
        <>
          <Button data-cut-action="otio-cancel" data-cut-otio-cancel availability={leave} onClick={onCancel}>Cancel</Button>
          <Button variant="primary" data-cut-otio-confirm busy={busy} onClick={onConfirm}>
            {busy ? 'Importing' : 'Replace timeline'}
          </Button>
        </>
      }
    >
      <div className="otio-body">
        <div className="otio-source">
          <Hint as="strong" tip={displayMediaPath(preview.path)}>{fileTail(preview.path)}</Hint>
          {preview.name && <span>{preview.name}</span>}
        </div>
        <dl className="otio-summary">
          <div><dt>Tracks</dt><dd>{preview.track_count}</dd></div>
          <div><dt>Clips</dt><dd>{preview.clips}</dd></div>
          <div><dt>Gaps</dt><dd>{preview.gaps}</dd></div>
          <div data-state={preview.media_missing > 0 ? 'warning' : 'ready'}>
            <dt>Media</dt><dd>{preview.media_available}/{preview.media_references}</dd>
          </div>
        </dl>
        <div className="otio-track-list" data-cut-otio-track-list>
          {preview.tracks.map((track, index) => (
            <div className="otio-track" key={`${track.kind}-${track.name}-${index}`}>
              <Icon name={track.kind === 'audio' ? 'audioClip' : 'videoClip'} size={14} />
              <span className="otio-track-name">{track.name || `${track.kind} ${index + 1}`}</span>
              <span>{track.clips} clip{track.clips === 1 ? '' : 's'}</span>
              <span>{duration(track.duration_ms)}</span>
            </div>
          ))}
        </div>
        <div className="otio-format">
          <span>Source format</span><strong>{format}</strong>
          <small>Current project format stays unchanged</small>
        </div>
        {preview.media_missing > 0 && (
          <Notice tone="warning" live="off" data-cut-otio-missing>
            {preview.missing_clips} offline clip{preview.missing_clips === 1 ? '' : 's'} will remain as timed gaps.
            {preview.missing_sources.length > 0 && <small className="otio-missing-sources">{preview.missing_sources.join(', ')}</small>}
          </Notice>
        )}
        {error && <Notice tone="error" live="assertive" data-cut-otio-error>{error}</Notice>}
      </div>
    </Dialog>
  )
}
