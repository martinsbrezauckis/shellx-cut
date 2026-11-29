// The shape of a tree, pure: which items are visible, how deep, and where the keys go. No React, no DOM.

export interface TreeNodeLike {
  id: string
  children?: readonly TreeNodeLike[]
}

export interface FlatItem<T extends TreeNodeLike> {
  item: T
  level: number
  parentId: string | null
  /** Position among its siblings, counted from 1, and how many siblings there are. */
  pos: number
  size: number
  expandable: boolean
  expanded: boolean
}

/** The items the person can see, in order: an item's children follow it only while it is expanded. */
export function flattenVisible<T extends TreeNodeLike>(items: readonly T[], expanded: ReadonlySet<string>): FlatItem<T>[] {
  const out: FlatItem<T>[] = []
  const walk = (list: readonly T[], level: number, parentId: string | null) => {
    list.forEach((item, index) => {
      const expandable = Boolean(item.children && item.children.length > 0)
      const open = expandable && expanded.has(item.id)
      out.push({ item, level, parentId, pos: index + 1, size: list.length, expandable, expanded: open })
      if (open) walk(item.children as readonly T[], level + 1, item.id)
    })
  }
  walk(items, 1, null)
  return out
}

export type TreeMove =
  | { kind: 'focus'; id: string }
  | { kind: 'expand'; id: string }
  | { kind: 'collapse'; id: string }
  | { kind: 'select'; id: string }
  | null

/** What a key does on the item `at` (an index into the visible list), per the ARIA tree pattern:
 * Up/Down move; Right expands a closed parent, else enters its first child; Left closes an open parent, else goes to the
 * parent; Home/End first and last; Enter and Space select. */
export function treeKey<T extends TreeNodeLike>(flat: readonly FlatItem<T>[], at: number, key: string): TreeMove {
  const here = flat[at]
  if (!here) return null
  switch (key) {
    case 'ArrowDown': return flat[at + 1] ? { kind: 'focus', id: flat[at + 1].item.id } : null
    case 'ArrowUp': return flat[at - 1] ? { kind: 'focus', id: flat[at - 1].item.id } : null
    case 'Home': return { kind: 'focus', id: flat[0].item.id }
    case 'End': return { kind: 'focus', id: flat[flat.length - 1].item.id }
    case 'ArrowRight':
      if (!here.expandable) return null
      if (!here.expanded) return { kind: 'expand', id: here.item.id }
      return flat[at + 1] && flat[at + 1].parentId === here.item.id ? { kind: 'focus', id: flat[at + 1].item.id } : null
    case 'ArrowLeft':
      if (here.expandable && here.expanded) return { kind: 'collapse', id: here.item.id }
      return here.parentId ? { kind: 'focus', id: here.parentId } : null
    case 'Enter':
    case ' ':
      return { kind: 'select', id: here.item.id }
    default:
      return null
  }
}
