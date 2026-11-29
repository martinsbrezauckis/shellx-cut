// Meter (design contract "Meter", 8.5): an audio level (master, mixer strip, Record
// input). Values are dBFS: `level` is what the bar shows now, `peak` the held peak
// (a thin tick), `min` / `max` the scale (default -60 to 0).
//
//   <Meter label="Master output level" level={-18.4} peak={-6} scale readout />
//   <Meter label="Strip A1" size="sm" level={rmsDb} peak={heldDb} clipped={clip} />
//
// Zones: green up to -12 dB, amber up to -3 dB, red above. The zone is also the
// scale ticks and the number (readout), never colour alone; a clipped signal also
// shows the latched word CLIP and the track's outline.
//
// Many of today's meters are written 60 times a second straight into the DOM
// (a requestAnimationFrame loop with refs, no setState, so the mixer is not
// re-rendered). `paintMeter(root, state)` is that path: it writes the same
// geometry the render does (`meterGeometry`), so both agree (test). `nextPeakHold`
// is the peak-hold both loops repeat today (hold, then fall to the new level).
//
// role="meter" with aria-valuenow and a spoken value in dB. A silent input
// (-Infinity) reads as the scale's floor.

import type { HTMLAttributes, Ref } from 'react'
import { cx } from '../base'

export type MeterSize = 'sm' | 'md'
export type MeterOrientation = 'vertical' | 'horizontal'

export interface MeterState {
  /** dBFS; -Infinity is silence. */
  level: number
  peak?: number
  clipped?: boolean
}

export interface MeterScale {
  min: number
  max: number
  /** Where green ends and amber starts, and where amber ends and red starts. */
  amberFrom: number
  redFrom: number
}

export const METER_DEFAULTS: MeterScale = { min: -60, max: 0, amberFrom: -12, redFrom: -3 }

/** 0 to 100: where a level sits on the scale. Silence and anything below the floor read 0. */
export function meterPercent(db: number, min = METER_DEFAULTS.min, max = METER_DEFAULTS.max): number {
  if (Number.isNaN(db) || db === -Infinity) return 0
  if (db === Infinity) return 100
  return Math.min(100, Math.max(0, ((db - min) / (max - min)) * 100))
}

export interface MeterGeometry {
  /** Share of the bar (0..100) the level covers. */
  levelPercent: number
  /** Where the held peak tick sits (0..100); null when there is no peak. */
  peakPercent: number | null
  zones: ReadonlyArray<{ zone: 'green' | 'amber' | 'red'; from: number; to: number }>
}

export function meterGeometry(state: MeterState, scale: MeterScale = METER_DEFAULTS): MeterGeometry {
  const amber = meterPercent(scale.amberFrom, scale.min, scale.max)
  const red = meterPercent(scale.redFrom, scale.min, scale.max)
  return {
    levelPercent: meterPercent(state.level, scale.min, scale.max),
    peakPercent: state.peak === undefined ? null : meterPercent(state.peak, scale.min, scale.max),
    zones: [
      { zone: 'green', from: 0, to: amber },
      { zone: 'amber', from: amber, to: red },
      { zone: 'red', from: red, to: 100 },
    ],
  }
}

/** The peak-hold of the mixer and master loops: a new peak at or above the held one (or after the hold time) replaces it. */
export function nextPeakHold(held: { db: number; until: number }, peakDb: number, now: number, holdMs = 1_200): { db: number; until: number } {
  return peakDb >= held.db || now > held.until ? { db: peakDb, until: now + holdMs } : held
}

export function formatDb(db: number): string {
  return Number.isFinite(db) ? `${db.toFixed(1)} dB` : '-∞ dB'
}

export function meterValueText(state: MeterState, clipLabel: string, format: (db: number) => string = formatDb): string {
  return state.clipped ? `${format(state.level)}, ${clipLabel}` : format(state.level)
}

const spoken = (db: number, scale: MeterScale) => (Number.isFinite(db) ? Math.min(scale.max, Math.max(scale.min, db)) : scale.min)

export interface MeterProps extends Omit<HTMLAttributes<HTMLDivElement>, 'children' | 'title'> {
  ref?: Ref<HTMLDivElement>
  /** What is measured ("Master output level"): the meter's name. */
  label: string
  level: number
  peak?: number
  orientation?: MeterOrientation
  /** sm: a slim strip beside a control (mixer strip, master); md: default. */
  size?: MeterSize
  min?: number
  max?: number
  amberFrom?: number
  redFrom?: number
  /** dB ticks beside the bar: true = every 12 dB, or the dB values to mark. */
  scale?: boolean | readonly number[]
  /** The peak as a number in mono. */
  readout?: boolean
  /** Latched clip: shows the word and outlines the bar. */
  clipped?: boolean
  clipLabel?: string
  /** Replaces the spoken value. */
  valueText?: string
  format?: (db: number) => string
}

