import { useEffect, useMemo, useState } from 'react'
import { Button } from '../../ds/controls'
import { NumberField, Select, type SelectEntry } from '../../ds/inputs'
import { Popover, type PopoverCloseReason } from '../../ds/overlays'
import { useControl } from '../../lib/availability/Greying'
import { conditionsOf } from './clipMenuFacts'
import { getTransitionsCatalog, type TransitionCatalogEntry } from '../../lib/catalogs'
import { crossfadeStartStyle, type Seam } from './layout'

const XFADE_DEFAULT_MS = 500

/** Fallback edit.crossfade transition styles if transitions.list is unreachable -
 *  the popover is normally CATALOG-DRIVEN (getTransitionsCatalog), so a new engine
 *  transition shows up without a source edit. This keeps the picker non-empty when
 *  the engine read fails. 'dissolve' is the classic cross-dissolve default. */
const TRANSITION_STYLES_FALLBACK = [
  'dissolve', 'fade', 'fadeblack', 'fadewhite', 'fadegrays', 'fadefast', 'fadeslow',
  'wipeleft', 'wiperight', 'wipeup', 'wipedown', 'wipetl', 'wipetr', 'wipebl', 'wipebr',
  'slideleft', 'slideright', 'slideup', 'slidedown',
  'smoothleft', 'smoothright', 'smoothup', 'smoothdown',
  'coverleft', 'coverright', 'coverup', 'coverdown',
  'revealleft', 'revealright', 'revealup', 'revealdown',
  'circleopen', 'circleclose', 'circlecrop', 'rectcrop',
  'horzopen', 'horzclose', 'vertopen', 'vertclose',
  'diagtl', 'diagtr', 'diagbl', 'diagbr',
  'hlslice', 'hrslice', 'vuslice', 'vdslice',
  'radial', 'pixelize', 'hblur', 'distance', 'squeezeh', 'squeezev', 'zoomin',
  'hlwind', 'hrwind', 'vuwind', 'vdwind',
] as const

/** The catalog names are ffmpeg's codenames; a person reads words. A name that is not here is shown with a capital letter. */
const STYLE_LABELS: Record<string, string> = {
  dissolve: 'Dissolve', fade: 'Fade', fadeblack: 'Fade through black', fadewhite: 'Fade through white', fadegrays: 'Fade through gray',
  fadefast: 'Fast fade', fadeslow: 'Slow fade',
  wipeleft: 'Wipe left', wiperight: 'Wipe right', wipeup: 'Wipe up', wipedown: 'Wipe down',
  wipetl: 'Wipe from top left', wipetr: 'Wipe from top right', wipebl: 'Wipe from bottom left', wipebr: 'Wipe from bottom right',
  slideleft: 'Slide left', slideright: 'Slide right', slideup: 'Slide up', slidedown: 'Slide down',
  smoothleft: 'Smooth slide left', smoothright: 'Smooth slide right', smoothup: 'Smooth slide up', smoothdown: 'Smooth slide down',
  coverleft: 'Cover left', coverright: 'Cover right', coverup: 'Cover up', coverdown: 'Cover down',
  revealleft: 'Reveal left', revealright: 'Reveal right', revealup: 'Reveal up', revealdown: 'Reveal down',
  circleopen: 'Circle open', circleclose: 'Circle close', circlecrop: 'Circle crop', rectcrop: 'Rectangle crop',
  horzopen: 'Horizontal open', horzclose: 'Horizontal close', vertopen: 'Vertical open', vertclose: 'Vertical close',
  diagtl: 'Diagonal from top left', diagtr: 'Diagonal from top right', diagbl: 'Diagonal from bottom left', diagbr: 'Diagonal from bottom right',
  hlslice: 'Slices from the left', hrslice: 'Slices from the right', vuslice: 'Slices from the bottom', vdslice: 'Slices from the top',
  radial: 'Radial', pixelize: 'Pixelate', hblur: 'Horizontal blur', distance: 'Distance', squeezeh: 'Squeeze horizontal', squeezev: 'Squeeze vertical',
  zoomin: 'Zoom in', hlwind: 'Wind from the left', hrwind: 'Wind from the right', vuwind: 'Wind from the bottom', vdwind: 'Wind from the top',
}
export const styleLabel = (name: string): string => Object.hasOwn(STYLE_LABELS, name) ? STYLE_LABELS[name] : `${name.charAt(0).toUpperCase()}${name.slice(1)}`

