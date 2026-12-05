import React, { useState } from 'react'
import {
  type RecordingSourceKind,
} from './regionPickerModel'
import type { RecordingRegionCapability } from './recordingRegionSelection'
import { useControl } from '../../lib/availability'
import { Button, Segmented } from '../../ds/controls'
import { Select } from '../../ds/inputs'
import { Notice } from '../../ds/feedback'
import { displayEntries, windowEntries, windowFullLabel } from './recordingSourceList'
import { configLockConditions, type RecordLock } from './recordLock'

// See RegionPickerOverlay: the source-contract renderer needs the classic JSX
// factory binding although the product build uses the automatic runtime.
void React

export interface MonitorInfo {
  id?: string
  index: number
  name: string
  width: number
  height: number
  primary: boolean
}

export interface WindowInfo {
  id: string
  title: string
  app: string
}

interface RecordingSourceControlProps {
  readonly sourceKind: RecordingSourceKind
  readonly monitors: readonly MonitorInfo[]
  readonly monitorIdx: number | null
  readonly windows: readonly WindowInfo[]
  readonly windowTargetId: string | null
  readonly selectedWindowMissing: boolean
  readonly portalChoiceKind?: 'display' | 'window' | null
  /** Why the source cannot change now (starting, recording, saving); null: it can. */
  readonly lock: RecordLock | null
  /** Pause and resume is on: it records one exact display, so a window source waits. */
  readonly pauseOn?: boolean
  /** Reads the sources again without the full capture check (a click on a kind or the list). */
  readonly onRefreshStatus?: () => void
  readonly allowWindow?: boolean
  readonly windowCaptureSupported?: boolean
  readonly regionCapability: RecordingRegionCapability
  readonly onRefresh: () => void | Promise<unknown>
  readonly onSourceKindChange: (source: RecordingSourceKind) => void
  readonly onMonitorChange: (index: number) => void
  readonly onWindowChange: (id: string | null) => void
}

function displayValue(monitors: readonly MonitorInfo[], monitorIdx: number | null): string {
  return `mon:${monitorIdx ?? (monitors.find((monitor) => monitor.primary)?.index ?? monitors[0]?.index ?? 1)}`
}

