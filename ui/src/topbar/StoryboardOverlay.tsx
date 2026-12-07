// StoryboardOverlay.tsx — the "see the whole edit at a glance" modal
// Reuses the family scrim/modal chrome
// shared with the env wizard & keymap overlay — scrim below the 54px top bar,
// --surface body, hairlines, --shadow-modal, Esc / click-outside / × close).
// Role: display ONLY. It renders the contact sheet returned by render.storyboard
// (a JPEG of N evenly-spaced composed-timeline frames tiled into a grid). The
// image arrives as base64 in the verb envelope (inline:true), so we render it
// directly as a data: URL — no extra /api/proxies fetch. Pure view: this never
// dispatches an edit verb and the engine creates no op for render.storyboard,
// so the zero-local-mutation invariant (zero-local-mutation contract) holds.
// Callers: topbar/ (owns the open/busy/result/error state). Deps: react +
// lib/client (StoryboardResult type) + storyboard.css.

import type { StoryboardResult } from '../lib/client'
import { Dialog } from '../ds/overlays/index'
import { Loading, Notice } from '../ds/feedback/index'
import './storyboard.css'

export interface StoryboardOverlayProps {
  /** true while render.storyboard is in flight (the modal shows a spinner). */
  busy: boolean
  /** The contact sheet, once the verb returns ok. null while busy / on error. */
  result: StoryboardResult | null
  /** A human-readable verb error (e.g. "timeline is empty") — shown honestly,
   *  never swallowed. null when there is no error. */
  error: string | null
  /** Close the overlay (Esc / scrim click / × button). */
  onClose: () => void
}

/** Format a duration in ms as a compact, glanceable `M:SS.s` (mono = fact). */
function fmtDuration(ms: number): string {
  const totalTenths = Number.isFinite(ms) ? Math.max(0, Math.round(ms / 100)) : 0
  const m = Math.floor(totalTenths / 600)
  const s = (totalTenths % 600) / 10
  return m > 0 ? `${m}:${s.toFixed(1).padStart(4, '0')}` : `${s.toFixed(1)}s`
}

/** The facts line of a sheet. A reply without its grid or its duration still draws (a malformed answer must not take the page down). */
export function storyboardMeta(result: Partial<Pick<StoryboardResult, 'count' | 'grid' | 'duration_ms'>>): string {
  return `${typeof result.count === 'number' ? `${result.count} frames` : 'Contact sheet'}${result.grid ? ` · ${result.grid[0]}×${result.grid[1]} grid` : ''}${typeof result.duration_ms === 'number' ? ` · ${fmtDuration(result.duration_ms)}` : ''}`
}

/**
 * Contact-sheet dialog on the shared Dialog (focus entry and return, Escape, the scrim and the close button are
 * the shared ones). Rendered only while open (the caller mounts it on demand). It always shows its chrome; the
 * body is busy / error / image depending on state, so the user sees progress and never a blank frame.
 */
export default function StoryboardOverlay({ busy, result, error, onClose }: StoryboardOverlayProps) {
  return (
    <Dialog
      title="Timeline contact sheet"
      description={result ? (
        <span className="sb-meta" data-cut-storyboard-meta>
          {storyboardMeta(result)}
        </span>
      ) : busy ? 'Sampling the composed timeline…' : 'A glance at the whole edit.'}
      size="lg"
      className="sb-modal"
      data-cut-storyboard
      data-cut-storyboard-open="true"
      data-cut-storyboard-state={busy ? 'busy' : error ? 'error' : result ? 'ready' : 'empty'}
      scrimProps={{ 'data-cut-storyboard-scrim': '' }}
      closeProps={{ 'data-cut-storyboard-close': '' }}
      onClose={() => onClose()}
    >
      <div className="sb-body">
        {busy ? (
          <Loading label="Making the contact sheet…" data-cut-storyboard-busy />
        ) : error ? (
          // Surface the verb error verbatim, then say what to do: an empty timeline must say so, never show nothing.
          <Notice tone="error" live="off" data-cut-storyboard-error title={error}>{/empty/i.test(error) ? 'Add a clip to the timeline, then try again.' : 'Try again, or check the timeline.'}</Notice>
        ) : result?.base64 ? (
          <img
            className="sb-img"
            data-cut-storyboard-img
            src={`data:${result.mime || 'image/jpeg'};base64,${result.base64}`}
            alt={`Timeline contact sheet — ${result.count} frames of the composed timeline`}
          />
        ) : (
          <Notice tone="error" live="off" data-cut-storyboard-error title="The contact sheet came back without a picture.">Try again.</Notice>
        )}
      </div>
    </Dialog>
  )
}
