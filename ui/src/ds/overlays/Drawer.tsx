// Drawer: a task panel on the right edge, below the top bar, for ONE tool (Title, Kinetic, Grade, Recipes, Stock,
// Settings, Mask). Same place, same width rules and the same `data-cut-*` hooks as today's drawers: the caller puts
// its hooks on the panel (`data-cut-title ...`, spread), on the scrim (`scrimProps`) and on its parts.
//
//   <Drawer title="Add title" description="Add an animated lower-third over a timed span." onClose={close}
//           footer={<><Button onClick={close}>Cancel</Button><Button variant="primary" onClick={apply}>Add title</Button></>}>
//     ...fields...
//   </Drawer>
//
// Two kinds, as today:
//   modal (default): a scrim covers the app below the top bar, the app behind is inert, focus is trapped and returns
//     (useBlockingOverlay), Escape and a press on the scrim close it.
//   docked (`modal={false}`): no scrim and nothing inert, the preview stays in use (the Mask drawer, a Title drawer in
//     "place anywhere" mode); Escape closes it (top layer only); focus goes in and returns.
// Switching between the two keeps the same elements, so a form inside keeps its state.
// `onClose(reason)` is the one way out: a drawer whose fields are dirty asks first, then closes (the caller decides).
// Sizes: `md` 420 px, `lg` 520 px, `split` 1040 px with a flush body for DrawerSplit; never wider than the window.
import {
  useEffect, useLayoutEffect, useRef,
  type ButtonHTMLAttributes, type HTMLAttributes, type KeyboardEvent as ReactKeyboardEvent, type ReactNode, type Ref, type RefObject,
} from 'react'
import { useBlockingOverlay } from '../../components/overlay/useBlockingOverlay'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, Layer, layerClassName, useMergedRefs, useStableId } from '../base'
import { CloseButton } from './CloseButton'
import { useEscapeLayer } from './escapeStack'
import { currentOpener, initialFocusTarget, restoreFocus } from './focus'
import { isolated } from './isolate'

export type DrawerCloseReason = 'escape' | 'scrim' | 'button'
export type DrawerSize = 'md' | 'lg' | 'split'

/** The default name of the close button (`closeLabel` replaces it). */
export const DEFAULT_DRAWER_CLOSE_LABEL = 'Close'

export interface DrawerProps extends Omit<HTMLAttributes<HTMLDivElement>, 'title' | 'role'> {
  ref?: Ref<HTMLDivElement>
  open?: boolean
  title: ReactNode
  /** One line under the title. */
  description?: ReactNode
  /** Buttons at the right of the header, left of the close button. */
  headerActions?: ReactNode
  /** The sticky footer: Apply / Cancel. */
  footer?: ReactNode
  size?: DrawerSize
  modal?: boolean
  busy?: boolean
  onClose: (reason: DrawerCloseReason) => void
  closeLabel?: string
  /** Props of the close button (`data-cut-*` id of today's close button). Part name: close. */
  closeProps?: ButtonHTMLAttributes<HTMLButtonElement> & { [attribute: `data-${string}`]: string | undefined }
  closeAvailability?: ControlAnswer
  initialFocusRef?: RefObject<HTMLElement | null>
  scrimProps?: HTMLAttributes<HTMLDivElement> & { [attribute: `data-${string}`]: string | undefined }
  children?: ReactNode
}

export function Drawer({ open = true, ...props }: DrawerProps) {
  return open ? <DrawerSurface {...props} /> : null
}

