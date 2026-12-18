import { useLayoutEffect, useRef, useState } from 'react'
import { Button, IconButton, Toolbar } from '../../ds/controls'
import { Menu } from '../../ds/overlays'
import { Icon } from '../../icons'
import { useControl } from '../../lib/availability'
import { formatClock, type TimeDisplayMode } from '../Timeline/layout'
import { MasterMeter } from './MasterMeter'
import type { ActiveVideo } from './model'
import { guideLabel, type GuideMode } from './usePreviewViewOptions'

/** Playback rate: 0 = paused; +/-1/+/-2/+/-4 = J/K/L shuttle ladder. */
export type Rate = -4 | -2 | -1 | 0 | 1 | 2 | 4

interface PreviewTransportProps {
  playheadMs: number
  durationMs: number
  fps: number
  timeMode: TimeDisplayMode
  rate: Rate
  playing: boolean
  snapNote: string | null
  snapBusy: boolean
  hasProject: boolean
  changedMedia: boolean
  exactBusy: boolean
  /** A dragged range or a video/audio clip is selected (the span Render selection would use). */
  hasSection: boolean
  audioOn: boolean
  mixBusy: boolean
  mixPending: boolean
  mixProblem: string | null
  meterAnalyser: AnalyserNode | null
  composed: boolean
  video: ActiveVideo | null
  guides: GuideMode
  isFullscreen: boolean
  onSeekTo: (ms: number) => void
  onShuttle: (dir: -1 | 1) => void
  onPlayPause: () => void
  onSnapFrame: () => void
  onRenderSection: () => void
  onAudioToggle: () => void
  onComposedToggle: () => void
  onCycleGuides: () => void
  onFullscreenToggle: () => void
}

/** Below this width of the bar, Frame, Render selection and Guides move into one
 * "More" menu (same ids, same verbs); play, shuttle, Audio, COMPOSED and Fullscreen
 * never leave the row. */
export const TRANSPORT_MORE_BELOW_PX = 520

function useBarWidth(ref: { current: HTMLElement | null }) {
  const [width, setWidth] = useState<number | null>(null)
  useLayoutEffect(() => {
    const element = ref.current
    if (!element) return
    setWidth(element.getBoundingClientRect().width)
    if (typeof ResizeObserver === 'undefined') return
    const observer = new ResizeObserver(() => setWidth(element.getBoundingClientRect().width))
    observer.observe(element)
    return () => observer.disconnect()
  }, [ref])
  return width
}

