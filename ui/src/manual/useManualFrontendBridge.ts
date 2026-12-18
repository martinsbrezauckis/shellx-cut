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
  isExpanded,
  mergeOpenings,
  NO_OPENINGS,
  openedByReveal,
  planLeave,
  planReveal,
  readOpenWorld,
  shouldPressOpener,
  watchOpenings,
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
  // The timeline and preview More menus and the Assets filter list only list controls.
  '[data-cut-action="timeline-more"]',
  '[data-cut-action="preview-transport-more"]',
  '[data-cut-asset-filter-choice]',
  '[data-cut-action="timeline-automate"][aria-expanded]',
  '[data-cut-rec-settings-tab="background"]',
  '[data-cut-rec-settings-tab="camera"]',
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

function nextFrame(): Promise<void> {
  return new Promise((resolve) => window.requestAnimationFrame(() => resolve()))
}

function isShown(element: Element | null): boolean {
  if (!element) return false
  const box = element.getBoundingClientRect()
  const style = window.getComputedStyle(element)
  return box.width > 0 && box.height > 0 && style.visibility !== 'hidden' && style.display !== 'none'
}

function waitForElement(selector: string, visibleUntil?: AbortSignal): Promise<HTMLElement | null> {
  const find = () => {
    const element = document.querySelector<HTMLElement>(selector)
    return visibleUntil && !isShown(element) ? null : element
  }
  const current = find()
  if (current) return Promise.resolve(current)
  return new Promise((resolve) => {
    const finish = (element: HTMLElement | null) => {
      window.clearTimeout(timeout)
      observer.disconnect()
      visibleUntil?.removeEventListener('abort', cancel)
      resolve(element)
    }
    const cancel = () => finish(null)
    const observer = new MutationObserver(() => {
      const element = find()
      if (element) finish(element)
    })
    const timeout = window.setTimeout(() => finish(find()), 1_500)
    visibleUntil?.addEventListener('abort', cancel)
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
  const pendingOpener = useRef<AbortController | null>(null)
  // What this bridge opened and has not closed again: the only things a later reveal or leaving the Manual may close.
  const openingsRef = useRef<readonly RevealOpening[]>(NO_OPENINGS)

  /** Closes the given openings the way a person would: a menu by its own opener, a drawer by the app. */
  const closeOpenings = useCallback(async (openings: readonly RevealOpening[]): Promise<void> => {
    if (openings.length === 0) return
    for (const opening of openings) {
      if (opening.kind === 'drawer') {
        if (!opening.displaced || !openSurface(opening.displaced)) closeDrawer(opening.id)
        continue
      }
      const opener = document.querySelector<HTMLElement>(opening.selector)
      if (!isExpanded(opener)) continue
      suppressSelectionRef.current = true
      try { opener?.click() } finally { suppressSelectionRef.current = false }
    }
    await nextFrame()
    await nextFrame()
  }, [closeDrawer, openSurface])

  /** Leaving the Manual: undo what the reveals opened. */
  const leave = useCallback(async (): Promise<void> => {
    pendingOpener.current?.abort()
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
    pendingOpener.current?.abort()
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

    const unavailable = target.unavailable ?? (embedded ? target.embeddedUnavailable : undefined)
    if (unavailable) {
      reply({ status: 'unavailable', message: unavailable })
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

    // A control that is greyed or absent without a selection: select the demo clip first, then let the editor settle.
    if (target.selectDemoClip && selectDemoClip()) {
      await nextFrame()
      await nextFrame()
    }

    const worldBefore = readOpenWorld([])
    const surfaceOpened = target.surface ? openSurface(target.surface) : false
    const pressedOpeners = new Set<string>()

    const press = (selector: string, opener: HTMLElement | null): boolean => {
      if (!opener || opener.matches(':disabled, [aria-selected="true"]') || !shouldPressOpener(isExpanded(opener))) return false
      if (opener instanceof HTMLInputElement && opener.type === 'checkbox' && opener.checked) return false
      suppressSelectionRef.current = true
      try { opener.click() } finally { suppressSelectionRef.current = false }
      pressedOpeners.add(selector)
      return true
    }
    const overflow = target.overflowOpenSelector
    const pressOverflow = () => Boolean(overflow && revealOpenerAllowed(overflow, embedded) &&
      press(overflow, document.querySelector<HTMLElement>(overflow)))

    let highlightSelector = target.selector
    let openerWasInvoked = false
    let actionOpenerWasSkipped = false
    if (target.openSelector) {
      let opener: HTMLElement | null
      if (surfaceOpened && target.surface === 'assets') {
        // Left tabs stay mounted behind display:none. Wait for the pane to show, but never
        // open a list behind a new interaction or a later Manual request.
        const pending = new AbortController()
        pendingOpener.current = pending
        const cancel = () => pending.abort()
        document.addEventListener('pointerdown', cancel, { capture: true, signal: pending.signal })
        document.addEventListener('keydown', cancel, { capture: true, signal: pending.signal })
        opener = await waitForElement(target.openSelector, pending.signal)
        if (pendingOpener.current === pending) pendingOpener.current = null
        const interrupted = pending.signal.aborted
        pending.abort()
        if (!opener || interrupted) {
          reply({ status: 'surface-only' })
          return
        }
      } else if (surfaceOpened) {
        await nextFrame()
        await nextFrame()
        opener = await waitForElement(target.openSelector)
      } else {
        opener = document.querySelector<HTMLElement>(target.openSelector)
      }
      // An opener can sit inside the More menu or a Record settings tab.
      if (!isShown(opener) && pressOverflow()) {
        await nextFrame()
        await nextFrame()
        opener = document.querySelector<HTMLElement>(target.openSelector)
      }
      const switchOn = opener instanceof HTMLInputElement && opener.type === 'checkbox' && opener.checked
      if (opener && isShown(opener) && !switchOn) {
        if (revealOpenerAllowed(target.openSelector, embedded)) {
          openerWasInvoked = press(target.openSelector, opener)
        } else {
          // Point to the switch only while its controls are hidden.
          highlightSelector = target.openSelector
          actionOpenerWasSkipped = true
        }
      }
    }

    // Surface opening and menu toggles schedule React state. Give that work two
    // frames before judging selector availability or asking HighlightOverlay to
    // scroll to it.
    if (openerWasInvoked || (surfaceOpened && !target.openSelector)) {
      await nextFrame()
      await nextFrame()
    }

    let element = highlightSelector ? document.querySelector<HTMLElement>(highlightSelector) : null
    // A control may have moved directly into More at this width.
    if (highlightSelector && !isShown(element) && pressOverflow()) {
      await nextFrame()
      await nextFrame()
    }
    const acted = { openers: [...pressedOpeners], drawer: surfaceOpened ? need.drawer : null }
    openingsRef.current = mergeOpenings(openingsRef.current, openedByReveal(acted, worldBefore, readOpenWorld(acted.openers)))
    if (highlightSelector && (surfaceOpened || pressedOpeners.size > 0)) {
      element = await waitForElement(highlightSelector)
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
        status: target.precision === 'surface' || actionOpenerWasSkipped || usedFallback ? 'surface-only' : 'shown',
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
    const stopWatchingOpenings = watchOpenings(openingsRef)

    window.addEventListener('message', onMessage)
    document.addEventListener('cut:manual-reveal', onLocalReveal)
    document.addEventListener('cut:manual-leave', onLeave)
    document.addEventListener('click', onClick, true)
    return () => {
      stopWatchingOpenings()
      window.removeEventListener('message', onMessage)
      document.removeEventListener('cut:manual-reveal', onLocalReveal)
      document.removeEventListener('cut:manual-leave', onLeave)
      document.removeEventListener('click', onClick, true)
    }
  }, [announce, leave, reveal])
}
