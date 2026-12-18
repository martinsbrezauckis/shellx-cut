import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from 'react'
import { sourceUrl, type GeneratedAssetRecord, type Project } from '../../lib/client'
import { AvailabilityGroup, greyAnswer, ReasonLine, useControl } from '../../lib/availability'
import { Icon } from '../../icons'
import { Button, Checkbox } from '../../ds/controls'
import { Disclosure, MediaPlayer } from '../../ds/containers'
import { nextRowIndex } from '../../ds/containers/List'
import { Dialog } from '../../ds/overlays'
import { Loading } from '../../ds/feedback'
import GenerationTake from './GenerationTake'
import { Hint } from '../../components/Hint'
import { MediaImage } from '../../lib/MediaImage'
import { MediaVideo } from '../../lib/MediaVideo'

export const MAX_REFERENCES = 4

function basename(path: string, fallback: string): string {
  const value = path.replace(/\\/g, '/').split('/').filter(Boolean).pop()
  return value || fallback
}

function visualAssets(project: Project | null) {
  return Object.entries(project?.assets ?? {}).flatMap(([id, asset]) => {
    const kind = (asset.probe as { kind?: unknown } | undefined)?.kind
    if (kind !== 'image' && kind !== 'video') return []
    return [{ id, kind, label: basename(asset.path, id) }]
  })
}

/** One tick box of the reference list. A box that is not ticked greys when four references are chosen. */
function ReferenceRow({ asset, checked, full, onToggle }: {
  asset: { id: string; kind: string; label: string }
  checked: boolean
  full: boolean
  onToggle: (assetId: string) => void
}) {
  const answer = useControl('generate-reference-toggle', { 'generate.reference-limit': !checked && full })
  return (
    <div className="gen-refs__row" data-cut-generate-reference={asset.id}>
      <Checkbox
        data-cut-action="generate-reference-toggle"
        data-cut-generate-reference-toggle={asset.id}
        checked={checked}
        availability={answer}
        reasonPlace="tooltip"
        onChange={() => onToggle(asset.id)}
        label={<><Icon name={asset.kind === 'video' ? 'videoClip' : 'image'} size={14} tone="asset" /><Hint describe={false} tip={asset.label}>{asset.label}</Hint><small>{asset.kind}</small></>}
      />
    </div>
  )
}

export function GenerationReferences({
  project,
  selected,
  onToggle,
}: {
  project: Project | null
  selected: string[]
  onToggle: (assetId: string) => void
}) {
  const assets = visualAssets(project)
  const full = selected.length >= MAX_REFERENCES
  const limit = greyAnswer({ 'generate.reference-limit': full })
  return (
    <Disclosure
      variant="details"
      title="Visual references"
      summary={<span data-cut-generate-reference-count>{selected.length}/{MAX_REFERENCES}</span>}
      defaultOpen={selected.length > 0}
      keepMounted
      className="gen-refs"
      data-cut-generate-references-toggle
      containerProps={{ 'data-cut-generate-references': true }}
    >
      {assets.length === 0 ? (
        <p className="gt-note">Import or generate an image or video to use as a reference.</p>
      ) : (
        <div className="gen-refs__list">
          {assets.map((asset) => (
            <ReferenceRow key={asset.id} asset={asset} checked={selected.includes(asset.id)} full={full} onToggle={onToggle} />
          ))}
        </div>
      )}
      {limit.state !== 'ready' && assets.length > 0 && <ReasonLine answer={limit} id="cut-availability-generate-reference-limit" />}
      <p className="gt-note">Only media from this project is shared with the generator.</p>
    </Disclosure>
  )
}

/** Compare, in the header of the list. Drawn only when there is something to compare. */
function CompareButton({ chosen, onOpen }: { chosen: number; onOpen: () => void }) {
  const answer = useControl('generated-compare', { 'generate.compare-needs-two': chosen !== 2 })
  return (
    <Button
      size="sm"
      data-cut-action="generated-compare"
      data-cut-generated-compare
      availability={answer}
      icon={<Icon name="diff" size={14} />}
      tooltip="Compare the two selected takes"
      onClick={onOpen}
    >
      Compare
    </Button>
  )
}

