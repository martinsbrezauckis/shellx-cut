import { useMemo, type MouseEvent } from 'react'
import { Button, InlineWord } from '../../ds/controls'
import type { WordSpan } from '../../lib/client'
import type { CutSpan } from '../Review/shared'
import { cutWordsByIndex } from './cutWordProjection'
import { Hint } from '../../components/Hint'

interface AssetWordsProps {
  assetId: string
  /** The file name a person knows this source by; the id stays in data-cut-*. */
  assetLabel?: string
  words: WordSpan[]
  cuts: CutSpan[]
  /** Non-destructive mute ranges (SOURCE ms, union across the asset's audio
   *  clips) — words overlapping any range render dimmed with an amber
   *  strike (distinct from the gray strike of a CUT: the word still occupies
   *  its time, just silent). */
  muted: Array<[number, number]>
  /** Non-destructive ignored SOURCE word ranges. Ignored words stay readable in
   *  source view, but captions/assemble skip them. */
  ignored: Array<[number, number]>
  activeIdx: number
  sel: [number, number] | null
  pending: [number, number] | null
  onWordDown: (asset: string, idx: number, atMs: number, ev: MouseEvent) => void
  onWordEnter: (asset: string, idx: number, atMs: number) => void
  onWordActivate: (asset: string, idx: number, atMs: number) => void
  onRestore: (opId: string) => void
}

const FILLER_WORDS = new Set(['um', 'uh', 'uhm', 'umm', 'er', 'erm', 'ah', 'hmm', 'mhm', 'like'])

const normalize = (w: string) => w.toLowerCase().replace(/[^a-z']/g, '')

const inRange = (idx: number, r: [number, number] | null) => !!r && idx >= r[0] && idx <= r[1]

export default function AssetWords({
  assetId,
  assetLabel,
  words,
  cuts,
  muted,
  ignored,
  activeIdx,
  sel,
  pending,
  onWordDown,
  onWordEnter,
  onWordActivate,
  onRestore,
}: AssetWordsProps) {
  const cutAt = useMemo(() => cutWordsByIndex(words, cuts), [words, cuts])

  const groups = useMemo(() => {
    const out: Array<{ op: CutSpan | null; words: WordSpan[] }> = []
    for (const w of words) {
      const op = cutAt.get(w.idx) ?? null
      const last = out[out.length - 1]
      if (last && last.op === op) last.words.push(w)
      else out.push({ op, words: [w] })
    }
    return out
  }, [words, cutAt])

  const renderWord = (w: WordSpan, removed: boolean) => {
    const isMuted = !removed && muted.some((r) => w.start_ms < r[1] && w.end_ms > r[0])
    const isIgnored = !removed && ignored.some((r) => w.idx >= r[0] && w.idx <= r[1])
    const selected = inRange(w.idx, sel)
    return (
      <InlineWord
        key={w.idx}
        className={selected ? 'tx-word tx-word--sel' : 'tx-word'}
        label={`Open source at ${w.start_ms} milliseconds for word ${w.word}`}
        removed={removed}
        filler={!removed && FILLER_WORDS.has(normalize(w.word))}
        muted={isMuted}
        ignored={isIgnored}
        active={w.idx === activeIdx}
        selected={selected}
        pending={inRange(w.idx, pending)}
        data-cut-action="word"
        data-word-idx={w.idx}
        data-asset={assetId}
        data-cut-word={`${assetId}:${w.idx}`}
        {...(isMuted ? { 'data-cut-word-muted': `${assetId}:${w.idx}` } : {})}
        {...(isIgnored ? { 'data-cut-word-ignored': `${assetId}:${w.idx}` } : {})}
        onMouseDown={(e) => onWordDown(assetId, w.idx, w.start_ms, e)}
        onMouseEnter={() => onWordEnter(assetId, w.idx, w.start_ms)}
        onActivate={() => onWordActivate(assetId, w.idx, w.start_ms)}
      >
        {w.word}
      </InlineWord>
    )
  }

  if (words.length === 0) {
    return (
      <div className="tx__asset" data-cut-transcript={assetId}>
        <Hint as="div" describe={false} className="tx__asset-header" tip={assetId}>{assetLabel || assetId}</Hint>
        <p className="tx__flow tx__flow--empty" data-cut-transcript-empty={assetId}>
          No speech was found in this clip.
        </p>
      </div>
    )
  }

  return (
    <div className="tx__asset" data-cut-transcript={assetId}>
      <Hint as="div" describe={false} className="tx__asset-header" tip={assetId}>{assetLabel || assetId}</Hint>
      <p className="tx__flow">
        {groups.map((g, i) =>
          g.op ? (
            <Hint
              key={`${g.op.opId}-${i}`}
              className="tx-removed"
              data-op-id={g.op.opId}
              data-cut-removed={g.op.opId}
              tip={g.op.rationale ? `${g.op.opId} — ${g.op.rationale}` : g.op.opId}
            >
              {g.words.map((w) => renderWord(w, true))}
              <Button
                variant="quiet"
                size="sm"
                className="tx-restore"
                data-cut-action="restore"
                data-cut-op={g.op.opId}
                onMouseDown={(e) => e.stopPropagation()}
                onClick={() => onRestore(g.op!.opId)}
              >
                Restore
              </Button>
            </Hint>
          ) : (
            g.words.map((w) => renderWord(w, false))
          ),
        )}
      </p>
    </div>
  )
}