export default function PreviewTransport({
  playheadMs,
  durationMs,
  fps,
  timeMode,
  rate,
  playing,
  snapNote,
  snapBusy,
  hasProject,
  changedMedia,
  exactBusy,
  hasSection,
  audioOn,
  mixBusy,
  mixPending,
  mixProblem,
  meterAnalyser,
  composed,
  video,
  guides,
  isFullscreen,
  onSeekTo,
  onShuttle,
  onPlayPause,
  onSnapFrame,
  onRenderSection,
  onAudioToggle,
  onComposedToggle,
  onCycleGuides,
  onFullscreenToggle,
}: PreviewTransportProps) {
  const barRef = useRef<HTMLDivElement>(null)
  const width = useBarWidth(barRef)
  const narrow = width !== null && width < TRANSPORT_MORE_BELOW_PX
  // Greying (GREYING.md): both commands need a project; Render selection also needs a range or video/audio clips.
  const frame = useControl('snapshot-frame', { 'project.none': !hasProject })
  const render = useControl('render-section', { 'project.none': !hasProject, 'preview.no-section': hasProject && !hasSection })
  const playback = useControl('preview-play', { 'source.changed': changedMedia })
  const guidesOn = guides !== 'off'
  const frameLabel = snapBusy ? 'Saving frame' : 'Frame'
  const renderLabel = exactBusy ? 'Rendering' : 'Render selection'
  return (
    <Toolbar ref={barRef} label="Preview transport" className="pv-transport" data-cut-transport data-cut-transport-more={narrow ? 'true' : 'false'}>
      <span className="pv-tc" data-cut-tc>
        {formatClock(playheadMs, fps, timeMode)} <span className="pv-dur">/ {formatClock(durationMs, fps, timeMode)}</span>
      </span>
      <div className="pv-buttons">
        <IconButton size="sm" label="To start" tooltip="To start" shortcut="Home" icon={<Icon name="skipBack" size={14} />} data-cut-transport-btn="start" onClick={() => onSeekTo(0)} />
        <Button
          variant="quiet"
          size="sm"
          aria-label="Shuttle back"
          tooltip="Shuttle back"
          shortcut="J"
          pressed={rate < 0}
          icon={<Icon name="rewind" size={14} />}
          data-cut-transport-btn="back"
          availability={playback}
          onClick={() => onShuttle(-1)}
        >
          {rate < -1 ? <span className="pv-rate">{Math.abs(rate)}×</span> : null}
        </Button>
        <IconButton
          size="sm"
          label="Play/Pause"
          tooltip="Play/Pause"
          shortcut="Space"
          pressed={rate === 1}
          icon={playing ? <Icon name="pause" size={14} /> : <Icon name="play" size={14} />}
          data-cut-transport-btn="play"
          availability={playback}
          onClick={onPlayPause}
        />
        <Button
          variant="quiet"
          size="sm"
          aria-label="Shuttle forward"
          tooltip="Shuttle forward"
          shortcut="L"
          pressed={rate > 1}
          icon={<Icon name="fastForward" size={14} />}
          data-cut-transport-btn="fwd"
          availability={playback}
          onClick={() => onShuttle(1)}
        >
          {rate > 1 ? <span className="pv-rate">{rate}×</span> : null}
        </Button>
        <IconButton size="sm" label="To end" tooltip="To end" shortcut="End" icon={<Icon name="skipForward" size={14} />} data-cut-transport-btn="end" onClick={() => onSeekTo(durationMs)} />
      </div>
      <div className="pv-chips">
        {snapNote && <span className="pv-snap-note" data-cut-snap-note>{snapNote}</span>}
        {!narrow && (
          <>
            <Button
              variant="quiet"
              size="sm"
              className="pv-icon-toggle pv-snap"
              data-cut-action="snapshot-frame"
              aria-label="Save current frame"
              tooltip="Save the current frame as an image asset"
              icon={<Icon name="exportFrame" size={14} />}
              busy={snapBusy}
              availability={frame}
              onClick={onSnapFrame}
            >
              <span className="pv-control-label">{frameLabel}</span>
            </Button>
            <Button
              variant="quiet"
              size="sm"
              className="pv-icon-toggle pv-section"
              data-cut-action="render-section"
              aria-label="Render selected range"
              tooltip="Render the selected range to the exact composite, verify the final look with full audio, then Save to Assets"
              icon={<Icon name="render" size={14} />}
              busy={exactBusy}
              availability={render}
              onClick={onRenderSection}
            >
              <span className="pv-control-label">{renderLabel}</span>
            </Button>
          </>
        )}
        <Button
          variant="quiet"
          size="sm"
          className="pv-icon-toggle pv-audio"
          data-cut-audio-toggle
          data-cut-audio-on={audioOn ? 'true' : 'false'}
          data-cut-audio-problem={audioOn && mixProblem ? mixProblem : undefined}
          pressed={audioOn}
          aria-label="Timeline audio monitoring"
          tooltip={audioOn
            ? mixProblem ?? (mixPending ? 'Updating timeline sound. The preview is silent until the mix is ready.' : 'Timeline audio monitoring ON: play to hear the full mix (all tracks, gains, fades; matches the export). Click to mute the preview.')
            : 'Timeline audio monitoring OFF: the preview is silent. Click to hear the mix on play.'}
          icon={<Icon name={audioOn ? 'volume' : 'mute'} size={14} />}
          busy={mixBusy ? 'quiet' : undefined}
          onClick={onAudioToggle}
        >
          <span className="pv-control-label">Audio</span>
        </Button>
        <MasterMeter analyser={meterAnalyser} active={audioOn && rate === 1} />
        <Button
          variant="quiet"
          size="sm"
          className="pv-composed"
          data-cut-quality-toggle
          data-cut-composed={composed ? 'true' : 'false'}
          pressed={composed}
          aria-label="Composed preview"
          tooltip={composed
            ? 'COMPOSED ON: while paused the preview shows the exact picture with titles, effects and grades; playback shows the fast preview. Click to show only the fast preview.'
            : `COMPOSED OFF: only the fast ${video?.kind ?? 'source'} preview; titles and effects are not shown. Click to show the exact picture while paused.`}
          onClick={onComposedToggle}
        >
          <Icon name="layers" size={14} className="pv-composed-icon" />
          <span className="pv-composed-label">COMPOSED</span>
          <span className="pv-composed-state">{composed ? 'ON' : 'OFF'}</span>
        </Button>
        {narrow ? (
          <Menu
            label="More preview actions"
            trigger={<IconButton size="sm" label="More transport actions" icon={<Icon name="moreH" size={14} />} data-cut-action="preview-transport-more" />}
            items={[] = [
    {
      label: snapBusy ? 'Saving frame' : 'Save current frame',
      icon: <Icon name="exportFrame" size={14} />,
      'data-cut-action': 'snapshot-frame',
      availability: frame,
      onSelect: onSnapFrame,
    },
    {
      label: renderLabel,
      icon: <Icon name="render" size={14} />,
      'data-cut-action': 'render-section',
      availability: render,
      onSelect: onRenderSection,
    },
    {
      label: guideLabel(guides),
      icon: <Icon name="gridDense" size={14} />,
      'data-cut-action': 'cycle-guides',
      onSelect: onCycleGuides,
    },
  ]}
          />
        ) : (
          <IconButton
            size="sm"
            label="Framing guides"
            tooltip={`${guideLabel(guides)}: click or press G to cycle (off, thirds, safe, both)`}
            icon={<Icon name="gridDense" size={14} />}
            pressed={guidesOn}
            data-cut-action="cycle-guides"
            data-cut-guides={guides}
            onClick={onCycleGuides}
          />
        )}
        <IconButton
          size="sm"
          label="Full screen"
          tooltip={isFullscreen ? 'Exit full screen' : 'Full-screen preview'}
          shortcut={isFullscreen ? 'F or Esc' : 'F'}
          icon={<Icon name={isFullscreen ? 'fullscreenExit' : 'fullscreen'} size={14} />}
          pressed={isFullscreen}
          data-cut-action="fullscreen-toggle"
          data-cut-fullscreen-on={isFullscreen ? 'true' : 'false'}
          onClick={onFullscreenToggle}
        />
      </div>
    </Toolbar>
  )
}
