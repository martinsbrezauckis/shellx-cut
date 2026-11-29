// Toast (design contract "Toast", 8.4): a short, non-blocking message about
// something that already happened (a failed verb, a refusal, a copy). The rules of
// the stack (how many, how long, what stays) are toastQueue.ts; this file draws
// them with the Notice anatomy on a float surface.
//
//   toast.show({ tone: 'error', text: 'The export folder is full. Free space, then try again.' })
//   <ToastHost />                         once, in the app shell
//
// What a person and a screen reader get (the contract, and what is added):
// - bottom right, above the status bar, newest at the bottom, three at most;
//   the rest wait (a count shows) and take the place of one that goes;
// - it never takes focus. Polite messages are role "status", an error is role
//   "alert". ADDED: F6 jumps into the stack and back (the first step toward the
//   region key of the shell); Escape on a toast dismisses that toast and gives
//   the focus back to where it was; Tab reaches the action and the dismiss;
// - an error and a toast with an action stay until dismissed; the others leave
//   after their time; the pointer or focus on a toast pauses its clock;
// - the same message raised again is one toast with a counter (x2), not a pile.
//
// Layout: Layer kind "toast" (z 200), width 440 px (the design's), at most the window minus 2 margins, long
// words wrap, nothing leaves the window.

import { useCallback, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore, type HTMLAttributes, type ReactNode } from 'react'
import type { AvailabilityAnswer } from '../../lib/availability/types'
import { Layer, OPEN_SURFACE_EVENT, cx, layerClassName, layerRoot } from '../base'
import { olderBehindDialog, splitToasts } from './toastLayers'
import { Notice, type NoticeTone } from './Notice'
import { Button } from '../controls'
import {
  createToastQueue, type DataAttributes, type ToastInput, type ToastItem, type ToastQueue, type ToastSnapshot, type ToastTone,
} from './toastQueue'

const EMPTY: ToastSnapshot = { visible: [], pending: 0 }

let shared: ToastQueue | null = null
/** The app's one queue (created on first use). */
export function defaultToastQueue(): ToastQueue {
  return (shared ??= createToastQueue())
}

/** `toast.show(...)` from anywhere in the app. */
export const toast = {
  show: (input: ToastInput) => defaultToastQueue().show(input),
  dismiss: (id: string) => defaultToastQueue().dismiss(id),
  clear: () => defaultToastQueue().clear(),
}

export function useToasts(queue: ToastQueue = defaultToastQueue()): ToastSnapshot {
  return useSyncExternalStore(queue.subscribe, queue.snapshot, () => EMPTY)
}

const NOTICE_TONE: Record<ToastTone, NoticeTone> = { info: 'info', success: 'success', warning: 'warning', error: 'error' }

export interface ToastProps extends Omit<HTMLAttributes<HTMLDivElement>, 'title'> {
  item: ToastItem
  onDismiss: (id: string) => void
  /** The dismiss button's name. */
  dismissLabel?: string
}

/** One toast: the Notice anatomy, its counter and its action. */
export function Toast({ item, onDismiss, dismissLabel, className, ...rest }: ToastProps) {
  const { attrs } = item
  const act = item.action
  return (
    <Notice
      {...rest}
      {...attrs?.toast}
      tone={NOTICE_TONE[item.tone]}
      title={item.title}
      live={item.tone === 'error' ? 'assertive' : 'polite'}
      className={cx('ds-toast', className)}
      data-ds-toast-id={item.id}
      actions={act ? (
        <Button
          size="sm"
          {...attrs?.action}
          data-cut-part="action"
          onClick={() => { act.onClick(); onDismiss(item.id) }}
        >
          {act.label}
        </Button>
      ) : undefined}
      onDismiss={() => onDismiss(item.id)}
      dismissLabel={dismissLabel}
      dismissProps={attrs?.dismiss}
    >
      <span {...attrs?.text}>{item.text}</span>
      {item.count > 1 ? <span className="ds-toast__count" data-ds-toast-count={item.count}> ×{item.count}</span> : null}
    </Notice>
  )
}

export interface ToastStackViewProps {
  snapshot: ToastSnapshot
  onDismiss: (id: string) => void
  onPause?: (id: string, who: string) => void
  onResume?: (id: string, who: string) => void
  dismissLabel?: string
  moreLabel?: (waiting: number) => string
}

