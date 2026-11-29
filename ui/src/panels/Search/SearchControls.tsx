import { useEffect, useRef, type FormEvent } from 'react'
import { Button, Kbd } from '../../ds/controls'
import { Select, TextField } from '../../ds/inputs'
import { explainIfUnavailable, useControl } from '../../lib/availability'
import { EVIDENCE_MODES, type EvidenceMode, type EvidenceScope } from './model'

interface SearchControlsProps {
  active: boolean
  query: string
  mode: EvidenceMode
  scope: EvidenceScope
  searching: boolean
  /** A refresh of the search index is running: Search waits for it. */
  preparing: boolean
  /** The index exists (or is not yet known: an unknown fact never greys). */
  indexed: boolean
  onQuery: (value: string) => void
  onMode: (value: EvidenceMode) => void
  onScope: (value: EvidenceScope) => void
  onSearch: () => void
}

export default function SearchControls({
  active, query, mode, scope, searching, preparing, indexed,
  onQuery, onMode, onScope, onSearch,
}: SearchControlsProps) {
  const inputRef = useRef<HTMLInputElement>(null)
  const run = useControl('intelligence-search', {
    'drawers.search-not-prepared': !indexed,
    'drawers.search-preparing': preparing,
    'drawers.search-term-missing': !query.trim(),
  })

  useEffect(() => {
    const focusSearch = (event: KeyboardEvent) => {
      if (!active || event.key !== '/' || event.metaKey || event.ctrlKey || event.altKey) return
      const target = event.target
      if (target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement || (target instanceof HTMLElement && target.isContentEditable)) return
      event.preventDefault()
      inputRef.current?.focus()
    }
    document.addEventListener('keydown', focusSearch)
    return () => document.removeEventListener('keydown', focusSearch)
  }, [active])

  const submit = (event: FormEvent) => {
    event.preventDefault()
    // Enter in the box says what the button says when Search cannot run now.
    if (explainIfUnavailable('intelligence-search')) return
    if (!searching) onSearch()
  }

  return (
    <form className="mi-search" data-cut-intelligence-controls onSubmit={submit}>
      <div className="mi-search__query">
        <TextField
          ref={inputRef}
          variant="search"
          aria-label="Search project evidence"
          value={query}
          onChange={(event) => onQuery(event.target.value)}
          onClear={() => onQuery('')}
          clearProps={{ 'data-cut-action': 'search-query-clear' } as never}
          placeholder="Describe a shot or type words that were spoken"
          autoComplete="off"
          data-cut-intelligence-query
        />
        <Kbd keys="/" />
      </div>
      <div className="mi-search__filters">
        <Select
          aria-label="Evidence type" data-cut-intelligence-kind value={mode}
          options={EVIDENCE_MODES.map((option) => ({ value: option.value, label: option.label }))}
          onChange={(value) => onMode(value as EvidenceMode)}
        />
        <Select
          aria-label="Search scope" data-cut-intelligence-scope value={scope}
          options={[{ value: 'all_project_media', label: 'All project media' }, { value: 'this_sequence', label: 'This sequence' }]}
          onChange={(value) => onScope(value as EvidenceScope)}
        />
        <Button
          type="submit"
          variant="primary"
          className="mi-search__submit"
          data-cut-intelligence-search
          data-cut-action="intelligence-search"
          busy={searching}
          availability={run}
          reasonPlace="inline"
        >
          {searching ? 'Searching…' : 'Search'}
        </Button>
      </div>
    </form>
  )
}
