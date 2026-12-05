import { greyAnswer, ReasonLine, useControl } from '../../lib/availability'
import { Icon } from '../../icons'
import { Button, Segmented } from '../../ds/controls'
import { NumberField, Select, TextField } from '../../ds/inputs'
import { Disclosure } from '../../ds/containers'
import { GenerationReferences } from './GenerationHistory'
import type { Project } from '../../lib/client'
import type { GreyAnswer } from '../../lib/availability/types'

export type PlacementMode = 'asset' | 'insert' | 'replace'

export function secondsLabel(ms: number): string {
  const seconds = ms / 1000
  return `${Number.isInteger(seconds) ? seconds : seconds.toFixed(1)} s`
}

interface SelectedMedia {
  clipId: string
  trackId: string
  locked: boolean
  durationMs?: number
}

/** Everything the running job would conflict with, in one block. While a generation runs the block
 *  greys together under the group's single line (the prompt, the generator and the kind stay editable
 *  as before). Controls take the group's answer through this one call. */
export function RequestOptions({
  project, references, onToggleReference, model, onModel, variation, onClearVariation,
  placementMode, onPlacementMode, videoTracks, insertTrack, onInsertTrack, insertDurationMs, onInsertDurationMs,
  playheadMs, selectedMedia, insertTrackReady, retryTarget,
}: {
  project: Project | null
  references: string[]
  onToggleReference: (assetId: string) => void
  model: string
  onModel: (value: string) => void
  variation: string | null
  onClearVariation: () => void
  placementMode: PlacementMode
  onPlacementMode: (mode: PlacementMode) => void
  /** The video tracks of the Insert destination and the chosen one. */
  videoTracks: readonly { id: string; locked: boolean }[]
  insertTrack: string
  onInsertTrack: (id: string) => void
  insertDurationMs: number
  onInsertDurationMs: (ms: number) => void
  playheadMs: number
  selectedMedia: SelectedMedia | null
  insertTrackReady: boolean
  retryTarget: string | null
}) {
  const options = useControl('generate-request-options')
  const lockedTrack = greyAnswer({ 'track.locked-target': true }) as GreyAnswer
  const insertLine = greyAnswer({ 'generate.insert-needs-track': !insertTrackReady })
  const replaceLine = greyAnswer({ 'selection.no-video-clip': !selectedMedia, 'track.locked': selectedMedia?.locked === true })
  return (
    <>
      <GenerationReferences project={project} selected={references} onToggle={onToggleReference} />

      <Disclosure
        variant="details"
        title="Advanced"
        keepMounted
        className="gen-advanced"
        data-cut-generate-advanced-toggle
        containerProps={{ 'data-cut-generate-advanced': true }}
      >
        <TextField
          variant="mono"
          data-cut-generate-model
          value={model}
          availability={options}
          placeholder="Provider default model"
          aria-label="Generation model override"
          onChange={(event) => onModel(event.target.value)}
        />
        <p className="gt-note">Leave blank to use the provider default.</p>
      </Disclosure>

      {variation && (
        <div className="gen-variant" data-cut-generate-variation={variation}>
          <span>Variation</span>
          <code>{variation}</code>
          <Button
            variant="quiet"
            size="sm"
            data-cut-generate-variation-clear
            availability={options}
            tooltip="Return to the reusable base take"
            onClick={onClearVariation}
          >
            Clear
          </Button>
        </div>
      )}

      <section className="gen-placement" data-cut-generate-placement>
        <span className="gt-field__label">Destination</span>
        <Segmented
          label="Generated media destination"
          value={placementMode}
          onChange={(value) => onPlacementMode(value === 'insert' || value === 'replace' ? value : 'asset')}
          options={([
            ['asset', 'Assets', 'assets', 'Import the generated media without changing the timeline'],
            ['insert', 'Insert', 'plus', 'Reserve a visible slot at the playhead, then fill it on success'],
            ['replace', 'Replace', 'reset', 'Keep the selected clip slot and replace its source on success'],
          ] as const).map(([mode, label, icon, tooltip]) => ({
            value: mode,
            label,
            icon: <Icon name={icon} size={14} />,
            tooltip,
            availability: options,
            props: { 'data-cut-generate-placement-mode': mode },
          }))}
        />
        {placementMode === 'insert' && (
          <div className="gen-placement__row" data-cut-generate-placement-insert>
            <Select
              label="Video track"
              data-cut-generate-placement-track
              value={insertTrack}
              availability={options}
              options={videoTracks.map((track) => ({
                value: track.id,
                label: track.locked ? `${track.id} (locked)` : track.id,
                ...(track.locked ? { availability: lockedTrack } : {}),
              }))}
              onChange={(value) => onInsertTrack(value)}
            />
            <div className="gt-field">
              <span className="gt-field__label">Slot seconds</span>
              <NumberField
                data-cut-generate-placement-duration
                aria-label="Slot length in seconds"
                value={insertDurationMs / 1000}
                min={0.1}
                max={3600}
                step={0.1}
                unit="s"
                availability={options}
                onPreview={(value) => onInsertDurationMs(Math.max(100, Math.min(3600000, Math.round(value * 1000))))}
                onCommit={(value) => onInsertDurationMs(Math.max(100, Math.min(3600000, Math.round(value * 1000))))}
              />
            </div>
          </div>
        )}
        {placementMode === 'insert' && (
          <p className="gen-placement__target">
            Playhead <code>{secondsLabel(Math.max(0, Math.round(playheadMs)))}</code>. The pending slot stays on failure or cancellation.
          </p>
        )}
        {placementMode === 'insert' && insertLine.state !== 'ready' && !retryTarget && (
          <ReasonLine answer={insertLine} id="cut-availability-generate-insert-track" />
        )}
        {placementMode === 'replace' && replaceLine.state === 'ready' && selectedMedia && (
          <p className="gen-placement__target" data-cut-generate-placement-target={selectedMedia.clipId}>
            Selected clip <code>{selectedMedia.clipId}</code>{selectedMedia.durationMs !== undefined ? ` · ${secondsLabel(selectedMedia.durationMs)}` : ''}.
          </p>
        )}
        {placementMode === 'replace' && replaceLine.state !== 'ready' && !retryTarget && (
          <div data-cut-generate-placement-target="">
            <ReasonLine answer={replaceLine} id="cut-availability-generate-replace-clip" />
          </div>
        )}
        {retryTarget && (
          <p className="gen-placement__target" data-cut-generate-retry-target={retryTarget}>
            Retry target <code>{retryTarget}</code> overrides the destination until inputs change.
          </p>
        )}
      </section>
    </>
  )
}

