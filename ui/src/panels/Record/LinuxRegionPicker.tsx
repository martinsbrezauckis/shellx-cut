import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from 'react'
import { Button } from '../../ds/controls'
import { TextField } from '../../ds/inputs'
import { Dialog } from '../../ds/overlays'
import {
  choiceFor, dragRectangle, frameProblem, initialRectangle, moveRectangle,
  parseRectangle, previewImageProblem, rectangleProblem, resizeRectangle, selectionIsCurrent,
  type LinuxPortalFrame, type LinuxRegionChoice, type LinuxRegionDirection,
  type LinuxRegionRectangle,
} from './LinuxRegionPickerModel'
import './regionPicker.css'
import './LinuxRegionPicker.css'

type Fields = Record<keyof LinuxRegionRectangle, string>
const emptyFields = (): Fields => ({ left: '', top: '', width: '', height: '' })
const fieldsOf = (rect: LinuxRegionRectangle): Fields => ({
  left: String(rect.left), top: String(rect.top), width: String(rect.width), height: String(rect.height),
})

export interface LinuxRegionPickerProps {
  /** Bounded preview of the portal-selected Monitor stream; stream dimensions remain authoritative. */
  readonly frame: LinuxPortalFrame | null
  /** The current portal geometry, independently checked by the parent. */
  readonly currentGeometryId: string | null
  readonly currentGeneration: number | null
  readonly onConfirm: (choice: LinuxRegionChoice) => void
  readonly onCancel: () => void
}

function directionOf(key: string): LinuxRegionDirection | null {
  return key === 'ArrowLeft' ? 'left' : key === 'ArrowRight' ? 'right'
    : key === 'ArrowUp' ? 'up' : key === 'ArrowDown' ? 'down' : null
}

function pointOnFrame(event: PointerEvent<HTMLDivElement>, frame: LinuxPortalFrame) {
  const bounds = event.currentTarget.getBoundingClientRect()
  if (bounds.width <= 0 || bounds.height <= 0) return null
  const x = ((event.clientX - bounds.left) / bounds.width) * frame.streamWidth
  const y = ((event.clientY - bounds.top) / bounds.height) * frame.streamHeight
  if (x < 0 || y < 0 || x > frame.streamWidth || y > frame.streamHeight) return null
  return { x, y }
}

