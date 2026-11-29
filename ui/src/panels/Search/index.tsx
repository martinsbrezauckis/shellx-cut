// Find > Moment — cited search across transcript, visual, perception, marker,
// and metadata evidence. The server owns the durable index and all search
// authority; this panel owns only filters, selection, and navigation intent.

import type { Project } from '../../lib/client'
import { Button } from '../../ds/controls'
import { EmptyState, Loading } from '../../ds/feedback'
import { AvailabilityGroup } from '../../lib/availability'
import { stepFor } from '../drawers/StartState'
import Coverage from './Coverage'
import SearchControls from './SearchControls'
import SearchResults from './SearchResults'
import { useMediaIntelligence } from './useMediaIntelligence'
import './search.css'

export interface SearchDrawerProps {
  project: Project | null
  playheadMs?: number
  active?: boolean
  session?: ReturnType<typeof useMediaIntelligence>
}

export default function SearchDrawer(props: SearchDrawerProps) {
  return props.session ? <SearchPanel {...props} search={props.session} /> : <StandaloneSearch {...props} />
}

function StandaloneSearch(props: SearchDrawerProps) {
  const search = useMediaIntelligence(props.project)
  return <SearchPanel {...props} search={search} />
}

function SearchPanel({ project, playheadMs = 0, active = true, search }: SearchDrawerProps & { search: ReturnType<typeof useMediaIntelligence> }) {
  const assetCount = Object.keys(project?.assets ?? {}).length
  // The index is known to be missing only after the status has answered; while the first
  // answer is on its way nothing is claimed.
  const noIndex = project !== null && assetCount > 0 && search.status !== null && !search.status.index_id && !search.rebuild
  const checking = project !== null && assetCount > 0 && search.status === null && search.statusBusy
  const conditions = {
    'project.none': project === null,
    'project.no-media': project !== null && assetCount === 0,
    'drawers.search-not-prepared': noIndex,
  }

  return (
    <section className="mi-panel" data-cut-search data-cut-search-open="true" data-cut-search-embed data-cut-intelligence aria-label="Find moment">
      <div className="mi-panel__body">
        <AvailabilityGroup
          id="find-moment-start" conditions={conditions} blocked="replace"
          onNext={() => { void search.prepare() }}
          renderEmpty={(answer, line) => {
            const step = stepFor(answer, { 'drawers.search-not-prepared': () => { void search.prepare() } })
            return (
              <div className="mi-start" data-cut-intelligence-empty={answer.rule === 'project.none' ? 'project' : answer.rule === 'project.no-media' ? 'media' : 'index'}>
                <EmptyState
                  form="rail" variant="no-content" answer={answer} group={line.group} id={line.id}
                  action={step ? <Button variant={answer.rule === 'project.none' || answer.rule === 'project.no-media' ? 'secondary' : 'cut'} data-cut-action="find-moment-start-step" onClick={step.run}>{step.label}</Button> : undefined}
                />
              </div>
            )
          }}
        >
          {checking ? (
            <Loading label="Checking search" />
          ) : (
            <>
              <SearchControls
                active={active} query={search.query} mode={search.mode} scope={search.scope}
                searching={search.searching} preparing={Boolean(search.rebuild)} indexed={Boolean(search.status?.index_id) || search.status === null}
                onQuery={search.setQuery} onMode={search.setMode} onScope={search.setScope}
                onSearch={() => { void search.runSearch() }}
              />
              <Coverage
                status={search.status} busy={search.statusBusy} rebuild={search.rebuild}
                onPrepare={() => { void search.prepare() }}
                onCancel={() => { void search.cancelPrepare() }}
                onRefresh={() => { void search.refreshStatus() }}
              />
              {search.error && <div className="mi-message mi-message--error" role="alert" data-cut-intelligence-error>{search.error}</div>}
              {search.notice && <p className="mi-message" data-cut-intelligence-notice>{search.notice}</p>}
              <SearchResults
                project={project} playheadMs={playheadMs}
                hits={search.hits} searchedQuery={search.searchedQuery}
                searching={search.searching} nextCursor={search.nextCursor} indexId={search.resultIndexId}
                selected={search.selected} onToggleSelected={search.toggleSelected}
                onLoadMore={() => { if (search.nextCursor) void search.runSearch(search.nextCursor) }}
              />
            </>
          )}
        </AvailabilityGroup>
      </div>
    </section>
  )
}
