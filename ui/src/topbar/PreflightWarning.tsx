import type { PregateReport, PregateRisk } from '../lib/client'
import { openCutManual } from '../lib/manual'
import { Disclosure, FactList, List, Row } from '../ds/containers/index'
import { Badge, Button } from '../ds/controls/index'
import { Dialog } from '../ds/overlays/index'
import { ExportCheckWarningBody } from '../components/exportChecks'
import type { ExportCheckActionHandler } from '../components/exportChecks/ExportCheckList'
import { PREGATE_RISK_KINDS } from './videoPreflight'

interface PreflightWarningProps {
  report: PregateReport
  actionLabel: string
  onCancel: () => void
  onContinue: () => void
  /** Buttons of the check list rows (go to place, install tools, Check now). */
  onAction?: ExportCheckActionHandler
}

const severityBadge = (severity: PregateRisk['severity']) => {
  if (severity === 'high') return <Badge status="error">Warning</Badge>
  if (severity === 'med') return <Badge status="review">Review</Badge>
  return <Badge>Note</Badge>
}

const RISK_COPY: Record<string, { title: string; guidance: string; guide: string }> = {
  empty_tail: {
    title: 'Black ending',
    guidance: 'The timeline continues after the last picture. In the timeline, trim the ending, shorten the sound, or add picture. You can export anyway if the black ending is intentional.',
    guide: 'cut.export.preflight.black_tail',
  },
  black_or_frozen: {
    title: 'Black or frozen footage',
    guidance: 'A clip contains black or still frames. A still picture can be intentional in a screen recording. In the timeline, trim or replace unwanted footage. You can export anyway if the still picture is intentional.',
    guide: 'cut.export.preflight.dead_frames',
  },
  slideshow_risk: {
    title: 'Long holds',
    guidance: 'The main video track has very few cuts. In the timeline, add cuts or movement, or shorten shots if the long holds are not intentional.',
    guide: 'cut.export.preflight.pacing',
  },
  silent_output: {
    title: 'Silent export',
    guidance: 'The timeline appears silent. In the timeline, add sound or unmute a sound track. You can export anyway if this is meant to be silent.',
    guide: 'cut.export.preflight.silent_audio',
  },
  tiny_or_zero_clips: {
    title: 'Tiny clip',
    guidance: 'One or more clips are shorter than a single frame. In the timeline, delete or lengthen them if they should be visible.',
    guide: 'cut.export.preflight.tiny_clips',
  },
  uniform_border: {
    title: 'Black border',
    guidance: 'A source file has black bands around the picture. Select the clip in the timeline and crop it in the Inspector if you do not want the bands.',
    guide: 'cut.export.preflight.borders',
  },
}

const RESOURCE_COPY: Record<string, { title: string; guidance: string }> = {
  memory_short: { title: 'Not enough free memory', guidance: 'This export may run slowly or stop because little memory is free. Close other apps, or reduce the picture size in Export settings.' },
  out_of_memory: { title: 'Too large for this computer', guidance: 'This export is estimated to need more memory than this computer has. Reduce the picture size in Export settings, or shorten the timeline.' },
  disk_short: { title: 'Output drive almost full', guidance: 'The export may run out of space. Free space on the drive containing the export folder, or choose another folder in Export settings.' },
  not_enough_space: { title: 'Not enough free space', guidance: 'The export is estimated to need more space than is available. Free space on the drive containing the export folder, or choose another folder in Export settings.' },
}

const riskCopyFor = (risk: PregateRisk, incomplete = false) => {
  if (risk.kind === 'checks_unavailable') return {
    title: 'Export checks could not run',
    guidance: risk.detail || 'Picture and sound were not checked because no check results were returned. Review the timeline and check the captions tools in Settings > AI & transcription.',
    guide: 'cut.export.preflight',
  }
  if (risk.kind === 'silent_output' && incomplete) return {
    title: 'Sound not fully checked',
    guidance: 'Sound was not checked for every file because some files have no saved analysis results. Listen to the timeline and check that the sound tracks are not muted before exporting.',
    guide: 'cut.export.preflight.silent_audio',
  }
  return RISK_COPY[risk.kind] ?? {
    ...(RESOURCE_COPY[risk.kind] ?? {
      title: 'Export warning',
      guidance: 'This check could not be explained. Review the picture and sound in the timeline before exporting; see Guide for export checks.',
    }),
    guide: 'cut.export.preflight',
  }
}

// Resource warnings currently carry their measurements in the sentence only.
// Keep those amounts without repeating command names or processing terms.
const resourceMeasurements = (risk: PregateRisk) => {
  if (!RESOURCE_COPY[risk.kind]) return ''
  const amounts = risk.detail?.match(/\d+(?:\.\d+)? GB/g) ?? []
  if (amounts.length < 2) return ''
  const memory = risk.kind === 'memory_short' || risk.kind === 'out_of_memory'
  return ` Estimated ${memory ? 'memory' : 'space'} needed: ${amounts[0]}. ${risk.kind === 'out_of_memory' ? 'Computer memory' : 'Available'}: ${amounts[1]}.${amounts[2] ? ` ${memory ? 'Memory including extra space on disk' : 'Space to free'}: ${amounts[2]}.` : ''}`
}