export function LinuxRegionPicker({ frame, currentGeometryId, currentGeneration, onConfirm, onCancel }: LinuxRegionPickerProps) {
  const [choice, setChoice] = useState<LinuxRegionChoice | null>(null)
  const [fields, setFields] = useState<Fields>(emptyFields)
  const [fieldError, setFieldError] = useState<string | null>(null)
  const [imageSize, setImageSize] = useState<{ dataUrl: string; width: number; height: number } | null>(null)
  const drag = useRef<{ x: number; y: number } | null>(null)
  const frameKey = frame ? `${frame.geometryId}:${frame.monitorId}:${frame.generation}:${frame.streamWidth}:${frame.streamHeight}:${frame.previewWidth}:${frame.previewHeight}` : ''
  const frameIssue = frameProblem(frame)
  const changed = !!frame && (currentGeometryId !== frame.geometryId || currentGeneration !== frame.generation)
  const imageIssue = !frameIssue && !changed && imageSize && frame
    ? previewImageProblem(frame, imageSize.dataUrl, imageSize.width, imageSize.height) : null
  const ready = !!frame && !frameIssue && !changed && !imageIssue
    && imageSize?.dataUrl === frame.dataUrl && imageSize.width === frame.previewWidth && imageSize.height === frame.previewHeight
  const current = ready && choice && selectionIsCurrent(frame, choice) ? choice : null
  const issue = frameIssue || (changed ? 'The shared display changed. Choose the display again.' : null)
    || imageIssue || (!ready ? 'Waiting for the shared display picture.' : null)

  useEffect(() => {
    setChoice(null)
    setFields(emptyFields())
    setFieldError(null)
    drag.current = null
  }, [frameKey])

  const select = (rect: LinuxRegionRectangle) => {
    if (!frame || !ready || rectangleProblem(rect, frame)) return
    setChoice(choiceFor(frame, rect))
    setFields(fieldsOf(rect))
    setFieldError(null)
  }

  const use = () => {
    if (current && !fieldError) onConfirm(current)
  }

  const onStageKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (!frame || !ready) return
    if (event.key === 'Enter' && current && !fieldError) {
      event.preventDefault()
      use()
      return
    }
    const direction = directionOf(event.key)
    if (!direction) return
    event.preventDefault()
    if (!current) {
      const start = initialRectangle(frame)
      if (start) select(start)
      return
    }
    const next = event.shiftKey
      ? resizeRectangle(current.rect, frame, direction)
      : moveRectangle(current.rect, frame, direction)
    if (next) select(next)
    else setFieldError('The area cannot move beyond this display or become smaller than 32 × 32 pixels.')
  }

  const updateField = (field: keyof Fields, value: string) => {
    if (!frame || !ready) return
    const next = { ...fields, [field]: value }
    setFields(next)
    const rect = parseRectangle(next, frame)
    if (rect) {
      setChoice(choiceFor(frame, rect))
      setFieldError(null)
    } else {
      const numbers = [next.left, next.top, next.width, next.height]
      const values = numbers.every((item) => /^(0|[1-9]\d*)$/.test(item))
        ? { left: Number(next.left), top: Number(next.top), width: Number(next.width), height: Number(next.height) } : null
      setFieldError(values ? rectangleProblem(values, frame) : 'Enter whole, nonnegative pixel numbers.')
    }
  }

  return <Dialog size="lg" title="Choose an area to record" onClose={onCancel}
    closeProps={{ 'data-cut-action': 'linux-region-picker::close' }}
    data-cut-linux-region-picker data-cut-linux-region-state={current && !fieldError ? 'selected' : 'needs-area'}
    footer={<>
      <Button variant="quiet" data-cut-action="record-linux-region-cancel" onClick={onCancel}>Cancel</Button>
      <Button variant="primary" data-cut-action="record-linux-region-use" onClick={use}
        availability={current && !fieldError ? { state: 'ready' } : { state: 'not-now', rule: 'record.linux-region-needs-area', reason: fieldError || issue || 'Choose an area first.' }}>
        Use area
      </Button>
    </>}>
    {issue && <p className="rec-region__status" role="status" data-cut-linux-region-reason>{issue}</p>}
    {frame && !frameIssue && !changed && <>
      <p className="linux-region__intro">Drag on the shared display picture. The outline shows the exact area that will be saved.</p>
      <div className="rec-region__stage linux-region__stage" role="img" tabIndex={0}
        aria-label="Shared display picture. Drag to choose an area. Press an arrow key to create a 32 by 32 pixel area."
        data-cut-linux-region-stage style={{ aspectRatio: `${frame.streamWidth} / ${frame.streamHeight}` }}
        onKeyDown={onStageKeyDown}
        onPointerDown={(event) => {
          if (!ready) return
          const point = pointOnFrame(event, frame)
          if (!point) return
          drag.current = point
          setChoice(null)
          setFields(emptyFields())
          event.currentTarget.setPointerCapture(event.pointerId)
          event.currentTarget.focus()
        }}
        onPointerMove={(event) => {
          if (!drag.current || !ready) return
          const point = pointOnFrame(event, frame)
          if (!point) return
          const rect = dragRectangle(drag.current, point, frame)
          if (rect) select(rect)
        }}
        onPointerUp={(event) => {
          if (!drag.current || !ready) return
          const point = pointOnFrame(event, frame)
          const rect = point && dragRectangle(drag.current, point, frame)
          drag.current = null
          if (event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId)
          if (rect) select(rect)
          else setFieldError('Drag an area at least 32 × 32 pixels inside the shared display.')
        }}
        onPointerCancel={() => {
          drag.current = null
          setChoice(null)
          setFields(emptyFields())
          setFieldError('The area selection was interrupted. Drag again or enter its position and size.')
        }}>
        <img src={frame.dataUrl} alt="" draggable={false} className="linux-region__frame"
          onLoad={(event) => setImageSize({ dataUrl: event.currentTarget.currentSrc, width: event.currentTarget.naturalWidth, height: event.currentTarget.naturalHeight })}
          onError={(event) => setImageSize({ dataUrl: event.currentTarget.currentSrc, width: 0, height: 0 })} />
        {current && <div className="rec-region__selection" data-cut-linux-region-selection
          style={{ left: `${current.rect.left / frame.streamWidth * 100}%`, top: `${current.rect.top / frame.streamHeight * 100}%`,
            width: `${current.rect.width / frame.streamWidth * 100}%`, height: `${current.rect.height / frame.streamHeight * 100}%` }}>
          <span>{current.rect.width} × {current.rect.height}</span>
        </div>}
      </div>
      <p className="linux-region__summary" data-cut-linux-region-size data-cut-rec-region-selection-summary data-cut-rec-region-label="Shared display"
        data-cut-rec-region-width={current?.rect.width} data-cut-rec-region-height={current?.rect.height}>{current ? `${current.rect.width} × ${current.rect.height} pixels` : `${frame.streamWidth} × ${frame.streamHeight} display`}</p>
      <div className="linux-region__fields">
        {(['left', 'top', 'width', 'height'] as const).map((field) => <TextField key={field} label={field[0].toUpperCase() + field.slice(1)}
          type="text" inputMode="numeric" size="sm" value={fields[field]} data-cut-linux-region-field={field}
          availability={ready ? { state: 'ready' } : { state: 'not-now', rule: 'record.linux-region-frame', reason: issue || 'Waiting for the display picture.' }}
          invalid={!!fieldError} onChange={(event) => updateField(field, event.target.value)} />)}
      </div>
      {fieldError && <p className="linux-region__error" role="alert" data-cut-linux-region-error>{fieldError}</p>}
      <p className="rec-region__keys">Arrow keys move by 2 pixels. Shift and an arrow key resize by 2 pixels. Enter uses the area; Escape cancels.</p>
    </>}
  </Dialog>
}
