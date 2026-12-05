import { useState } from 'react'
import type { MotionClipLink } from '../../lib/client'
import { Availability, ReasonLine, availabilitySentence, greyAnswer, useAvailability, useControl, useOwnControl } from '../../lib/availability'
import { callVerb, currentEditorProjectOrigin } from '../../lib/client'
import { pickMotionPackage } from '../../lib/tauri'
import { Badge, Button } from '../../ds/controls'
import type { BadgeStatus } from '../../ds/controls'
import { Disclosure } from '../../ds/containers'
import { failureText } from './inspectorFeedback'
import MotionEffectsSection from './MotionEffectsSection'
import MotionTrackingSection from './MotionTrackingSection'
import { Hint } from '../../components/Hint'

export interface MotionLinkSectionProps {
  link: MotionClipLink
}

function shortDigest(value: string): string {
  return value.length > 14 ? `${value.slice(0, 12)}…` : value
}

// The state of the link in a person's words (the state code stays in data-cut-motion-link-state).
const STATE_WORDS: Record<MotionClipLink['state'], { word: string; status: BadgeStatus }> = {
  'linked-current': { word: 'Linked and current', status: 'success' },
  'source-dirty': { word: 'Needs a new render', status: 'review' },
  rendering: { word: 'Rendering', status: 'running' },
  'missing-source': { word: 'Source missing', status: 'error' },
  'render-error': { word: 'Render failed', status: 'error' },
  incompatible: { word: 'Not compatible', status: 'error' },
  relinking: { word: 'Relinking', status: 'running' },
}