function ticksOf(scale: MeterProps['scale'], s: MeterScale): number[] {
  if (!scale) return []
  if (Array.isArray(scale)) return [...scale]
  const out: number[] = []
  for (let db = s.max; db >= s.min; db -= 12) out.push(db)
  return out
}

export function Meter({
  label, level, peak, orientation = 'vertical', size = 'md', min = METER_DEFAULTS.min, max = METER_DEFAULTS.max,
  amberFrom = METER_DEFAULTS.amberFrom, redFrom = METER_DEFAULTS.redFrom, scale, readout, clipped, clipLabel = 'CLIP',
  valueText, format = formatDb, className, ...rest
}: MeterProps) {
  const range: MeterScale = { min, max, amberFrom, redFrom }
  const geometry = meterGeometry({ level, peak }, range)
  const vertical = orientation === 'vertical'
  const along = vertical ? 'bottom' : 'left'
  const extent = vertical ? 'height' : 'width'
  const ticks = ticksOf(scale, range)
  return (
    <div
      {...rest}
      className={cx('ds-meter', vertical ? 'ds-meter--v' : 'ds-meter--h', `ds-meter--${size}`, clipped && 'ds-meter--clipped', className)}
      role="meter"
      aria-label={label}
      aria-valuemin={min}
      aria-valuemax={max}
      aria-valuenow={spoken(level, range)}
      aria-valuetext={valueText ?? meterValueText({ level, clipped }, clipLabel, format)}
      data-ds-meter=""
      data-ds-meter-clip={clipped ? '' : undefined}
    >
      <div className="ds-meter__track">
        {geometry.zones.map((zone) => (
          <span key={zone.zone} className={`ds-meter__zone ds-meter__zone--${zone.zone}`} style={{ [along]: `${zone.from}%`, [extent]: `${zone.to - zone.from}%` }} />
        ))}
        <span className="ds-meter__mask" data-ds-meter-mask="" style={{ [vertical ? 'top' : 'right']: 0, [extent]: `${100 - geometry.levelPercent}%` }} />
        <span className="ds-meter__peak" data-ds-meter-peak="" hidden={geometry.peakPercent === null} style={geometry.peakPercent === null ? undefined : { [along]: `${geometry.peakPercent}%` }} />
      </div>
      {ticks.length ? (
        <div className="ds-meter__scale" aria-hidden="true">
          {ticks.map((db) => <span key={db} className="ds-meter__tick" style={{ [along]: `${meterPercent(db, min, max)}%` }}>{db}</span>)}
        </div>
      ) : null}
      {readout ? <span className="ds-meter__readout" data-ds-meter-readout="">{peak === undefined ? format(level) : format(peak)}</span> : null}
      <span className="ds-meter__clip" data-ds-meter-clip-flag="" hidden={!clipped}>{clipLabel}</span>
    </div>
  )
}

/**
 * The imperative route for a meter drawn by a requestAnimationFrame loop: writes
 * the mask, the peak tick, the spoken value, the readout and the clip flag of a
 * rendered Meter without a React render. Same geometry as the render.
 */
export function paintMeter(root: HTMLElement, state: MeterState, options: { clipLabel?: string; format?: (db: number) => string } = {}): void {
  const min = Number(root.getAttribute('aria-valuemin'))
  const max = Number(root.getAttribute('aria-valuemax'))
  const scale: MeterScale = { ...METER_DEFAULTS, min: Number.isFinite(min) ? min : METER_DEFAULTS.min, max: Number.isFinite(max) ? max : METER_DEFAULTS.max }
  const g = meterGeometry(state, scale)
  const vertical = root.classList.contains('ds-meter--v')
  const mask = root.querySelector<HTMLElement>('[data-ds-meter-mask]')
  const tick = root.querySelector<HTMLElement>('[data-ds-meter-peak]')
  const readout = root.querySelector<HTMLElement>('[data-ds-meter-readout]')
  const flag = root.querySelector<HTMLElement>('[data-ds-meter-clip-flag]')
  const format = options.format ?? formatDb
  if (mask) mask.style[vertical ? 'height' : 'width'] = `${100 - g.levelPercent}%`
  if (tick) {
    tick.hidden = g.peakPercent === null
    if (g.peakPercent !== null) tick.style[vertical ? 'bottom' : 'left'] = `${g.peakPercent}%`
  }
  if (readout) readout.textContent = format(state.peak ?? state.level)
  if (flag) flag.hidden = !state.clipped
  root.classList.toggle('ds-meter--clipped', Boolean(state.clipped))
  if (state.clipped) root.setAttribute('data-ds-meter-clip', ''); else root.removeAttribute('data-ds-meter-clip')
  root.setAttribute('aria-valuenow', String(spoken(state.level, scale)))
  root.setAttribute('aria-valuetext', meterValueText(state, options.clipLabel ?? flag?.textContent ?? 'CLIP', format))
}