/** The stack without the portal and without the keys: what the sheet and the markup tests draw. */
export function ToastStackView({
  snapshot, onDismiss, onPause, onResume, dismissLabel, moreLabel = (waiting) => `${waiting} more`,
}: ToastStackViewProps): ReactNode {
  if (snapshot.visible.length === 0) return null
  return (
    <>
      {snapshot.visible.map((item) => (
        <div
          key={item.id}
          className="ds-toast-slot"
          data-ds-toast-slot={item.id}
          onPointerEnter={() => onPause?.(item.id, 'pointer')}
          onPointerLeave={() => onResume?.(item.id, 'pointer')}
          onFocus={() => onPause?.(item.id, 'focus')}
          onBlur={(event) => { if (!event.currentTarget.contains(event.relatedTarget as Node | null)) onResume?.(item.id, 'focus') }}
        >
          <Toast item={item} onDismiss={onDismiss} dismissLabel={dismissLabel} />
        </div>
      ))}
      {snapshot.pending > 0 ? <div className="ds-toast-more" data-ds-toast-more={snapshot.pending}>{moreLabel(snapshot.pending)}</div> : null}
    </>
  )
}

export interface ToastStackProps {
  queue?: ToastQueue
  /** The region's name for assistive technology. */
  label?: string
  dismissLabel?: string
  moreLabel?: (waiting: number) => string
}

/** The stack in the layer: bottom right above the status bar. Mount once (ToastHost). */
export function ToastStack({ queue = defaultToastQueue(), label = 'Notifications', dismissLabel, moreLabel }: ToastStackProps) {
  const snapshot = useToasts(queue)
  // A modal dialog (and its scrim) is above the notices that were on screen when it opened; a notice raised meanwhile stays above it.
  const dialogOpen = useModalDialogOpen()
  const [older, setOlder] = useState<ReadonlySet<string>>(new Set())
  const visibleKey = snapshot.visible.map((item) => item.id).join(' ')
  useLayoutEffect(() => {
    setOlder((previous) => olderBehindDialog(previous, dialogOpen, snapshot.visible.map((item) => item.id)))
  }, [dialogOpen, visibleKey, snapshot.visible])
  const { front, behind } = splitToasts(snapshot.visible, dialogOpen ? older : new Set())
  const rootRef = useRef<HTMLDivElement | null>(null)
  const returnTo = useRef<HTMLElement | null>(null)
  const hadFocus = useRef(false)
  const shown = front.length > 0

  const leave = useCallback(() => {
    const target = returnTo.current
    returnTo.current = null
    hadFocus.current = false
    if (target && target.isConnected) target.focus()
    else if (document.activeElement instanceof HTMLElement && rootRef.current?.contains(document.activeElement)) document.activeElement.blur()
  }, [])

  // F6: into the stack and back. Only while a toast is shown, so the key is free otherwise.
  useEffect(() => {
    if (!shown) return undefined
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== 'F6' || event.ctrlKey || event.metaKey || event.altKey || event.defaultPrevented) return
      const root = rootRef.current
      if (!root) return
      event.preventDefault()
      if (root.contains(document.activeElement)) leave()
      else { returnTo.current = document.activeElement instanceof HTMLElement ? document.activeElement : null; root.focus() }
    }
    document.addEventListener('keydown', onKey)
    return () => document.removeEventListener('keydown', onKey)
  }, [shown, leave])

  // A toast that held the focus is gone (dismissed): the focus goes back where it was.
  useLayoutEffect(() => {
    const root = rootRef.current
    if (hadFocus.current && (!root || !root.contains(document.activeElement))) leave()
  }, [snapshot, leave])

  if (!shown && behind.length === 0) return null
  return (
    <Layer>
      {behind.length > 0 && (
        <div className={cx(layerClassName('toast'), 'ds-toast-stack', 'ds-toast-stack--behind')} data-ds-toast-stack-behind="">
          <ToastStackView snapshot={{ visible: behind, pending: 0 }} onDismiss={queue.dismiss} onPause={queue.pause} onResume={queue.resume} dismissLabel={dismissLabel} />
        </div>
      )}
      {shown && <div
        ref={rootRef}
        role="region"
        aria-label={label}
        tabIndex={-1}
        className={cx(layerClassName('toast'), 'ds-toast-stack', 'ds-focusable')}
        data-ds-toast-stack=""
        onFocus={(event) => {
          if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
            returnTo.current = event.relatedTarget instanceof HTMLElement ? event.relatedTarget : returnTo.current
          }
          hadFocus.current = true
        }}
        onBlur={(event) => { if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget as Node)) hadFocus.current = false }}
        onKeyDown={(event) => {
          if (event.key !== 'Escape') return
          event.preventDefault()
          event.stopPropagation()
          const id = (event.target as HTMLElement).closest('[data-ds-toast-id]')?.getAttribute('data-ds-toast-id')
          if (id) queue.dismiss(id)
          else leave()
        }}
      >
        <ToastStackView
          snapshot={{ visible: front, pending: snapshot.pending }}
          onDismiss={queue.dismiss}
          onPause={queue.pause}
          onResume={queue.resume}
          dismissLabel={dismissLabel}
          moreLabel={moreLabel}
        />
      </div>}
    </Layer>
  )
}

