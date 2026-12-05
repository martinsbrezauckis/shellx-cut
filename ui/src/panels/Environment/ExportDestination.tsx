import { displayMediaPath } from '../../lib/mediaPath'
import { useEffect, useState } from 'react'
import { applyExportOutputDirResult, refreshOutputFolder } from '../../lib/exportDestination'
import { useOutputFolderStatus } from '../../lib/useOutputFolder'
import { isTauri, pickFolder, revealExportFolder } from '../../lib/tauri'
import { Availability, availabilitySentence, useAvailability, useControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { Card } from '../../ds/containers'
import { Notice } from '../../ds/feedback'
import { exportClearConditions } from './settingsConditions'
import { writeClipboardText } from '../../lib/clipboard'

export default function ExportDestination() {
  // The engine holds the destination; this panel only shows it and changes it.
  const chooser = useAvailability('shell.desktop')
  const status = useOutputFolderStatus()
  const dir = status?.dir ?? null
  const resolvedDir = status?.resolved_dir ?? null
  const [note, setNote] = useState('')
  const [opening, setOpening] = useState(false)
  const clearAnswer = useControl('export-default-clear', exportClearConditions({ loaded: status !== null, hasFolder: Boolean(dir) }))
  const openAnswer = useControl('export-folder-open', { 'settings.export-folder-unavailable': !resolvedDir })
  const copyAnswer = useControl('export-folder-copy', { 'settings.export-folder-unavailable': !resolvedDir })

  useEffect(() => { void refreshOutputFolder() }, [])

  const choose = async () => {
    setNote('')
    if (chooser.state === 'absent') {
      setNote(availabilitySentence('shell.desktop'))
      return
    }
    const picked = await pickFolder()
    if (!picked) return
    const result = await applyExportOutputDirResult(picked)
    if (result.ok) {
      await refreshOutputFolder()
      setNote('Default export folder updated.')
    } else {
      setNote(result.message)
    }
  }

  const clear = async () => {
    const result = await applyExportOutputDirResult(null)
    if (result.ok) {
      await refreshOutputFolder()
      setNote('Using each project exports folder.')
    } else {
      setNote(result.message)
    }
  }

  const openFolder = async () => {
    setNote('')
    setOpening(true)
    try {
      const reply = await revealExportFolder()
      setNote(reply.message)
    } finally { setOpening(false) }
  }

  const copyFolder = async () => {
    setNote('')
    if (!resolvedDir) { setNote('Open a project to see its export folder.'); return }
    try {
      await writeClipboardText(resolvedDir)
      setNote('Export folder path copied.')
    } catch { setNote('Could not copy the path. Select the path above and copy it instead.') }
  }

  return (
    <Card
      as="article"
      className="env-export-destination"
      data-cut-export-default-folder
      data-cut-output-dir={dir ?? ''}
      title={<span data-cut-export-default-heading>Default save folder</span>}
    >
      <p className="env-export-role">Exports and recordings use this by default. Save As can override one file.</p>
      <code className="env-export-path" data-cut-export-resolved-path>{resolvedDir ? displayMediaPath(resolvedDir) : 'Open a project to see its exports folder'}</code>
      <div className="env-export-actions">
        <Button
          data-cut-action="export-default-clear" data-cut-export-default-clear
          availability={clearAnswer}
          onClick={() => void clear()}
        >
          Clear
        </Button>
        <Availability rule="shell.desktop" replacement={<p data-cut-export-default-desktop-only>Choosing a folder needs the desktop app.</p>}>
          <Button data-cut-action="settings-export-folder" data-cut-export-default-pick onClick={() => void choose()}>
            Choose export folder
          </Button>
        </Availability>
        {isTauri() ? (
          <Button data-cut-action="export-folder-open" data-cut-export-folder-open availability={openAnswer} busy={opening} onClick={() => void openFolder()}>
            Open folder
          </Button>
        ) : (
          <Button data-cut-action="export-folder-copy" data-cut-export-folder-copy availability={copyAnswer} onClick={() => void copyFolder()}>
            Copy path
          </Button>
        )}
      </div>
      {status && !status.usable && (
        <Notice tone="warning" form="inline" data-cut-export-default-problem>
          {status.problem} {status.suggested_action}
        </Notice>
      )}
      {note && <p className="env-export-note" data-cut-export-default-note role="status">{note}</p>}
    </Card>
  )
}
