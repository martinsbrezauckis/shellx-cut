// MotionManagement.tsx — read-only ShellX Motion posture in Settings > Video.
//
// This surface intentionally separates a detected local runtime from a managed
// install. Fixed system facts hide management actions when unavailable;
// runtime discovery, its status and read-only details remain useful.

import { Availability, availabilitySentence } from '../../lib/availability'
import { useCallback, useEffect, useRef, useState } from 'react'
import { Badge, Button } from '../../ds/controls'
import { Disclosure, FactList } from '../../ds/containers'
import { Loading, Notice } from '../../ds/feedback'
import {
  fetchMotionManagementStatus,
  type MotionManagementStatus,
} from '../../lib/doctor'
import './motion-management.css'

type MotionAction = 'install' | 'repair' | 'update' | 'remove'

// The server bounds each of its three fixed discovery commands to 15 seconds.
// This client deadline still prevents Settings from staying in a loading state
// if the local server or transport stops responding before it returns a status.
const MOTION_STATUS_UI_TIMEOUT_MS = 50_000
const MOTION_STATUS_TIMEOUT_MESSAGE =
  'Checking ShellX Motion took too long. Nothing was changed. Choose Re-check to try again.'
const MOTION_STATUS_ERROR_MESSAGE = 'ShellX Motion could not be checked. Try again.'

async function fetchMotionStatusWithinDeadline(): Promise<MotionManagementStatus | null> {
  let timer: number | undefined
  try {
    return await Promise.race([
      fetchMotionManagementStatus(),
      new Promise<never>((_resolve, reject) => {
        timer = window.setTimeout(() => reject(new Error('motion-status-timeout')), MOTION_STATUS_UI_TIMEOUT_MS)
      }),
    ])
  } finally {
    if (timer !== undefined) window.clearTimeout(timer)
  }
}

function runtimeChip(status: MotionManagementStatus['runtime']['status']): { label: string; tone: 'review' | 'neutral' } {
  switch (status) {
    case 'discovered-unmanaged':
      return { label: 'Detected', tone: 'review' }
    case 'unverified':
      return { label: 'Needs a check', tone: 'neutral' }
    case 'not-discovered':
      return { label: 'Not found', tone: 'neutral' }
  }
}

/** The plain sentence that leads (what a person reads first). */
function plainSummary(status: MotionManagementStatus): string {
  if (status.runtime.status === 'discovered-unmanaged') return 'ShellX Motion was found on this computer.'
  if (status.runtime.status === 'unverified') {
    return 'A copy of ShellX Motion was found, but Cut could not check it. Choose Re-check to try again.'
  }
  return 'ShellX Motion was not found on this computer.'
}

/** The engine's own wording: kept for support, under Advanced details. */
function runtimeSummary(status: MotionManagementStatus): string {
  if (status.runtime.status === 'discovered-unmanaged') {
    return 'Local runtime found. Catalog and Template-to-Cut descriptor are verified; connector execution is not qualified.'
  }
  if (status.runtime.status === 'unverified') {
    return 'A local Motion candidate was found, but Cut could not verify its read-only discovery contract.'
  }
  return 'No local ShellX Motion runtime was detected. Cut cannot install it until the verified distribution prerequisite is available.'
}

function AdvancedDetails({ status }: { status: MotionManagementStatus }) {
  const cli = status.runtime.cli
  const engine = status.runtime.engine
  const checked = (value: 'verified' | 'not-verified') => (value === 'verified' ? 'Checked' : 'Not checked')
  return (
    <Disclosure
      variant="details"
      title="Advanced details"
      className="motion-management-advanced"
      data-cut-motion-advanced-toggle
      containerProps={{ 'data-cut-motion-advanced': true }}
    >
      <p className="env-card-hint">{runtimeSummary(status)}</p>
      <p className="motion-management-blocker" id="motion-management-blocker" data-cut-motion-blocker data-cut-motion-blocker-id={status.distribution.blocker.id}>
        <strong>{status.distribution.blocker.id}</strong> — {status.distribution.blocker.message}
      </p>
      <FactList
        className="env-advanced-list"
        items={[
          { label: 'Runtime', value: chipLabel(status) },
          { label: 'Engine status', value: status.runtime.status, mono: true },
          { label: 'Command line tool', value: cli ? `${cli.name} ${cli.version}` : 'Not checked' },
          { label: 'Engine', value: engine ? `${engine.name} ${engine.version}` : 'Not checked' },
          { label: 'Platform', value: status.runtime.platform ?? 'Not checked' },
          { label: 'Template catalog', value: checked(status.connector.catalog) },
          { label: 'Template description', value: checked(status.connector.descriptor) },
          { label: 'Capability', value: status.connector.capabilityId, mono: true },
          { label: 'Managed by Cut', value: 'No' },
        ]}
      />
    </Disclosure>
  )
}

