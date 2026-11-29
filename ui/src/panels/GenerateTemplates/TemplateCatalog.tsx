import type { GenerateTemplateSummary } from '../../lib/client'
import { Button, Segmented } from '../../ds/controls'
import { TextField } from '../../ds/inputs'
import { EmptyState, Loading } from '../../ds/feedback'
import { Card } from '../../ds/containers'
import { KIND_FILTERS, kindLabel, type KindFilter } from './model'

interface TemplateCatalogProps {
  kind: KindFilter
  query: string
  templates: GenerateTemplateSummary[]
  selectedId: string | null
  loadingList: boolean
  /** The list request failed (not "nothing matches"). */
  listFailed: boolean
  onKind: (kind: KindFilter) => void
  onQuery: (query: string) => void
  onSelected: (id: string) => void
  /** Show every template again: clears the search and the kind filter. */
  onShowAll: () => void
  /** Ask for the list again after a failure. */
  onReload: () => void
}

export default function TemplateCatalog({
  kind,
  query,
  templates,
  selectedId,
  loadingList,
  listFailed,
  onKind,
  onQuery,
  onSelected,
  onShowAll,
  onReload,
}: TemplateCatalogProps) {
  return (
    <aside className="gt-catalog" aria-label="Generate template catalog">
      <div className="gt-toolbar">
        <TextField
          variant="search"
          label="Search"
          data-cut-generate-template-search
          value={query}
          onChange={(e) => onQuery(e.target.value)}
          placeholder="lower third, callout, captions"
        />
        <Segmented
          label="Template kind"
          variant="wrap"
          size="sm"
          value={kind}
          onChange={(value) => onKind(KIND_FILTERS.find((k) => k === value) ?? kind)}
          options={KIND_FILTERS.map((k) => ({ value: k, label: kindLabel(k), props: { 'data-cut-generate-kind': k } }))}
        />
      </div>

      <div className="gt-list" data-cut-generate-template-list>
        {loadingList && <Loading label="Loading templates" />}
        {!loadingList && listFailed && (
          <EmptyState
            form="rail"
            variant="error"
            text="Templates did not load."
            action={<Button data-cut-generate-template-reload onClick={onReload}>Try again</Button>}
          />
        )}
        {!loadingList && !listFailed && templates.length === 0 && (
          <EmptyState
            form="rail"
            variant="no-content"
            text="No templates match your search."
            action={<Button data-cut-generate-template-show-all onClick={onShowAll}>Show all templates</Button>}
          />
        )}
        {templates.map((template) => (
          <Card
            key={template.id}
            variant="selectable"
            selected={template.id === selectedId}
            title={template.title}
            badge={kindLabel(template.kind)}
            className="gt-card"
            data-cut-generate-template-card
            data-cut-generate-template-id={template.id}
            onPress={() => onSelected(template.id)}
          >
            <span className="gt-card__summary">{template.summary}</span>
            <span className="gt-card__badges">
              {template.capabilities.map((cap) => <span key={cap}>{cap}</span>)}
            </span>
          </Card>
        ))}
      </div>
    </aside>
  )
}
