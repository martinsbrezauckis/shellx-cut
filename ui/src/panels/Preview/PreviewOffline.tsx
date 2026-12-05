import { useMemo, type CSSProperties, type Ref } from 'react'
import { Button } from '../../ds/controls'
import { Icon } from '../../icons'
import { useOfflineMedia } from '../../app/OfflineMediaContext'
import type { Project } from '../../lib/client'
import { offlineAssetView, type OfflineAssetView } from '../../lib/offlineMedia'
import { activeBaseAssetId } from './model'
import { assetMediaKind } from '../Assets/mediaReadiness'
import { overlayBoxStyle, type OverlayLayer } from './composite'
import { Hint } from '../../components/Hint'
import { activeChangedAudioAsset, changedTimelineMedia } from './changedMediaAudio'
import './previewFrameError.css'

export function usePreviewOfflineMedia(
  project: Project | null,
  playheadMs: number,
  overlays: OverlayLayer[],
) {
  const media = useOfflineMedia()
  const resolved = useMemo(() => {
    // A missing title or shape movie is not offline media to relink: Cut draws
    // it again before the next exact frame (or says, on the picture, why it
    // cannot), so the stage stays live and asks for that frame.
    const offline = new Set([...media.offlineAssetIds].filter((id) => !isDrawnTitle(project, id)))
    const changed = new Set(media.changedAssetIds)
    const unavailable = new Set([...offline, ...changed])
    const view = (assetId: string | null | undefined) => {
      const asset = offlineAssetView(project, unavailable, assetId)
      return asset ? { ...asset, changed: changed.has(asset.id) && !offline.has(asset.id) } : null
    }
    return {
      unavailableOnStage: view(activeBaseAssetId(project, playheadMs)) ?? view(activeChangedAudioAsset(project, playheadMs, changed)),
      changedInEdit: changedTimelineMedia(project, changed),
      onlineOverlays: overlays.filter((overlay) => !unavailable.has(overlay.assetId)),
      offlineOverlays: overlays.flatMap((overlay) => {
        const asset = view(overlay.assetId)
        return asset ? [{ overlay, asset }] : []
      }),
    }
  }, [media.changedAssetIds, media.offlineAssetIds, overlays, playheadMs, project])
  return { ...media, ...resolved }
}

function isDrawnTitle(project: Project | null, assetId: string): boolean {
  const asset = project?.assets[assetId]
  return !!asset && assetMediaKind({ path: asset.path, probe: (asset.probe ?? {}) as { kind?: string } }) === 'title'
}

export function PreviewOfflineAsset({
  asset,
  relinking,
  overlay = false,
  style,
  onRelink,
  onUseNew,
}: {
  asset: OfflineAssetView
  relinking: boolean
  overlay?: boolean
  style?: CSSProperties
  onRelink: (assetId: string) => Promise<boolean>
  onUseNew?: (assetId: string) => void
}) {
  return (
    <div
      className={`pv-offline ds-on-media${overlay ? ' pv-offline--overlay' : ''}${asset.changed ? ' pv-offline--changed' : ''}`}
      data-cut-preview-offline={asset.changed ? undefined : asset.id}
      data-cut-preview-changed={asset.changed ? asset.id : undefined}
      data-cut-preview-offline-kind={overlay ? 'overlay' : 'base'}
      style={style}
      role="status"
    >
      <Icon name="warning" size={overlay ? 16 : 20} />
      <span className="pv-offline__copy">
        <strong>{asset.changed ? overlay ? 'Overlay source changed on disk' : 'Source file changed on disk' : overlay ? 'Overlay source cannot be read' : 'Source file cannot be read'}</strong>
        <Hint describe={false} tip={asset.label}>{asset.changed ? `${asset.label} changed since it was added to this project.` : asset.label}</Hint>
      </span>
      {asset.changed && onUseNew && <Button size="sm" variant="secondary" data-cut-action="use-new-file" data-cut-preview-use-new={asset.id} onClick={() => onUseNew(asset.id)}>Use the new file</Button>}
      <Button
        size="sm"
        className="pv-offline__relink"
        data-cut-action="preview-relink-offline"
        data-cut-preview-relink={asset.id}
        busy={relinking}
        onClick={() => void onRelink(asset.id)}
      >
        {relinking ? 'Relinking' : 'Relink…'}
      </Button>
    </div>
  )
}

export function PreviewOfflineStage({
  stageRef,
  stageBox,
  asset,
  relinking,
  onRelink,
  onUseNew,
}: {
  stageRef: Ref<HTMLDivElement>
  stageBox: { w: number; h: number }
  asset: OfflineAssetView
  relinking: boolean
  onRelink: (assetId: string) => Promise<boolean>
  onUseNew?: (assetId: string) => void
}) {
  return (
    <div
      ref={stageRef}
      className="pv-stage"
      data-cut-stage
      data-cut-preview-surface={asset.changed ? 'changed' : 'offline'}
      style={{ width: stageBox.w || undefined, height: stageBox.h || undefined }}
    >
      <PreviewOfflineAsset asset={asset} relinking={relinking} onRelink={onRelink} onUseNew={onUseNew} />
    </div>
  )
}

export function PreviewOfflineOverlays({
  entries,
  relinkingAssetId,
  onRelink,
  onUseNew,
}: {
  entries: Array<{ overlay: OverlayLayer; asset: OfflineAssetView }>
  relinkingAssetId: string | null
  onRelink: (assetId: string) => Promise<boolean>
  onUseNew?: (assetId: string) => void
}) {
  return entries.map(({ overlay, asset }) => (
    <PreviewOfflineAsset
      key={overlay.clipId}
      asset={asset}
      overlay
      style={overlayBoxStyle(overlay.transform, overlay.sourceAspect)}
      relinking={relinkingAssetId === asset.id}
      onRelink={onRelink}
      onUseNew={onUseNew}
    />
  ))
}

export { PreviewFrameError } from './PreviewFrameError'