interface CrossfadePopoverProps {
  seam: Seam
  leftPx: number
  topPx: number
  heightPx: number
  onApply: (durationMs: number, transition: string) => void
  onClose: (reason: PopoverCloseReason) => void
}

/** Crossfade duration editor for a selected seam. The parent owns the actual
 * edit.crossfade dispatch; this component owns the floating control surface: an anchor spanning the seam lane
 * (inside the scrolling content, so the popover follows it) and the shared Popover drawn in the layer root. */
export default function CrossfadePopover({
  seam,
  leftPx,
  topPx,
  heightPx,
  onApply,
  onClose,
}: CrossfadePopoverProps) {
  const [val, setVal] = useState<number>(seam.xfadeMs > 0 ? seam.xfadeMs : XFADE_DEFAULT_MS)
  const [style, setStyle] = useState<string>(() => crossfadeStartStyle(seam))
  const [catalog, setCatalog] = useState<TransitionCatalogEntry[]>([])
  const [anchor, setAnchor] = useState<HTMLSpanElement | null>(null)
  const clear = useControl('clear-xfade', conditionsOf(seam.xfadeMs === 0 && 'timeline.crossfade-none'))

  useEffect(() => {
    let live = true
    void getTransitionsCatalog().then((c) => { if (live) setCatalog(c.transitions) })
    return () => { live = false }
  }, [])

  const options = useMemo<SelectEntry[]>(() => {
    // A stored style the list does not know (a newer file) stays selectable by its own name, so Apply never swaps it silently.
    const known = new Set<string>(catalog.length === 0 ? TRANSITION_STYLES_FALLBACK : catalog.map((t) => t.name))
    const extra: SelectEntry[] = known.has(style) ? [] : [{ value: style, label: styleLabel(style) }]
    if (catalog.length === 0) return [...extra, ...TRANSITION_STYLES_FALLBACK.map((s) => ({ value: s, label: styleLabel(s) }))]
    const groups = new Map<string, TransitionCatalogEntry[]>()
    for (const t of catalog) groups.set(t.category, [...(groups.get(t.category) ?? []), t])
    return [...extra, ...[...groups.entries()].map(([group, items]) => ({
      group,
      options: items.map((t) => ({ value: t.name, label: styleLabel(t.name), title: t.description })),
    }))]
  }, [catalog, style])

  return (
    <>
      <span ref={setAnchor} data-cut-xfade-anchor="" aria-hidden="true" style={{ position: 'absolute', left: leftPx, top: topPx, width: 1, height: heightPx }} />
      <Popover
        anchor={anchor}
        side="top"
        align="center"
        size="sm"
        title="Crossfade"
        data-cut-xfade-pop={`${seam.leftId}:${seam.rightId}`}
        onClose={onClose}
        actions={
          <>
            <Button variant="primary" data-cut-action="apply-xfade" onClick={() => onApply(val, style)}>Apply</Button>
            <Button variant="quiet" data-cut-action="clear-xfade" availability={clear} reasonPlace="inline" onClick={() => onApply(0, style)}>Clear</Button>
          </>
        }
      >
        <NumberField
          label="Length"
          unit="ms"
          min={0}
          step={50}
          value={val}
          data-cut-xfade-input=""
          onPreview={(v) => setVal(Math.max(0, Math.round(v)))}
          onCommit={(v) => setVal(Math.max(0, Math.round(v)))}
          onKeyDown={(event) => { if (event.key === 'Enter') onApply(val, style) }}
        />
        <Select
          aria-label="Transition style"
          data-cut-xfade-style=""
          data-cut-xfade-style-count={catalog.length || undefined}
          options={options}
          value={style}
          onChange={(value) => setStyle(String(value))}
        />
        <p className="tl-xfade-pop__note">The transition overlaps the two clips and shortens the timeline.</p>
      </Popover>
    </>
  )
}
