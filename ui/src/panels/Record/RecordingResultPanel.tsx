import { Availability, useAvailability, useControl } from '../../lib/availability'
import { Badge, Button, Segmented } from '../../ds/controls'
import { Card, Disclosure, FactList } from '../../ds/containers'
import { Notice } from '../../ds/feedback'
import { RecordingInputHookWarning } from './RecordingInputHookWarning'
import { UNOBSERVED_INPUT_HOOK, type RecordingInputHook } from './recordingInputHook'
import { cursorCorrelationLabel, type CursorCorrelation, type StudioRawStreams } from './studioTypes'
import { RECORDING_EXPORT_FAILURE_NOTICE, recordingNotice } from './recordingUiModel'
import { recordingResultTitle } from './recordingResultTitle'
import type { RecordingQualityResolution } from './recordingQuality'
import './recordingResultPanel.css'

interface RecordingResultPanelProps {
  outcome: 'saved' | 'processing' | 'partial' | 'recovery'
  raw: boolean
  message: string
  duration: string | null
  shorterScreenDuration?: string | null
  rawSaved: boolean
  polishedClipSaved: boolean
  standaloneSaved: boolean
  hasMic: boolean
  hasSystem: boolean
  streams: StudioRawStreams | null
  inputHook?: RecordingInputHook
  cursorCorrelation: CursorCorrelation | null
  cadence: string
  quality: RecordingQualityResolution | null
  hotkeyScope: string
  exportFormat: 'mp4' | 'gif'
  exportRunning: boolean
  exportCancelable: boolean
  exportBlocked?: 'project' | 'delivery' | null
  rawCopyRunning: boolean
  rawCopyCancelable: boolean
  exportNote: string
  rawCopyNote: string
  recoveryAction: 'retry_stop' | 'check_status' | null
  onFormat: (format: 'mp4' | 'gif') => void
  onExport: () => void
  onCancelExport: () => void
  onSaveRawCopy: () => void
  onCancelRawCopy: () => void
  onAddRawToTimeline: () => void
  onOpenEdit?: () => void
  onNewRecording: () => void
  onOpenOutputSettings?: () => void
  onRecovery: () => void
}

