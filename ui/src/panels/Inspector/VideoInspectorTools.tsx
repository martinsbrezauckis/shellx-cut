import { useEffect, useMemo, useState } from 'react'
import InspectorSection from '../../components/inspector/InspectorSection'
import { getEffectsCatalog, type EffectCatalogEntry } from '../../lib/catalogs'
import { type Project } from '../../lib/client'
import type { DoctorReport } from '../../lib/doctor'
import { runUserVerb } from '../../lib/userActionFeedback'
import { greyAnswer, useControl } from '../../lib/availability'
import { Button, Chip } from '../../ds/controls'
import { Select } from '../../ds/inputs'
import { blurFacesConditions, noFaceFound, stabilizeConditions } from './inspectorVideoAnswers'
import { applyVisual, openVideoSetup } from './videoToolActions'
import EffectChainControls, { type EffectOption } from './EffectChainControls'
import VideoColorSection from './VideoColorSection'
import RecordingZoomSection from './RecordingZoomSection'
import { OldRecordingZoomSection } from './OldRecordingZoomSection'
import { layoutTrack } from '../Timeline/layout'
import {
  BLEND_MODES,
  REDACT_CENTRE_POINTS,
  REDACT_PRESETS,
  VIDEO_EFFECTS,
  ZOOM_INTENSITIES,
  blendModeFromInput,
  blendModeLabel,
  clipEffectFromCatalog,
  isObject,
  redactModeFromInput,
  type BlendMode,
  type InspectorMediaSelection,
  type RedactMode,
} from './model'
import {
  videoEffectsSummary,
  videoMotionSummary,
  videoPrivacySummary,
} from './inspectorTaskModel'
import type { useInspectorAutoVideoControls } from './useInspectorAutoVideoControls'
import type { useInspectorColorControls } from './useInspectorColorControls'

type AutoVideoControls = ReturnType<typeof useInspectorAutoVideoControls>
type ColorControls = ReturnType<typeof useInspectorColorControls>

interface VideoInspectorToolsProps {
  project: Project | null
  projectRevision?: string | null
  playheadMs?: number
  selection: InspectorMediaSelection
  doctor: DoctorReport | null
  isOverlayVideo: boolean
  trackBlendMode: BlendMode
  auto: AutoVideoControls
  color: ColorControls
  onOpenDrawer: (name: string) => void
  /** Moves the playhead (the step "Go to clip start" of Add zoom here). */
  onSeek?: (atMs: number) => void
}

