// Table (design "Table"): columns of comparable data (the keymap, receipts, diagnostics). A native <table>: header
// cells are <th scope="col">, rows are <tr>, so assistive technology reads columns and rows without help.
//
//   <Table label="Shortcuts" columns={cols} rows={items} rowKey={(r) => r.id} sort={sort} onSort={setSortKey} selectedKeys={chosen}
//          onRowActivate={(r) => edit(r)} empty={<p>No shortcuts match.</p>} />
//
// Header 28 px, rows 32 px, the header stays at the top of its scrolling parent (sticky), numeric columns are right-aligned
// mono with tabular figures. A sortable column header is a button inside the <th> (aria-sort on the th: ascending,
// descending, none); pressing it calls `onSort(key)` and the CALLER decides the next direction and sorts the rows (the
// table never reorders data it does not own). A sort button takes the column's `availability` through the base layer.
// `onRowActivate` makes rows one tab stop each (Tab, not arrows: arrow-key cell navigation belongs to a grid, and no table
// of this product is a grid; add it with a grid role when one is): Enter or Space activates, a click on the row activates
// unless it came from a control inside the row. `selectedKeys` marks rows aria-selected. A long cell truncates with the full
// text as its title (`truncate` is the default); set `wrap` on a column whose text must wrap.
// Empty: `empty` is drawn in one full-width row of the body, never an empty frame. `busy` sets aria-busy on the table.
// Every unknown prop goes on the <table>.

import { ArrowDown, ArrowUp, ChevronsUpDown } from 'lucide-react'
import type { HTMLAttributes, KeyboardEvent as ReactKeyboardEvent, MouseEvent as ReactMouseEvent, ReactNode, Ref, TableHTMLAttributes } from 'react'
import type { ControlAnswer } from '../../lib/availability'
import { cx, useControlAvailability } from '../base'
import { fromChildControl, shieldChildControls } from './childControl'

export interface TableColumn<R> {
  key: string
  header: ReactNode
  /** Right-aligned mono figures. */
  numeric?: boolean
  mono?: boolean
  sortable?: boolean
  /** The sort button's own answer (a rule can grey it). */
  sortAvailability?: ControlAnswer
  /** The name of the sort button for assistive technology; defaults to the header text when it is a string. */
  sortLabel?: string
  /** What the cell shows; default: row[key]. */
  cell?: (row: R, index: number) => ReactNode
  /** A CSS width of the column (a token expression, e.g. calc(var(--space-7) * 3)). */
  width?: string
  wrap?: boolean
}

export interface TableSort { key: string; direction: 'ascending' | 'descending' }

export interface TableProps<R> extends Omit<TableHTMLAttributes<HTMLTableElement>, 'onSelect'> {
  ref?: Ref<HTMLTableElement>
  /** The table's name. */
  label: string
  columns: readonly TableColumn<R>[]
  rows: readonly R[]
  rowKey: (row: R, index: number) => string
  sort?: TableSort | null
  onSort?: (key: string) => void
  selectedKeys?: ReadonlySet<string>
  onRowActivate?: (row: R, event: ReactMouseEvent<HTMLTableRowElement> | ReactKeyboardEvent<HTMLTableRowElement>) => void
  /** Extra attributes for a row (data-cut-* hooks, a class). */
  rowProps?: (row: R, index: number) => HTMLAttributes<HTMLTableRowElement> & Record<`data-${string}`, string | number | boolean | undefined>
  /** A rule's answer for a row (it greys the activating row with its reason: aria-disabled, never activated). */
  rowAvailability?: (row: R, index: number) => ControlAnswer | undefined
  empty?: ReactNode
  busy?: boolean
  density?: 'default' | 'dense'
}

/** What a sort button puts on its element (see useRow in List.tsx for why this is a hook of its own). */
export function useSortButton<R>(column: TableColumn<R>, onSort?: (key: string) => void) {
  const name = column.sortLabel ?? (typeof column.header === 'string' ? column.header : undefined)
  return useControlAvailability(
    { availability: column.sortAvailability, reason: 'tooltip', tip: name ? { label: name } : null },
    { type: 'button' as const, onClick: () => onSort?.(column.key) },
  )
}

function SortHeader<R>({ column, sort, onSort }: { column: TableColumn<R>; sort: TableSort | null | undefined; onSort?: (key: string) => void }) {
  const active = sort?.key === column.key ? sort.direction : null
  const av = useSortButton(column, onSort)
  const Glyph = active === 'ascending' ? ArrowUp : active === 'descending' ? ArrowDown : ChevronsUpDown
  return (
    <>
      <button {...av.props} data-cut-part="sort" data-cut-part-key={column.key} className="ds-table__sort ds-focusable ds-focusable--inset ds-greyable">
        <span className="ds-table__sort-text">{column.header}</span>
        <Glyph className="ds-icon ds-icon--sm" aria-hidden="true" focusable="false" />
      </button>
      {av.tooltip}
    </>
  )
}