export function RecordingSourceControl({
  sourceKind,
  monitors,
  monitorIdx,
  windows,
  windowTargetId,
  selectedWindowMissing,
  portalChoiceKind = null,
  lock,
  pauseOn = false,
  onRefreshStatus,
  allowWindow = true,
  windowCaptureSupported = true,
  regionCapability,
  onRefresh,
  onSourceKindChange,
  onMonitorChange,
  onWindowChange,
}: RecordingSourceControlProps) {
  const [refreshing, setRefreshing] = useState(false)
  const [refreshError, setRefreshError] = useState<string | null>(null)
  const lockConditions = configLockConditions(lock)
  const refreshAnswer = useControl('record-source-refresh', lockConditions)
  const displayAnswer = useControl('record-source-display', lockConditions)
  const windowAnswer = useControl('record-source-window', { ...lockConditions, 'record.window-pause': pauseOn })
  const regionAnswer = useControl('record-source-region', { ...lockConditions, 'record.region-unsupported': !regionCapability.available })
  const listAnswer = useControl('rec-source', lockConditions)
  const refresh = async (): Promise<boolean> => {
    if (lock !== null || refreshing) return false
    setRefreshing(true)
    setRefreshError(null)
    try {
      const refreshed = await onRefresh()
      if (refreshed === false) {
        setRefreshError('Could not refresh sources. Try again.')
        return false
      }
      return true
    }
    catch {
      setRefreshError('Could not refresh sources. Try again.')
      return false
    }
    finally { setRefreshing(false) }
  }
  const selectedWindow = windowTargetId ? windows.find((window) => window.id === windowTargetId) : undefined
  const visibleSourceKind = sourceKind === 'window' && !windowCaptureSupported ? 'display' : sourceKind
  const selectionValue = visibleSourceKind === 'window' && !selectedWindowMissing && windowTargetId
    ? `win:${windowTargetId}`
    : visibleSourceKind === 'window' ? '' : displayValue(monitors, monitorIdx)
  const sourceKinds = !allowWindow
    ? (['display', 'region'] as const)
    : (['display', 'window', 'region'] as const)

  return (
    <div className="rec__source-control" data-cut-rec-source-kind={visibleSourceKind}>
      <Segmented
        className="rec__source-kinds"
        label="Recording source type"
        mode="toggle"
        value={visibleSourceKind}
        onChange={(kind) => {
          if (onRefreshStatus) onRefreshStatus(); else void refresh()
          onSourceKindChange(kind as RecordingSourceKind)
        }}
        options={sourceKinds.map((kind) => kind === 'display'
          ? { value: kind, label: 'Display', availability: displayAnswer, props: { 'data-cut-action': 'record-source-display', 'data-cut-rec-source-kind-button': kind } }
          : kind === 'window'
            ? { value: kind, label: 'Window', availability: windowAnswer, props: { 'data-cut-action': 'record-source-window', 'data-cut-rec-source-kind-button': kind } }
            : { value: kind, label: 'Region', availability: regionAnswer, props: { 'data-cut-action': 'record-source-region', 'data-cut-rec-source-kind-button': kind } })}
      />
      <Button
        variant="quiet"
        size="sm"
        data-cut-action="record-source-refresh"
        availability={refreshAnswer}
        busy={refreshing}
        tooltip={allowWindow ? 'Refresh the available displays and application windows' : 'Refresh the available displays'}
        onClick={() => { void refresh() }}
      >
        {refreshing ? 'Refreshing…' : 'Refresh sources'}
      </Button>
      {refreshError && <Notice tone="error" className="rec__source-note" data-cut-rec-source-refresh-error>{refreshError}</Notice>}
      {!regionCapability.available && <span className="rec__source-note" data-cut-rec-region-unavailable>{regionCapability.reason}</span>}

      {portalChoiceKind ? (
        <Notice tone="neutral" live="off" className="rec__source-note" data-cut-rec-paused-portal-source>
          Shared {portalChoiceKind} selected for the part after Resume.
        </Notice>
      ) : visibleSourceKind === 'region' ? (
        <span className="rec__source-note" data-cut-rec-region-ready>Choose a fixed area on one display.</span>
      ) : (
        <>
          <Select
            className="rec__source-list"
            data-cut-rec-source={visibleSourceKind}
            data-cut-rec-monitor={visibleSourceKind === 'window' ? '' : String(monitorIdx ?? '')}
            data-cut-rec-window={visibleSourceKind === 'window' ? (windowTargetId ?? '') : ''}
            availability={listAnswer}
            invalid={visibleSourceKind === 'window' && selectedWindowMissing}
            // Opening the list reads the sources again, as a press on the old native list did.
            onOpenChange={(open) => { if (open) { if (onRefreshStatus) onRefreshStatus(); else void refresh() } }}
            value={selectionValue}
            placeholder="Choose a display"
            title={selectedWindow ? windowFullLabel(selectedWindow) : undefined}
            options={visibleSourceKind === 'display' ? displayEntries(monitors) : windowEntries(windows)}
            onChange={(value) => {
              if (value.startsWith('win:')) {
                onSourceKindChange('window')
                onWindowChange(value.slice(4))
              } else if (value.startsWith('mon:')) {
                onSourceKindChange('display')
                onMonitorChange(Number(value.slice(4)))
              } else {
                onSourceKindChange('window')
                onWindowChange(null)
              }
            }}
            aria-label={visibleSourceKind === 'display'
              ? 'Choose a display to record'
              : 'Choose an application window to record'}
          />

          {visibleSourceKind === 'window' && !windowTargetId && !selectedWindowMissing && (
            <Notice tone="neutral" live="off" className="rec__source-note" data-cut-rec-window-no-selection>
              Choose the app window to record. If it just opened, refresh sources.
            </Notice>
          )}
          {visibleSourceKind === 'window' && selectedWindowMissing && (
            <Notice tone="warning" live="off" className="rec__source-note" data-cut-rec-window-missing>
              The selected window closed or changed identity. Choose another source before recording.
            </Notice>
          )}
          {visibleSourceKind === 'display' && monitors.length < 2 && allowWindow && windows.length < 1 && (
            <Notice tone="neutral" live="off" className="rec__source-note" data-cut-rec-source-note>
              Choose a display or window here when one is listed. Otherwise, choose what to share in the system picker when you start.
            </Notice>
          )}
          {visibleSourceKind === 'display' && monitors.length < 1 && !allowWindow && (
            <Notice tone="neutral" live="off" className="rec__source-note" data-cut-rec-source-note>
              Choose what to share in the system picker when you start.
            </Notice>
          )}
        </>
      )}
    </div>
  )
}
