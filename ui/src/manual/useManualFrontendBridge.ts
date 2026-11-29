import { useCallback, useEffect, useRef } from 'react'
import {
  CUT_MANUAL_PROTOCOL,
  isEmbeddedManualFrontend,
  isManualFrontendMessage,
  isSameManualWindow,
  manualPostMessageTargetOrigin,
  type ManualFrontendMessage,
} from './protocol'
import { manualFeatureForElement, manualFeatureTarget, type ManualFeatureTarget } from './targets'
import { uiSurface } from '../app/uiSurfaceRegistry'
import { MANUAL_FEATURE_BY_ID } from './content'
import {
  mergeOpenings,
  NO_OPENINGS,
  openedByReveal,
  planLeave,
  planReveal,
  shouldPressOpener,
  type OpenWorld,
  type RevealNeed,
  type RevealOpening,
} from './revealOpenings'

type ManualRevealRequest = Extract<ManualFrontendMessage, { type: 'reveal' }>
type ManualRevealResult = Extract<ManualFrontendMessage, { type: 'reveal-result' }>

interface ManualFrontendBridgeOptions {
  /** Opens the same registered surface used by ui.open and the command palette. */
  openSurface: (id: string) => boolean
  /** Selects the first clip of the open project, as a person would; false when the project has none. */
  selectDemoClip: () => boolean
  /** Closes the app's drawer when it is the given one; another drawer (the person's) stays. */
  closeDrawer: (id: string) => void
}

/**
 * Passive openers: controls whose sole effect is to open a menu or a list. They may be pressed anywhere, also in the
 * installed app against the person's own project: a documentation request must never render, export, mutate, or
 * start a job merely to show where a button lives. Entries with an action-shaped opener must be reviewed here
 * before a manual reveal may click them.
 */
const PASSIVE_REVEAL_OPENERS = new Set([
  '[data-cut-render-opts]',
  '[data-cut-export-btn]',
  // The timeline toolbar's More menu and the Assets filter list only list controls.
  '[data-cut-action="timeline-more"]',
  '[data-cut-asset-filter-choice]',
])

/**
 * Demo-only openers: controls that change a setting of the person's workspace when pressed. They are pressed ONLY in
 * the embedded Manual, whose editor is a demo engine with nothing of the person's in it. In the installed app the
 * same entry opens its surface and reports that the control is not shown, because a help entry must never turn on a
 * person's setting (the Camera switch would put the camera into their next recording).
 */
const DEMO_ONLY_REVEAL_OPENERS = new Set([
  '[data-cut-rec-camera-toggle]',
])

/** True when the bridge may press this opener: passive ones everywhere, demo-only ones in the embedded Manual. */
export function revealOpenerAllowed(selector: string, embedded: boolean): boolean {
  return PASSIVE_REVEAL_OPENERS.has(selector) || (embedded && DEMO_ONLY_REVEAL_OPENERS.has(selector))
}

/** The demo clip is selected only when nothing is selected: a person's own selection is never replaced. */
export function maySelectDemoClip(selectedClipIds: readonly string[]): boolean {
  return selectedClipIds.length === 0
}

/** The drawer of a surface, or null when the surface is a page, a panel or a tab. */
function drawerOfSurface(surfaceId: string | undefined): string | null {
  const action = surfaceId ? uiSurface(surfaceId)?.action : undefined
  return action?.kind === 'drawer' ? action.drawer : null
}

function isExpanded(element: Element | null): boolean {
  return element?.getAttribute('aria-expanded') === 'true'
}

/** What is open now among the named openers, and in the drawer slot (the app root carries `data-cut-drawer`). */
function readOpenWorld(selectors: readonly string[]): OpenWorld {
  const expandedOpeners = new Set<string>()
  for (const selector of selectors) if (isExpanded(document.querySelector(selector))) expandedOpeners.add(selector)
  return { expandedOpeners, drawer: document.querySelector('[data-cut-drawer]')?.getAttribute('data-cut-drawer') ?? null }
}