function DrawerSurface({
  title, description, headerActions, footer, size = 'md', modal = true, busy, onClose, closeLabel = DEFAULT_DRAWER_CLOSE_LABEL,
  closeProps, closeAvailability, initialFocusRef, scrimProps, className, children, ref, onKeyDown, ...rest
}: Omit<DrawerProps, 'open'>) {
  const titleId = useStableId('ds-drawer-title')
  const bodyRef = useRef<HTMLDivElement>(null)
  const reason = useRef<DrawerCloseReason>('escape')
  const latest = useRef(onClose)
  latest.current = onClose
  const overlay = useBlockingOverlay<HTMLDivElement>(() => latest.current(reason.current), modal)
  const setRef = useMergedRefs<HTMLDivElement>(ref, overlay.dialogRef as Ref<HTMLDivElement>)
  useEscapeLayer(!modal, () => latest.current('escape'))

  const opener = useRef<HTMLElement | null | undefined>(undefined)
  if (opener.current === undefined) opener.current = currentOpener()
  useLayoutEffect(() => {
    const surface = overlay.dialogRef.current
    if (surface) initialFocusTarget(surface, bodyRef.current, initialFocusRef?.current).focus({ preventScroll: true })
    // Only when the drawer appears.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])
  // The modal hook returns focus itself; a docked drawer does it here (unless focus went elsewhere on purpose).
  const wasModal = useRef(modal)
  wasModal.current = modal
  useEffect(() => () => {
    const active = document.activeElement
    if (!wasModal.current && (!active || active === document.body)) restoreFocus(opener.current)
  }, [])

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    onKeyDown?.(event)
    reason.current = 'escape'
    if (modal) overlay.onDialogKeyDown(event)
    // Keys that start in a docked drawer's fields are not the editor's shortcuts.
    else if (event.target instanceof HTMLElement && /^(INPUT|TEXTAREA|SELECT)$/.test(event.target.tagName)) event.stopPropagation()
  }
  return (
    <Layer>
      <div
        {...scrimProps}
        className={cx(layerClassName('dialog'), 'ds-scrim', 'ds-scrim--drawer', !modal && 'ds-scrim--passive', scrimProps?.className)}
        data-cut-overlay-part=""
        {...isolated<HTMLDivElement>({
          ...scrimProps,
          onMouseDown: (event) => { scrimProps?.onMouseDown?.(event); if (modal) { reason.current = 'scrim'; overlay.onScrimMouseDown(event) } },
        })}
      >
        <DrawerFrame
          {...rest}
          ref={setRef}
          modal={modal}
          size={size}
          title={title}
          titleId={titleId}
          description={description}
          headerActions={headerActions}
          footer={footer}
          busy={busy}
          bodyRef={bodyRef}
          className={className}
          onKeyDown={handleKeyDown}
          close={<CloseButton {...closeProps} label={closeLabel} availability={closeAvailability} onClick={(event) => { closeProps?.onClick?.(event); reason.current = 'button'; onClose('button') }} />}
        >{children}</DrawerFrame>
      </div>
    </Layer>
  )
}

interface DrawerFrameProps extends Omit<HTMLAttributes<HTMLDivElement>, 'title' | 'role'> {
  ref?: Ref<HTMLDivElement>
  modal: boolean
  size: DrawerSize
  title: ReactNode
  titleId: string
  description?: ReactNode
  headerActions?: ReactNode
  footer?: ReactNode
  busy?: boolean
  bodyRef?: Ref<HTMLDivElement>
  close: ReactNode
}

/** The drawer's panel: head, scrolling body, sticky footer. Drawn alone (in flow) by the component sheet. */
export function DrawerFrame({ modal, size, title, titleId, description, headerActions, footer, busy, bodyRef, close, className, children, ref, ...rest }: DrawerFrameProps) {
  return (
    <div
      {...rest}
      ref={ref}
      role="dialog"
      aria-modal={modal ? 'true' : 'false'}
      aria-labelledby={titleId}
      aria-busy={busy || undefined}
      data-cut-blocking-overlay={modal ? '' : undefined}
      tabIndex={-1}
      className={cx('ds-drawer', `ds-drawer--${size}`, className)}
    >
      <div className="ds-drawer__head">
        <div className="ds-drawer__heading">
          <h2 id={titleId} className="ds-drawer__title">{title}</h2>
          {description ? <p className="ds-drawer__description">{description}</p> : null}
        </div>
        {headerActions ? <div className="ds-drawer__head-actions">{headerActions}</div> : null}
        {close}
      </div>
      <div ref={bodyRef} className="ds-drawer__body">{children}</div>
      {footer ? <div className="ds-drawer__foot">{footer}</div> : null}
    </div>
  )
}

/** A split drawer keeps any search above the panes. The rail and page scroll independently.
 * Supply equivalent compact navigation for narrow windows. Attributes go on the page. */
export function DrawerSplit({ rail, compact, children, className, ...page }: HTMLAttributes<HTMLElement> & {
  rail: ReactNode
  compact: ReactNode
}) {
  return (
    <div className="ds-drawer__split">
      <div className="ds-drawer__compact">{compact}</div>
      <div className="ds-drawer__rail ds-scroll ds-scroll--y">{rail}</div>
      <main {...page} className={cx('ds-drawer__page', 'ds-scroll', className)}>{children}</main>
    </div>
  )
}
