// Result rows for Find media. Kept separate so the panel index owns requests
// and the durable coordinator while this component owns stable credit/import UI.

import { Icon } from '../../icons'
import { Badge, Button } from '../../ds/controls'
import { useControl } from '../../lib/availability'
import { stockImportKey } from './importCoordinator'
import { type ProviderHit, providerLabel, safeExternalUrl } from './providerCatalog'
import { Hint } from '../../components/Hint'

interface StockResultsProps {
  hits: ProviderHit[]
  fetchingId: string | null
  fetched: Readonly<Record<string, string>>
  onFetch: (hit: ProviderHit) => void
}

const formatDuration = (ms: number | null) => (ms && ms > 0 ? `${(ms / 1000).toFixed(1)}s` : '')

export function StockResults({ hits, fetchingId, fetched, onFetch }: StockResultsProps) {
  if (hits.length === 0) return null
  return (
    <div className="dr-hits" data-cut-stock-results aria-busy={fetchingId !== null}>
      {hits.map((hit) => (
        <StockHit key={`${hit.provider}:${hit.id}`} hit={hit} fetchingId={fetchingId} fetchedAssetId={fetched[stockImportKey(hit.provider, hit.id)]} onFetch={onFetch} />
      ))}
    </div>
  )
}

function StockHit({ hit, fetchingId, fetchedAssetId, onFetch }: { hit: ProviderHit; fetchingId: string | null; fetchedAssetId: string | undefined; onFetch: (hit: ProviderHit) => void }) {
  const licenseUrl = safeExternalUrl(hit.licenseUrl)
  const sourceUrl = safeExternalUrl(hit.sourceUrl)
  const importing = fetchingId !== null
  const importingThisHit = fetchingId === hit.id
  // One id for every row's Import; the row's identity stays in data-cut-stock-fetch. A project that is
  // not open is the group's reason (stock-results): it wins over these.
  const answer = useControl('stock-fetch', {
    'drawers.stock-added': !!fetchedAssetId,
    'drawers.import-running': importing && !importingThisHit,
  })
  return (
    <div className="dr-hit" data-cut-stock-hit={hit.id} data-cut-stock-hit-provider={hit.provider}>
      <div className="dr-hit__main">
        <Hint as="div" describe={false} className="dr-hit__title" tip={hit.title}>{hit.title}</Hint>
        <div className="dr-hit__meta">
          <Badge status="neutral" data-cut-stock-hit-provider-label>{providerLabel(hit.provider)}</Badge>
          <Badge status="neutral">{hit.kind}</Badge>
          {hit.filetype && <Badge status="neutral">{hit.filetype}</Badge>}
          {formatDuration(hit.durationMs) && <Badge status="neutral">{formatDuration(hit.durationMs)}</Badge>}
          {licenseUrl
            ? <a className="dr-link" data-cut-stock-hit-license href={licenseUrl} target="_blank" rel="noreferrer">{hit.license.toUpperCase()}</a>
            : <Badge status="neutral" data-cut-stock-hit-license>{hit.license.toUpperCase()}</Badge>}
          {hit.requiresAttribution && <Badge status="review" data-cut-stock-hit-attribution-required>Attribution required</Badge>}
          {sourceUrl && <a className="dr-link" data-cut-stock-hit-source href={sourceUrl} target="_blank" rel="noreferrer">Source</a>}
        </div>
        <Hint as="div" className="dr-hit__credit" data-cut-stock-hit-attribution tip={hit.attribution}>Credit: {hit.attribution}</Hint>
      </div>
      <Button
        size="sm"
        data-cut-stock-fetch={hit.id}
        data-cut-action="stock-fetch"
        availability={answer}
        busy={importingThisHit}
        aria-label={fetchedAssetId ? `${hit.title} is already added` : `Import ${hit.title}`}
        icon={fetchedAssetId ? <Icon name="check" size={14} tone="success" /> : undefined}
        onClick={() => onFetch(hit)}
      >
        {fetchedAssetId ? 'Added' : importingThisHit ? 'Importing…' : 'Import'}
      </Button>
    </div>
  )
}
