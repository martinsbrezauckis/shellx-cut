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
import { humanFailureMessage, missingVideoToolsMessage } from '../../lib/userActionFeedback'
import { FRAME_DETAIL_LIMIT, type PreviewFrameFailure } from './PreviewPoster'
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
    return {
      baseOffline: offlineAssetView(project, offline, activeBaseAssetId(project, playheadMs)),
      onlineOverlays: overlays.filter((overlay) => !offline.has(overlay.assetId)),
      offlineOverlays: overlays.flatMap((overlay) => {
        const asset = offlineAssetView(project, offline, overlay.assetId)
        return asset ? [{ overlay, asset }] : []
      }),
    }
  }, [media.offlineAssetIds, overlays, playheadMs, project])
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
}: {
  asset: OfflineAssetView
  relinking: boolean
  overlay?: boolean
  style?: CSSProperties
  onRelink: (assetId: string) => Promise<boolean>
}) {
  return (
    <div
      className={`pv-offline${overlay ? ' pv-offline--overlay' : ''}`}
      data-cut-preview-offline={asset.id}
      data-cut-preview-offline-kind={overlay ? 'overlay' : 'base'}
      style={style}
      role="status"
    >
      <Icon name="warning" size={overlay ? 16 : 20} />
      <span className="pv-offline__copy">
        <strong>{overlay ? 'Overlay source cannot be read' : 'Source file cannot be read'}</strong>
        <Hint describe={false} tip={asset.label}>{asset.label}</Hint>
      </span>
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
}: {
  stageRef: Ref<HTMLDivElement>
  stageBox: { w: number; h: number }
  asset: OfflineAssetView
  relinking: boolean
  onRelink: (assetId: string) => Promise<boolean>
}) {
  return (
    <div
      ref={stageRef}
      className="pv-stage"
      data-cut-stage
      data-cut-preview-surface="offline"
      style={{ width: stageBox.w || undefined, height: stageBox.h || undefined }}
    >
      <PreviewOfflineAsset asset={asset} relinking={relinking} onRelink={onRelink} />
    </div>
  )
}

export function PreviewOfflineOverlays({
  entries,
  relinkingAssetId,
  onRelink,
}: {
  entries: Array<{ overlay: OverlayLayer; asset: OfflineAssetView }>
  relinkingAssetId: string | null
  onRelink: (assetId: string) => Promise<boolean>
}) {
  return entries.map(({ overlay, asset }) => (
    <PreviewOfflineAsset
      key={overlay.clipId}
      asset={asset}
      overlay
      style={overlayBoxStyle(overlay.transform, overlay.sourceAspect)}
      relinking={relinkingAssetId === asset.id}
      onRelink={onRelink}
    />
  ))
}

export function PreviewFrameError({ failure }: { failure: PreviewFrameFailure }) {
  // Match Settings for missing tools; keep the engine's technical cause/action in diagnostics.
  const setup = missingVideoToolsMessage({ ok: false, error: failure.error })
  const sentence = humanFailureMessage(setup ? { message: setup } : failure.error, 'The frame request failed.')
  return (
    <div className="pv-frame-error pv-frame-error--response" data-cut-preview-frame-error role="alert"
      data-cut-preview-media-problem="frame" data-cut-frame-status={failure.status ?? 'network'}
      data-cut-frame-code={failure.error.code.slice(0, FRAME_DETAIL_LIMIT)} data-cut-frame-message={failure.error.message.slice(0, FRAME_DETAIL_LIMIT)} data-cut-frame-cause={failure.error.cause?.slice(0, FRAME_DETAIL_LIMIT)} data-cut-frame-next-step={failure.error.suggested_action?.slice(0, FRAME_DETAIL_LIMIT)}
      data-cut-frame-url={failure.url.slice(0, FRAME_DETAIL_LIMIT)}>
      <Icon name="warning" size={20} />
      <div className="pv-offline__copy">
        <strong data-cut-preview-media-problem-title>Preview frame could not be loaded</strong>
        <span data-cut-preview-media-problem-detail>{sentence}</span>
      </div>
    </div>
  )
}
