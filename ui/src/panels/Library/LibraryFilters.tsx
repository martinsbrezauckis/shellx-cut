import { Icon } from '../../icons'
import { IconButton, Tabs } from '../../ds/controls'
import { Select, TextField } from '../../ds/inputs'
import { TYPE_TABS, sortKeyFromInput, type SortKey, type TypeFilter } from './model'

export interface LibraryFiltersProps {
  type: TypeFilter
  sort: SortKey
  search: string
  activeTagFilter: string | null
  onTypeChange: (type: TypeFilter) => void
  onSortChange: (sort: SortKey) => void
  onSearchChange: (value: string) => void
  onClearTagFilter: () => void
}

/** Type tabs, Sort and Search. Index draws them while the Library has an item or a filter is set (never on the empty Library). */
export function LibraryFilters({
  type,
  sort,
  search,
  activeTagFilter,
  onTypeChange,
  onSortChange,
  onSearchChange,
  onClearTagFilter,
}: LibraryFiltersProps) {
  return (
    <>
      <div className="lb-toolbar">
        <Tabs
          className="lb-tabs"
          data-cut-library-tabs=""
          label="Media type"
          variant="pill"
          value={type}
          onChange={(value) => onTypeChange(value as TypeFilter)}
          tabs={TYPE_TABS.map((tab) => ({
            value: tab.key,
            label: tab.label,
            props: { 'data-cut-library-tab': tab.key },
          }))}
        />
        <Select
          size="md"
          fit="widest"
          className="lb-sort"
          data-cut-library-sort
          aria-label="Sort the Library"
          value={sort}
          options={[
            { value: 'added', label: 'Newest' },
            { value: 'recent', label: 'Recently used' },
            { value: 'uses', label: 'Most used' },
            { value: 'name', label: 'Name' },
          ]}
          onChange={(value) => onSortChange(sortKeyFromInput(value, sort))}
        />
        <TextField
          variant="search"
          className="lb-search"
          data-cut-library-search
          aria-label="Search the Library"
          placeholder={'Search name or #tag…'}
          value={search}
          onChange={(event) => onSearchChange(event.target.value)}
          onClear={() => onSearchChange('')}
        />
      </div>

      {activeTagFilter && (
        <div className="lb-tagfilter" data-cut-library-tagfilter>
          <Icon name="bookmark" size={14} />
          <span>#{activeTagFilter}</span>
          <IconButton
            size="xs"
            className="lb-tagfilter-x"
            data-cut-library-tagfilter-clear
            label="Clear tag filter"
            icon={<Icon name="close" size={14} />}
            onClick={onClearTagFilter}
          />
        </div>
      )}
    </>
  )
}
