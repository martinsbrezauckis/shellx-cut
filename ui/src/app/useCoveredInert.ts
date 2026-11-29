// A floating panel that is drawn OVER the editor (the Comments rail) covers controls. What a person cannot see they
// must not reach: the Tab key, a screen reader's cursor and a press all skip a control that lies under the panel
// (WCAG 2.4.11, focus not obscured). Large editors dock such panels and push the layout; Cut's minimum window (1100 px)
// has no room to push the left column, so the rail stays an overlay and the covered controls are made `inert` while
// it is open. `inert` is removed again, element by element, when the panel closes or the layout moves.
//
// How: walk the siblings of the panel (the rest of its row). An element wholly under the panel is inert as a whole;
// one that only partly overlaps is searched deeper; a control that is cut by the panel's edge is inert, as one
// piece with everything in it (a tab half under the panel is not a tab to press); other leaves (text) by their middle. Menus and dialogs live in the shared layer outside this row and
// are never touched. The scan runs again when the row resizes or its content changes.
import { useEffect, type RefObject } from 'react'

const MARK = 'data-cut-covered-by-rail'

// A control a person acts on. Any part under the panel cuts it off, so it is inert as one piece.
const CONTROL = 'button,a[href],input:not([type=hidden]),select,textarea,summary,[role=button],[role=tab],[role=option],[role=slider],[role=combobox],[role=switch],[role=checkbox],[role=radio],[contenteditable=""],[contenteditable=true]'
// A focusable AREA (a row, a scroller with tabindex) is large and holds controls of its own: inert as a whole only when its
// middle is under the panel, otherwise its children are judged one by one (the timeline's scroller must stay usable).
const FOCUSABLE_AREA = '[tabindex],[role=row]'

function overlaps(a: DOMRect, b: DOMRect): boolean {
  return a.right > b.left && a.left < b.right && a.bottom > b.top && a.top < b.bottom
}

function inside(inner: DOMRect, outer: DOMRect): boolean {
  return inner.left >= outer.left - 1 && inner.right <= outer.right + 1 && inner.top >= outer.top - 1 && inner.bottom <= outer.bottom + 1
}

/** The elements under `cover` that should be inert: parents wholly under it, else the deepest straddling leaves by their middle. */
export function coveredElements(container: Element, cover: Element, coverBox: DOMRect): Element[] {
  const found: Element[] = []
  const visit = (parent: Element) => {
    for (const child of Array.from(parent.children)) {
      if (child === cover || child.contains(cover)) { if (child !== cover) visit(child); continue }
      const box = child.getBoundingClientRect()
      if (box.width === 0 || box.height === 0) {
        // display: contents (no box of its own) or hidden: look at what it holds.
        if (getComputedStyle(child).display === 'contents') visit(child)
        continue
      }
      if (!overlaps(box, coverBox)) continue
      if (inside(box, coverBox)) { found.push(child); continue }
      const middleUnder = () => {
        const x = box.left + box.width / 2
        const y = box.top + box.height / 2
        return x >= coverBox.left && x <= coverBox.right && y >= coverBox.top && y <= coverBox.bottom
      }
      if (child.matches(CONTROL)) { found.push(child); continue }
      if (child.matches(FOCUSABLE_AREA) && middleUnder()) { found.push(child); continue }
      if (child.children.length > 0) { visit(child); continue }
      if (middleUnder()) found.push(child)
    }
  }
  visit(container)
  return found
}

/** While `active`, make everything in the row of `coverRef` that the panel covers inert. */
export function useCoveredInert(coverRef: RefObject<HTMLElement | null>, active: boolean): void {
  useEffect(() => {
    const cover = coverRef.current
    const row = cover?.parentElement
    if (!active || !cover || !row) return undefined
    let timer = 0
    const applied = new Set<Element>()
    const clear = () => {
      for (const element of applied) { element.removeAttribute('inert'); element.removeAttribute(MARK) }
      applied.clear()
    }
    const scan = () => {
      timer = 0
      const next = new Set(coveredElements(row, cover, cover.getBoundingClientRect()))
      for (const element of applied) if (!next.has(element)) { element.removeAttribute('inert'); element.removeAttribute(MARK); applied.delete(element) }
      for (const element of next) {
        if (applied.has(element) || element.hasAttribute('inert')) continue
        element.setAttribute('inert', '')
        element.setAttribute(MARK, '')
        applied.add(element)
      }
    }
    // A short wait keeps a burst of changes (a list that fills, a panel that mounts) to one scan.
    const schedule = () => { if (!timer) timer = window.setTimeout(scan, 80) }
    scan()
    const resize = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(schedule)
    resize?.observe(row)
    resize?.observe(cover)
    // Content that mounts later (a lazy panel, a tab that loads) is scanned when it arrives. Attribute changes are not
    // watched: this hook writes attributes itself.
    const mutations = new MutationObserver(schedule)
    mutations.observe(row, { childList: true, subtree: true })
    window.addEventListener('resize', schedule)
    return () => {
      if (timer) window.clearTimeout(timer)
      resize?.disconnect()
      mutations.disconnect()
      window.removeEventListener('resize', schedule)
      clear()
    }
  }, [coverRef, active])
}