/** True while a modal dialog is open (a layer of kind dialog that is not a docked, passive drawer). */
function useModalDialogOpen(): boolean {
  const [open, setOpen] = useState(false)
  useEffect(() => {
    if (typeof MutationObserver === 'undefined') return undefined
    const root = layerRoot()
    const read = () => setOpen(root.querySelector('.ds-layer--dialog:not(.ds-scrim--passive):not([hidden])') !== null)
    read()
    const observer = new MutationObserver(read)
    observer.observe(root, { childList: true, subtree: true, attributes: true, attributeFilter: ['hidden', 'class'] })
    return () => observer.disconnect()
  }, [])
  return open
}

/** The one place in the shell. */
export function ToastHost(props: ToastStackProps) {
  return <ToastStack {...props} />
}

// ---- the two routes that raise toasts today ----

/** The attributes today's tests and agents read on the shared action notice (components/UserActionFeedback.tsx). */
export const USER_ACTION_FEEDBACK_ATTRS: NonNullable<ToastInput['attrs']> = {
  toast: { 'data-cut-user-action-feedback': true },
  text: { 'data-cut-user-action-feedback-message': true },
  action: { 'data-cut-user-action-open-setup': true },
  dismiss: { 'data-cut-user-action-dismiss': true },
}

/** What `cut:user-action-feedback` carries (lib/userActionFeedback.ts), as far as the stack needs it. */
export interface FeedbackDetail {
  message: string
  setupSurface?: string
  code?: string | null
  persistent?: boolean
}

/** A refusal reason is a hint, not a failure: a neutral toast that leaves by itself. */
const HINT_CODES = new Set(['not_now', 'busy'])

/**
 * The toast for a `cut:user-action-feedback` event. A greyed control's reason
 * (code not_now / busy) is a neutral info toast; a message the app keeps
 * (persistent or `persistentCodes`) is a warning that stays; every other
 * message is a failure: error tone, stays until dismissed (today it left after
 * 8 s: the contract says an error stays). `setupAction` is the words of the
 * "Open setup" step, which opens the named surface through the app's route.
 */
export function toastFromFeedback(
  detail: FeedbackDetail,
  options: { setupAction: string; persistentCodes?: ReadonlySet<string>; attrs?: ToastInput['attrs'] },
): ToastInput {
  const code = detail.code ?? undefined
  const kept = detail.persistent === true || (code !== undefined && options.persistentCodes?.has(code) === true)
  const hint = code !== undefined && HINT_CODES.has(code)
  const surface = detail.setupSurface
  return {
    tone: hint ? 'info' : kept ? 'warning' : 'error',
    text: detail.message,
    sticky: kept,
    key: hint ? `hint|${detail.message}` : undefined,
    action: surface ? { label: options.setupAction, onClick: () => document.dispatchEvent(new CustomEvent(OPEN_SURFACE_EVENT, { detail: { id: surface } })) } : undefined,
    attrs: options.attrs ?? USER_ACTION_FEEDBACK_ATTRS,
  }
}

/** Pass to `setReasonAnnouncer` (lib/availability/controlRegistry.ts): a refused activation with no tooltip or line in sight says its reason as a neutral toast. */
export function announceReasonAsToast(reason: string, answer: AvailabilityAnswer, queue: ToastQueue = defaultToastQueue()): void {
  queue.show({ tone: 'info', text: reason, key: `reason|${'rule' in answer ? answer.rule : reason}`, attrs: USER_ACTION_FEEDBACK_ATTRS })
}

export type { DataAttributes }