function nextFrame(): Promise<void> {
  return new Promise((resolve) => window.requestAnimationFrame(() => resolve()))
}

function isShown(element: Element | null): boolean {
  if (!element) return false
  const box = element.getBoundingClientRect()
  const style = window.getComputedStyle(element)
  return box.width > 0 && box.height > 0 && style.visibility !== 'hidden' && style.display !== 'none'
}

function waitForElement(selector: string, timeoutMs = 1_500): Promise<HTMLElement | null> {
  const current = document.querySelector<HTMLElement>(selector)
  if (current) return Promise.resolve(current)
  return new Promise((resolve) => {
    const observer = new MutationObserver(() => {
      const element = document.querySelector<HTMLElement>(selector)
      if (!element) return
      window.clearTimeout(timeout)
      observer.disconnect()
      resolve(element)
    })
    const timeout = window.setTimeout(() => {
      observer.disconnect()
      resolve(document.querySelector<HTMLElement>(selector))
    }, timeoutMs)
    observer.observe(document.documentElement, { childList: true, subtree: true, attributes: true })
  })
}

function localRevealRequest(value: unknown): ManualRevealRequest | null {
  if (isManualFrontendMessage(value) && value.type === 'reveal') return value
  if (!value || typeof value !== 'object') return null
  const detail = value as Record<string, unknown>
  if (typeof detail.featureId !== 'string' || typeof detail.requestId !== 'string') return null
  return {
    schema: CUT_MANUAL_PROTOCOL,
    type: 'reveal',
    featureId: detail.featureId,
    requestId: detail.requestId,
  }
}

function targetLabel(target: ManualFeatureTarget): string {
  return MANUAL_FEATURE_BY_ID.get(target.featureId)?.title ?? 'Control'
}

/**
 * Connects an embedded manual to this real editor instance. Incoming requests
 * only open registered surfaces or passive menus, then reuse the app's native
 * local-highlight event. The bridge deliberately owns no project mutation.
 */