export default function MotionLinkSection({ link }: MotionLinkSectionProps) {
  const relinkAvailability = useAvailability('shell.desktop')
  const [busy, setBusy] = useState<'edit' | 'refresh' | 'relink' | null>(null)
  const [note, setNote] = useState<string | null>(null)
  const [details, setDetails] = useState(false)
  const canRefresh = link.availability?.canRefresh ?? !!link.sourcePath
  const canEditInMotion = link.availability?.canEditInMotion === true
  const stateWords = STATE_WORDS[link.state] ?? { word: link.state.replaceAll('-', ' '), status: 'neutral' as BadgeStatus }

  // One source line over the two actions. Edit in Motion opens another app and changes
  // nothing here, so it stays active on a locked track (useOwnControl takes no lock group);
  // Refresh render and Relink replace the clip's render and take the lock answer.
  const sourceAnswer = greyAnswer({ 'inspector.motion-source-missing': !canRefresh })
  const editAnswer = useOwnControl('motion-edit', {
    'inspector.motion-source-missing': !canRefresh,
    'inspector.motion-editor-missing': !canEditInMotion,
    'operation.running': busy !== null && busy !== 'edit',
  })
  const refreshAnswer = useControl('motion-refresh', {
    'inspector.motion-source-missing': !canRefresh,
    'operation.running': busy !== null && busy !== 'refresh',
  })
  const relinkAnswer = useControl('motion-relink', { 'operation.running': busy !== null && busy !== 'relink' })

  const editInMotion = async () => {
    if (busy || !canEditInMotion) return
    setBusy('edit')
    setNote('Opening ShellX Motion…')
    try {
      const result = await callVerb('motion.link.edit', { clip: link.clipId })
      setNote(result.ok ? 'Opened in ShellX Motion.' : failureText(result, 'The Motion editor could not be opened. Try again.'))
    } catch {
      setNote('The Motion editor could not be opened. Try again.')
    } finally {
      setBusy(null)
    }
  }

  const refresh = async () => {
    if (busy || !canRefresh) return
    setBusy('refresh')
    setNote('Rendering a new picture…')
    try {
      const result = await callVerb('motion.link.refresh', {
        clip: link.clipId,
        preset: 'mp4-h264',
        rationale: 'inspector: refresh linked Motion clip',
      })
      setNote(result.ok ? 'The render is refreshed. Undo restores the earlier one.' : failureText(result, 'The render could not be refreshed. Try again.'))
    } catch {
      setNote('The render could not be refreshed. Try again.')
    } finally {
      setBusy(null)
    }
  }

  const relink = async () => {
    if (busy) return
    const expected_project_origin_sha256 = currentEditorProjectOrigin()
    if (!expected_project_origin_sha256) {
      setNote('Wait for this project to finish loading, then relink the source.')
      return
    }
    if (relinkAvailability.state === 'absent') {
      setNote(availabilitySentence('shell.desktop'))
      return
    }
    const packageDir = await pickMotionPackage()
    if (!packageDir) return
    setBusy('relink')
    setNote('Checking the Motion package…')
    try {
      const result = await callVerb('motion.link.relink', {
        clip: link.clipId,
        package_dir: packageDir,
        rationale: 'inspector: relink Motion package',
        expected_project_origin_sha256,
      })
      setNote(result.ok ? 'The source is relinked. Refresh the render to update the picture.' : failureText(result, 'The source could not be relinked. Try again.'))
    } catch {
      setNote('The source could not be relinked. Try again.')
    } finally {
      setBusy(null)
    }
  }

  return (
    <div className="insp__group insp__motion-link" data-cut-inspector-group="motion-link" data-cut-motion-link-state={link.state}>
      <div className="insp__group-title">ShellX Motion</div>
      <Badge status={stateWords.status} data-cut-motion-status>{stateWords.word}</Badge>
      <dl className="insp__props">
        <dt>Source</dt><Hint as="dd" tip={link.motionSourceId}>{link.motionId}</Hint>
        <dt>Mode</dt><dd>{link.mode === 'rendered_media' ? 'Rendered picture' : 'Cut effects'}</dd>
      </dl>
      <Disclosure
        variant="details"
        title="Details"
        open={details}
        onOpenChange={setDetails}
        data-cut-motion-details-toggle
      >
        <dl className="insp__props">
          <dt>Package</dt><Hint as="dd" tip={link.packageId}>{link.packageId}</Hint>
          <dt>Source revision</dt><Hint as="dd" tip={link.sourceRevision}>{shortDigest(link.sourceRevision)}</Hint>
          <dt>Render</dt><Hint as="dd" tip={link.render.sha256}>{shortDigest(link.render.sha256)}</Hint>
          {link.lastReceiptId && (<><dt>Receipt</dt><Hint as="dd" tip={link.lastReceiptId}>{shortDigest(link.lastReceiptId)}</Hint></>)}
        </dl>
      </Disclosure>
      <p className="insp__hint">Cut keeps this clip in place; ShellX Motion makes the weather, water, light and 3D. Edit it in ShellX Motion, then refresh the render.</p>
      {sourceAnswer.state !== 'ready' && (
        <ReasonLine answer={sourceAnswer} id="motion-source-reason" legacyClassName="insp__hint" onNext={relinkAvailability.state === 'absent' ? undefined : () => void relink()} />
      )}
      <div className="insp__motion-actions">
        <Button
          data-cut-motion-edit={link.clipId}
          tooltip="Open weather, effects, curves and keyframes in ShellX Motion"
          busy={busy === 'edit'}
          availability={editAnswer}
          onClick={() => void editInMotion()}
        >
          {busy === 'edit' ? 'Opening…' : 'Edit in Motion'}
        </Button>
        <Button
          data-cut-motion-refresh={link.clipId}
          data-cut-action="motion-refresh"
          tooltip="Render a new picture and replace this clip's render in place"
          busy={busy === 'refresh'}
          availability={refreshAnswer}
          onClick={() => void refresh()}
        >
          {busy === 'refresh' ? 'Rendering…' : 'Refresh render'}
        </Button>
        <Availability rule="shell.desktop">
          <Button
            data-cut-action="motion-relink"
            data-cut-motion-relink={link.clipId}
            busy={busy === 'relink'}
            availability={relinkAnswer}
            onClick={() => void relink()}
          >
            {busy === 'relink' ? 'Relinking…' : 'Relink source…'}
          </Button>
        </Availability>
      </div>
      {note && <p className="insp__motion-note" role="status" data-cut-motion-action-status>{note}</p>}
      <MotionEffectsSection link={link} />
      <MotionTrackingSection link={link} />
    </div>
  )
}