/** List-level Insert and Replace controls acting on the currently selected take. */
function TakeSelectionActions({
  selectedItem,
  placing,
  insertBlocked,
  replaceNoVideo,
  replaceLocked,
  onInsert,
  onReplace,
}: {
  selectedItem: GeneratedAssetRecord | null
  placing: boolean
  insertBlocked: boolean
  replaceNoVideo: boolean
  replaceLocked: boolean
  onInsert: (record: GeneratedAssetRecord) => void
  onReplace: (record: GeneratedAssetRecord) => void
}) {
  const unverified = !!selectedItem && selectedItem.integrity !== 'verified'
  const insert = useControl('generated-insert', {
    'generate.take-none': !selectedItem,
    'generate.take-unverified': unverified,
    'generate.take-busy': placing,
    'generate.insert-needs-track': insertBlocked,
  })
  const replace = useControl('generated-replace', {
    'generate.take-none': !selectedItem,
    'generate.take-unverified': unverified,
    'generate.take-busy': placing,
    'selection.no-video-clip': replaceNoVideo,
    'track.locked': replaceLocked,
  })
  return (
    <AvailabilityGroup
      id="generated-take-actions"
      conditions={{
        'generate.take-none': !selectedItem,
        'generate.take-busy': placing,
      }}
      blocked="grey"
      linePlace="end"
    >
      <div className="gen-history__bar" data-cut-generated-actions>
        <Button
          variant="secondary"
          size="sm"
          data-cut-action="generated-insert"
          data-cut-generated-insert={selectedItem?.asset_id ?? ''}
          availability={insert}
          tooltip="Insert the selected take at the playhead"
          icon={<Icon name="plus" size={14} />}
          onClick={() => { if (selectedItem && selectedItem.integrity === 'verified') onInsert(selectedItem) }}
        >
          Insert
        </Button>
        <Button
          variant="secondary"
          size="sm"
          data-cut-action="generated-replace"
          data-cut-generated-replace={selectedItem?.asset_id ?? ''}
          availability={replace}
          tooltip="Replace the selected video clip with the selected take"
          icon={<Icon name="reset" size={14} />}
          onClick={() => { if (selectedItem && selectedItem.integrity === 'verified') onReplace(selectedItem) }}
        >
          Replace
        </Button>
      </div>
    </AvailabilityGroup>
  )
}

