import type { MotionClipLink, MotionEffectLayerSummary } from '../../lib/motionLinkModel'
import { Hint } from '../../components/Hint'

export interface MotionEffectsSectionProps {
  link: MotionClipLink
}

const MAX_VISIBLE_LAYERS = 8

function countLabel(count: number, singular: string): string {
  return `${count} ${singular}${count === 1 ? '' : 's'}`
}

function layerName(layer: MotionEffectLayerSummary): string {
  return layer.name || layer.id || 'Unnamed layer'
}

function percent(value: number | null | undefined): string | null {
  return typeof value === 'number' && Number.isFinite(value)
    ? `${Math.round(value * 100)}%`
    : null
}

export default function MotionEffectsSection({ link }: MotionEffectsSectionProps) {
  const effects = link.effects
  if (!effects) return null
  if (!effects.available) {
    return (
      <section className="insp__motion-effects" data-cut-motion-effects data-cut-motion-effects-state="unavailable">
        <div className="insp__subhead">Key and roto</div>
        <p className="insp__motion-warning">This package cannot be read right now. The last render still plays.</p>
      </section>
    )
  }
  const keyed = effects.keyedLayerCount ?? 0
  const roto = effects.rotoLayerCount ?? 0
  const tracked = effects.trackedRotoLayerCount ?? 0
  const layers = (effects.layers ?? []).slice(0, MAX_VISIBLE_LAYERS)
  const hidden = Math.max(0, (effects.layers?.length ?? 0) - layers.length)
  return (
    <section className="insp__motion-effects" data-cut-motion-effects data-cut-motion-effects-state={link.state === 'source-dirty' ? 'render-stale' : 'current'}>
      <div className="insp__subhead">Key and roto</div>
      {keyed === 0 && roto === 0 ? (
        <p className="insp__hint">This clip has no chroma key or roto layers.</p>
      ) : (
        <>
          <div className="insp__motion-effect-counts" aria-label="Key and roto summary">
            <span>{countLabel(keyed, 'keyed layer')}</span>
            <span>{countLabel(roto, 'roto layer')}</span>
            {tracked > 0 && <span>{tracked} tracked</span>}
          </div>
          <ul className="insp__motion-effect-list">
            {layers.map((layer, index) => {
              const spill = percent(layer.keying?.spillSuppression)
              return (
                <li key={`${layer.id || 'layer'}-${index}`} data-cut-motion-effect-layer={layer.id || index}>
                  <Hint as="strong" tip={layer.id || undefined}>{layerName(layer)}</Hint>
                  <span className="insp__motion-effect-tags">
                    {layer.keying && <span>Chroma{layer.keying.keyColor ? ` · ${layer.keying.keyColor}` : ''}</span>}
                    {spill && <span>Spill {spill}</span>}
                    {layer.keying?.matteCleanup && <span>Matte cleanup</span>}
                    {layer.roto && <span>Roto · {layer.roto.frameCount} frame{layer.roto.frameCount === 1 ? '' : 's'}</span>}
                    {layer.roto?.tracked && <span>Tracked{layer.roto.model ? ` · ${layer.roto.model}` : ''}</span>}
                  </span>
                </li>
              )
            })}
          </ul>
          {(effects.truncated || hidden > 0) && <p className="insp__hint">More layers exist. Open ShellX Motion to see them all.</p>}
        </>
      )}
      <p className={link.state === 'source-dirty' ? 'insp__motion-warning' : 'insp__hint'}>
        {link.state === 'source-dirty'
          ? 'The source changed after this render. Refresh the render to update the picture.'
          : 'ShellX Motion owns the key color, spill and matte settings; Cut keeps a rendered picture.'}
      </p>
    </section>
  )
}