const formatRange = (risk: PregateRisk) => {
  const range = risk.range_ms
  if (!range) return ''
  const start = Math.max(0, Math.round(range[0] / 100) / 10)
  const end = Math.max(start, Math.round(range[1] / 100) / 10)
  return ` (${start}s-${end}s)`
}

/** What the warning says and asks, without the dialog around it: unit tests draw this directly (the dialog is
 * drawn in the layer root and has no server markup). */
export function PreflightWarningContent(props: PreflightWarningProps) {
  const { report, actionLabel, onCancel, onContinue, onAction } = props
  const checks = report.export_checks
  const risks = (report.risks ?? []).filter((risk) => !checks || !PREGATE_RISK_KINDS.has(risk.kind))
  const uninstrumented = checks ? [] : report.uninstrumented_assets ?? []
  const continueLabel = actionLabel === 'rendering queued deliveries' ? 'Queue anyway' : 'Export anyway'
  const warnings = risks.map((risk, index) => {
    const { title, guidance, guide } = riskCopyFor(risk, uninstrumented.length > 0)
    return { risk, key: `${risk.kind}-${index}`, title: title + formatRange(risk), guidance, guide }
  })
  const guideFeature = warnings[0]?.guide ?? 'cut.export.preflight'
  const summary = `Review these warnings and checks that could not be completed before ${actionLabel}. You can cancel to make changes or choose to continue anyway.`
  return (
    <>
      <div className="tb-pregate-body" data-cut-pregate-blocked="false">
        {checks ? null : <p>{summary}</p>}
        {checks && <ExportCheckWarningBody checks={checks} onAction={onAction} />}
        {(warnings.length > 0 || uninstrumented.length > 0) && (
          <List label="Export warnings" roving={false}>
            {warnings.map(({ key, risk, title, guidance }) => (
              <Row
                key={key}
                data-cut-pregate-risk
                data-cut-pregate-risk-kind={risk.kind}
                data-severity={risk.severity}
                leading={severityBadge(risk.severity)}
                primary={<span className="tb-pregate-title">{title}</span>}
              >
                <span className="tb-pregate-guidance">{guidance}</span>
              </Row>
            ))}
            {uninstrumented.length > 0 && (
              <Row data-cut-pregate-risk data-severity="low" leading={severityBadge('low')} primary={<span className="tb-pregate-title">Files not checked</span>}>
                <span className="tb-pregate-guidance">Black or frozen picture, sound levels and black borders were not checked for {uninstrumented.length} file{uninstrumented.length === 1 ? '' : 's'} because there are no saved analysis results. Review these files in the timeline before exporting. If analysis is unavailable, check the captions tools in Settings &gt; AI &amp; transcription.</span>
              </Row>
            )}
          </List>
        )}
        <Disclosure
          title="Details"
          variant="details"
          keepMounted
          data-cut-pregate-details-toggle
          containerProps={{ 'data-cut-pregate-details': '' }}
        >
          <FactList items={[
            { label: 'Files with saved analysis', value: report.perception_assets ?? 0 },
            { label: 'Files not checked', value: (report.uninstrumented_assets ?? []).length },
          ]} />
          {warnings.length > 0 && (
            <List label="Check details" roving={false}>
              {warnings.map(({ key, risk, title, guidance }) => (
                <Row key={key} primary={<span className="tb-pregate-title">{title}</span>}>
                  <span className="tb-pregate-guidance">{guidance}{resourceMeasurements(risk)}</span>
                </Row>
              ))}
            </List>
          )}
        </Disclosure>
      </div>
      <div className="tb-pregate-actions">
        <>
          <Button variant="quiet" data-cut-pregate-cancel onClick={onCancel}>Cancel</Button>
          <Button
            data-cut-pregate-guide
            data-cut-pregate-guide-feature={guideFeature}
            onClick={() => {
              if (guideFeature === 'cut.export.preflight') openCutManual('cut.export.preflight')
              else openCutManual(guideFeature)
            }}
          >
            Guide
          </Button>
          <Button variant="primary" data-cut-pregate-continue tooltip={continueLabel} onClick={onContinue}>
            {continueLabel}
          </Button>
        </>
      </div>
    </>
  )
}

export default function PreflightWarning(props: PreflightWarningProps) {
  return (
    <Dialog
      title="Review before export"
      size="lg"
      className="tb-pregate"
      data-cut-pregate-warning
      aria-label="Export checks"
      closeLabel="Close export checks"
      closeProps={{ 'data-cut-pregate-close': '' }}
      onClose={() => props.onCancel()}
    >
      <PreflightWarningContent {...props} />
    </Dialog>
  )
}
