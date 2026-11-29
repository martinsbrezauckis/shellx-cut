import { useState } from 'react'
import InspectorSection from '../../components/inspector/InspectorSection'
import { runUserVerb } from '../../lib/userActionFeedback'
import { AvailabilityGroup, greyAnswer, useControl, type ControlAnswer } from '../../lib/availability'
import { Button, Chip } from '../../ds/controls'
import EffectChainControls from './EffectChainControls'
import {
  AUDIO_EFFECTS,
  CLEANUP_STRENGTHS,
  EQ_PRESETS,
  cleanupStrengthFromInput,
  type CleanupStrength,
  type InspectorMediaSelection,
} from './model'
import { audioCleanupSummary, duckingSummary } from './inspectorTaskModel'
import { Select } from '../../ds/inputs'
import { useHint } from '../../components/Hint'
import { unlockTrack } from './TrackLockGate'

/** Inside the track-locked group (TrackLockGate) `useControl` answers with the GROUP's answer, whose one line is at the top of the
 * scrolled Inspector, so a greyed action showed nothing at itself. These two actions answer with their OWN grey instead (the same
 * rule and sentence the group says): Duck draws the reason line under itself with the step, Clean voice shows it as its tooltip.
 * The lock is listed first, so it wins over the other reason (the person can fix it right there). */
export function useAudioLockAnswers(trackLocked: boolean, speechTrackId: string | null, trackId: string): { clean: ControlAnswer; duck: ControlAnswer } {
  const cleanConditions = { 'track.locked': trackLocked }
  // Ducking needs another audio track that holds the speech to duck under.
  const duckConditions = { 'track.locked': trackLocked, 'inspector.duck-needs-track': !(speechTrackId && speechTrackId !== trackId) }
  const clean = useControl('audio-cleanup-voice', cleanConditions)
  const duck = useControl('inspector-duck', duckConditions)
  return {
    clean: clean.state !== 'ready' && clean.group ? greyAnswer(cleanConditions) as ControlAnswer : clean,
    duck: duck.state !== 'ready' && duck.group ? greyAnswer(duckConditions) as ControlAnswer : duck,
  }
}

interface AudioInspectorToolsProps {
  selection: InspectorMediaSelection
  /** The selected clip's track is locked: the page's lock line is far above, so the greyed actions say it themselves. */
  trackLocked: boolean
  speechTrackId: string | null
  onOpenDrawer: (name: string) => void
}