/** The generate button and the controls that belong to a running or armed request. Rendered inside the
 *  project group, so with no project none of this exists. */
export function RunControls({
  provider, kind, armed, busy, phase, jobId, descriptionEmpty, placementMode, retryTarget,
  insertTrackReady, selectedMedia, onGenerate, onCancelJob, onDisarm,
}: {
  provider: string
  kind: string
  armed: boolean
  busy: boolean
  phase: string
  jobId: string | null
  descriptionEmpty: boolean
  placementMode: PlacementMode
  retryTarget: string | null
  insertTrackReady: boolean
  selectedMedia: SelectedMedia | null
  onGenerate: () => void
  onCancelJob: () => void
  onDisarm: () => void
}) {
  const inserting = !retryTarget && placementMode === 'insert'
  const replacing = !retryTarget && placementMode === 'replace'
  const run = useControl('generate-run', {
    'generate.media-describe': descriptionEmpty,
    'generate.insert-needs-track': inserting && !insertTrackReady,
    'selection.no-video-clip': replacing && !selectedMedia,
    'track.locked': replacing && selectedMedia?.locked === true,
  })
  const cancelling = phase === 'Canceling…'
  return (
    <>
      <Button
        variant={armed ? 'danger' : 'primary'}
        data-cut-action="generate-run"
        data-cut-generate-run
        data-cut-generate-armed={armed || undefined}
        busy={busy}
        availability={run}
        tooltip={armed ? `Run my ${provider} CLI to generate this ${kind}` : undefined}
        // The one cause that lives here (an empty description) is said under the button; a cause that lives at the
        // Destination choice (Replace needs a clip, Insert needs a track) is said once there, and here only as the tooltip.
        reasonPlace={run.state !== 'ready' && run.rule === 'generate.media-describe' ? 'inline' : 'tooltip'}
        icon={busy || armed ? undefined : <Icon name="effect" size={14} tone="brand" />}
        onClick={onGenerate}
      >
        {busy
          ? phase || 'Generating…'
          : armed
            ? `Confirm — run my ${provider} CLI`
            : `Generate ${kind} (AI)`}
      </Button>
      {busy && jobId && (
        <Button
          variant="quiet"
          size="sm"
          data-cut-generate-job-cancel={jobId}
          busy={cancelling}
          icon={cancelling ? undefined : <Icon name="close" size={14} />}
          onClick={onCancelJob}
        >
          {cancelling ? 'Canceling…' : 'Cancel generation'}
        </Button>
      )}
      {armed && !busy && (
        <Button variant="quiet" size="sm" data-cut-generate-cancel onClick={onDisarm}>
          Cancel
        </Button>
      )}
    </>
  )
}
