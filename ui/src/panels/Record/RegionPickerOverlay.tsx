import React, { useEffect, useMemo, useRef, useState, type KeyboardEvent, type PointerEvent } from 'react'
import { Button } from '../../ds/controls'
import { Dialog } from '../../ds/overlays'
import { Select } from '../../ds/inputs'
import { useControl } from '../../lib/availability'
import './regionPicker.css'
import {
  fitRegionToDisplay,
  nudgeRegion,
  regionPreviewStyle,
  type RegionPickerCapability,
  type RegionPickerDisplay,
  type RegionRect,
} from './regionPickerModel'

// The retained source-contract renderer compiles TSX with the classic factory;
// Vite's automatic runtime still tree-shakes this binding from the product build.
void React

interface Point { x: number; y: number }

export interface RegionPickerOverlayProps {
  readonly capability: Extract<RegionPickerCapability, { availability: 'available' }>
  readonly onCancel: () => void
  /** Whether this system offers Window recording; the sentence for "no display" names only what is offered. Default: it does. */
  readonly windowOffered?: boolean
  /** A later native bridge must convert this UI-local choice to an opaque one-use ticket. */
  readonly onConfirm: (selection: { displayUiId: string; rect: RegionRect }) => void
}

function displayById(displays: readonly RegionPickerDisplay[], uiId: string): RegionPickerDisplay | null {
  return displays.find((display) => display.uiId === uiId) ?? null
}

function stagePoint(event: PointerEvent<HTMLDivElement>, display: RegionPickerDisplay): Point {
  const bounds = event.currentTarget.getBoundingClientRect()
  const x = Math.min(display.width, Math.max(0, ((event.clientX - bounds.left) / bounds.width) * display.width))
  const y = Math.min(display.height, Math.max(0, ((event.clientY - bounds.top) / bounds.height) * display.height))
  return { x, y }
}

function dragRegion(start: Point, end: Point, display: RegionPickerDisplay): RegionRect | null {
  return fitRegionToDisplay({
    x: Math.min(start.x, end.x),
    y: Math.min(start.y, end.y),
    width: Math.abs(end.x - start.x),
    height: Math.abs(end.y - start.y),
  }, display)
}

export function RegionPickerOverlay({ capability, onCancel, onConfirm, windowOffered = true }: RegionPickerOverlayProps) {
  const [displayUiId, setDisplayUiId] = useState(capability.displays[0]?.uiId ?? '')
  const [selection, setSelection] = useState<RegionRect | null>(null)
  const dragStartRef = useRef<Point | null>(null)
  const display = useMemo(() => displayById(capability.displays, displayUiId), [capability.displays, displayUiId])
  const lastRegion = capability.lastRegion
  const use = useControl('record-region-use', { 'record.region-no-selection': !selection || !display })
  const suggestion = lastRegion && lastRegion.displayUiId === displayUiId ? lastRegion.rect : null

  useEffect(() => {
    if (displayById(capability.displays, displayUiId)) return
    setDisplayUiId(capability.displays[0]?.uiId ?? '')
    setSelection(null)
  }, [capability.displays, displayUiId])

  const useSuggestion = () => {
    if (!display || !suggestion) return
    setSelection(fitRegionToDisplay(suggestion, display))
  }

  const onRegionKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.defaultPrevented) return
    if (event.key === 'Enter') {
      if (!selection || !display) return
      event.preventDefault()
      onConfirm({ displayUiId: display.uiId, rect: selection })
      return
    }
    const direction = event.key === 'ArrowLeft' ? 'left'
      : event.key === 'ArrowRight' ? 'right'
        : event.key === 'ArrowUp' ? 'up'
          : event.key === 'ArrowDown' ? 'down' : null
    if (!direction || !selection || !display) return
    event.preventDefault()
    setSelection(nudgeRegion(selection, display, direction, event.shiftKey))
  }

  return (
    <Dialog
      size="lg"
      className="rec-region"
      title="Choose the part of one display to record"
      description={undefined}
      data-cut-rec-region-picker
      data-cut-rec-region-state={selection ? 'selected' : 'no-selection'}
      aria-describedby="cut-region-picker-help"
      onClose={onCancel}
      closeProps={{ 'data-cut-action': 'record-region-cancel' }}
      onKeyDown={onRegionKeyDown}
      footer={(
        <>
          <Button variant="quiet" data-cut-action="record-region-cancel-footer" onClick={onCancel}>Cancel</Button>
          <Button
            variant="primary"
            data-cut-action="record-region-use"
            availability={use}
            onClick={() => {
              if (selection && display) onConfirm({ displayUiId: display.uiId, rect: selection })
            }}
          >
            Use this region
          </Button>
        </>
      )}
    >
      {capability.displays.length === 0 || !display ? (
        <p className="rec-region__status" data-cut-rec-region-no-display role="status">
          {windowOffered ? 'No display is available right now. Choose Display or Window instead.' : 'No display is available right now. Choose Display instead.'}
        </p>
      ) : (
        <>
          <div className="rec-region__display">
            <Select
              label="Display"
              size="sm"
              value={displayUiId}
              options={capability.displays.map((candidate) => ({ value: candidate.uiId, label: `${candidate.label} — ${candidate.width} × ${candidate.height}` }))}
              data-cut-rec-region-display
              onChange={(value) => {
                setDisplayUiId(value)
                setSelection(null)
              }}
            />
          </div>

          <div
            className="rec-region__stage"
            data-cut-rec-region-stage
            data-cut-rec-region-display-name={display.label}
            style={{ aspectRatio: `${display.width} / ${display.height}` }}
            onPointerDown={(event) => {
              const point = stagePoint(event, display)
              dragStartRef.current = point
              event.currentTarget.setPointerCapture(event.pointerId)
            }}
            onPointerMove={(event) => {
              const start = dragStartRef.current
              if (!start) return
              setSelection(dragRegion(start, stagePoint(event, display), display))
            }}
            onPointerUp={(event) => {
              dragStartRef.current = null
              event.currentTarget.releasePointerCapture(event.pointerId)
            }}
            onPointerCancel={() => { dragStartRef.current = null }}
          >
            <div className="rec-region__display-label" data-cut-rec-region-display-facts>
              <strong>{display.label}</strong>
              <span>{display.width} × {display.height}</span>
            </div>
            <div className="rec-region__canvas-hint" aria-hidden="true">Drag to choose an area</div>
            {selection && (
              <div className="rec-region__selection" data-cut-rec-region-selection style={regionPreviewStyle(selection, display)}>
                <span>{selection.width} × {selection.height}</span>
              </div>
            )}
          </div>

          <div className="rec-region__guidance" id="cut-region-picker-help">
            {selection ? (
              <p data-cut-rec-region-selection-summary>
                {display.label}, {selection.width} × {selection.height}. This selection stays on this display.
              </p>
            ) : (
              <p data-cut-rec-region-no-selection>Drag over the preview to choose what to record.</p>
            )}
            {suggestion && (
              <Button variant="quiet" size="sm" data-cut-action="record-region-use-last" onClick={useSuggestion}>
                Use last region as a starting point
              </Button>
            )}
            <p className="rec-region__keys">Arrow keys move the selection. Hold Shift to move farther. Enter uses it; Escape cancels.</p>
          </div>
        </>
      )}
    </Dialog>
  )
}
