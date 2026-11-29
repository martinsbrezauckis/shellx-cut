import { displayMediaPath } from '../../lib/mediaPath'
import { folderTail } from '../../lib/exportDestination'
import { useOutputFolderStatus } from '../../lib/useOutputFolder'
import { cardLabel, type DoctorReport } from '../../lib/doctor'
import { Badge, Button } from '../../ds/controls'
import { List, Row } from '../../ds/containers'
import type { SettingsCategoryId } from './settingsModel'

interface SettingsOverviewProps {
  report: DoctorReport | null
  scanFailed?: boolean
  onRescan?: () => void
  onNavigate: (category: SettingsCategoryId) => void
  onOpenRecording: () => void
}

function statusFor(report: DoctorReport | null, ids: string[]) {
  const cards = report?.cards.filter((card) => ids.includes(card.id)) ?? []
  if (!report || cards.length === 0) return { tone: 'unknown', label: 'Checking…' }
  const missing = cards.find((card) => card.status === 'missing')
  if (missing) return { tone: 'missing', label: `${cardLabel(missing).title} needs setup` }
  if (cards.some((card) => card.status === 'degraded' || card.status === 'unknown')) {
    return { tone: 'degraded', label: 'Needs attention' }
  }
  return { tone: 'ok', label: 'Ready' }
}

const TONE_BADGE: Record<string, 'success' | 'review' | 'error' | 'neutral'> = { ok: 'success', degraded: 'review', missing: 'error', unknown: 'neutral' }

export default function SettingsOverview({ report, scanFailed = false, onRescan, onNavigate, onOpenRecording }: SettingsOverviewProps) {
  const outputFolder = useOutputFolderStatus()
  const outputDir = outputFolder?.dir ?? null
  // Keep the overview focused on required capabilities. Optional accelerators
  // and matte tooling remain visible in their detailed categories without
  // making a healthy first-run setup look broken.
  const video = statusFor(report, ['ffmpeg', 'ffprobe'])
  const ai = statusFor(report, ['perception'])
  const apiReady = Boolean(report?.addr)

  const rows = [
    {
      id: 'video',
      label: 'Video editing',
      detail: video.label,
      tone: video.tone,
      action: 'Review video setup',
      run: () => onNavigate('video-performance'),
    },
    {
      id: 'destination',
      label: 'Default save folder',
      detail: outputDir ? `${folderTail(displayMediaPath(outputDir))}${outputFolder && !outputFolder.usable ? ' (not usable: ' + (outputFolder.problem ?? 'Cut cannot write there') + ')' : ''}` : 'Each project’s exports folder',
      tone: 'ok',
      action: 'Change folder',
      run: () => onNavigate('general'),
    },
    {
      id: 'ai',
      label: 'AI & transcription',
      detail: ai.label,
      tone: ai.tone,
      action: 'Review AI setup',
      run: () => onNavigate('ai-transcription'),
    },
    {
      id: 'recording',
      label: 'Recording',
      detail: 'Check sources and permissions in the Record workspace',
      tone: 'unknown',
      action: 'Open Record workspace',
      run: onOpenRecording,
    },
    {
      id: 'agent',
      label: 'Local agent control',
      detail: apiReady ? 'Debug API running · MCP available' : 'Waiting for the local engine',
      tone: apiReady ? 'ok' : 'unknown',
      action: 'View agent control',
      run: () => onNavigate('agent-control'),
    },
  ]

  return (
    <section className="settings-section" aria-labelledby="settings-overview-title" data-cut-settings-overview>
      <div className="settings-section-head">
        <p className="settings-eyebrow">At a glance</p>
        <h3 id="settings-overview-title">Your editing setup</h3>
        <p>Start with the item that needs attention. Advanced details stay inside each destination.</p>
      </div>
      {scanFailed && !report && (
        <div className="settings-scan-failed" role="status" data-cut-env-scan-failed>
          <span>The machine check did not finish.</span>
          <Button data-cut-settings-scan-retry data-cut-env-scan-retry onClick={onRescan}>Re-scan</Button>
        </div>
      )}
      <List label="Setup at a glance" selection="none" className="settings-overview-list">
        {rows.map((row) => (
          <Row
            key={row.id}
            as="li"
            role="group"
            rowKey={row.id}
            aria-label={row.label}
            data-cut-settings-overview-row={row.id}
            leading={<Badge status={TONE_BADGE[row.tone] ?? 'neutral'} dot size="sm" aria-hidden="true" className={`settings-status settings-status--${row.tone}`} />}
            primary={row.label}
            secondary={row.detail}
            actions={<Button data-cut-settings-overview-action={row.id} onClick={row.run}>{row.action}</Button>}
          />
        ))}
      </List>
    </section>
  )
}
