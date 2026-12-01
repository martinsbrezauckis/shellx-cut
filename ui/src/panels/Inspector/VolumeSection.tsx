import { publishUserActionHint, runUserVerb } from '../../lib/userActionFeedback'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { mediaClipTimelineDurationMs } from '../../lib/client'
import { VolumeAutomationFallback, useVolumeAutomation } from '../../app/VolumeAutomationContext'
import InspectorSection from '../../components/inspector/InspectorSection'
import PropertyRow from '../../components/inspector/PropertyRow'
import VolumeAutomationEditor from './VolumeAutomationEditor'
import { unlockTrack } from './TrackLockGate'
import type { VolumeUnavailableReason } from './inspectorMediaTarget'
import type { InspectorMediaClip } from './model'

export interface VolumeSectionProps {
  clip: InspectorMediaClip
  /** Ephemeral project.state revision used by controlled automation mutations. */
  projectRevision?: string | null
  /** True unavailability reason when a video clip has no sound or no single editable audio target. */
  unavailable?: VolumeUnavailableReason | null
}

export default function VolumeSection(props: VolumeSectionProps) {
  return (
    <VolumeAutomationFallback>
      <VolumeSectionBody {...props} />
    </VolumeAutomationFallback>
  )
}

function VolumeSectionBody({ clip, projectRevision, unavailable = null }: VolumeSectionProps) {
  const clipId = clip.id
  const gainDb = typeof clip.gain_db === 'number' ? clip.gain_db : 0
  const durationMs = mediaClipTimelineDurationMs(clip)
  const keyframes = clip.keyframes
  const automation = useVolumeAutomation({
    clipId,
    durationMs,
    keyframes,
    projectRevision,
    hasSpeedRamp: clip.speed_ramp != null,
    staticGainDb: gainDb,
  })
  const gainState = automation.staticGainState
  const effectiveAutomationPoints = gainState.effectivePointCount
  const gainSummary = gainDb === 0 ? '0 dB' : `${gainDb > 0 ? '+' : ''}${gainDb} dB`
  const isIdentity = gainDb === 0 && effectiveAutomationPoints === 0
  // Automation points override a single gain: the reset has nothing it may do while they exist.
  const resetAnswer = useControl('inspector-section-reset', {
    'inspector.nothing-to-reset': isIdentity && !unavailable,
    'inspector.gain-automation': !unavailable && effectiveAutomationPoints > 0,
    'inspector.no-sound': unavailable?.rule === 'inspector.no-sound',
    'timeline.detach-audio-first': unavailable?.rule === 'timeline.detach-audio-first',
    'timeline.linked-doubled': unavailable?.rule === 'timeline.linked-doubled',
    'track.locked': unavailable?.rule === 'track.locked',
  })
  const sectionSummary = unavailable?.rule === 'inspector.no-sound'
    ? 'No sound'
    : unavailable?.rule === 'timeline.detach-audio-first'
      ? 'Detach audio'
      : unavailable?.rule === 'timeline.linked-doubled'
        ? 'Multiple links'
        : effectiveAutomationPoints
          ? `${effectiveAutomationPoints} automation point${effectiveAutomationPoints === 1 ? '' : 's'} · ${gainSummary}`
          : gainSummary
  // A static-gain edit that cannot start yet: the project's revision or a refresh is not the person's to fix and lasts
  // moments, so nothing is greyed; the sentence comes when they try (a second click while one runs is ignored).
  const explainGainBlocked = (): boolean => {
    if (unavailable) return true
    if (gainState.inFlight) return true
    if (!gainState.projectRevision) publishUserActionHint('The project is still loading. Try again in a moment.', { source: 'edit.gain' })
    else if (gainState.refreshRequired) publishUserActionHint('The project changed. Try again.', { source: 'edit.gain' })
    else return false
    return true
  }
  const resetVolume = () => {
    if (gainDb === 0 || explainGainBlocked()) return
    void automation.runStaticGain((controls) => runUserVerb(
      'edit.gain',
      { clip: clipId, db: 0, rationale: 'inspector: reset gain', ...controls },
      'The level could not be changed. Try again.',
    ))
  }
  return (
    <InspectorSection
      title="Volume"
      sectionKey="volume"
      summary={sectionSummary}
      summaryTone={isIdentity || (unavailable !== null && unavailable.rule !== 'track.locked') ? 'neutral' : 'active'}
      resetAvailability={resetAnswer}
      onReset={resetVolume}
    >
      <AvailabilityGroup
        id="inspector-volume"
        conditions={{
          'inspector.no-sound': unavailable?.rule === 'inspector.no-sound',
          'timeline.detach-audio-first': unavailable?.rule === 'timeline.detach-audio-first',
          'timeline.linked-doubled': unavailable?.rule === 'timeline.linked-doubled',
          'track.locked': unavailable?.rule === 'track.locked',
        }}
        blocked="grey"
        onNext={unavailable?.rule === 'track.locked' ? () => unlockTrack(unavailable.trackId) : undefined}
      >
        {/* Automation points override a single gain: the row greys under one line with the step that clears them. */}
        <AvailabilityGroup
          id="inspector-gain"
          conditions={{ 'inspector.gain-automation': gainState.effectivePointCount > 0 }}
          blocked="grey"
          onNext={() => void automation.commit([], automation.track.interp, 'inspector: clear volume automation')}
        >
          <PropertyRow
            label="Gain" propKey="gain" unit="dB"
            value={gainDb} min={-60} max={12} step={0.5} default={0}
            onCommit={(v) => {
              if (explainGainBlocked()) return
              void automation.runStaticGain((controls) => runUserVerb(
                'edit.gain',
                { clip: clipId, db: v, rationale: `inspector: gain ${v} dB`, ...controls },
                'The level could not be changed. Try again.',
              ))
            }}
          />
        </AvailabilityGroup>
        <VolumeAutomationEditor
          key={clipId}
          clipId={clipId}
          durationMs={durationMs}
          keyframes={keyframes}
          projectRevision={projectRevision}
          hasSpeedRamp={clip.speed_ramp != null}
          staticGainDb={gainDb}
        />
      </AvailabilityGroup>
    </InspectorSection>
  )
}