type RowExtra = HTMLAttributes<HTMLTableRowElement> & Record<`data-${string}`, string | number | boolean | undefined>

/** What an activating row puts on its element: through the shared availability hook, so a row can be greyed with a
 * reason (aria-disabled, the reason as its description, a refused click or key explains and activates nothing) and
 * carries the caller's own props like Row does. The click or key of a control INSIDE the row is never refused. */
export function useTableRow<R>({ row, rowKey, selected, onRowActivate, extra, availability }: {
  row: R
  rowKey: string
  selected: boolean | undefined
  onRowActivate: TableProps<R>['onRowActivate']
  extra: RowExtra
  availability?: ControlAnswer
}) {
  const { className: extraClass, onClick, onKeyDown, ...extraRest } = extra as HTMLAttributes<HTMLTableRowElement>
  const callerProps = {
    ...extraRest,
    onClick: (event: ReactMouseEvent<HTMLTableRowElement>) => {
      onClick?.(event)
      if (onRowActivate && !event.defaultPrevented && !fromChildControl(event)) onRowActivate(row, event)
    },
    onKeyDown: (event: ReactKeyboardEvent<HTMLTableRowElement>) => {
      onKeyDown?.(event)
      if (!onRowActivate || event.defaultPrevented || event.target !== event.currentTarget) return
      if (event.key === 'Enter' || event.key === ' ') { event.preventDefault(); onRowActivate(row, event) }
    },
  }
  const av = useControlAvailability({ availability, reason: 'tooltip' }, callerProps as Record<string, unknown> & { ref?: Ref<HTMLElement> })
  const props = {
    ...shieldChildControls(av.props, callerProps),
    className: cx(onRowActivate && 'ds-table__row--action', onRowActivate && 'ds-focusable', onRowActivate && 'ds-focusable--inset', onRowActivate && 'ds-greyable', extraClass),
    'aria-selected': selected,
    'data-ds-selected': selected ? '' : undefined,
    tabIndex: onRowActivate ? 0 : extraRest.tabIndex,
    'data-cut-part': onRowActivate ? 'row' : undefined,
    'data-cut-part-key': onRowActivate ? rowKey : undefined,
  }
  return { av, props }
}

function TableBodyRow<R>({ row, index, rowKey, columns, selected, onRowActivate, extra, availability }: {
  row: R; index: number; rowKey: string; columns: readonly TableColumn<R>[]; selected: boolean | undefined
  onRowActivate: TableProps<R>['onRowActivate']; extra: RowExtra; availability?: ControlAnswer
}) {
  const { av, props } = useTableRow({ row, rowKey, selected, onRowActivate, extra, availability })
  return (
    <>
      <tr {...(props as HTMLAttributes<HTMLTableRowElement>)}>
        {columns.map((column) => {
          const value = column.cell ? column.cell(row, index) : (row as Record<string, ReactNode>)[column.key]
          return (
            <td
              key={column.key}
              className={cx(column.numeric && 'ds-table__num', column.mono && 'ds-table__mono', column.wrap && 'ds-table__wrap')}
              title={!column.wrap && typeof value === 'string' ? value : undefined}
            >
              {value}
            </td>
          )
        })}
      </tr>
      {av.tooltip}
    </>
  )
}

export function Table<R>({
  label, columns, rows, rowKey, sort, onSort, selectedKeys, onRowActivate, rowProps, rowAvailability, empty, busy, density = 'default', className, ref, ...rest
}: TableProps<R>) {
  return (
    <table {...rest} ref={ref} className={cx('ds-table', density === 'dense' && 'ds-table--dense', className)} aria-label={rest['aria-label'] ?? label} aria-busy={busy || undefined}>
      <thead>
        <tr>
          {columns.map((column) => (
            <th
              key={column.key}
              scope="col"
              className={cx(column.numeric && 'ds-table__num')}
              style={column.width ? { width: column.width } : undefined}
              aria-sort={column.sortable ? (sort?.key === column.key ? sort.direction : 'none') : undefined}
            >
              {column.sortable ? <SortHeader column={column} sort={sort} onSort={onSort} /> : column.header}
            </th>
          ))}
        </tr>
      </thead>
      <tbody>
        {rows.length === 0 && empty ? (
          <tr className="ds-table__empty"><td colSpan={Math.max(1, columns.length)}>{empty}</td></tr>
        ) : rows.map((row, index) => {
          const key = rowKey(row, index)
          return (
            <TableBodyRow
              key={key}
              row={row}
              index={index}
              rowKey={key}
              columns={columns}
              selected={selectedKeys ? Boolean(selectedKeys.has(key)) : undefined}
              onRowActivate={onRowActivate}
              extra={rowProps?.(row, index) ?? {}}
              availability={rowAvailability?.(row, index)}
            />
          )
        })}
      </tbody>
    </table>
  )
}
