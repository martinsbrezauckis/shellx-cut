// Drop zone (design 8.3 "Drop zone"): where files can be dropped to import. A dashed box
// with an icon, one sentence (the children), and a Browse button, which is the keyboard
// path to the same thing. Variants by state: idle, over (a drag is above it) and error
// (a rejected file). Rejections name the file and the reason in the site's words (`error`).
//
// Two ways to receive files, one `onFiles`:
// - the browser's own drag and drop (dragenter / dragover / drop with a DataTransfer);
//   `accept` filters them, the refused ones go to `onReject`;
// - the desktop app's native drop (Tauri delivers paths, not DOM events): the site feeds
//   its own state in through `over`, and gets its paths through its own route.
// Browse: `onBrowse` opens the file picker (the site's route) and the button is the
// keyboard equivalent of dropping. It is drawn only when `onBrowse` is given.
//
// Greyed (`availability`): the zone cannot take files now. Drag-over does not highlight,
// a drop explains and imports nothing, Browse is greyed with the reason. The browser's own
// "open the dropped file" is always cancelled on the zone: a miss must not navigate the window.

import { Upload } from 'lucide-react'
import { useCallback, useRef, useState, type ButtonHTMLAttributes, type DragEvent, type HTMLAttributes, type ReactNode, type Ref } from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, mergeIds, useControlAvailability, useStableId, type ReasonNext } from '../base'
import { Button } from '../controls'
import { sortFiles } from './dropModel'

/** The Browse button: `onBrowse` draws it; its text and attributes are meaningless without it (a type error rather than a silent no-op). */
export type DropZoneBrowse =
  | { onBrowse?: undefined; browseLabel?: undefined; browseProps?: undefined }
  | { onBrowse: () => void; browseLabel?: string; browseProps?: Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'title' | 'disabled' | 'children'> }

export type DropZoneProps = DropZoneBaseProps & DropZoneBrowse

export interface DropZoneBaseProps extends Omit<HTMLAttributes<HTMLDivElement>, 'onDrop' | 'children'> {
  ref?: Ref<HTMLDivElement>
  /** Files dropped on the zone (already filtered by `accept`). */
  onFiles?: (files: File[]) => void
  /** Files that did not match `accept`. */
  onReject?: (files: File[]) => void
  /** The native <input accept> grammar: ".mp4,.mov", "video/*". Empty takes everything. */
  accept?: string
  /** Force the over look (the desktop app's native drag state). */
  over?: boolean
  /** The rejection or failure text, the site's words; draws the error variant. */
  error?: ReactNode
  /** The sentence ("Drop media here to import"). */
  children: ReactNode
  icon?: ReactNode
  availability?: ControlAnswer
  reasonPlace?: 'tooltip' | 'inline'
  onNext?: ReasonNext
}

export function DropZone({
  ref, onFiles, onReject, accept, over: forcedOver, error, children, onBrowse, browseLabel = 'Browse…', icon, availability, reasonPlace, onNext, browseProps,
  className, id, ...rest
}: DropZoneProps) {
  const generated = useStableId('ds-dropzone')
  const zoneId = id ?? generated
  const hintId = `${zoneId}-hint`
  const [dragging, setDragging] = useState(false)
  // dragenter/dragleave also fire for every child the pointer crosses: count them.
  const depth = useRef(0)
  const greyed = Boolean(availability && availability.state !== 'ready')

  const handleDrop = useCallback((event: DragEvent<HTMLDivElement>) => {
    depth.current = 0
    setDragging(false)
    const files = Array.from(event.dataTransfer?.files ?? [])
    if (files.length === 0) return
    const { accepted, rejected } = sortFiles(files, accept)
    if (rejected.length > 0) onReject?.(rejected)
    if (accepted.length > 0) onFiles?.(accepted)
  }, [accept, onFiles, onReject])

  const av = useControlAvailability(
    { availability, reason: reasonPlace ?? 'inline', onNext },
    {
      ...rest,
      id: zoneId,
      ref,
      role: 'group' as const,
      'aria-describedby': mergeIds(rest['aria-describedby'], hintId),
      onDrop: handleDrop,
    },
  )
  // The browser opens a file dropped anywhere that does not cancel the drag: the zone always cancels it.
  const allow = (event: DragEvent<HTMLDivElement>) => {
    if (!event.dataTransfer?.types?.includes('Files')) return false
    event.preventDefault()
    return true
  }
  const onDragEnter = (event: DragEvent<HTMLDivElement>) => { if (allow(event)) { depth.current += 1; if (!greyed) setDragging(true) } }
  const onDragOver = (event: DragEvent<HTMLDivElement>) => {
    if (!allow(event)) return
    event.dataTransfer.dropEffect = greyed ? 'none' : 'copy'
  }
  const onDragLeave = (event: DragEvent<HTMLDivElement>) => {
    if (!event.dataTransfer?.types?.includes('Files')) return
    depth.current = Math.max(0, depth.current - 1)
    if (depth.current === 0) setDragging(false)
  }
  const isOver = !greyed && (forcedOver ?? dragging)
  const variant = error ? 'error' : isOver ? 'over' : 'idle'
  return (
    <>
      <div
        {...av.props}
        onDragEnter={onDragEnter}
        onDragOver={onDragOver}
        onDragLeave={onDragLeave}
        data-cut-dropzone-state={variant}
        className={cx('ds-dropzone', `ds-dropzone--${variant}`, 'ds-greyable', 'ds-greyable--filled', className)}
      >
        <span className="ds-dropzone__icon">{icon ?? <Upload className="ds-icon ds-icon--xl" aria-hidden="true" focusable="false" />}</span>
        <span id={hintId} className="ds-dropzone__text">{children}</span>
        {onBrowse ? (
          <Button size="sm" {...browseProps} data-cut-part="browse" availability={availability} reasonPlace="tooltip" onClick={() => onBrowse()}>
            {browseLabel}
          </Button>
        ) : null}
        <span className="ds-dropzone__status" role="status" aria-live="polite">{error}</span>
      </div>
      {av.reason}{av.tooltip}
    </>
  )
}
