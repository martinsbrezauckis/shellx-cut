// Popover: a small task panel anchored to a button, a clip or a point (trim, crossfade, paste attributes, speed).
//
//   <Popover open={open} onClose={() => setOpen(false)} anchor={buttonElement} title="Trim"
//            actions={<Button variant="primary" onClick={done}>Done</Button>}>...fields...</Popover>
//
// Placement: under its anchor (flips above, clamps to the window, follows scrolling and resizing), at a point
// (`at`), or centred when it has neither. Portalled into the layer root above any dialog it opens from.
//
// Two ways to behave, as today's popovers do:
//   non-modal (default): the editor behind stays usable; Escape closes (top layer only); a press outside closes and
//     goes on to what it hit; Tab stays inside; focus goes to the first control and returns to the opener.
//   modal: the editor behind is inert and a press outside closes it and goes no further (useBlockingOverlay: focus
//     entry, trap and return, Escape, `data-cut-blocking-overlay`). Today's Trim and Paste attributes are this.
// role="dialog" with its title as its name; `busy` sets aria-busy (the caller shows its own busy controls).
// Every key that starts inside belongs to the popover: the editor's shortcuts do not fire from a stepper's focus.
import {
  useEffect, useLayoutEffect, useRef, useState,
  type ButtonHTMLAttributes, type HTMLAttributes, type KeyboardEvent as ReactKeyboardEvent, type ReactNode, type Ref, type RefObject,
} from 'react'
import { useBlockingOverlay } from '../../components/overlay/useBlockingOverlay'
import {
  cx, Layer, layerClassName, scopeOf, useDismiss, useFloatingPosition, useMergedRefs, useStableId, type Align, type PointAnchor, type Side,
} from '../base'
import { CloseButton } from './CloseButton'
import { useEscapeLayer } from './escapeStack'
import { currentOpener, initialFocusTarget, restoreFocus, tabbables } from './focus'
import { isolated } from './isolate'

export type PopoverCloseReason = 'escape' | 'outside' | 'button'
export type PopoverSize = 'sm' | 'md' | 'lg'

/** The close button: `closeLabel` draws it and names it, `closeProps` are its attributes. `closeProps` alone would draw nothing, so it is a type error. */
export type PopoverClose =
  | { closeLabel?: undefined; closeProps?: undefined }
  | { closeLabel: string; closeProps?: ButtonHTMLAttributes<HTMLButtonElement> & { [attribute: `data-${string}`]: string | undefined } }

export type PopoverProps = PopoverBaseProps & PopoverClose

export interface PopoverBaseProps extends Omit<HTMLAttributes<HTMLDivElement>, 'title' | 'role'> {
  ref?: Ref<HTMLDivElement>
  /** Mounted = open when omitted (the `{pop && <Popover/>}` pattern of today). */
  open?: boolean
  anchor?: Element | null
  at?: PointAnchor
  side?: Side
  align?: Align
  title?: ReactNode
  /** One more line under the title (what the popover does, in plain words). */
  description?: ReactNode
  /** Right-aligned footer: the caller's buttons (one primary action). */
  actions?: ReactNode
  size?: PopoverSize
  modal?: boolean
  busy?: boolean
  onClose?: (reason: PopoverCloseReason) => void
  /** The element that takes focus first (default: the first control of the body, or one marked `data-autofocus`). */
  initialFocusRef?: RefObject<HTMLElement | null>
  /** Props of the modal backdrop (`data-cut-*` hooks). */
  backdropProps?: HTMLAttributes<HTMLDivElement> & { [attribute: `data-${string}`]: string | undefined }
  children?: ReactNode
}

export function Popover({
  open = true, anchor, at, side = 'bottom', align = 'start', title, description, actions, size = 'md', modal = false, busy,
  closeLabel, closeProps, onClose, initialFocusRef, backdropProps, className, children, ref, onKeyDown, ...rest
}: PopoverProps) {
  if (!open) return null
  return (
    <PopoverSurface
      anchor={anchor} at={at} side={side} align={align} title={title} description={description} actions={actions} size={size}
      modal={modal} busy={busy} closeLabel={closeLabel} closeProps={closeProps} onClose={onClose} initialFocusRef={initialFocusRef} backdropProps={backdropProps}
      className={className} surfaceRef={ref} onKeyDown={onKeyDown} rest={rest}
    >{children}</PopoverSurface>
  )
}

interface SurfaceProps extends Pick<PopoverBaseProps, 'anchor' | 'at' | 'side' | 'align' | 'title' | 'description' | 'actions' | 'size' | 'modal' | 'busy' | 'onClose' | 'initialFocusRef' | 'backdropProps' | 'className' | 'onKeyDown' | 'children'> {
  surfaceRef?: Ref<HTMLDivElement>
  rest: HTMLAttributes<HTMLDivElement>
  closeLabel?: string
  closeProps?: ButtonHTMLAttributes<HTMLButtonElement> & { [attribute: `data-${string}`]: string | undefined }
}

