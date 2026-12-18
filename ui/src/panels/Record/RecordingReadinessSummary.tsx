import { useCallback, useRef, useState, type KeyboardEvent } from 'react'
import { openPermissionSettings } from '../../lib/tauri'
import { Circle } from 'lucide-react'
import { Badge, Button } from '../../ds/controls'
import { Card, Disclosure } from '../../ds/containers'
import { Notice } from '../../ds/feedback'
import { useDismissOnOutside } from './useDismissOnOutside'
import { recordingNotice, recordingCardNotice, recordCardLabel, recordingInputUnavailable, type RecordCard } from './recordingUiModel'
import { RECORDING_FRAME_RATE_MIN } from './recordingFrameRate'
import type { ScreenCheck } from './recordDoctorRead'

interface RecordingReadinessSummaryProps {
  readonly cards: readonly RecordCard[]
  readonly videoEncoder?: unknown
  readonly ready: boolean | null
  readonly startAllowed: boolean | null
  /** What the status read knows about screen capture without capturing. */
  readonly screenCheck?: ScreenCheck | null
  /** Run the full check, including the short screen capture, on request. */
  readonly onCheck?: () => void
  /** The engine's operating system from the environment report ('macos', 'windows', 'linux'); null until it is known. */
  readonly hostOs?: string | null
}

function cardStatus(card: RecordCard): 'ok' | 'degraded' | 'unknown' | 'missing' {
  // Doctor explicitly reports compiled support, not a startup check.
  if (card.status === 'ok' && /\bunchecked\b|\bnot checked\b/i.test(card.detail)) return 'unknown'
  if (card.status === 'ok') return 'ok'
  if (card.status === 'degraded') return 'degraded'
  if (card.status === 'unknown') return 'unknown'
  return 'missing'
}

const CHECK_BADGE = { ok: 'success', degraded: 'review', unknown: 'neutral', missing: 'error' } as const
const READINESS_STATUS = { ready: 'ok', attention: 'error', pending: 'review', unknown: 'running' } as const

/** The state as a word, so the small colour mark beside it is never the only signal. */
const CARD_STATE_WORDS: Record<ReturnType<typeof cardStatus>, string> = {
  ok: 'OK',
  degraded: 'Needs attention',
  unknown: 'Not checked',
  missing: 'Unavailable',
}

/** What a screen capture that has not been checked yet says. Only macOS may ask for screen access at the check, so that clause is shown there alone. */
export function screenNotCheckedDetail(hostOs: string | null | undefined): string {
  const start = 'ShellX Cut checks it when you start recording. Check now to see the result first'
  return hostOs === 'macos' ? `${start}; macOS may ask for screen access.` : `${start}.`
}

function readinessSummary(cards: readonly RecordCard[], videoEncoder: unknown, ready: boolean | null, startAllowed: boolean | null, screenCheck: ScreenCheck | null | undefined, hostOs: string | null | undefined): { label: string; detail: string; state: keyof typeof READINESS_STATUS } {
  if (screenCheck === 'permission_needed') {
    return {
      label: 'Screen recording permission needed',
      detail: hostOs === 'macos' ? 'macOS may ask for screen recording access, then open privacy settings. Turn on ShellX Cut there, then quit and reopen it.' : 'Turn on ShellX Cut in System Settings > Privacy & Security > Screen & System Audio Recording, then quit and reopen ShellX Cut. Check again afterwards.',
      state: 'attention',
    }
  }
  if (screenCheck === 'not_checked' && startAllowed === true) {
    return {
      label: 'Screen capture not checked yet',
      detail: screenNotCheckedDetail(hostOs),
      state: 'pending',
    }
  }
  if (startAllowed === false) {
    const encoderCard = cards.find(card => card.name === 'video_encoder' && card.status === 'degraded')
    if (encoderCard?.detail.trim()) {
      const encoder = videoEncoder !== null && typeof videoEncoder === 'object'
        ? videoEncoder as Record<string, unknown> : null
      // Doctor checks the exact source/rate. Only its settings-specific refusal
      // permits a lower-rate retry; it does not promise that retry will work.
      const retry = encoder?.reason === 'video_encoder_unavailable' && encoder.ready === false
        && encoder.checked === true && typeof encoder.fps === 'number' && Number.isFinite(encoder.fps)
        && encoder.fps > RECORDING_FRAME_RATE_MIN
      return {
        label: recordingNotice(encoderCard.detail, 'Video recording is unavailable at these settings.'),
        detail: retry ? 'Try a lower frame rate, then check again.'
          : encoder?.reason === 'video_encoder_unavailable'
            ? "This PC's graphics adapter cannot record at these settings."
            : '',
        state: 'attention',
      }
    }
    return {
      label: 'Capture setup needs attention',
      detail: 'Screen capture is not ready on this machine. Review the checks before recording.',
      state: 'attention',
    }
  }
  if (ready === false && startAllowed === true) {
    return {
      label: 'Choose a screen to record',
      detail: 'Choose what to share in the system picker when you start.',
      state: 'pending',
    }
  }
  if (ready === true && startAllowed === true) {
    return {
      label: 'Capture checks passed',
      detail: 'Choose a source to continue.',
      state: 'ready',
    }
  }
  return {
    label: 'Checking capture setup',
    detail: 'An unknown status is not ready to record.',
    state: 'unknown',
  }
}

