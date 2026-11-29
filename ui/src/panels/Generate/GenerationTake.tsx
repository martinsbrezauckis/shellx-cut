import { AvailabilityGroup, useControl } from '../../lib/availability'
import { sourceUrl, type GeneratedAssetRecord } from '../../lib/client'
import { Icon } from '../../icons'
import { Button, Checkbox } from '../../ds/controls'
import { releaseMediaElement } from '../../lib/mediaElementRelease'
import { Hint } from '../../components/Hint'

const releaseVideoRef = (node: HTMLVideoElement | null) => {
  if (!node) return
  return () => releaseMediaElement(node)
}

export interface TakeFlags {
  /** A take is being placed on the timeline right now. */
  placing: boolean
  /** No unlocked video track to insert onto. */
  insertBlocked: boolean
  /** Replace needs a selected video clip on an unlocked track. */
  replaceNoVideo: boolean
  replaceLocked: boolean
  /** Four visual references are already chosen. */
  referencesFull: boolean
}

function generationTime(value: number | null): string | null {
  if (!value) return null
  const date = new Date(value)
  return Number.isNaN(date.getTime()) ? null : date.toLocaleString()
}

/** The compare tick of a take. Drawn only for a verified take. */
function CompareTick({ item, checked, blocked, onToggle }: {
  item: GeneratedAssetRecord
  checked: boolean
  blocked: boolean
  onToggle: () => void
}) {
  const answer = useControl('generated-compare-select', { 'generate.compare-limit': !checked && blocked })
  return (
    <Checkbox
      aria-label="Select this take for side-by-side comparison"
      data-cut-action="generated-compare-select"
      data-cut-generated-compare-select={item.asset_id}
      checked={checked}
      availability={answer}
      reasonPlace="tooltip"
      onChange={onToggle}
    />
  )
}

/** The five buttons of a verified take. Rendered inside the take's group: a take that failed its
 *  file check shows one sentence instead (the group replaces this whole row). */
function TakeActions({ item, isChosen, isReference, flags, onChoose, onInsert, onReplace, onToggleReference, onPrepareVariation }: {
  item: GeneratedAssetRecord
  isChosen: boolean
  isReference: boolean
  flags: TakeFlags
  onChoose: () => void
  onInsert: () => void
  onReplace: () => void
  onToggleReference: () => void
  onPrepareVariation: () => void
}) {
  const insert = useControl('generated-insert', {
    'generate.take-busy': flags.placing,
    'generate.insert-needs-track': flags.insertBlocked,
  })
  const replace = useControl('generated-replace', {
    'generate.take-busy': flags.placing,
    'selection.no-video-clip': flags.replaceNoVideo,
    'track.locked': flags.replaceLocked,
  })
  const reference = useControl('generated-use-reference', { 'generate.reference-limit': !isReference && flags.referencesFull })
  return (
    <div className="gen-history__actions">
      <Button
        variant="secondary"
        size="sm"
        pressed={isChosen}
        data-cut-generated-select={item.asset_id}
        tooltip="Mark this take as your pick."
        icon={<Icon name="check" size={14} />}
        onClick={onChoose}
      >
        {isChosen ? 'Chosen' : 'Choose'}
      </Button>
      <Button
        variant="secondary"
        size="sm"
        data-cut-action="generated-insert"
        data-cut-generated-insert={item.asset_id}
        availability={insert}
        tooltip="Insert this take at the playhead"
        icon={<Icon name="plus" size={14} />}
        onClick={onInsert}
      >
        Insert
      </Button>
      <Button
        variant="secondary"
        size="sm"
        data-cut-action="generated-replace"
        data-cut-generated-replace={item.asset_id}
        availability={replace}
        tooltip="Replace the selected video clip in place"
        icon={<Icon name="reset" size={14} />}
        onClick={onReplace}
      >
        Replace
      </Button>
      <Button
        variant="secondary"
        size="sm"
        pressed={isReference}
        data-cut-action="generated-use-reference"
        data-cut-generated-use-reference={item.asset_id}
        availability={reference}
        tooltip="Use this media as a visual reference"
        icon={<Icon name={isReference ? 'check' : 'link'} size={14} />}
        onClick={onToggleReference}
      >
        {isReference ? 'Referenced' : 'Reference'}
      </Button>
      {item.provider && item.kind ? (
        <Button
          variant="secondary"
          size="sm"
          data-cut-generated-variation={item.asset_id}
          tooltip="Load this request as a new take; generation still requires explicit confirmation"
          icon={<Icon name="reset" size={14} />}
          onClick={onPrepareVariation}
        >
          New variation
        </Button>
      ) : null}
    </div>
  )
}

/** One generated take: its picture, its facts, its tick for comparing and its actions. */
export default function GenerationTake({ item, isChosen, isReference, isCompared, compareBlocked, flags, onToggleCompare, onChoose, onInsert, onReplace, onToggleReference, onPrepareVariation }: {
  item: GeneratedAssetRecord
  isChosen: boolean
  isReference: boolean
  isCompared: boolean
  /** Two takes are chosen already, or this one is from another request. */
  compareBlocked: boolean
  flags: TakeFlags
  onToggleCompare: () => void
  onChoose: () => void
  onInsert: () => void
  onReplace: () => void
  onToggleReference: () => void
  onPrepareVariation: () => void
}) {
  const verified = item.integrity === 'verified'
  const when = generationTime(item.created_at_ms)
  return (
    <article
      className={`gen-history__item ${isChosen ? 'gen-history__item--chosen' : ''}`}
      data-cut-generated-asset={item.asset_id}
      data-cut-generated-integrity={item.integrity}
      data-cut-generated-chosen={isChosen || undefined}
    >
      <div className="gen-history__media">
        {verified && item.kind === 'image' ? (
          <img src={sourceUrl(item.asset_id)} alt="" loading="lazy" />
        ) : verified && item.kind === 'video' ? (
          <video ref={releaseVideoRef} src={sourceUrl(item.asset_id)} muted preload="metadata" aria-label="Generated video preview" />
        ) : (
          <Icon name="warning" size={18} tone="warn" />
        )}
      </div>
      <div className="gen-history__main">
        <div className="gen-history__title">
          {verified ? <CompareTick item={item} checked={isCompared} blocked={compareBlocked} onToggle={onToggleCompare} /> : <span />}
          <Hint as="p" describe={false} tip={item.prompt}>{item.prompt || 'Generated media'}</Hint>
          {isChosen && <span><Icon name="check" size={14} /> chosen</span>}
        </div>
        <div className="gen-history__facts">
          <span>{item.provider ?? 'unknown'} · {item.kind ?? 'media'}</span>
          {item.model && <Hint describe={false} tip={item.model}>{item.model}</Hint>}
          {item.variation && <span>{item.variation}</span>}
          <span className={`gen-history__integrity gen-history__integrity--${item.integrity}`}>
            {verified ? <Icon name="verified" size={14} tone="success" /> : <Icon name="warning" size={14} tone="warn" />}
            {item.integrity.replaceAll('_', ' ')}
          </span>
        </div>
        <small>{when ? `${when} · ` : ''}{item.cost_note}</small>
        <AvailabilityGroup
          id="generate-take-unverified"
          conditions={{ 'generate.take-unverified': !verified }}
          blocked="replace"
        >
          <TakeActions
            item={item}
            isChosen={isChosen}
            isReference={isReference}
            flags={flags}
            onChoose={onChoose}
            onInsert={onInsert}
            onReplace={onReplace}
            onToggleReference={onToggleReference}
            onPrepareVariation={onPrepareVariation}
          />
        </AvailabilityGroup>
      </div>
    </article>
  )
}
