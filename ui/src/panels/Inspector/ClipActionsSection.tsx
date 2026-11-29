import type { TrackKind } from '../../lib/client'
import { Availability, AvailabilityGroup, useControl } from '../../lib/availability'
import { publishUserActionHint } from '../../lib/userActionFeedback'
import { Button } from '../../ds/controls'
import { Select } from '../../ds/inputs'

export interface ClipActionAssetOption {
  id: string
  label: string
}

export interface ClipActionsSectionProps {
  trackKind: TrackKind
  sourceHasAudio?: boolean
  /** The clip plays at another speed than 1×, or carries a speed ramp: its audio cannot be split off. */
  retimed: boolean
  replaceOptions: ClipActionAssetOption[]
  replaceAssetId: string
  note: string | null
  onReplaceAssetChange: (assetId: string) => void
  onReplaceSource: () => void
  onDetachAudio: () => void
}

export default function ClipActionsSection({
  trackKind,
  sourceHasAudio,
  retimed,
  replaceOptions,
  replaceAssetId,
  note,
  onReplaceAssetChange,
  onReplaceSource,
  onDetachAudio,
}: ClipActionsSectionProps) {
  return (
    <div className="insp__group" data-cut-inspector-quick-actions>
      <div className="insp__group-title">Clip actions</div>
      {/* Swapping the source needs another compatible clip: without one the whole row greys under one line with the step. */}
      <AvailabilityGroup id="inspector-replace-source" conditions={{ 'timeline.no-other-source': replaceOptions.length === 0 }} blocked="grey">
        <ReplaceSource
          replaceOptions={replaceOptions}
          replaceAssetId={replaceAssetId}
          onReplaceAssetChange={onReplaceAssetChange}
          onReplaceSource={onReplaceSource}
        />
      </AvailabilityGroup>
      {trackKind === 'video' && (
        <Availability rule="editing.detach-audio" subject={{ streams: { audio: sourceHasAudio } }}>
          <DetachAudio retimed={retimed} sourceHasAudio={sourceHasAudio} onDetachAudio={onDetachAudio} />
        </Availability>
      )}
      {note && <p className="insp__hint" role="status" data-cut-inspector-quick-actions-note>{note}</p>}
    </div>
  )
}

function ReplaceSource({ replaceOptions, replaceAssetId, onReplaceAssetChange, onReplaceSource }: Pick<ClipActionsSectionProps, 'replaceOptions' | 'replaceAssetId' | 'onReplaceAssetChange' | 'onReplaceSource'>) {
  // Inside a greyed group this is the group's answer; the button is ready otherwise.
  const answer = useControl('inspector-replace-source', {})
  return (
    <div className="insp__row">
      <Select
        label="Replace with"
        data-cut-inspector-replace-asset=""
        options={replaceOptions.map((asset) => ({ value: asset.id, label: asset.label }))}
        value={replaceAssetId || null}
        placeholder="Choose a clip"
        availability={answer}
        onChange={(value) => onReplaceAssetChange(String(value))}
      />
      <Button
        data-cut-inspector-action="replace-source"
        data-cut-action="inspector-replace-source"
        availability={answer}
        tooltip="Swap this clip source while keeping its slot and timing"
        onClick={() => void onReplaceSource()}
      >
        Replace source
      </Button>
    </div>
  )
}

function DetachAudio({ retimed, sourceHasAudio, onDetachAudio }: Pick<ClipActionsSectionProps, 'retimed' | 'sourceHasAudio' | 'onDetachAudio'>) {
  const answer = useControl('inspector-detach-audio', { 'inspector.detach-retimed': retimed })
  return (
    <div className="insp__row">
      <Button
        data-cut-inspector-action="detach-audio"
        data-cut-action="inspector-detach-audio"
        availability={answer}
        tooltip="Move this clip's audio onto its own editable audio track"
        onClick={() => {
          // The source has not been looked at yet: that lasts moments and is not the person's to fix, so the button
          // stays active and answers here instead of asking the engine something it cannot know.
          if (sourceHasAudio === undefined) {
            publishUserActionHint('This source has not been checked for sound yet. Try again in a moment.', { source: 'edit.detach_audio' })
            return
          }
          void onDetachAudio()
        }}
      >
        Detach audio
      </Button>
    </div>
  )
}