/** Post-Stop facts and actions. Paths stay in the native owner, not ordinary DOM. */
export function RecordingResultPanel({
  outcome, raw, message, duration, shorterScreenDuration, rawSaved, polishedClipSaved, standaloneSaved, hasMic, hasSystem,
  streams, inputHook = UNOBSERVED_INPUT_HOOK, cursorCorrelation, cadence, quality, hotkeyScope, exportFormat, exportRunning,
  rawCopyRunning, rawCopyCancelable, exportCancelable, exportBlocked, exportNote, rawCopyNote, recoveryAction, onFormat, onExport,
  onCancelExport, onSaveRawCopy, onCancelRawCopy, onAddRawToTimeline,
  onOpenEdit, onNewRecording, onOpenOutputSettings, onRecovery,
}: RecordingResultPanelProps) {
  const chooser = useAvailability('shell.desktop')
  const formatAnswer = useControl('record-export-format', { 'record.export-running': exportRunning })
  const exportAnswer = useControl('record-export', {
    'record.export-other-project': exportBlocked === 'project',
    'record.export-running': exportBlocked === 'delivery',
  })
  const newTakeAnswer = useControl('record-new-take', { 'record.exit-finalizing': outcome === 'processing' })
  const saved = outcome === 'saved'
  const title = recordingResultTitle(outcome, raw, standaloneSaved)
  const streamNames = streams
    ? [streams.screen && 'Screen', streams.camera && 'Camera', streams.mic && 'Microphone',
      streams.system && 'Computer sound', streams.studio_events && 'Studio changes'].filter(Boolean).join(' · ')
    : 'Stream details unavailable'

  return (
    <section className="rec-result" data-cut-rec-result={outcome} role="status" aria-busy={outcome === 'processing'}>
      <Notice tone={saved ? 'success' : outcome === 'processing' ? 'running' : 'warning'} live="off">
        <strong role="heading" aria-level={2}>{title}</strong>
        <br />{recordingNotice(message)}
      </Notice>
      <RecordingInputHookWarning input={inputHook} saved={rawSaved} />
      <Card
        title={<span data-cut-rec-result-duration>
          Recorded video · {duration === null ? 'length unavailable' : `about ${duration}`}
          {shorterScreenDuration && ` · Screen part about ${shorterScreenDuration}`}
        </span>}
        badge={quality && <Badge data-cut-rec-result-dimensions>Video · {quality.width} × {quality.height}</Badge>}
      >
        <FactList aria-label="Recording result" items={[
          { label: 'Raw MP4', value: rawSaved ? 'saved in the default export folder' : 'not confirmed saved' },
          { label: 'Current project', value: polishedClipSaved ? 'polished editable clip added' : standaloneSaved ? 'unchanged' : raw ? 'unchanged until Add to timeline' : 'clip not confirmed' },
          ...(standaloneSaved ? [{ label: 'Polished MP4', value: 'saved in the default export folder' }] : []),
        ]} />
      </Card>

      {outcome === 'recovery' && recoveryAction === 'retry_stop' && (
        <Button data-cut-action="record-retry-stop" onClick={onRecovery}>Retry Stop for this capture</Button>
      )}
      {outcome === 'recovery' && recoveryAction !== 'retry_stop' && (
        <Button data-cut-action="record-check-capture-status" onClick={onRecovery}>Check capture status</Button>
      )}

      {rawSaved && (
        <Card data-cut-rec-export title={<span role="heading" aria-level={2}>Export</span>}>
          <div className="rec-result__export">
            <p>{chooser.state === 'absent'
              ? 'The recording is saved in the default export folder. Use its file there, or add it to the timeline to edit and export it.'
              : raw
              ? 'The unchanged MP4 is already saved. Add it to the timeline or save a copy elsewhere.'
              : standaloneSaved
                ? 'The original and polished MP4 files are saved in the default export folder.'
              : polishedClipSaved
                ? 'The original MP4 is saved. Export the polished clip when it is ready, or save a copy of the original.'
                : 'The original MP4 is saved. The polished clip is not confirmed; you can save a copy of the original.'}</p>
            <div className="rec-result__actions">
              {raw && <Button data-cut-action="record-add-raw" onClick={onAddRawToTimeline}>Add to timeline</Button>}
              {!raw && polishedClipSaved && (
                <>
                  <Segmented
                    label="Export format"
                    size="sm"
                    mode="toggle"
                    value={exportFormat}
                    onChange={(format) => onFormat(format as 'mp4' | 'gif')}
                    options={(['mp4', 'gif'] as const).map((format) => ({
                      value: format, label: format.toUpperCase(), availability: formatAnswer,
                      props: { 'data-cut-action': 'record-export-format', 'data-cut-rec-export-fmt': format },
                    }))}
                  />
                  <Button data-cut-action="record-export" availability={exportAnswer} busy={exportRunning} onClick={onExport}>Export as recorded</Button>
                  {exportCancelable && <Button data-cut-action="record-export-cancel" onClick={onCancelExport}>Cancel export</Button>}
                </>
              )}
              {rawCopyCancelable && <Button data-cut-action="record-copy-cancel" onClick={onCancelRawCopy}>Cancel copy</Button>}
              {onOpenOutputSettings && <Button data-cut-action="record-output-settings" onClick={onOpenOutputSettings}>Export folder settings</Button>}
              <Availability rule="shell.desktop">
              {raw ? (
                <Button data-cut-action="record-save-copy" busy={rawCopyRunning} onClick={onSaveRawCopy}>Save a copy…</Button>
              ) : (
                <Button data-cut-action="record-save-raw-copy" busy={rawCopyRunning} onClick={onSaveRawCopy}>Save raw MP4 copy…</Button>
              )}
              </Availability>
            </div>
            {rawCopyNote && <Notice tone="info" className="rec__export-note" data-cut-rec-copy-note>{recordingNotice(rawCopyNote, 'The recording copy could not be saved. Choose a destination and try again.')}</Notice>}
            {!raw && !standaloneSaved && <Notice tone="neutral" live="off" className="rec__export-note">Edits you make later in Edit are not in this file. Export from Edit to include them.</Notice>}
            {exportNote && (
              <Notice tone="info" className="rec__export-note" data-cut-rec-export-note>
                {recordingNotice(exportNote, exportRunning ? 'Exporting recording…' : RECORDING_EXPORT_FAILURE_NOTICE)}
              </Notice>
            )}
          </div>
        </Card>
      )}

      <Disclosure
        variant="details"
        title="Recording details"
        keepMounted
        data-cut-action="record-details-toggle"
        containerProps={{ 'data-cut-rec-recording-details': '' }}
      >
        <p><strong>Streams:</strong> {streamNames}. {hasMic && hasSystem ? 'Microphone and computer sound tracks saved.' : hasMic ? 'Microphone audio track saved.' : hasSystem ? 'Computer sound track saved.' : 'No audio source was confirmed.'}</p>
        <p><strong>Pointer:</strong> {cursorCorrelationLabel(cursorCorrelation)}.</p>
        <p><strong>Frame timing:</strong> {cadence}.</p>
        <p><strong>Shortcut:</strong> {hotkeyScope}.</p>
        {quality && (
          <Disclosure
            variant="details"
            title="Advanced video facts"
            data-cut-action="rec-quality-advanced"
            containerProps={{ 'data-cut-rec-result-quality': '' }}
          >
            <p data-cut-rec-result-encoder>Final encoder: {quality.encoder}.</p>
          </Disclosure>
        )}
      </Disclosure>
      {outcome !== 'recovery' && (
        <div className="rec-result__next">
          {polishedClipSaved && onOpenEdit && <Button data-cut-action="record-open-edit" onClick={onOpenEdit}>Open clip in Edit</Button>}
          <Button data-cut-action="record-new-take" availability={newTakeAnswer} reasonPlace="inline" onClick={onNewRecording}>New recording</Button>
        </div>
      )}
    </section>
  )
}