/** Compact outcome first; individual Doctor facts stay available without occupying setup flow. */
export function RecordingReadinessSummary({ cards, videoEncoder, ready, startAllowed, screenCheck, onCheck, hostOs = null }: RecordingReadinessSummaryProps) {
  const inputUnavailable = recordingInputUnavailable(cards)
  const summary = readinessSummary(cards, videoEncoder, ready, startAllowed, screenCheck, hostOs)
  const encoderBlocked = startAllowed === false && cards.some(card => card.name === 'video_encoder' && card.status === 'degraded')
  const [settingsNote, setSettingsNote] = useState<string | null>(null)
  // The privacy page exists on Windows and macOS; when the system is not known the step is drawn and the refusal answers.
  const offerSettings = screenCheck === 'permission_needed' && hostOs !== 'linux'
  const openSettings = async () => {
    const reply = await openPermissionSettings('screen')
    setSettingsNote(reply.status === 'opened'
      ? 'Privacy settings opened. Turn on ShellX Cut there, then check again.'
      : `${reply.cause} ${reply.suggested_action}`)
  }
  const offerCheck = onCheck && (screenCheck === 'not_checked' || screenCheck === 'permission_needed')
  // The checks are a drop-down list under the card: closed by default; Escape, a press or a focus move outside closes it.
  const wrapRef = useRef<HTMLDivElement>(null)
  const [checksOpen, setChecksOpen] = useState(false)
  const openRef = useRef(false)
  openRef.current = checksOpen
  const isChecksOpen = useCallback(() => openRef.current, [])
  const closeChecks = useCallback(() => setChecksOpen(false), [])
  useDismissOnOutside(wrapRef, isChecksOpen, closeChecks)
  const closeChecksOnEscape = (event: KeyboardEvent<HTMLElement>) => {
    if (event.key !== 'Escape' || !checksOpen) return
    setChecksOpen(false)
    wrapRef.current?.querySelector<HTMLElement>('[data-cut-action="record-readiness-details-toggle"]')?.focus()
  }
  return (
    <Card variant="status" status={READINESS_STATUS[summary.state]} className="rec__readiness" data-cut-rec-cards data-cut-rec-encoder-blocked={encoderBlocked || undefined} data-cut-rec-readiness data-cut-rec-readiness-state={summary.state} data-cut-rec-screen-check={screenCheck ?? undefined}>
      <div className="rec__readiness-row">
        <div className="rec__readiness-summary">
          <strong role="status" data-cut-rec-readiness-label>{summary.label}</strong>
          <p data-cut-rec-readiness-detail>{summary.detail}</p>
          {offerSettings && (
            <Button size="sm" className="rec__readiness-check" data-cut-action="record-permission-settings-screen" data-cut-rec-permission-settings="screen" onClick={() => { void openSettings() }}>
              {hostOs === 'macos' ? 'Ask and open privacy settings' : 'Open privacy settings'}
            </Button>
          )}
          {settingsNote && <Notice tone="info" className="rec__source-note" data-cut-rec-permission-settings-note>{settingsNote}</Notice>}
          {offerCheck && (
            <Button size="sm" className="rec__readiness-check" data-cut-action="record-capture-check" onClick={onCheck}>
              {screenCheck === 'permission_needed' ? 'Check again' : 'Check now'}
            </Button>
          )}
        </div>
        {inputUnavailable !== null && (
          <Notice tone="warning" className="rec__source-note" data-cut-rec-input-unavailable>
            Show keystrokes, click highlights and click-based automatic zoom are unavailable. Scroll and input activity data will also be absent.
            {' '}You can start a plain recording with screen and sound. Turn off Show keystrokes if it was selected.
          </Notice>
        )}
        <div ref={wrapRef} className="rec__readiness-wrap" onKeyDown={closeChecksOnEscape}>
          <Disclosure
            variant="details"
            title={<>{cards.length} technical checks</>}
            open={checksOpen}
            onOpenChange={setChecksOpen}
            keepMounted
            data-cut-action="record-readiness-details-toggle"
            containerProps={{ 'data-cut-rec-readiness-details': '' }}
            bodyProps={{ className: 'rec__readiness-body' }}
          >
            <Card>
              <div className="rec__cards" role="list">
                {cards.map((card) => {
                  const status = cardStatus(card)
                  return (
                    <div key={card.name} className="rec__card" data-cut-rec-card={card.name} data-cut-rec-card-status={status} role="listitem">
                      <span className="rec__card-name">{recordCardLabel(card.name)}</span>
                      <span className="rec__card-state">
                        <Badge status={CHECK_BADGE[status]} icon={status === 'unknown' ? <Circle /> : undefined}>{CARD_STATE_WORDS[status]}</Badge>
                      </span>
                      <span className="rec__card-detail">{recordingCardNotice(card, status === 'unknown' ? 'Not checked yet. Check when you start recording.' : status === 'ok' ? 'Available for recording.' : 'Unavailable with the current setup. Check your devices and system permissions, then check again.')}</span>
                    </div>
                  )
                })}
              </div>
            </Card>
          </Disclosure>
        </div>
      </div>
    </Card>
  )
}