export default function GenerationHistory({
  items,
  loading,
  selectedReferences,
  selectedAssetId,
  placing,
  insertBlocked,
  replaceNoVideo,
  replaceLocked,
  onToggleReference,
  onPrepareVariation,
  onSelectTake,
  onInsert,
  onReplace,
}: {
  items: GeneratedAssetRecord[]
  loading: boolean
  selectedReferences: string[]
  selectedAssetId: string | null
  /** A take is being placed on the timeline. */
  placing: boolean
  insertBlocked: boolean
  replaceNoVideo: boolean
  replaceLocked: boolean
  onToggleReference: (assetId: string) => void
  onPrepareVariation: (record: GeneratedAssetRecord) => void
  onSelectTake: (record: GeneratedAssetRecord | null) => void
  onInsert: (record: GeneratedAssetRecord) => void
  onReplace: (record: GeneratedAssetRecord) => void
}) {
  const [compareIds, setCompareIds] = useState<string[]>([])
  const [compareOpen, setCompareOpen] = useState(false)
  const [activeId, setActiveId] = useState<string | null>(selectedAssetId ?? items[0]?.asset_id ?? null)
  const listRef = useRef<HTMLDivElement | null>(null)
  const compareItems = useMemo(
    () => compareIds.flatMap((id) => items.find((item) => item.asset_id === id) ?? []),
    [compareIds, items],
  )
  const compareFamily = compareItems[0]?.family_id ?? null
  const selectedItem = useMemo(
    () => (selectedAssetId ? items.find((item) => item.asset_id === selectedAssetId) ?? null : null),
    [items, selectedAssetId],
  )

  useEffect(() => {
    const available = new Set(items.filter((item) => item.integrity === 'verified').map((item) => item.asset_id))
    setCompareIds((current) => current.filter((id) => available.has(id)))
  }, [items])

  useEffect(() => {
    if (selectedAssetId && items.some((item) => item.asset_id === selectedAssetId)) {
      setActiveId(selectedAssetId)
      return
    }
    setActiveId((current) => (current && items.some((item) => item.asset_id === current) ? current : items[0]?.asset_id ?? null))
  }, [items, selectedAssetId])

  const effectiveActiveId = (activeId && items.some((item) => item.asset_id === activeId))
    ? activeId
    : (selectedItem?.asset_id ?? items[0]?.asset_id ?? null)

  const handleRowKeyDown = (itemId: string, event: KeyboardEvent<HTMLElement>) => {
    const current = items.findIndex((candidate) => candidate.asset_id === itemId)
    if (current < 0) return
    const nextIndex = nextRowIndex(items.length, current, event.key)
    if (nextIndex < 0) return
    event.preventDefault()
    if (nextIndex === current) return
    const nextItem = items[nextIndex]
    setActiveId(nextItem.asset_id)
    const rows = listRef.current ? Array.from(listRef.current.querySelectorAll<HTMLElement>('[data-cut-generated-asset]')) : []
    rows[nextIndex]?.focus()
  }

  const toggleCompare = (item: GeneratedAssetRecord) => {
    setCompareIds((current) => {
      if (current.includes(item.asset_id)) return current.filter((id) => id !== item.asset_id)
      if (current.length >= 2 || (compareFamily && compareFamily !== item.family_id)) return current
      return [...current, item.asset_id]
    })
  }

  const referencesFull = selectedReferences.length >= MAX_REFERENCES

  return (
    <section className="gen-history" data-cut-generate-history>
      <header className="gen-history__head">
        <span>Generated media</span>
        <div>
          {items.length > 0 && <CompareButton chosen={compareIds.length} onOpen={() => setCompareOpen(true)} />}
          <small data-cut-generate-history-count>{loading ? 'Loading...' : items.length}</small>
        </div>
      </header>
      {loading && items.length === 0 && <Loading label="Loading generated media" />}
      {!loading && items.length === 0 ? (
        <p className="gt-note" data-cut-generate-history-empty>No generated media in this project yet.</p>
      ) : (
        <>
          {items.length > 0 && (
            <TakeSelectionActions
              selectedItem={selectedItem}
              placing={placing}
              insertBlocked={insertBlocked}
              replaceNoVideo={replaceNoVideo}
              replaceLocked={replaceLocked}
              onInsert={onInsert}
              onReplace={onReplace}
            />
          )}
          <div ref={listRef} className="gen-history__list" role="grid" aria-label="Generated takes">
            {items.map((item) => {
              const isSelected = selectedAssetId === item.asset_id
              const isCompared = compareIds.includes(item.asset_id)
              const compareBlocked = !isCompared && (compareIds.length >= 2 || (!!compareFamily && compareFamily !== item.family_id))
              return (
                <GenerationTake
                  key={item.asset_id}
                  item={item}
                  isSelected={isSelected}
                  isReference={selectedReferences.includes(item.asset_id)}
                  isCompared={isCompared}
                  compareBlocked={compareBlocked}
                  referencesFull={referencesFull}
                  tabIndex={item.asset_id === effectiveActiveId ? 0 : -1}
                  onSelect={({ toggle }) => {
                    onSelectTake(toggle && isSelected ? null : item)
                  }}
                  onFocus={() => setActiveId(item.asset_id)}
                  onKeyDown={(event) => handleRowKeyDown(item.asset_id, event)}
                  onToggleCompare={() => toggleCompare(item)}
                  onToggleReference={() => onToggleReference(item.asset_id)}
                  onPrepareVariation={() => onPrepareVariation(item)}
                />
              )
            })}
          </div>
        </>
      )}
      <Dialog
        open={compareOpen && compareItems.length === 2}
        size="lg"
        className="gen-compare"
        title="Compare takes"
        description="Takes from the same request. Look at both before choosing."
        closeLabel="Close comparison"
        closeProps={{ 'data-cut-generated-compare-close': '' }}
        scrimProps={{ 'data-cut-action': 'generated-compare-backdrop', 'data-cut-generated-compare-backdrop': '' }}
        data-cut-generated-compare-dialog=""
        onClose={() => setCompareOpen(false)}
      >
        <div className="gen-compare__grid">
          {compareItems.map((item, index) => (
            <article className="gen-compare__take" key={item.asset_id} data-cut-generated-compare-take={item.asset_id}>
              {item.kind === 'video' ? (
                <MediaPlayer className="gen-compare__media" label={`Generated video take ${index + 1}`}
                  failure="This take could not play. Close the comparison and try again.">
                  <MediaVideo src={sourceUrl(item.asset_id)} muted preload="metadata" playsInline />
                </MediaPlayer>
              ) : (
                <div className="gen-compare__media"><MediaImage src={sourceUrl(item.asset_id)} alt="" /></div>
              )}
              <div className="gen-compare__details">
                <Hint as="p" describe={false} tip={item.prompt}>{item.prompt || 'Generated media'}</Hint>
                <small>{item.variation ?? 'Base take'} · {item.model ?? item.provider ?? 'provider default'}</small>
                <Button
                  variant="secondary"
                  size="sm"
                  data-cut-generated-choose={item.asset_id}
                  icon={<Icon name="check" size={14} />}
                  onClick={() => { onSelectTake(item); setCompareOpen(false) }}
                >
                  Select this take
                </Button>
              </div>
            </article>
          ))}
        </div>
      </Dialog>
    </section>
  )
}