export default function AudioInspectorTools({
  selection,
  trackLocked,
  speechTrackId,
  onOpenDrawer,
}: AudioInspectorToolsProps) {
  const hint1 = useHint('How aggressively to denoise, gate, and compress')
  const clip = selection.clip
  const [cleanupStrength, setCleanupStrength] = useState<CleanupStrength>('medium')
  const [cleanupNote, setCleanupNote] = useState<string | null>(null)
  const [cleanupBusy, setCleanupBusy] = useState(false)
  const [effectBusy, setEffectBusy] = useState(false)
  const { clean: cleanAnswer, duck: duckAnswer } = useAudioLockAnswers(trackLocked, speechTrackId, selection.trackId)
  const effectsSummary = audioCleanupSummary(clip)
  const duckSummary = duckingSummary(speechTrackId)

  const cleanupVoice = async () => {
    if (cleanupBusy || effectBusy) return
    setCleanupBusy(true)
    setCleanupNote(null)
    const result = await runUserVerb('audio.cleanup_voice', {
      clip: clip.id,
      strength: cleanupStrength,
      rationale: `inspector: clean voice (${cleanupStrength})`,
    }, 'The voice could not be cleaned. Try again.')
    setCleanupBusy(false)
    // A refusal is shown by runUserVerb as a sentence; only a success leaves a note here.
    if (result?.ok) {
      setCleanupNote('Voice cleaned.')
      setTimeout(() => setCleanupNote(null), 4000)
    }
  }

  return (
    <>
      <InspectorSection
        title="Voice cleanup"
        sectionKey="audio-cleanup"
        summary="One-click voice repair"
      >
        <div className="insp__group" data-cut-inspector-group="audio-cleanup">
          <p className="insp__hint">
            Remove steady noise, control room tone, compress peaks, and tune speech EQ in one undoable pass.
          </p>
          <div className="insp__row" data-cut-inspector-cleanup>
            <Select
              aria-label="Cleanup strength"
              data-cut-inspector-cleanup-strength=""
              options={CLEANUP_STRENGTHS.map(({ strength, label }) => ({ value: strength, label }))}
              value={cleanupStrength}
              {...hint1.props}
              onChange={(value) => setCleanupStrength(cleanupStrengthFromInput(String(value), cleanupStrength))}
            />{hint1.node}
            <Button
              variant="primary"
              data-cut-action="audio-cleanup-voice"
              busy={cleanupBusy}
              availability={cleanAnswer}
              onClick={() => void cleanupVoice()}
            >
              {cleanupBusy ? 'Cleaning voice…' : 'Clean voice'}
            </Button>
          </div>
          {cleanupNote && (
            <p className="insp__hint" role="status" data-cut-inspector-cleanup-note>{cleanupNote}</p>
          )}
        </div>
      </InspectorSection>

      <InspectorSection
        title="Audio effects & EQ"
        sectionKey="audio-effects"
        defaultCollapsed
        summary={effectsSummary.label}
        summaryTone={effectsSummary.tone}
      >
        <div className="insp__group" data-cut-inspector-group="audio-effects">
          {/* While a voice cleanup runs it rewrites the chain: the chain waits under one line (busy, with the reason). */}
          <AvailabilityGroup id="inspector-effect-chain-busy" conditions={{ 'inspector.cleanup-running': cleanupBusy }} blocked="grey">
            <EffectChainControls
              clipId={clip.id}
              effects={clip.effects}
              kind="audio"
              options={AUDIO_EFFECTS}
              onBusyChange={setEffectBusy}
            />
          </AvailabilityGroup>
          <div className="insp__group-title insp__group-title--sub">EQ preset</div>
          <div className="insp__effects" data-cut-inspector-eq>
            {EQ_PRESETS.map(({ preset, label }) => (
              <EqPreset
                key={preset}
                preset={preset}
                label={label}
                onClick={() => void runUserVerb('edit.eq', {
                  clip: clip.id,
                  preset,
                  enabled: true,
                  rationale: `inspector: eq ${preset}`,
                }, 'The EQ could not be changed. Try again.')}
              />
            ))}
            <EqPreset
              preset="clear"
              label="Clear"
              onClick={() => void runUserVerb('edit.eq', {
                clip: clip.id,
                enabled: false,
                rationale: 'inspector: clear eq',
              }, 'The EQ could not be changed. Try again.')}
            />
          </div>
        </div>
      </InspectorSection>

      <InspectorSection
        title="Mix & ducking"
        sectionKey="audio-mix"
        defaultCollapsed
        summary={duckSummary.label}
        summaryTone={duckSummary.tone}
      >
        <div className="insp__group" data-cut-inspector-group="audio-mix">
          <div className="insp__tools">
            {/* Opening a drawer changes nothing in the clip: these stay active even on a locked track. */}
            <Button variant="quiet" block data-cut-inspector-tool="mixer" onClick={() => onOpenDrawer('mixer')}>
              Open audio mixer
            </Button>
            <Button variant="quiet" block data-cut-inspector-tool="music" onClick={() => onOpenDrawer('music')}>
              Add or edit music
            </Button>
          </div>
          <div className="insp__group-title insp__group-title--sub">Duck under speech</div>
          <div className="insp__row">
            <Button
              data-cut-action="inspector-duck"
              data-cut-inspector-action="duck"
              availability={duckAnswer}
              reasonPlace="inline"
              onNext={() => (duckAnswer.state !== 'ready' && duckAnswer.rule === 'track.locked' ? unlockTrack(selection.trackId) : onOpenDrawer('music'))}
              onClick={() => void runUserVerb('edit.duck', {
                music_track: selection.trackId,
                against_track: speechTrackId ?? '',
                db: -18,
                attack_ms: 150,
                rationale: 'inspector: duck music -18dB under speech',
              }, 'The automatic ducking could not be applied. Try again.')}
            >
              Duck −18 dB
            </Button>
          </div>
        </div>
      </InspectorSection>
    </>
  )
}

/** One EQ preset button (own component: inside a locked track it takes the group's answer). */
function EqPreset({ preset, label, onClick }: { preset: string; label: string; onClick: () => void }) {
  const answer = useControl('inspector-eq-preset', {})
  return (
    <Chip data-cut-action="inspector-eq-preset" data-cut-inspector-eq-preset={preset} availability={answer} onClick={onClick}>
      {label}
    </Chip>
  )
}
