import { safeSystemText } from '../lib/safeSystemText'

/** A selector is valid for this DOM node's lifetime. Read ui.state again after
 * a panel, menu, or list rerenders before reusing one. */
export interface UiHighlightTarget {
  selector: string
  label: string
  disabled: boolean
  in_view: boolean
}

export interface UiHighlightTargets {
  items: UiHighlightTarget[]
  total: number
  truncated: boolean
}

export const MAX_UI_HIGHLIGHT_TARGETS = 400
export const MAX_UI_HIGHLIGHT_TARGETS_BYTES = 24 * 1024
export const EMPTY_UI_HIGHLIGHT_TARGETS: UiHighlightTargets = { items: [], total: 0, truncated: false }

const CONTROL_SELECTOR = [
  'button', 'input:not([type="hidden"])', 'select', 'textarea', 'a[href]', 'summary', '[tabindex]', '[data-cut-clip]',
  '[role="button"]', '[role="tab"]', '[role="menuitem"]', '[role="menuitemcheckbox"]',
  '[role="menuitemradio"]', '[role="checkbox"]', '[role="radio"]', '[role="switch"]',
  '[role="slider"]', '[role="option"]', '[contenteditable]', '[data-cut-action]',
].join(',')
const SAFE_ID = /^[A-Za-z][A-Za-z0-9_-]{0,80}$/
const SAFE_ACTION = /^[a-z][a-z0-9_-]{0,80}$/
const tokens = new WeakMap<Element, string>()
let nextToken = 0

function selectorFor(element: HTMLElement, doc: Document): string {
  const action = element.getAttribute('data-cut-action')
  if (action && SAFE_ACTION.test(action)) {
    const selector = `[data-cut-action="${action}"]`
    if (doc.querySelectorAll(selector).length === 1) return selector
  }
  if (element.id && SAFE_ID.test(element.id)) {
    const selector = `#${element.id}`
    if (doc.querySelectorAll(selector).length === 1) return selector
  }
  let token = tokens.get(element)
  if (!token) {
    token = `cut-ui-${++nextToken}`
    tokens.set(element, token)
  }
  // The token is an opaque DOM identity, never an attribute value from the
  // project or a path. This attribute is excluded from observer filters.
  if (element.getAttribute('data-cut-ui-target') !== token) element.setAttribute('data-cut-ui-target', token)
  return `[data-cut-ui-target="${token}"]`
}

function visibleInLayout(element: HTMLElement): boolean {
  if (element.closest('.ds-hl')) return false
  if (element.closest('[hidden],[inert],[aria-hidden="true"]')) return false
  if (element instanceof HTMLInputElement && element.type === 'hidden') return false
  const style = getComputedStyle(element)
  if (style.display === 'none' || style.visibility === 'hidden' || style.visibility === 'collapse') return false
  const rect = element.getBoundingClientRect()
  return rect.width > 0 && rect.height > 0
}

function labelText(node: Node): string {
  if (node.nodeType === Node.TEXT_NODE) return node.textContent || ''
  if (!(node instanceof Element) || node.matches('input,textarea,select,script,style,[contenteditable]')) return ''
  return Array.from(node.childNodes, labelText).join('')
}

/** Read the same safe name for the callout and ui.state. A panel's contents are not its name. */
export function highlightTargetName(element: HTMLElement | null): string | undefined {
  if (!element) return undefined
  const referenced = element.getAttribute('aria-labelledby')?.trim().split(/\s+/)
    .map((id) => element.ownerDocument.getElementById(id))
    .filter((node): node is HTMLElement => node instanceof HTMLElement)
    .map(labelText).filter(Boolean).join(' ')
  const named = element.getAttribute('aria-label')
  const field = element instanceof HTMLInputElement || element instanceof HTMLTextAreaElement || element instanceof HTMLSelectElement
  let label = referenced || named
  if (!label && field) label = Array.from(element.labels || [], labelText).join(' ')
  if (!label && !field && !element.isContentEditable && !element.hasAttribute('contenteditable') && element.matches(CONTROL_SELECTOR)) {
    label = labelText(element)
  }
  return safeSystemText(label, 80) || undefined
}

function inWindow(element: HTMLElement): boolean {
  const rect = element.getBoundingClientRect()
  if (rect.left < 0 || rect.top < 0 || rect.right > innerWidth || rect.bottom > innerHeight) return false
  return [[0.2, 0.2], [0.8, 0.2], [0.5, 0.5], [0.2, 0.8], [0.8, 0.8]].every(([x, y]) => {
    const hit = document.elementsFromPoint(rect.left + rect.width * x, rect.top + rect.height * y)
      .find((candidate) => !candidate.closest('.ds-hl'))
    return Boolean(hit && (element.contains(hit) || hit.contains(element)))
  })
}

/** Inventory rendered interactive controls, including those outside the scroll
 * viewport. Never read field values, href/title or project-derived attributes. */
export function readUiHighlightTargets(doc: Document = document): UiHighlightTargets {
  if (!doc.querySelectorAll) return EMPTY_UI_HIGHLIGHT_TARGETS
  const items: UiHighlightTarget[] = []
  const encoder = new TextEncoder()
  let bytes = 2 // JSON array brackets
  let full = false
  let total = 0
  for (const element of doc.querySelectorAll<HTMLElement>(CONTROL_SELECTOR)) {
    if (!visibleInLayout(element)) continue
    total += 1
    if (full || items.length >= MAX_UI_HIGHLIGHT_TARGETS) continue
    const item = {
      selector: selectorFor(element, doc),
      label: highlightTargetName(element) || element.getAttribute('role') || element.tagName.toLowerCase(),
      disabled: element.matches(':disabled,[aria-disabled="true"]'),
      in_view: inWindow(element),
    }
    const cost = encoder.encode(JSON.stringify(item)).length + (items.length ? 1 : 0)
    if (bytes + cost > MAX_UI_HIGHLIGHT_TARGETS_BYTES) { full = true; continue }
    bytes += cost
    items.push(item)
  }
  return { items, total, truncated: total > items.length }
}