export default function VideoInspectorTools({
  project,
  projectRevision,
  playheadMs = 0,
  selection,
  doctor,
  isOverlayVideo,
  trackBlendMode,
  auto,
  color,
  onOpenDrawer,
  onSeek,
}: VideoInspectorToolsProps) {
  const clip = selection.clip
  const [drawRedact, setDrawRedact] = useState(false)
  const [redactMode, setRedactMode] = useState<RedactMode>('blur')
  const [redactNote, setRedactNote] = useState<string | null>(null)
  const [effectCatalog, setEffectCatalog] = useState<EffectCatalogEntry[]>([])

  useEffect(() => {
    let live = true
    void getEffectsCatalog().then((catalog) => {
      if (live) setEffectCatalog(catalog)
    })
    return () => { live = false }
  }, [])

  const curatedVideoKeys = useMemo(
    () => new Set<string>(VIDEO_EFFECTS.map((option) => option.eff.type)),
    [],
  )
  const extraVideoEffects = useMemo<EffectOption[]>(
    () => effectCatalog
      .filter((entry) => entry.track === 'video' && !entry.overlay_only && !curatedVideoKeys.has(entry.key))
      .flatMap((entry) => {
        const effect = clipEffectFromCatalog(entry)
        return effect ? [{ eff: effect, label: entry.key, description: entry.description }] : []
      }),
    [curatedVideoKeys, effectCatalog],
  )

  useEffect(() => {
    if (drawRedact) {
      document.dispatchEvent(new CustomEvent('cut:redact-draw', {
        detail: { active: true, clip: clip.id, mode: redactMode },
      }))
    } else {
      document.dispatchEvent(new CustomEvent('cut:redact-draw', { detail: { active: false } }))
    }
    return () => {
      document.dispatchEvent(new CustomEvent('cut:redact-draw', { detail: { active: false } }))
    }
  }, [clip.id, drawRedact, redactMode])

  useEffect(() => {
    const onDone = (event: Event) => {
      const ok = event instanceof CustomEvent && isObject(event.detail) && 'ok' in event.detail
        ? event.detail.ok
        : false
      setDrawRedact(false)
      setRedactNote(ok ? 'Region obscured.' : 'Drawing was canceled.')
      setTimeout(() => setRedactNote(null), 4000)
    }
    document.addEventListener('cut:redact-draw-done', onDone)
    return () => document.removeEventListener('cut:redact-draw-done', onDone)
  }, [])

  // The engine answers ok with "found 0" when the frame has no face: say so out loud.
  const blurFaces = async () => {
    const result = await runUserVerb('edit.redact', {
      clip: clip.id,
      faces: true,
      mode: 'blur',
      strength: 30,
      rationale: 'inspector: blur faces',
    }, 'Faces could not be blurred. Try again.')
    if (!result?.ok) return
    document.dispatchEvent(new CustomEvent('cut:show-composed'))
    setRedactNote(noFaceFound(result.result)
      ? 'No face was found in this frame. Move the playhead to a frame with a face.'
      : 'Blurred the faces in this frame.')
    setTimeout(() => setRedactNote(null), 4000)
  }

  const motion = videoMotionSummary(clip)
  const effectsSummary = videoEffectsSummary(clip, trackBlendMode)
  const privacy = videoPrivacySummary(clip)
  const stabilizationApplied = Boolean(clip.stabilize)
  // Stabilize greys with ONE reason (tools check, setup, speed ramp); removing it is never blocked.
  const stabilizeAnswer = useControl('stabilize', stabilizationApplied ? {} : stabilizeConditions(doctor, clip))
  const zoomRunning = auto.autoBusy !== '' && auto.autoBusy !== 'zoom'
  const autoZoomAnswer = useControl('auto-zoom', { 'operation.running': zoomRunning })
  const layerMotionAnswer = greyAnswer()
  const blurAnswer = useControl('inspector-redact-faces', blurFacesConditions(doctor))
  const redactAnswer = useControl('inspector-redact-preset')
  const clearRedactAnswer = useControl('inspector-redact-clear', { 'inspector.nothing-to-clear': !clip.mask })
  const drawAnswer = useControl('redact-draw')
  const drawModeAnswer = useControl('inspector-redact-mode')
  const intensityAnswer = useControl('autozoom-intensity')
  // The engine accepts a blend on the bottom video track but it changes nothing there (core/edit.rs set_track_blend): the row stays in its place and says why.
  const blendAnswer = useControl('inspector-blend', { 'inspector.blend-base-track': !isOverlayVideo })
  const track = project?.tracks.find(t => t.id === selection.trackId)
  const span = track && layoutTrack(track).find(item => item.id === clip.id)
  const timelineAtPlayhead = span && playheadMs >= span.startMs && playheadMs < span.startMs + span.durMs ? playheadMs : null

  return (
    <>
      {clip.recording && !clip.recording.camera && <RecordingZoomSection key={clip.id} clip={clip.id} revision={projectRevision} timelineAtPlayhead={timelineAtPlayhead} onGoToClipStart={onSeek && span ? () => onSeek(span.startMs) : undefined} />}
      {!clip.recording && clip.old_recording && <OldRecordingZoomSection key={clip.id} clip={clip.id} revision={projectRevision} />}
      <InspectorSection
        title="Stabilization & auto zoom"
        sectionKey="video-motion"
        summary={motion.label}
        summaryTone={motion.tone}
      >
        <div className="insp__group" data-cut-inspector-group="video-motion">
          <div className="insp__group-title">Motion repair</div>
          <div className="insp__row">
            <Button
              pressed={stabilizationApplied}
              data-cut-action="stabilize"
              data-cut-inspector-action="stabilize"
              data-cut-inspector-stabilize-applied={stabilizationApplied ? 'true' : 'false'}
              reasonPlace="inline"
              availability={stabilizeAnswer}
              onNext={() => {
                // The step of the reason on the line: the ramp is cleared here, the tools are set up in Settings.
                if (stabilizeAnswer.state !== 'ready' && stabilizeAnswer.rule === 'clip.speed-ramp') {
                  applyVisual(runUserVerb('edit.speed_ramp', { clip: clip.id, points: [], rationale: 'inspector: clear speed ramp' }, 'The speed ramp could not be cleared. Try again.'))
                } else openVideoSetup()
              }}
              onClick={() => void runUserVerb('edit.stabilize', {
                clip: clip.id,
                enabled: !stabilizationApplied,
                rationale: `inspector: ${stabilizationApplied ? 'remove' : 'apply'} stabilization`,
              }, stabilizationApplied ? 'Stabilization could not be removed. Try again.' : 'This clip could not be stabilized. Try again.')}
            >
              {stabilizationApplied ? 'Remove stabilization' : 'Stabilize'}
            </Button>
            <Button
              data-cut-inspector-tool="layer"
              availability={layerMotionAnswer}
              onClick={() => onOpenDrawer('layer')}
            >
              Layer motion
            </Button>
          </div>
          {!clip.recording && <><div className="insp__group-title insp__group-title--sub">Automatic punch-ins</div>
          <div className="insp__row" data-cut-inspector-autozoom>
            <Select
              data-cut-autozoom-intensity
              aria-label="How far each punch zooms in"
              value={String(auto.zoomIntensity)}
              availability={intensityAnswer}
              options={ZOOM_INTENSITIES.map(({ value, label }) => ({ value: String(value), label }))}
              onChange={(value) => auto.setZoomIntensity(Number(value))}
            />
            <Button
              data-cut-action="auto-zoom"
              tooltip="Add punch-in zooms at detected emphasis beats"
              busy={auto.autoBusy === 'zoom'}
              availability={autoZoomAnswer}
              onClick={() => void auto.autoZoom()}
            >
              {auto.autoBusy === 'zoom' ? 'Adding zooms…' : 'Add auto zoom'}
            </Button>
          </div></>}
        </div>
      </InspectorSection>

      {auto.autoNote && <p className="insp__hint" role="status" data-cut-inspector-auto-note>{auto.autoNote}</p>}

      <VideoColorSection
        project={project}
        selection={selection}
        auto={auto}
        color={color}
        onOpenDrawer={onOpenDrawer}
      />

      <InspectorSection
        title="Effects & compositing"
        sectionKey="video-effects"
        defaultCollapsed
        summary={effectsSummary.label}
        summaryTone={effectsSummary.tone}
      >
        <div className="insp__group" data-cut-inspector-group="video-effects">
          <EffectChainControls
            clipId={clip.id}
            effects={clip.effects}
            kind="video"
            options={VIDEO_EFFECTS}
            extraOptions={extraVideoEffects}
            onApplied={() => document.dispatchEvent(new CustomEvent('cut:show-composed'))}
          />
          {(
            <>
              <div className="insp__group-title insp__group-title--sub">Blend mode</div>
              <div className="insp__row">
                <Select
                  data-cut-inspector-blend
                  data-cut-action="inspector-blend"
                  aria-label="Blend mode"
                  value={trackBlendMode}
                  availability={blendAnswer}
                  options={BLEND_MODES.map((mode) => ({ value: mode, label: blendModeLabel(mode) }))}
                  onChange={(value) => {
                    const mode = blendModeFromInput(value, trackBlendMode)
                    applyVisual(runUserVerb('edit.blend', {
                      track: selection.trackId,
                      mode,
                      rationale: `inspector: blend ${mode}`,
                    }, 'The blend mode could not be changed. Try again.'))
                  }}
                />
              </div>
            </>
          )}
        </div>
      </InspectorSection>

      <InspectorSection
        title="Privacy & redaction"
        sectionKey="video-privacy"
        defaultCollapsed
        summary={privacy.label}
        summaryTone={privacy.tone}
      >
        <div className="insp__group" data-cut-inspector-group="video-privacy">
          <div className="insp__tools">
            <Button data-cut-inspector-tool="matte" onClick={() => onOpenDrawer('matte')}>
              Remove or replace background
            </Button>
            <Button data-cut-inspector-tool="shape" onClick={() => onOpenDrawer('shape')}>
              Add shape or mask
            </Button>
          </div>
          <div className="insp__group-title insp__group-title--sub">Quick privacy</div>
          <div className="insp__effects" data-cut-inspector-privacy>
            <Chip size="sm" data-cut-inspector-redact="faces" data-cut-action="inspector-redact-faces" availability={blurAnswer}
              onClick={() => void blurFaces()}>
              Blur faces
            </Chip>
            {REDACT_PRESETS.map(({ mode, label }) => (
              <Chip key={mode} size="sm" data-cut-inspector-redact={mode} availability={redactAnswer}
                onClick={() => applyVisual(runUserVerb('edit.redact', {
                  clip: clip.id,
                  shape: 'rect',
                  points: REDACT_CENTRE_POINTS,
                  mode,
                  strength: mode === 'blur' ? 25 : 16,
                  rationale: `inspector: redact ${mode} center`,
                }, `${label} could not be applied. Try again.`))}>
                {label}
              </Chip>
            ))}
            <Chip size="sm" data-cut-inspector-redact="clear" data-cut-action="inspector-redact-clear" availability={clearRedactAnswer}
              onClick={() => applyVisual(runUserVerb('edit.redact', {
                clip: clip.id,
                enabled: false,
                rationale: 'inspector: clear redaction',
              }, 'The redaction could not be cleared. Try again.'))}>
              Clear
            </Chip>
          </div>
          <div className="insp__group-title insp__group-title--sub">Draw a region</div>
          <div className="insp__row">
            <Select
              data-cut-inspector-redact-mode
              aria-label="Draw mode"
              value={redactMode}
              availability={drawModeAnswer}
              options={[{ value: 'blur', label: 'Blur' }, { value: 'pixelate', label: 'Pixelate' }, { value: 'box', label: 'Solid box' }]}
              onChange={(value) => setRedactMode(redactModeFromInput(value, redactMode))}
            />
            <Button pressed={drawRedact}
              data-cut-action="redact-draw" data-cut-redact-drawing={drawRedact ? 'true' : 'false'}
              availability={drawAnswer}
              onClick={() => setDrawRedact((value) => !value)}>
              {drawRedact ? 'Drawing — drag on preview…' : 'Draw region'}
            </Button>
          </div>
          {redactNote && <p className="insp__hint" role="status" data-cut-inspector-redact-note>{redactNote}</p>}
        </div>
      </InspectorSection>
    </>
  )
}