function PopoverSurface({ anchor, at, side, align, title, description, actions, size, modal, busy, closeLabel, closeProps, onClose, initialFocusRef, backdropProps, className, surfaceRef, onKeyDown, rest, children }: SurfaceProps) {
  const [panel, setPanel] = useState<HTMLDivElement | null>(null)
  const bodyRef = useRef<HTMLDivElement>(null)
  const setRef = useMergedRefs<HTMLDivElement>(surfaceRef, setPanel)
  const titleId = useStableId('ds-pop-title')
  const descriptionId = useStableId('ds-pop-desc')
  const opener = useRef<HTMLElement | null | undefined>(undefined)
  if (opener.current === undefined) opener.current = currentOpener()
  const closing = useRef<PopoverCloseReason>('escape')
  const close = (reason: PopoverCloseReason) => { closing.current = reason; onClose?.(reason) }
  const closeRef = useRef(close)
  closeRef.current = close

  const overlay = useBlockingOverlay<HTMLDivElement>(() => closeRef.current(closing.current === 'outside' ? 'outside' : 'escape'), modal)
  const setSurface = useMergedRefs<HTMLDivElement>(setRef, overlay.dialogRef as Ref<HTMLDivElement>)

  useEscapeLayer(!modal, () => closeRef.current('escape'))

  // Placement. A point or an element; neither = centred by CSS.
  const point = at ?? null
  const place = anchor ?? point
  useFloatingPosition(place, panel, { open: place !== null, side, align, limitHeight: true })

  // Focus in (the modal hook focuses the first control; the target here may be a better one), and back on close.
  useLayoutEffect(() => {
    if (!panel) return
    initialFocusTarget(panel, bodyRef.current, initialFocusRef?.current).focus({ preventScroll: true })
    // Only when the popover appears.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [panel])
  useEffect(() => () => {
    // Back to the opener, unless a press elsewhere closed it or a command moved focus on purpose.
    const active = document.activeElement
    if (!modal && closing.current !== 'outside' && (!active || active === document.body)) restoreFocus(opener.current)
  }, [modal])

  // Non-modal: a press outside closes it and goes on to what it hit. A list, menu, picker or popover opened from within floats
  // elsewhere in the layer: it is "inside" by the owner chain (useDismiss), not by a selector.
  useDismiss(!modal && Boolean(panel), {
    anchor, floating: panel,
    onDismiss: () => { closing.current = 'outside'; closeRef.current('outside') },
  })

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    onKeyDown?.(event)
    if (modal) { overlay.onDialogKeyDown(event); return }
    // Whatever starts inside belongs to the popover; Tab stays inside.
    event.stopPropagation()
    if (event.key !== 'Tab' || event.defaultPrevented || !panel) return
    const stops = tabbables(panel)
    if (stops.length === 0) { event.preventDefault(); panel.focus(); return }
    const first = stops[0]
    const last = stops[stops.length - 1]
    const active = document.activeElement
    if (event.shiftKey && (active === first || active === panel)) { event.preventDefault(); last.focus() }
    else if (!event.shiftKey && (active === last || !panel.contains(active))) { event.preventDefault(); first.focus() }
  }

  const scope = scopeOf(anchor ?? null)
  const centred = place === null
  return (
    <Layer>
      {modal ? (
        <div
          {...backdropProps}
          className={cx(layerClassName('popover'), 'ds-scrim', 'ds-scrim--clear', backdropProps?.className)}
          data-cut-overlay-part=""
          {...isolated<HTMLDivElement>({ onMouseDown: (event) => { closing.current = 'outside'; overlay.onScrimMouseDown(event) } })}
        />
      ) : null}
      <PopoverFrame
        {...rest}
        {...isolated<HTMLDivElement>(rest)}
        ref={setSurface}
        modal={Boolean(modal)}
        size={size ?? 'md'}
        centred={centred}
        atPoint={anchor == null && at != null}
        title={title}
        titleId={titleId}
        description={description}
        descriptionId={descriptionId}
        actions={actions}
        busy={busy}
        bodyRef={bodyRef}
        theme={scope.theme}
        media={scope.media}
        className={className}
        onKeyDown={handleKeyDown}
        close={closeLabel ? <CloseButton {...closeProps} label={closeLabel} onClick={(event) => { closeProps?.onClick?.(event); close('button') }} /> : null}
      >{children}</PopoverFrame>
    </Layer>
  )
}

interface PopoverFrameProps extends Omit<HTMLAttributes<HTMLDivElement>, 'title' | 'role'> {
  ref?: Ref<HTMLDivElement>
  modal: boolean
  size: PopoverSize
  centred?: boolean
  /** Placed at a point (corner on it, no gap), not under an element. */
  atPoint?: boolean
  title?: ReactNode
  titleId: string
  description?: ReactNode
  descriptionId: string
  actions?: ReactNode
  busy?: boolean
  bodyRef?: Ref<HTMLDivElement>
  theme?: string
  media?: boolean
  close: ReactNode
  /** In the layer: the floating classes. The component sheet draws the frame in flow without them. */
  floating?: boolean
}

/** The popover's panel: title, description, body, actions. Drawn alone (in flow) by the component sheet. */
export function PopoverFrame({ modal, size, centred, atPoint, title, titleId, description, descriptionId, actions, busy, bodyRef, theme, media, close, floating = true, className, children, ref, ...rest }: PopoverFrameProps) {
  return (
    <div
      {...rest}
      ref={ref}
      role="dialog"
      aria-modal={modal ? 'true' : undefined}
      aria-labelledby={title ? titleId : undefined}
      aria-describedby={description ? descriptionId : undefined}
      aria-busy={busy || undefined}
      data-cut-blocking-overlay={modal ? '' : undefined}
      tabIndex={-1}
      data-theme={theme}
      className={cx(floating && layerClassName('popover'), 'ds-pop', `ds-pop--${size}`, centred && 'ds-pop--centered', atPoint && 'ds-pop--at', media && 'ds-on-media', className)}
    >
      {title || close ? (
        <div className="ds-pop__head">
          {title ? <h2 id={titleId} className="ds-pop__title">{title}</h2> : <span />}
          {close}
        </div>
      ) : null}
      {description ? <p id={descriptionId} className="ds-pop__description">{description}</p> : null}
      <div ref={bodyRef} className="ds-pop__body">{children}</div>
      {actions ? <div className="ds-pop__actions">{actions}</div> : null}
    </div>
  )
}
