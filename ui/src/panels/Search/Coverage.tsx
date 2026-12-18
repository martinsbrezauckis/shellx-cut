import type { MediaEvidenceKind, MediaIntelligenceStatusResult } from '../../lib/client'
import { Icon } from '../../icons'
import { Button, IconButton } from '../../ds/controls'
import { Disclosure } from '../../ds/containers'
import { Loading, Progress } from '../../ds/feedback'
import { useControl } from '../../lib/availability'
import { coverageSummary, KIND_PRESENTATION } from './model'

interface CoverageProps {
  status: MediaIntelligenceStatusResult | null
  busy: boolean
  starting: boolean
  rebuild: { progress: number; message: string; cancelling: boolean } | null
  onPrepare: () => void
  onCancel: () => void
  onRefresh: () => void
}

const KINDS: MediaEvidenceKind[] = ['transcript', 'visual', 'scene', 'beat', 'marker', 'metadata']

export default function Coverage({ status, busy, starting, rebuild, onPrepare, onCancel, onRefresh }: CoverageProps) {
  const waiting = busy || starting
  const needsAttention = !status?.index_id || status?.stale || !status?.complete
  const actionLabel = status?.index_id ? 'Refresh search' : 'Prepare search'
  const refresh = useControl('intelligence-refresh', { 'drawers.search-preparing': Boolean(rebuild) })

  return (
    <section className="mi-coverage" data-cut-intelligence-coverage={status?.complete ? 'complete' : 'partial'}>
      <div className="mi-coverage__summary">
        {rebuild || waiting ? (
          <Loading size="sm" label={rebuild?.message ?? (starting ? 'Preparing search' : 'Checking search coverage')} />
        ) : (
          <span className="mi-coverage__state" aria-live="polite">
            <Icon name={status?.stale ? 'warning' : status?.index_id ? 'check' : 'info'} size={14} tone={status?.stale ? 'warn' : status?.index_id ? 'success' : 'default'} />
            {status ? coverageSummary(status) : 'Search coverage unavailable.'}
          </span>
        )}
        <div className="mi-coverage__actions">
          {rebuild ? null : (
            <Button size="sm" onClick={onPrepare} busy={waiting ? 'quiet' : undefined} data-cut-intelligence-prepare>{actionLabel}</Button>
          )}
          <IconButton
            size="sm"
            label="Check search coverage again"
            icon={<Icon name="reset" size={14} />}
            busy={waiting ? 'quiet' : undefined}
            onClick={onRefresh}
            availability={refresh}
            data-cut-intelligence-refresh
            data-cut-action="intelligence-refresh"
          />
        </div>
      </div>
      {rebuild && (
        <Progress
          value={Math.round(rebuild.progress * 100)}
          label="Preparing search"
          onCancel={onCancel}
          cancelLabel={rebuild.cancelling ? 'Canceling…' : 'Cancel'}
          cancelBusy={rebuild.cancelling}
          cancelProps={{ 'data-cut-intelligence-cancel': '' }}
        />
      )}
      {status && needsAttention && (
        <Disclosure title="Coverage details" variant="details" data-cut-intelligence-coverage-toggle containerProps={{ 'data-cut-intelligence-coverage-details': '' }}>
          <dl className="mi-coverage__list">
            {KINDS.map((kind) => {
              const coverage = status.coverage[kind]
              return <div key={kind}><dt>{KIND_PRESENTATION[kind].label}</dt><dd>{coverage.ready}/{coverage.total} ready{coverage.stale ? ` · ${coverage.stale} stale` : ''}</dd></div>
            })}
          </dl>
          <p>Prepare search only derives citations from analysis already stored in this project.</p>
        </Disclosure>
      )}
    </section>
  )
}
