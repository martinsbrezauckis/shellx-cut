// What the preview monitor shows and the problem it reports, read from its
// rendered attributes for ui.state.preview (moved out of uiControlState.ts,
// which re-exports these, to keep that module within its size limit).
import type { UiDomDocument } from './uiControlState'

/** What the preview monitor shows, read from its rendered attributes, so an
 * agent knows what a screenshot of the preview means. */
export interface PreviewViewState {
  /** 'composed': the exact frame is drawn while paused (default); 'live': the person turned it off. */
  mode: 'composed' | 'live'
  /** composed_frame | live_preview | source_frame | none (including a waiting stopped base) */
  showing: string
  /** Elements at the playhead the shown picture leaves out (titles, fades, ...). */
  hidden_elements: string[]
  /** File the live preview plays at the playhead; null: no live clip (gap, image). */
  media: 'proxy' | 'original' | null
  /** The Audio switch: the preview plays the timeline mix. */
  sound: boolean
  /** The framing guides over the picture. */
  guides: 'off' | 'thirds' | 'safe' | 'both'
  /** The exact frame over the paused live preview: off | waiting | pending | shown | failed. */
  composed_frame: {
    state: string
    at_ms: number | null
    reason: string | null
    latency_ms: number | null
    requests: number
  } | null
}

/** What the preview monitor says it cannot show, as visibly rendered. */
import { safeSystemText } from '../lib/safeSystemText'

export interface PreviewMediaProblemState {
  kind: string
  asset_ids: string[]
  message: string
}

/** The monitor's media-problem notice, read from what is rendered. */
export function readPreviewMediaProblem(documentRef: UiDomDocument = document): PreviewMediaProblemState | null {
  const notice = documentRef.querySelector<HTMLElement>('[data-cut-preview-media-problem]')
  const kind = notice?.dataset.cutPreviewMediaProblem?.trim()
  if (!notice || !kind) return null
  const assets = notice.dataset.cutPreviewMediaAssets?.trim()
  const text = (selector: string) => (notice.querySelector?.(selector)?.textContent ?? '').replace(/\s+/g, ' ').trim()
  const title = text('[data-cut-preview-media-problem-title]')
  const detail = text('[data-cut-preview-media-problem-detail]')
  return {
    kind,
    asset_ids: assets ? assets.split(/\s+/) : [],
    // Title and detail are separate blocks on screen; keep them apart here too.
    message: safeSystemText(title && detail ? `${title}. ${detail}` : (notice.textContent ?? ''), 400),
  }
}

const numberAttr = (value: string | undefined): number | null =>
  value === undefined || value === '' || !Number.isFinite(Number(value)) ? null : Number(value)

/** The preview monitor's mode and what it shows, read from what is rendered. */
export function readPreviewView(documentRef: UiDomDocument = document): PreviewViewState | null {
  const root = documentRef.querySelector<HTMLElement>('[data-cut-panel="preview"][data-cut-preview-mode]')
  const mode = root?.dataset.cutPreviewMode
  if (!root || (mode !== 'composed' && mode !== 'live')) return null
  const hidden = root.dataset.cutPreviewHidden?.trim()
  const frame = documentRef.querySelector<HTMLElement>('[data-cut-composed-frame-state]')
  const guides = root.dataset.cutPreviewGuides
  return {
    mode,
    sound: root.dataset.cutPreviewSound !== 'off',
    guides: guides === 'thirds' || guides === 'safe' || guides === 'both' ? guides : 'off',
    showing: root.dataset.cutPreviewShowing ?? 'none',
    hidden_elements: hidden ? hidden.split(/\s+/) : [],
    media: root.dataset.cutPreviewMedia === 'proxy' || root.dataset.cutPreviewMedia === 'original' ? root.dataset.cutPreviewMedia : null,
    composed_frame: frame ? {
      state: frame.dataset.cutComposedFrameState ?? 'off',
      at_ms: numberAttr(frame.dataset.cutComposedFrameAt),
      reason: frame.dataset.cutComposedFrameError ?? null,
      latency_ms: numberAttr(frame.dataset.cutComposedFrameLatency),
      requests: numberAttr(frame.dataset.cutComposedFrameRequests) ?? 0,
    } : null,
  }
}

/** The timeline's zoom and the range it accepts (1 = 50 pixels per second). */
export interface TimelineViewState {
  zoom: number
  min_zoom: number
  max_zoom: number
}

export function readTimelineView(documentRef: UiDomDocument = document): TimelineViewState | null {
  const root = documentRef.querySelector<HTMLElement>('[data-cut-panel="timeline"][data-cut-timeline-zoom]')
  const zoom = numberAttr(root?.dataset.cutTimelineZoom)
  const min = numberAttr(root?.dataset.cutTimelineMinZoom)
  const max = numberAttr(root?.dataset.cutTimelineMaxZoom)
  return zoom === null || min === null || max === null ? null : { zoom, min_zoom: min, max_zoom: max }
}
