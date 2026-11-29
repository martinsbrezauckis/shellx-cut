import { useEffect, useMemo, useState } from 'react'
import { sourceUrl, type GeneratedAssetRecord, type Project } from '../../lib/client'
import { greyAnswer, ReasonLine, useControl } from '../../lib/availability'
import { Icon } from '../../icons'
import { Button, Checkbox } from '../../ds/controls'
import { Disclosure } from '../../ds/containers'
import { Dialog } from '../../ds/overlays'
import { Loading } from '../../ds/feedback'
import { releaseMediaElement } from '../../lib/mediaElementRelease'
import GenerationTake, { type TakeFlags } from './GenerationTake'
import { Hint } from '../../components/Hint'

const releaseVideoRef = (node: HTMLVideoElement | null) => {
  if (!node) return
  return () => releaseMediaElement(node)
}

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

export default function GenerationHistory({
  items,
  loading,
  selectedReferences,
  chosenAssetId,
  placing,
  insertBlocked,
  replaceNoVideo,
  replaceLocked,
  onToggleReference,
  onPrepareVariation,
  onChoose,
  onInsert,
  onReplace,
}: {
  items: GeneratedAssetRecord[]
  loading: boolean
  selectedReferences: string[]
  chosenAssetId: string | null
  /** A take is being placed on the timeline. */
  placing: boolean
  insertBlocked: boolean
  replaceNoVideo: boolean
  replaceLocked: boolean
  onToggleReference: (assetId: string) => void
  onPrepareVariation: (record: GeneratedAssetRecord) => void
  onChoose: (record: GeneratedAssetRecord) => void
  onInsert: (record: GeneratedAssetRecord) => void
  onReplace: (record: GeneratedAssetRecord) => void
}) {
  const [compareIds, setCompareIds] = useState<string[]>([])
  const [compareOpen, setCompareOpen] = useState(false)
  const compareItems = useMemo(
    () => compareIds.flatMap((id) => items.find((item) => item.asset_id === id) ?? []),
    [compareIds, items],
  )
  const compareFamily = compareItems[0]?.family_id ?? null

  useEffect(() => {
    const available = new Set(items.filter((item) => item.integrity === 'verified').map((item) => item.asset_id))
    setCompareIds((current) => current.filter((id) => available.has(id)))
  }, [items])

  const toggleCompare = (item: GeneratedAssetRecord) => {
    setCompareIds((current) => {
      if (current.includes(item.asset_id)) return current.filter((id) => id !== item.asset_id)
      if (current.length >= 2 || (compareFamily && compareFamily !== item.family_id)) return current
      return [...current, item.asset_id]
    })
  }

  const flags: TakeFlags = {
    placing,
    insertBlocked,
    replaceNoVideo,
    replaceLocked,
    referencesFull: selectedReferences.length >= MAX_REFERENCES,
  }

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
          <div className="gen-history__list">
            {items.map((item) => {
              const isCompared = compareIds.includes(item.asset_id)
              const compareBlocked = !isCompared && (compareIds.length >= 2 || (!!compareFamily && compareFamily !== item.family_id))
              return (
                <GenerationTake
                  key={item.asset_id}
                  item={item}
                  isChosen={chosenAssetId === item.asset_id}
                  isReference={selectedReferences.includes(item.asset_id)}
                  isCompared={isCompared}
                  compareBlocked={compareBlocked}
                  flags={flags}
                  onToggleCompare={() => toggleCompare(item)}
                  onChoose={() => onChoose(item)}
                  onInsert={() => onInsert(item)}
                  onReplace={() => onReplace(item)}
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
          {compareItems.map((item) => (
            <article className="gen-compare__take" key={item.asset_id} data-cut-generated-compare-take={item.asset_id}>
              <div className="gen-compare__media">
                {item.kind === 'video' ? (
                  <video ref={releaseVideoRef} src={sourceUrl(item.asset_id)} controls muted preload="metadata" aria-label="Generated video take" />
                ) : (
                  <img src={sourceUrl(item.asset_id)} alt="" />
                )}
              </div>
              <div className="gen-compare__details">
                <Hint as="p" describe={false} tip={item.prompt}>{item.prompt || 'Generated media'}</Hint>
                <small>{item.variation ?? 'Base take'} · {item.model ?? item.provider ?? 'provider default'}</small>
                <Button
                  variant="secondary"
                  size="sm"
                  data-cut-generated-choose={item.asset_id}
                  icon={<Icon name="check" size={14} />}
                  onClick={() => { onChoose(item); setCompareOpen(false) }}
                >
                  Choose this take
                </Button>
              </div>
            </article>
          ))}
        </div>
      </Dialog>
    </section>
  )
}
