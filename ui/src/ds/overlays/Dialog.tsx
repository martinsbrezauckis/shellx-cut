// Dialog: a blocking question or form. The app behind is inert, focus goes in, is trapped and comes back to the
// opener; Escape, the close button and a press on the scrim close it. It uses useBlockingOverlay (its contract
// stays: components/overlay/useBlockingOverlay.ts), and normally draws itself in the layer root.
// Preview needs both frames to fill the monitor and remain visible in browser fullscreen. A centered portal
// lives outside that fullscreen subtree. The contained size keeps the shared dialog in its positioned parent
// while still blocking the rest of the app.
//
//   <Dialog title="Remove this render?" role="alertdialog" size="sm" onClose={cancel}
//           footer={<><Button data-autofocus onClick={cancel}>Keep it</Button><Button variant="danger" onClick={remove}>Remove</Button></>}>
//     <p>The file {name} is deleted from the disk.</p>
//   </Dialog>
//
// Conventions followed (Premiere, Resolve and Final Cut dialogs): the title names the dialog (it is its accessible
// name); the footer holds the actions right-aligned, secondary left of primary, ONE primary; a destructive question
// names the object and the consequence in its body and focuses the SAFE action first (mark it `data-autofocus`, or
// pass `initialFocusRef`); a body that is taller than the window scrolls inside it (the smallest window, 1100 x 680,
// keeps the title and the footer in sight).
// A dialog that blocks while work runs (`busy`) says what runs (`busyLabel`, with a spinner, in the footer) and does
// not close: Escape and a press on the scrim answer by stressing that line (never a silent no-op), and the close button
// is not drawn unless the caller gives its rule's sentence (`closeAvailability`: it is then greyed with that reason).
import {
  Fragment, useCallback, useEffect, useLayoutEffect, useRef, useState,
  type ButtonHTMLAttributes, type HTMLAttributes, type KeyboardEvent as ReactKeyboardEvent, type ReactNode, type Ref, type RefObject,
} from 'react'
import { useBlockingOverlay } from '../../components/overlay/useBlockingOverlay'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, Layer, layerClassName, Spinner, useMergedRefs, useStableId } from '../base'
import { CloseButton } from './CloseButton'
import { initialFocusTarget } from './focus'
import { isolated } from './isolate'

export type DialogCloseReason = 'escape' | 'scrim' | 'button'
export type DialogSize = 'sm' | 'md' | 'lg' | 'contained'

/** The default name of the close button for assistive technology and its tooltip (`closeLabel` replaces it). */
export const DEFAULT_DIALOG_CLOSE_LABEL = 'Close'
/** How long a refused close stresses the busy line. */
export const BUSY_FLASH_MS = 700

export interface DialogProps extends Omit<HTMLAttributes<HTMLDivElement>, 'title' | 'role'> {
  ref?: Ref<HTMLDivElement>
  /** Mounted = open when omitted (the `{dialog && <Dialog/>}` pattern of today). */
  open?: boolean
  /** The dialog's name. */
  title: ReactNode
  /** One line under the title; the dialog's description for assistive technology. */
  description?: ReactNode
  size?: DialogSize
  /** `alertdialog` for a question that needs an answer (confirm, destructive). */
  role?: 'dialog' | 'alertdialog'
  footer?: ReactNode
  /** Left of the footer's actions: a caption (the counts, the destination). */
  meta?: ReactNode
  /** Work runs and blocks: see the file comment. */
  busy?: boolean
  /** What runs ("Rendering 2 of 5"), shown with the spinner while `busy`. The caller's words. */
  busyLabel?: ReactNode
  /** Called for Escape, the scrim and the close button (never while busy). The caller may ask first, then close. */
  onClose: (reason: DialogCloseReason) => void
  closeLabel?: string
  /** Props of the close button (`data-cut-*` id of today's close button). Part name: close. */
  closeProps?: ButtonHTMLAttributes<HTMLButtonElement> & { [attribute: `data-${string}`]: string | undefined }
  /** A greyed close button with its rule's sentence (while busy, or when the work cannot be left). */
  closeAvailability?: ControlAnswer
  /** The element that takes focus first (default: the first control of the body, or one marked `data-autofocus`). */
  initialFocusRef?: RefObject<HTMLElement | null>
  /** Props of the scrim element (`data-cut-*` hooks of today's backdrops). */
  scrimProps?: HTMLAttributes<HTMLDivElement> & { [attribute: `data-${string}`]: string | undefined }
  children?: ReactNode
}

export function Dialog({ open = true, ...props }: DialogProps) {
  return open ? <DialogSurface {...props} /> : null
}

