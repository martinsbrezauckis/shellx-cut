import { Fragment, useState } from 'react'
import { callVerb } from '../../lib/client'
import { Button } from '../../ds/controls'
import { OPEN_SURFACE_EVENT } from '../../ds/base/ReasonLine'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import InspectorSection from '../../components/inspector/InspectorSection'

const isObject = (v: unknown): v is object => v !== null && typeof v === 'object'

const SCORE_FACTOR_LABELS: Record<string, string> = {
  speech_density: 'Speech density',
  word_rate: 'Word rate',
  confidence: 'Transcript confidence',
  energy: 'Audio energy',
  visual_dynamics: 'Visual motion',
}

interface ClipScore {
  score: number
  duration_ms?: number
  factors?: Record<string, number>
  signals?: { words?: number; scenes?: number; silence_ms?: number; dead_ms?: number }
}

function clipScoreFrom(v: unknown): ClipScore | null {
  if (!isObject(v)) return null
  const score = Reflect.get(v, 'score')
  if (typeof score !== 'number') return null
  const duration = Reflect.get(v, 'duration_ms')
  const factors = Reflect.get(v, 'factors')
  const signals = Reflect.get(v, 'signals')
  return {
    score,
    duration_ms: typeof duration === 'number' ? duration : undefined,
    factors: isObject(factors) ? Object.fromEntries(Object.entries(factors).filter(([, value]) => typeof value === 'number')) : undefined,
    signals: isObject(signals) ? Object.fromEntries(Object.entries(signals).filter(([, value]) => typeof value === 'number')) : undefined,
  }
}

/** Opens the Settings page whose card installs the captions and analysis tool (the step of `captions.not-installed`). */
const openCaptionsSetup = () => {
  document.dispatchEvent(new CustomEvent(OPEN_SURFACE_EVENT, { detail: { id: 'settings-ai-transcription' } }))
}

export default function EngagementSection({ clipId, analysisMissing }: { clipId: string; analysisMissing: boolean }) {
  const [busy, setBusy] = useState(false)
  const [score, setScore] = useState<ClipScore | null>(null)
  const [err, setErr] = useState<string | null>(null)

  const run = async () => {
    setBusy(true)
    setErr(null)
    try {
      const r = await callVerb('score.clip', { clip: clipId })
      const scoreResult = r.ok ? clipScoreFrom(r.result) : null
      if (scoreResult) {
        setScore(scoreResult)
      } else {
        setErr(r.error?.code === 'not_found'
          ? 'Wait for the clip analysis to finish, then score it.'
          : 'The clip could not be scored. Try again.')
      }
    } catch {
      setErr('The clip could not be scored. Try again.')
    } finally {
      setBusy(false)
    }
  }

  return (
    <InspectorSection
      title="Short-form score"
      titleHint="Rates speech density, pace, audio energy, and visual motion for short-form potential"
      sectionKey="engagement"
      defaultCollapsed
      summary={score ? `Scored ${Math.round(score.score)} out of 100` : 'Not scored yet'}
      summaryTone={score ? 'active' : 'neutral'}
    >
      <AvailabilityGroup id="inspector-score" conditions={{ 'captions.not-installed': analysisMissing }} blocked="grey" onNext={openCaptionsSetup}>
      <div className="insp__group" data-cut-inspector-group="engagement">
        {!score && (
          <ScoreButton busy={busy} again={false} onRun={() => void run()} />
        )}
        {err && <p className="insp__hint" data-cut-inspector-score-error>{err}</p>}
        {score && (
          <>
            <div className="insp__score" data-cut-inspector-score={Math.round(score.score)}>
              <span className="insp__score-num">{Math.round(score.score)}</span>
              <span className="insp__score-max">/ 100</span>
            </div>
            {score.factors && Object.keys(score.factors).length > 0 && (
              <dl className="insp__props" data-cut-inspector-score-factors>
                {Object.entries(score.factors).map(([k, v]) => (
                  <Fragment key={k}>
                    <dt>{SCORE_FACTOR_LABELS[k] ?? k}</dt>
                    <dd>{Math.abs(v) <= 1 ? `${Math.round(v * 100)}%` : v.toFixed(2)}</dd>
                  </Fragment>
                ))}
              </dl>
            )}
            {score.signals && (typeof score.signals.words === 'number' || typeof score.signals.scenes === 'number') && (
              <p className="insp__hint" data-cut-inspector-score-signals>
                {typeof score.signals.words === 'number' && `${score.signals.words} words`}
                {typeof score.signals.words === 'number' && typeof score.signals.scenes === 'number' && ' · '}
                {typeof score.signals.scenes === 'number' && `${score.signals.scenes} scenes`}
              </p>
            )}
            <ScoreButton busy={busy} again onRun={() => void run()} />
          </>
        )}
      </div>
      </AvailabilityGroup>
    </InspectorSection>
  )
}

/** Score this clip / Re-score: one Button that is busy while the score is being worked out. */
function ScoreButton({ busy, again, onRun }: { busy: boolean; again: boolean; onRun: () => void }) {
  // Inside the "install captions" group this is the group's answer; ready otherwise.
  const answer = useControl('score-clip', {})
  return again ? (
    <Button
      data-cut-action="score-clip-again"
      availability={answer}
      busy={busy}
      tooltip="Re-score this clip"
      onClick={onRun}
    >
      {busy ? 'Scoring…' : 'Re-score'}
    </Button>
  ) : (
    <Button
      data-cut-action="score-clip"
      availability={answer}
      busy={busy}
      tooltip="Rate how engaging this clip is for short-form edits. Requires captions and content analysis."
      onClick={onRun}
    >
      {busy ? 'Scoring…' : 'Score this clip'}
    </Button>
  )
}
