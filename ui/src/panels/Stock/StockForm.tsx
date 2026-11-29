// The Find media form. Its members are children of the "stock-import" group in index.tsx, so while one
// import runs a single line says why they wait and each greys in place (GREYING.md section 2, step 6).
import type { ReactNode } from 'react'
import { Button } from '../../ds/controls'
import { Tabs } from '../../ds/controls'
import { Select, TextField } from '../../ds/inputs'
import { explainIfUnavailable, useControl } from '../../lib/availability'
import FolderChoice from '../drawers/FolderChoice'
import {
  type AssetKind, type AssetProvider, type AssetProviderName,
  providerAllowsEmptyQuery, providerLabel, providerNeedsDirectory, providerQueryLabel, providerQueryPlaceholder,
} from './providerCatalog'

export interface StockFormProps {
  providers: AssetProvider[]
  provider: AssetProviderName
  meta: AssetProvider
  kind: AssetKind
  q: string
  dir: string
  searching: boolean
  onProvider: (value: string) => void
  onKind: (kind: AssetKind) => void
  onQuery: (value: string) => void
  onFolder: (path: string) => void
  onFolderStart: () => void
  onSearch: () => void
  children?: ReactNode
}

export function StockForm({ providers, provider, meta, kind, q, dir, searching, onProvider, onKind, onQuery, onFolder, onFolderStart, onSearch }: StockFormProps) {
  const sourceAnswer = useControl('stock-source', {})
  const kindAnswer = useControl('stock-kind', {})
  const queryAnswer = useControl('stock-query', {})
  const searchAnswer = useControl('stock-search', {
    'drawers.stock-needs-setup': meta.needsKey,
    'drawers.folder-missing': providerNeedsDirectory(meta.name) && !dir.trim(),
    'drawers.search-term-missing': !providerAllowsEmptyQuery(meta.name) && !q.trim(),
  })
  const label = searching ? 'Searching…' : meta.name === 'stickers' && !q.trim() ? 'Browse stickers' : 'Search'
  return (
    <>
      <Select
        label="Source" data-cut-stock-provider value={provider} availability={sourceAnswer}
        options={providers.map((item) => ({ value: item.name, label: `${providerLabel(item.name)}${item.network ? '' : ' · offline'}` }))}
        onChange={(value) => onProvider(value)}
      />

      <p className="dr-note" data-cut-stock-provider-note data-cut-stock-provider-network={meta.network ? 'network' : 'offline'}>
        {meta.note} {meta.network ? 'This source is contacted when you search or import a result.' : 'This source works offline.'}
      </p>

      <div className="dr-field">
        <span className="dr-field__label">Kind</span>
        <div data-cut-stock-kind>
          <Tabs
            label="Kind"
            variant="pill"
            value={kind}
            onChange={(value) => onKind(value as AssetKind)}
            tabs={meta.kinds.map((item) => ({ value: item, label: item, availability: kindAnswer, props: { 'data-cut-stock-kind-opt': item } }))}
          />
        </div>
      </div>

      {providerNeedsDirectory(meta.name) && (
        <FolderChoice area="stock" label="Folder" dialogTitle="Choose media folder — ShellX Cut" value={dir} onChooseStart={onFolderStart} onSelected={onFolder} />
      )}

      <TextField
        label={providerQueryLabel(meta.name)}
        data-cut-stock-query
        placeholder={providerQueryPlaceholder(meta.name)}
        value={q}
        onChange={(event) => onQuery(event.target.value)}
        onKeyDown={(event) => { if (event.key === 'Enter' && !explainIfUnavailable('stock-search')) onSearch() }}
        availability={queryAnswer}
        autoFocus
      />

      <Button variant="primary" data-cut-stock-search data-cut-action="stock-search" availability={searchAnswer} reasonPlace="inline" busy={searching} onClick={onSearch}>{label}</Button>
    </>
  )
}
