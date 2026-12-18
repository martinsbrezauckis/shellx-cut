import { useMemo, useState } from 'react'
import { Loading, Notice } from '../../ds/feedback'
import { frameUrl, type Project } from '../../lib/client'
import { formatTemporalTime } from '../../lib/formatTemporalTime'
import { useEditorMediaUrl } from '../../lib/useEditorMediaUrl'
import { layoutTrack } from '../Timeline/layout'

// Cut draws transparent title and shape movies without a playback proxy.
// Sample one use in the current sequence, independent of the moving playhead.
// The middle of the laid clip avoids a typical entrance or exit animation.
function titleSample(project: Project, assetId: string): number | null {
  for (const track of project.tracks) {
    if (track.kind !== 'video' || track.visible === false) continue
    const use = layoutTrack(track).find(item => item.asset === assetId && item.durMs > 0)
    if (use) return Math.floor(use.startMs + use.durMs / 2)
  }
  return null
}

export function DrawnTitlePreview({ project, assetId }: { project: Project; assetId: string }) {
  const atMs = useMemo(() => titleSample(project, assetId), [project, assetId])
  if (atMs === null) return (
    <Notice data-cut-source-title-preview="unused">
      This overlay has no clip on a visible track in this sequence. Choose All uses to find it or drag it from Assets to an overlay track.
    </Notice>
  )
  const resource = frameUrl(atMs, project.project_revision, true)
  return <TitleFrame key={resource} atMs={atMs} resource={resource} />
}

function TitleFrame({ atMs, resource }: { atMs: number; resource: string }) {
  const [state, setState] = useState<'loading' | 'ready' | 'failed'>('loading')
  const fail = () => setState('failed')
  const src = useEditorMediaUrl(state === 'failed' ? null : resource, fail)
  if (state === 'failed') return (
    <Notice tone="warning" data-cut-source-title-preview="failed">
      Cut could not show this timeline frame. Choose All uses to open the clip and check it in Preview.
    </Notice>
  )
  const label = `Composed timeline frame at ${formatTemporalTime(atMs)}`
  return (
    <div data-cut-source-title-preview={state} data-cut-source-title-at-ms={atMs}>
      <div className="source-monitor__stage source-monitor__stage--video">
        {state === 'loading' && <Loading label="Drawing timeline frame" />}
        {src && <img className="source-monitor__media" src={src} alt={label} onLoad={() => setState('ready')} onError={fail} />}
      </div>
      <Notice form="compact">{label}. Cut draws this overlay on the timeline. Choose All uses to open a clip for editing.</Notice>
    </div>
  )
}
