// Tree (design "Tree"): nested items that open and close (the Library's folders and collections).
//
//   <Tree label="Library" items={items} selected={id} onSelect={(id) => open(id)} defaultExpanded={['folders']} />
//
// ARIA tree pattern: role tree > role treeitem with aria-level, aria-setsize, aria-posinset, aria-expanded (on parents only)
// and aria-selected. The items are drawn FLAT (every visible item a direct child of the tree, the level in aria-level and
// the indent), which is valid and keeps the keyboard simple. ONE tab stop for the whole tree (the selected item, else the
// first). Keys: Up / Down move, Right opens a closed parent or goes to its first child, Left closes an open parent or goes to
// the parent, Home / End, Enter and Space select. A click selects; the chevron (mouse) opens and closes. A busy folder shows
// a spinner in place of its chevron. Items are 28 px, indent 16 px per level, the count is mono.
//
// An item takes `availability` like any control (greyed = aria-disabled, still focusable, selecting is refused with the
// reason); `actions` (rename, remove) sit at the end of the item and are separate controls: their clicks and keys are theirs,
// the item never refuses or acts on them. Expanded state: `expanded` + `onExpandedChange` (controlled) or `defaultExpanded`.
// Every unknown prop goes on the tree element.

import { ChevronRight } from 'lucide-react'
import { useRef, useState, type HTMLAttributes, type KeyboardEvent as ReactKeyboardEvent, type MouseEvent as ReactMouseEvent, type ReactNode, type Ref } from 'react'
import type { ControlAnswer } from '../../lib/availability'
import { cx, Spinner, useControlAvailability, useMergedRefs } from '../base'
import { fromChildControl, shieldChildControls } from './childControl'
import { flattenVisible, treeKey, type FlatItem } from './treeModel'

export interface TreeItemData {
  id: string
  label: ReactNode
  icon?: ReactNode
  count?: ReactNode
  children?: readonly TreeItemData[]
  busy?: boolean
  availability?: ControlAnswer
  actions?: ReactNode
  /** Hooks for the item's element (data-cut-* attributes, a title). */
  props?: HTMLAttributes<HTMLDivElement> & Record<`data-${string}`, string | number | boolean | undefined>
}

export interface TreeProps extends Omit<HTMLAttributes<HTMLDivElement>, 'onSelect'> {
  ref?: Ref<HTMLDivElement>
  label?: string
  labelledBy?: string
  items: readonly TreeItemData[]
  selected?: string | null
  onSelect?: (id: string, item: TreeItemData) => void
  expanded?: ReadonlySet<string>
  defaultExpanded?: Iterable<string>
  onExpandedChange?: (expanded: Set<string>) => void
}

/** What a tree item puts on its element (see useRow in List.tsx for why this is a hook of its own). */
export function useTreeNode(item: TreeItemData, onSelect: () => void) {
  const { className, onClick, ...itemProps } = item.props ?? {}
  const callerProps = {
    ...itemProps,
    role: 'treeitem' as const,
    onClick: (event: ReactMouseEvent<HTMLDivElement>) => { onClick?.(event); if (!event.defaultPrevented && !fromChildControl(event)) onSelect() },
  }
  const av = useControlAvailability({ availability: item.availability, reason: 'tooltip' }, callerProps as Record<string, unknown> & { ref?: Ref<HTMLElement> })
  return { av, className, elementProps: shieldChildControls(av.props, callerProps) }
}

