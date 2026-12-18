import type { KeyboardEvent } from 'react'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { sourceUrl, type GeneratedAssetRecord } from '../../lib/client'
import { Icon } from '../../icons'
import { cx } from '../../ds/base'
import { Button, Checkbox } from '../../ds/controls'
import { fromChildControl } from '../../ds/containers/childControl'
import { Hint } from '../../components/Hint'
import { MediaImage } from '../../lib/MediaImage'
import { MediaVideo } from '../../lib/MediaVideo'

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

/** Secondary per-take actions for a verified take. Rendered inside the take's group: a take that
 *  failed its file check shows one sentence instead (the group replaces this whole row). */
function TakeActions({ item, isReference, referencesFull, onToggleReference, onPrepareVariation }: {
  item: GeneratedAssetRecord
  isReference: boolean
  referencesFull: boolean
  onToggleReference: () => void
  onPrepareVariation: () => void
}) {
  const reference = useControl('generated-use-reference', { 'generate.reference-limit': !isReference && referencesFull })
  return (
    <div className="gen-history__actions">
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

/** One generated take: its picture, its facts, its tick for comparing and its secondary actions.
 *  Clicking the take selects it so the list-level Insert and Replace actions operate on it. */
export default function GenerationTake({
  item,
  isSelected,
  isReference,
  isCompared,
  compareBlocked,
  referencesFull,
  tabIndex = 0,
  onSelect,
  onFocus,
  onKeyDown,
  onToggleCompare,
  onToggleReference,
  onPrepareVariation,
}: {
  item: GeneratedAssetRecord
  isSelected: boolean
  isReference: boolean
  isCompared: boolean
  /** Two takes are chosen already, or this one is from another request. */
  compareBlocked: boolean
  referencesFull: boolean
  tabIndex?: number
  onSelect: (mods: { toggle: boolean }) => void
  onFocus?: () => void
  onKeyDown?: (event: KeyboardEvent<HTMLElement>) => void
  onToggleCompare: () => void
  onToggleReference: () => void
  onPrepareVariation: () => void
}) {
  const verified = item.integrity === 'verified'
  const when = generationTime(item.created_at_ms)
  return (
    <div
      className={cx(
        'gen-history__item',
        'ds-focusable',
        'ds-focusable--inset',
        isSelected && 'gen-history__item--selected',
      )}
      role="row"
      aria-label={[item.prompt || 'Generated media', item.variation].filter(Boolean).join(' · ')}
      aria-selected={isSelected}
      tabIndex={tabIndex}
      data-cut-action="generated-select"
      data-cut-generated-select={item.asset_id}
      data-cut-generated-asset={item.asset_id}
      data-cut-generated-integrity={item.integrity}
      data-cut-generated-chosen={isSelected || undefined}
      onFocus={onFocus}
      onClick={(event) => {
        if (fromChildControl(event) || Boolean((event.target as Element | null)?.closest?.('label'))) return
        onSelect({ toggle: event.ctrlKey || event.metaKey })
      }}
      onKeyDown={(event) => {
        if (event.target !== event.currentTarget || fromChildControl(event)) return
        if (event.altKey || event.metaKey) return
        if (event.key === 'Enter' || event.key === ' ') {
          event.preventDefault()
          onSelect({ toggle: event.ctrlKey })
          return
        }
        onKeyDown?.(event)
      }}
    >
      <div role="gridcell" className="gen-history__media">
        {verified && item.kind === 'image' ? (
          <MediaImage src={sourceUrl(item.asset_id)} alt="" loading="lazy" />
        ) : verified && item.kind === 'video' ? (
          <MediaVideo src={sourceUrl(item.asset_id)} muted preload="metadata" aria-label="Generated video preview" />
        ) : (
          <Icon name="warning" size={18} tone="warn" />
        )}
      </div>
      <div role="gridcell" className="gen-history__main">
        <div className="gen-history__title">
          {verified ? <CompareTick item={item} checked={isCompared} blocked={compareBlocked} onToggle={onToggleCompare} /> : <span />}
          <Hint as="p" describe={false} tip={item.prompt}>{item.prompt || 'Generated media'}</Hint>
          {isSelected && <span data-cut-generated-selected-badge><Icon name="check" size={14} /> selected</span>}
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
            isReference={isReference}
            referencesFull={referencesFull}
            onToggleReference={onToggleReference}
            onPrepareVariation={onPrepareVariation}
          />
        </AvailabilityGroup>
      </div>
    </div>
  )
}