function DialogSurface({
  title, description, size = 'md', role = 'dialog', footer, meta, busy = false, busyLabel, onClose,
  closeLabel = DEFAULT_DIALOG_CLOSE_LABEL, closeProps, closeAvailability, initialFocusRef, scrimProps, className, children, ref, onKeyDown, ...rest
}: Omit<DialogProps, 'open'>) {
  const titleId = useStableId('ds-dialog-title')
  const descriptionId = useStableId('ds-dialog-desc')
  const bodyRef = useRef<HTMLDivElement>(null)
  const reason = useRef<DialogCloseReason>('escape')
  const [explained, setExplained] = useState(false)
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  useEffect(() => () => { if (timer.current) clearTimeout(timer.current) }, [])
  const stress = useCallback(() => {
    setExplained(true)
    if (timer.current) clearTimeout(timer.current)
    timer.current = setTimeout(() => setExplained(false), BUSY_FLASH_MS)
  }, [])

  const latest = useRef({ busy, onClose, stress })
  latest.current = { busy, onClose, stress }
  const attempt = useCallback((why: DialogCloseReason) => {
    if (latest.current.busy) latest.current.stress()
    else latest.current.onClose(why)
  }, [])
  const overlay = useBlockingOverlay<HTMLDivElement>(() => attempt(reason.current), true)
  const setRef = useMergedRefs<HTMLDivElement>(ref, overlay.dialogRef as Ref<HTMLDivElement>)

  // The overlay focuses the first control it finds (the close button); a dialog opens on its first real control.
  useLayoutEffect(() => {
    const surface = overlay.dialogRef.current
    if (surface) initialFocusTarget(surface, bodyRef.current, initialFocusRef?.current).focus({ preventScroll: true })
    // Only when the dialog appears.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    onKeyDown?.(event)
    reason.current = 'escape'
    overlay.onDialogKeyDown(event)
  }
  const showClose = !busy || closeAvailability !== undefined
  const contained = size === 'contained'
  const Container = contained ? Fragment : Layer
  return (
    <Container>
      <div
        {...scrimProps}
        className={cx(layerClassName('dialog'), 'ds-scrim', contained ? 'ds-scrim--contained' : 'ds-scrim--center', scrimProps?.className)}
        data-cut-overlay-part=""
        {...isolated<HTMLDivElement>({
          ...scrimProps,
          onMouseDown: (event) => { scrimProps?.onMouseDown?.(event); reason.current = 'scrim'; overlay.onScrimMouseDown(event) },
        })}
      >
        <DialogFrame
          {...rest}
          ref={setRef}
          role={role}
          size={size}
          title={title}
          titleId={titleId}
          description={description}
          descriptionId={descriptionId}
          footer={footer}
          meta={meta}
          busy={busy}
          busyLabel={busyLabel}
          explained={explained}
          bodyRef={bodyRef}
          className={className}
          onKeyDown={handleKeyDown}
          close={showClose ? <CloseButton {...closeProps} label={closeLabel} availability={closeAvailability} onClick={(event) => { closeProps?.onClick?.(event); attempt('button') }} /> : null}
        >{children}</DialogFrame>
      </div>
    </Container>
  )
}

interface DialogFrameProps extends Omit<HTMLAttributes<HTMLDivElement>, 'title' | 'role'> {
  ref?: Ref<HTMLDivElement>
  role?: 'dialog' | 'alertdialog'
  size: DialogSize
  title: ReactNode
  titleId: string
  description?: ReactNode
  descriptionId: string
  footer?: ReactNode
  meta?: ReactNode
  busy: boolean
  busyLabel?: ReactNode
  explained: boolean
  bodyRef?: Ref<HTMLDivElement>
  close: ReactNode
}

/** The dialog's panel: head, body, footer. Drawn alone (in flow, no overlay behaviour) by the component sheet. */
export function DialogFrame({ role = 'dialog', size, title, titleId, description, descriptionId, footer, meta, busy, busyLabel, explained, bodyRef, close, className, children, ref, ...rest }: DialogFrameProps) {
  const showFoot = Boolean(footer || meta || busy)
  return (
    <div
      {...rest}
      ref={ref}
      role={role}
      aria-modal="true"
      aria-labelledby={titleId}
      aria-describedby={description ? descriptionId : undefined}
      aria-busy={busy || undefined}
      data-cut-blocking-overlay=""
      tabIndex={-1}
      className={cx('ds-dialog', `ds-dialog--${size}`, className)}
    >
      <div className="ds-dialog__head">
        <h2 id={titleId} className="ds-dialog__title">{title}</h2>
        {close}
      </div>
      <div ref={bodyRef} className="ds-dialog__body">
        {description ? <p id={descriptionId} className="ds-dialog__description">{description}</p> : null}
        {children}
      </div>
      {showFoot ? (
        <div className="ds-dialog__foot">
          {busy ? (
            <span role="status" className="ds-dialog__status" data-ds-explained={explained ? 'true' : undefined}>
              <Spinner size="sm" />{busyLabel}
            </span>
          ) : meta ? <span className="ds-dialog__meta">{meta}</span> : null}
          {footer ? <div className="ds-dialog__actions">{footer}</div> : null}
        </div>
      ) : null}
    </div>
  )
}