function chipLabel(status: MotionManagementStatus): string {
  return runtimeChip(status.runtime.status).label
}

type LifecycleAction = MotionAction

/** Only the actions the engine says it can run are drawn. While none is, the group is not drawn and the
 * place says why once (settings.motion-managed). */
function LifecycleControls({ status }: { status: MotionManagementStatus }) {
  const actions = (['install', 'repair', 'update', 'remove'] as LifecycleAction[])
    .filter((action) => status.distribution.actions[action].available)
  if (actions.length === 0) return null
  return (
    <div className="motion-management-actions" data-cut-action="settings-motion-actions" aria-label="ShellX Motion lifecycle actions">
      {actions.map((action) => (
        <Button
          key={action}
          size="sm"
          data-cut-motion-action={action}
          data-cut-action={`settings-motion-${action}`}
        >
          {action[0].toUpperCase() + action.slice(1)}
        </Button>
      ))}
    </div>
  )
}

/** Compact Settings > Video surface for a local Motion runtime and its explicit
 * distribution-management boundary. It owns no mutation path. */
export default function MotionManagement() {
  const [status, setStatus] = useState<MotionManagementStatus | null>(null)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const requestSequence = useRef(0)

  const refresh = useCallback(async () => {
    const request = ++requestSequence.current
    setLoading(true)
    setError(null)
    try {
      const next = await fetchMotionStatusWithinDeadline()
      if (request !== requestSequence.current) return
      if (!next) {
        setError(MOTION_STATUS_ERROR_MESSAGE)
        return
      }
      setStatus(next)
    } catch (reason) {
      if (request !== requestSequence.current) return
      setError(reason instanceof Error && reason.message === 'motion-status-timeout'
        ? MOTION_STATUS_TIMEOUT_MESSAGE
        : MOTION_STATUS_ERROR_MESSAGE)
    } finally {
      if (request === requestSequence.current) setLoading(false)
    }
  }, [])

  useEffect(() => {
    void refresh()
    return () => { requestSequence.current += 1 }
  }, [refresh])

  if (loading && !status) {
    return <div className="motion-management-empty" data-cut-motion-status-loading><Loading label="Checking ShellX Motion…" /></div>
  }
  if (!status) {
    const timedOut = error === MOTION_STATUS_TIMEOUT_MESSAGE
    return (
      <Notice
        tone="error"
        live="assertive"
        className="motion-management-empty"
        data-cut-motion-status-error
        data-cut-motion-status-timeout={timedOut ? 'true' : undefined}
        actions={<Button size="sm" data-cut-motion-refresh onClick={() => void refresh()}>Try again</Button>}
      >
        {error ?? MOTION_STATUS_ERROR_MESSAGE}
      </Notice>
    )
  }

  const chip = runtimeChip(status.runtime.status)
  const cliVersion = status.runtime.cli?.version
  const timedOut = error === MOTION_STATUS_TIMEOUT_MESSAGE
  const managed = (['install', 'repair', 'update', 'remove'] as LifecycleAction[])
    .some((action) => status.distribution.actions[action].available)

  return (
    <section className="motion-management" data-cut-motion-management data-cut-motion-runtime={status.runtime.status}>
      <div className={`motion-management-row motion-management-row--${status.runtime.status}${cliVersion ? '' : ' motion-management-row--no-facts'}`}>
        <Badge status={chip.tone} data-cut-motion-status>{chip.label}</Badge>
        <div className="motion-management-copy">
          <span className="env-row-title">ShellX Motion</span>
          <span className="env-row-role">Optional motion graphics and rendered templates</span>
        </div>
        {cliVersion && (
          <div className="env-row-facts">
            <span className="env-fact env-fact--summary" data-cut-motion-version>CLI {cliVersion}</span>
          </div>
        )}
        <Button size="sm" data-cut-motion-refresh busy={loading} onClick={() => void refresh()}>
          {loading ? 'Checking…' : 'Re-check'}
        </Button>
      </div>

      <div className="motion-management-detail">
        <p className="env-card-hint" data-cut-motion-summary>{plainSummary(status)}</p>
        {error && (
          <Notice tone="error" live="assertive" data-cut-motion-verification-error data-cut-motion-status-timeout={timedOut ? 'true' : undefined}>
            {error}
          </Notice>
        )}
        <AdvancedDetails status={status} />
        {managed ? (
          <Availability rule="settings.motion-managed"><LifecycleControls status={status} /></Availability>
        ) : (
          <Notice tone="neutral" live="off" data-cut-motion-managed-note>{availabilitySentence('settings.motion-managed')}</Notice>
        )}
      </div>
    </section>
  )
}