function Node({ flat, selected, tabStop, onSelect, onToggle }: {
  flat: FlatItem<TreeItemData>
  selected: boolean
  tabStop: boolean
  onSelect: () => void
  onToggle: () => void
}) {
  const { item } = flat
  const { av, className, elementProps } = useTreeNode(item, onSelect)
  return (
    <>
      <div
        {...(elementProps as HTMLAttributes<HTMLDivElement>)}
        className={cx('ds-tree__item', 'ds-focusable', 'ds-focusable--inset', 'ds-greyable', selected && 'ds-tree__item--selected', className)}
        // data-driven indent: the level times a token step
        style={{ paddingInlineStart: `calc(var(--space-2) + ${flat.level - 1} * var(--space-4))` }}
        tabIndex={tabStop ? 0 : -1}
        aria-level={flat.level}
        aria-setsize={flat.size}
        aria-posinset={flat.pos}
        aria-expanded={flat.expandable ? flat.expanded : undefined}
        aria-selected={selected}
        data-cut-part="item"
        data-cut-part-key={item.id}
        data-ds-tree-id={item.id}
        data-ds-selected={selected ? '' : undefined}
      >
        <span
          className="ds-tree__chev-box"
          onClick={flat.expandable ? (event) => { event.stopPropagation(); onToggle() } : undefined}
        >
          {item.busy ? <Spinner size="sm" /> : flat.expandable ? <ChevronRight className="ds-icon ds-icon--sm ds-tree__chev" aria-hidden="true" focusable="false" /> : null}
        </span>
        {item.icon ? <span className="ds-tree__icon">{item.icon}</span> : null}
        <span className="ds-tree__label">{item.label}</span>
        {item.count !== undefined && item.count !== null ? <span className="ds-tree__count">{item.count}</span> : null}
        {item.actions ? <span className="ds-tree__actions">{item.actions}</span> : null}
      </div>
      {av.tooltip}
    </>
  )
}

export function Tree({
  label, labelledBy, items, selected = null, onSelect, expanded, defaultExpanded, onExpandedChange, className, ref, onKeyDown, ...rest
}: TreeProps) {
  const own = useRef<HTMLDivElement | null>(null)
  const merged = useMergedRefs<HTMLDivElement>(ref, own)
  const [ownExpanded, setOwnExpanded] = useState<Set<string>>(() => new Set(defaultExpanded ?? []))
  const [active, setActive] = useState<string | null>(null)
  const open = expanded ?? ownExpanded
  const flat = flattenVisible(items, open)
  const stopId = flat.some((entry) => entry.item.id === active) ? active : flat.some((entry) => entry.item.id === selected) ? selected : (flat[0]?.item.id ?? null)

  const setOpen = (id: string, value: boolean) => {
    const next = new Set(open)
    if (value) next.add(id)
    else next.delete(id)
    if (expanded === undefined) setOwnExpanded(next)
    onExpandedChange?.(next)
  }
  const focusItem = (id: string) => {
    setActive(id)
    own.current?.querySelector<HTMLElement>(`[data-ds-tree-id="${id.replace(/["\\]/g, '\\$&')}"]`)?.focus()
  }
  const handleKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    onKeyDown?.(event)
    const target = event.target as HTMLElement
    if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey || !target.hasAttribute('data-ds-tree-id') || target !== event.target) return
    const at = flat.findIndex((entry) => entry.item.id === target.getAttribute('data-ds-tree-id'))
    const move = treeKey(flat, at, event.key)
    if (!move) return
    event.preventDefault()
    if (move.kind === 'focus') focusItem(move.id)
    else if (move.kind === 'expand') setOpen(move.id, true)
    else if (move.kind === 'collapse') setOpen(move.id, false)
    else onSelect?.(move.id, flat[at].item)
  }
  return (
    <div
      {...rest}
      ref={merged}
      role="tree"
      aria-label={label ?? rest['aria-label']}
      aria-labelledby={labelledBy ?? rest['aria-labelledby']}
      className={cx('ds-tree', className)}
      onKeyDown={handleKeyDown}
      onFocus={(event) => {
        rest.onFocus?.(event)
        const id = (event.target as HTMLElement).getAttribute?.('data-ds-tree-id')
        if (id) setActive(id)
      }}
    >
      {flat.map((entry) => (
        <Node
          key={entry.item.id}
          flat={entry}
          selected={selected === entry.item.id}
          tabStop={stopId === entry.item.id}
          onSelect={() => { setActive(entry.item.id); onSelect?.(entry.item.id, entry.item) }}
          onToggle={() => setOpen(entry.item.id, !entry.expanded)}
        />
      ))}
    </div>
  )
}
