import { Button, IconButton } from '../../ds/controls'
import { Icon } from '../../icons'
import type { ReelSpan } from './model'
import { Hint } from '../../components/Hint'

interface ReelTrayProps {
  reel: ReelSpan[]
  reelAsset: string | null
  /** The file name a person knows the reel's source by (the asset id stays in data-cut-*). */
  reelAssetLabel?: string | null
  reelBusy: boolean
  reelNote: string
  onClear: () => void
  onAssemble: () => void
  onRemove: (index: number) => void
}

/** The ordered reel tray (the tray order IS the reel order). With no spans it
 * says how to begin and draws neither Clear nor Assemble: nothing to work on
 * (GREYING.md P3 ii). Assemble shows its own busy state while it runs. */
export default function ReelTray({
  reel,
  reelAsset,
  reelAssetLabel,
  reelBusy,
  reelNote,
  onClear,
  onAssemble,
  onRemove,
}: ReelTrayProps) {
  return (
    <div className="tx__reel" data-cut-reel="" {...(reelAsset ? { 'data-cut-reel-asset': reelAsset } : {})}>
      <div className="tx__reel-head">
        <span className="tx__reel-title">
          Reel{reelAsset ? <Hint className="tx__reel-asset" tip={reelAsset}> · {reelAssetLabel || reelAsset}</Hint> : ''}
        </span>
        <span className="tx__reel-meta">
          {reel.length} span{reel.length === 1 ? '' : 's'}
        </span>
        {reel.length > 0 && (
          <span className="tx__reel-actions">
            <Button size="sm" data-cut-action="reel-clear" tooltip="Empty the reel tray" onClick={onClear}>
              Clear
            </Button>
            <Button
              size="sm"
              variant="primary"
              data-cut-action="assemble-reel"
              tooltip="Build the highlight reel from these moments in order"
              busy={reelBusy}
              onClick={onAssemble}
            >
              {reelBusy ? 'Assembling' : 'Assemble reel'}
            </Button>
          </span>
        )}
      </div>
      {reel.length === 0 ? (
        <p className="tx__reel-empty" data-cut-reel-empty="">
          Select words, then choose Add to reel.
          <span className="tx__reel-empty-detail">Spans play in the order listed here.</span>
        </p>
      ) : (
        <ol className="tx__reel-list">
          {reel.map((s, i) => (
            <li className="tx__reel-row" key={`${s.asset}:${s.range[0]}-${s.range[1]}:${i}`} data-cut-reel-span={`${s.range[0]}-${s.range[1]}`}>
              <span className="tx__reel-idx">{i + 1}</span>
              <Hint describe={false} className="tx__reel-snippet" tip={s.snippet}>{s.snippet || '—'}</Hint>
              <IconButton
                size="xs"
                data-cut-action="reel-remove"
                label={`Remove span ${i + 1}`}
                tooltip="Remove this span from the reel"
                icon={<Icon name="close" size={14} />}
                onClick={() => onRemove(i)}
              />
            </li>
          ))}
        </ol>
      )}
      {reelNote && <p className="tx__reel-note" data-cut-reel-note="">{reelNote}</p>}
    </div>
  )
}