export function useManualFrontendBridge({ openSurface, selectDemoClip, closeDrawer }: ManualFrontendBridgeOptions): void {
  const suppressSelectionRef = useRef(false)
  // What this bridge opened and has not closed again: the only things a later reveal or leaving the Manual may close.
  const openingsRef = useRef<readonly RevealOpening[]>(NO_OPENINGS)

  /** Closes the given openings the way a person would: a menu by its own opener, a drawer by the app. */
  const closeOpenings = useCallback(async (openings: readonly RevealOpening[]): Promise<void> => {
    if (openings.length === 0) return
    for (const opening of openings) {
      if (opening.kind === 'drawer') { closeDrawer(opening.id); continue }
      const opener = document.querySelector<HTMLElement>(opening.selector)
      if (!isExpanded(opener)) continue
      suppressSelectionRef.current = true
      try { opener?.click() } finally { suppressSelectionRef.current = false }
    }
    await nextFrame()
    await nextFrame()
  }, [closeDrawer])

  /** Leaving the Manual: undo what the reveals opened. */
  const leave = useCallback(async (): Promise<void> => {
    const record = openingsRef.current
    if (record.length === 0) return
    const selectors = record.flatMap((o) => (o.kind === 'menu' ? [o.selector] : []))
    openingsRef.current = NO_OPENINGS
    await closeOpenings(planLeave(record, readOpenWorld(selectors)))
  }, [closeOpenings])

  const announce = useCallback((message: ManualFrontendMessage, localEvent: string) => {
    document.dispatchEvent(new CustomEvent(localEvent, { detail: message }))
    if (window.parent !== window) window.parent.postMessage(message, manualPostMessageTargetOrigin())
  }, [])

  const reveal = useCallback(async (request: ManualRevealRequest): Promise<void> => {
    const target = manualFeatureTarget(request.featureId)
    const embedded = isEmbeddedManualFrontend()
    const reply = (result: Omit<ManualRevealResult, 'schema' | 'type' | 'featureId' | 'requestId'>) => {
      announce({
        schema: CUT_MANUAL_PROTOCOL,
        type: 'reveal-result',
        featureId: request.featureId,
        requestId: request.requestId,
        ...result,
      }, 'cut:manual-reveal-result')
    }

    if (target.unavailable) {
      reply({ status: 'unavailable', message: target.unavailable })
      return
    }

    // What an EARLIER entry opened and this one does not need is closed first, so that it cannot cover this entry's
    // drawer or highlight. The person's own openings are not in the record and stay.
    const need: RevealNeed = {
      openers: [target.openSelector, target.overflowOpenSelector].filter((s): s is string => typeof s === 'string'),
      drawer: drawerOfSurface(target.surface),
    }
    const earlier = openingsRef.current
    const earlierSelectors = earlier.flatMap((o) => (o.kind === 'menu' ? [o.selector] : []))
    const plan = planReveal(earlier, need, readOpenWorld(earlierSelectors))
    openingsRef.current = plan.keep
    await closeOpenings(plan.close)
    const worldBefore = readOpenWorld(need.openers)

    // A control that is greyed or absent without a selection: select the demo clip first, then let the editor settle.
    if (target.selectDemoClip && selectDemoClip()) {
      await nextFrame()
      await nextFrame()
    }

    let surfaceOpened = false
    if (target.surface) surfaceOpened = openSurface(target.surface)

    let highlightSelector = target.selector
    let openerWasInvoked = false
    let actionOpenerWasSkipped = false
    if (target.openSelector) {
      // The opener may belong to the surface that was just opened: give it the same moment to be drawn.
      const opener = surfaceOpened
        ? await waitForElement(target.openSelector)
        : document.querySelector<HTMLElement>(target.openSelector)
      if (!opener) {
        if (!target.surface) {
          reply({ status: 'missing', message: 'The control is not available in this editor view.' })
          return
        }
      } else if (opener instanceof HTMLInputElement && opener.type === 'checkbox' && opener.checked) {
        // A switch that is already on has already shown its controls: pressing it again would hide them.
      } else if (revealOpenerAllowed(target.openSelector, embedded) && !shouldPressOpener(isExpanded(opener))) {
        // Its menu is already open (the person's, or this bridge's from the entry before): pressing would close it.
      } else if (revealOpenerAllowed(target.openSelector, embedded) && !opener.matches(':disabled')) {
        // `.click()` is intentionally limited to the allowlists above.
        suppressSelectionRef.current = true
        try {
          opener.click()
          openerWasInvoked = true
        } finally {
          suppressSelectionRef.current = false
        }
      } else if (!revealOpenerAllowed(target.openSelector, embedded)) {
        // Storyboard and any future action-shaped opener remains a visible
        // pointer only. Do not make an undocumented action safe by accident.
        highlightSelector = target.openSelector
        actionOpenerWasSkipped = true
      }
    }

    // Surface opening and menu toggles schedule React state. Give that work two
    // frames before judging selector availability or asking HighlightOverlay to
    // scroll to it.
    if (surfaceOpened || openerWasInvoked) {
      await nextFrame()
      await nextFrame()
    }

    let element = highlightSelector
      ? (surfaceOpened || openerWasInvoked
        ? await waitForElement(highlightSelector)
        : document.querySelector<HTMLElement>(highlightSelector))
      : null

    // The control may have moved into an overflow menu at this width: open that menu, which only lists the controls.
    const overflow = target.overflowOpenSelector
    if (highlightSelector && !isShown(element) && overflow && revealOpenerAllowed(overflow, embedded)) {
      const menuButton = document.querySelector<HTMLElement>(overflow)
      if (menuButton && !menuButton.matches(':disabled')) {
        suppressSelectionRef.current = true
        try {
          menuButton.click()
        } finally {
          suppressSelectionRef.current = false
        }
        await nextFrame()
        await nextFrame()
        element = await waitForElement(highlightSelector)
      }
    }
    // Conditional controls can disappear after their initial loading state. Choose the visible prerequisite instead.
    let usedFallback = false
    if (target.fallbackSelector) {
      await new Promise((resolve) => window.setTimeout(resolve, 500))
      element = highlightSelector ? document.querySelector<HTMLElement>(highlightSelector) : null
      const loading = target.fallbackWhileLoading && isShown(document.querySelector(target.fallbackWhileLoading))
      if (!isShown(element) || loading) {
        const fallback = document.querySelector<HTMLElement>(target.fallbackSelector)
        if (isShown(fallback)) { element = fallback; highlightSelector = target.fallbackSelector; usedFallback = true }
      }
    }
    // Whatever was closed before and is open now was opened by this reveal: remember it for the next one.
    openingsRef.current = mergeOpenings(
      openingsRef.current,
      openedByReveal(need, worldBefore, readOpenWorld(need.openers)),
    )
    if (isShown(element) && highlightSelector) {
      document.dispatchEvent(new CustomEvent('cut:local-highlight', {
        detail: {
          selector: highlightSelector,
          label: usedFallback ? (MANUAL_FEATURE_BY_ID.get(target.featureId)?.title ?? targetLabel(target)) : targetLabel(target),
          description: usedFallback && target.fallbackGuidance
            ? MANUAL_FEATURE_BY_ID.get(target.featureId)?.[target.fallbackGuidance]
            : usedFallback && target.fallbackHint ? target.fallbackHint : actionOpenerWasSkipped
            ? target.openSelector === '[data-cut-rec-camera-toggle]'
              ? 'Turn on Camera to show this control.'
              : 'This action is highlighted but was not run from the manual.'
            : undefined,
          duration_ms: 0,
          dismissOnInteraction: true,
          scroll: true,
        },
      }))
      reply({
        status: actionOpenerWasSkipped || usedFallback ? 'surface-only' : 'shown',
        ...(actionOpenerWasSkipped
          ? { message: 'The action was highlighted without running it.' }
          : {}),
      })
      return
    }

    if (surfaceOpened) {
      reply({
        status: 'surface-only',
        message: 'The related editor surface opened, but this exact control is not available in the current state.',
      })
      return
    }

    reply({ status: 'missing', message: 'The documented control is not available in this editor view.' })
  }, [announce, closeOpenings, openSurface, selectDemoClip])

  useEffect(() => {
    const mode = isEmbeddedManualFrontend() ? 'embedded' : 'local'
    announce({ schema: CUT_MANUAL_PROTOCOL, type: 'ready', mode }, 'cut:manual-ready')

    const onMessage = (event: MessageEvent<unknown>) => {
      if (!isSameManualWindow(event) || !isManualFrontendMessage(event.data) || event.data.type !== 'reveal') return
      void reveal(event.data)
    }
    const onLocalReveal = (event: Event) => {
      const request = localRevealRequest((event as CustomEvent<unknown>).detail)
      if (request) void reveal(request)
    }
    const onClick = (event: MouseEvent) => {
      if (suppressSelectionRef.current || !(event.target instanceof Element)) return
      const featureId = manualFeatureForElement(event.target)
      if (!featureId) return
      announce({ schema: CUT_MANUAL_PROTOCOL, type: 'selected', featureId }, 'cut:manual-selected')
    }

    const onLeave = () => { void leave() }

    window.addEventListener('message', onMessage)
    document.addEventListener('cut:manual-reveal', onLocalReveal)
    document.addEventListener('cut:manual-leave', onLeave)
    document.addEventListener('click', onClick, true)
    return () => {
      window.removeEventListener('message', onMessage)
      document.removeEventListener('cut:manual-reveal', onLocalReveal)
      document.removeEventListener('cut:manual-leave', onLeave)
      document.removeEventListener('click', onClick, true)
    }
  }, [announce, leave, reveal])
}
