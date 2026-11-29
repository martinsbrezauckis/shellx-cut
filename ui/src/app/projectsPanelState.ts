// The no-project state has ONE starting action. When the Projects panel is already open and visible, "Open Projects" would change nothing a
// person can see, so the action becomes "Create a project" and moves the cursor into the panel's name field (with a short highlight).
// While a name is being typed, the panel's own Create project is the one accent action and the Preview's steps back to a quiet one.
// When the panel is collapsed or on another tab, the action opens it as before and the field takes the cursor once it is drawn.
import { useSyncExternalStore } from 'react'

const PANEL = '[data-cut-panel="projects"]'
const NAME_FIELD = '[data-cut-projects-newname]'

export function projectsPanelVisible(): boolean {
  const panel = document.querySelector(PANEL)
  return !!panel && panel.getClientRects().length > 0
}

/** Put the cursor in the new-project name field and mark it for a moment. Waits a few frames for a panel that is just opening. */
export function focusNewProjectName(): void {
  let frames = 0
  const attempt = () => {
    const field = document.querySelector<HTMLInputElement>(NAME_FIELD)
    if (field && field.getClientRects().length > 0) {
      field.focus()
      field.setAttribute('data-cut-attention', 'true')
      window.setTimeout(() => field.removeAttribute('data-cut-attention'), 1400)
      return
    }
    if (++frames < 20) requestAnimationFrame(attempt)
  }
  requestAnimationFrame(attempt)
}

export type ProjectsStartState = 'closed' | 'open' | 'naming'

let listeners = new Set<() => void>()
let observer: MutationObserver | null = null
let pending = false
let snapshot: ProjectsStartState = 'closed'
function read(): ProjectsStartState {
  if (!projectsPanelVisible()) return 'closed'
  const field = document.querySelector<HTMLInputElement>(NAME_FIELD)
  return field && field.value.trim().length > 0 ? 'naming' : 'open'
}
function refresh() {
  pending = false
  const next = read()
  if (next !== snapshot) { snapshot = next; listeners.forEach((listener) => listener()) }
}
const schedule = () => { if (!pending) { pending = true; requestAnimationFrame(refresh) } }
function subscribe(listener: () => void) {
  listeners.add(listener)
  if (!observer) {
    observer = new MutationObserver(schedule)
    observer.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ['hidden', 'class', 'style', 'aria-selected'] })
    document.addEventListener('input', schedule, true)
  }
  snapshot = read()
  return () => {
    listeners.delete(listener)
    if (listeners.size === 0) { observer?.disconnect(); observer = null; document.removeEventListener('input', schedule, true) }
  }
}
/** 'closed': the panel is not drawn; 'open': drawn, name field empty; 'naming': drawn and a name is being typed (the panel's own Create project is the action then). */
export function useProjectsStartState(): ProjectsStartState {
  return useSyncExternalStore(subscribe, () => snapshot, () => 'closed' as ProjectsStartState)
}
