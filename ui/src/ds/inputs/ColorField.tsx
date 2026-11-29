// Color field (design 8.3 "Color field"): choose a colour (caption colour, title colour,
// marker colour): a swatch button that opens Cut's own picker, and a mono hex field.
// Cut's own picker (not the system colour dialog, which differs on every system and is
// the same kind of native control as the system list): a saturation / brightness area,
// a hue strip and, when `presets` are given, a row of named swatches.
//
// The colour VALUE is data and the only place a raw colour is written (the swatch's
// background, the picker's gradients: marked ds-allow below). The swatch has a 1 px
// control border so white is visible on a light surface.
//
// Value in "#RRGGBB" (upper case); `onChange` fires with a valid colour while the person
// drags in the picker, picks a preset or types a finished hex (#rgb widens). Text that is
// not a colour is not reported: on blur the field goes back to the current colour, and
// while it is wrong the field is marked invalid (`errorText` is the site's sentence).
// Keyboard: Enter or Space on the swatch opens the picker, Escape closes it (focus returns
// to the swatch), arrows move inside the picker's area (Shift x10) and strip.
// The input takes `data-cut-*`; the swatch button takes `swatchProps`.

import { useCallback, useEffect, useRef, useState, type ButtonHTMLAttributes, type InputHTMLAttributes, type KeyboardEvent, type PointerEvent, type ReactNode, type Ref } from 'react'
import type { ControlAnswer } from '../../lib/availability/types'
import {
  cx, Layer, layerClassName, mergeIds, useEscapeLayer, scopeOf, useControlAvailability, useDismiss, useFloatingPosition, useMergedRefs, useStableId, type ReasonNext, textTraits,
} from '../base'
import { Field, fieldDescribedBy } from './Field'
import { useProjectSessionFence } from './ProjectSessionFence'
import { hexToHsv, hsvToHex, normalizeHex, type Hsv } from './colorModel'

export interface ColorPreset { name: string; value: string }

export interface ColorFieldProps extends Omit<InputHTMLAttributes<HTMLInputElement>, 'value' | 'onChange' | 'size' | 'type' | 'defaultValue'> {
  ref?: Ref<HTMLInputElement>
  /** "#RRGGBB". */
  value: string
  onChange: (hex: string) => void
  /** Named swatches under the picker's area (each is a button named "Name #HEX"). */
  presets?: readonly ColorPreset[]
  /** The swatch button's accessible name before the value ("Color" by default: "Color, #3B82F6"). */
  swatchLabel?: string
  /** More props for the swatch button (data-cut-*, title). */
  swatchProps?: ButtonHTMLAttributes<HTMLButtonElement>
  /** Hide the area and strip and offer only the presets (a field with a fixed palette). */
  presetsOnly?: boolean
  size?: 'sm' | 'md'
  label?: string
  help?: ReactNode
  invalid?: boolean
  errorText?: string
  inline?: boolean
  availability?: ControlAnswer
  reasonPlace?: 'tooltip' | 'inline'
  onNext?: ReasonNext
}

/** A drag over an element reports (x, y) as 0..1 fractions; the press and every move report. */
function useDrag(onMove: (x: number, y: number) => void) {
  const element = useRef<HTMLDivElement | null>(null)
  const active = useRef(false)
  const report = (event: PointerEvent<HTMLDivElement>) => {
    const rect = element.current?.getBoundingClientRect()
    if (!rect || rect.width === 0 || rect.height === 0) return
    onMove(Math.min(1, Math.max(0, (event.clientX - rect.left) / rect.width)), Math.min(1, Math.max(0, (event.clientY - rect.top) / rect.height)))
  }
  return {
    ref: element,
    onPointerDown: (event: PointerEvent<HTMLDivElement>) => {
      if (event.button !== 0) return
      event.preventDefault()
      active.current = true
      event.currentTarget.setPointerCapture?.(event.pointerId)
      event.currentTarget.focus({ preventScroll: true })
      report(event)
    },
    onPointerMove: (event: PointerEvent<HTMLDivElement>) => { if (active.current) report(event) },
    onPointerUp: (event: PointerEvent<HTMLDivElement>) => { active.current = false; event.currentTarget.releasePointerCapture?.(event.pointerId) },
    onPointerCancel: () => { active.current = false },
  }
}

export function ColorField({
  ref, value, onChange, presets, swatchLabel = 'Color', swatchProps, presetsOnly, size = 'sm', label, help, invalid, errorText, inline, availability, reasonPlace,
  onNext, className, id, readOnly, onBlur, onKeyDown, ...rest
}: ColorFieldProps) {
  const fence = useProjectSessionFence()
  const editSession = useRef<number | null>(null)
  const stale = () => Boolean(fence && fence.current() !== (editSession.current ?? fence.rendered))
  const generated = useStableId('ds-color')
  const inputId = id ?? generated
  const pickerId = `${inputId}-picker`
  const framed = Boolean(label || help || errorText)
  const normal = normalizeHex(value) ?? '#000000'
  const [draft, setDraft] = useState<string | null>(null)
  const [open, setOpen] = useState(false)
  const [swatch, setSwatch] = useState<HTMLButtonElement | null>(null)
  const [panel, setPanel] = useState<HTMLDivElement | null>(null)
  const inputRef = useMergedRefs<HTMLInputElement>(ref)
  // The picker holds hue separately: grey and black have no hue of their own, and a drag across them must not reset it.
  const [hsv, setHsv] = useState<Hsv>(() => hexToHsv(normal) ?? { h: 0, s: 0, v: 0 })
  const valueRef = useRef(normal)
  useEffect(() => {
    if (normal === valueRef.current) return
    valueRef.current = normal
    const next = hexToHsv(normal)
    if (next) setHsv((current) => (hsvToHex(current) === normal ? current : { h: next.s === 0 || next.v === 0 ? current.h : next.h, s: next.s, v: next.v }))
  }, [normal])
  const text = draft ?? normal
  const bad = draft !== null && normalizeHex(draft) === null

  const av = useControlAvailability(
    { availability, reason: reasonPlace ?? (framed ? 'inline' : 'tooltip'), kind: 'text', onNext },
    {
      ...textTraits(),
      ...rest,
      id: inputId,
      ref: inputRef,
      readOnly,
      type: 'text' as const,
      maxLength: 7,
      value: text,
      'aria-describedby': mergeIds(rest['aria-describedby'], fieldDescribedBy(inputId, { help, error: (invalid || bad) && errorText })),
      onChange: (event: React.ChangeEvent<HTMLInputElement>) => {
        if (editSession.current === null) editSession.current = fence?.rendered ?? null
        if (stale()) { setDraft(null); return }
        const next = event.currentTarget.value
        setDraft(next)
        const hex = normalizeHex(next)
        if (hex) { valueRef.current = hex; onChange(hex) }
      },
      onBlur: (event: React.FocusEvent<HTMLInputElement>) => { if (!stale()) onBlur?.(event); editSession.current = null; setDraft(null) },
      onKeyDown: (event: KeyboardEvent<HTMLInputElement>) => {
        onKeyDown?.(event)
        if (event.key === 'Escape' && draft !== null) { event.preventDefault(); event.stopPropagation(); setDraft(null) }
      },
    },
  )
  const blocked = av.blocked

  const apply = useCallback((next: Hsv) => {
    if (stale()) return
    setHsv(next)
    const hex = hsvToHex(next)
    valueRef.current = hex
    setDraft(null)
    onChange(hex)
  }, [onChange, fence])
  const area = useDrag((x, y) => apply({ ...hsv, s: x, v: 1 - y }))
  const strip = useDrag((x) => apply({ ...hsv, h: x * 360 }))
  const pick = (hex: string) => { if (stale()) return; const next = normalizeHex(hex); if (next) { setDraft(null); valueRef.current = next; onChange(next); const h = hexToHsv(next); if (h) setHsv(h) } }

  const close = useCallback((refocus: boolean) => { setOpen(false); if (refocus) swatch?.focus({ preventScroll: true }) }, [swatch])
  useFloatingPosition(swatch, panel, { open, side: 'bottom', align: 'start', limitHeight: true })
  useDismiss(open, { anchor: swatch, floating: panel, onDismiss: () => close(false) })
  // Escape closes only the innermost layer: the picker (or, first, an unfinished hex draft), before a popover or dialog around the field.
  const escapeRef = useRef<() => void>(() => {})
  escapeRef.current = () => { if (draft !== null) setDraft(null); else close(true) }
  useEscapeLayer(open, () => escapeRef.current())
  useEffect(() => { if (blocked && open) setOpen(false) }, [blocked, open])

  const nudge = (event: KeyboardEvent<HTMLDivElement>, kind: 'area' | 'strip') => {
    const big = event.shiftKey ? 0.1 : 0.01
    const delta: Record<string, [number, number]> = { ArrowLeft: [-big, 0], ArrowRight: [big, 0], ArrowUp: [0, -big], ArrowDown: [0, big] }
    const move = delta[event.key]
    if (!move) return
    event.preventDefault()
    if (kind === 'area') apply({ ...hsv, s: Math.min(1, Math.max(0, hsv.s + move[0])), v: Math.min(1, Math.max(0, hsv.v - move[1])) })
    else apply({ ...hsv, h: Math.min(360, Math.max(0, hsv.h + (move[0] + move[1]) * 360)) })
  }
  const onPanelKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); close(true) }
  }

  const scope = scopeOf(swatch)
  const hueColor = hsvToHex({ h: hsv.h, s: 1, v: 1 })
  const swatchGrey = av.greyed
  const control = (
    <span className={cx('ds-colorfield', `ds-colorfield--${size}`, className)}>
      <button
        {...swatchProps}
        ref={setSwatch}
        type="button"
        aria-label={`${swatchLabel}, ${normal}`}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-controls={open ? pickerId : undefined}
        aria-disabled={swatchGrey ? true : undefined}
        aria-describedby={swatchGrey ? av.reasonId : undefined}
        data-cut-availability={swatchGrey?.state}
        data-cut-availability-rule={swatchGrey?.rule}
        data-cut-part="swatch"
        className={cx('ds-colorfield__swatch', 'ds-focusable', 'ds-greyable', swatchProps?.className)}
        // ds-allow: inline-color the swatch shows the colour value itself (data)
        style={{ backgroundColor: normal }}
        onClick={av.guard(() => { if (!readOnly) setOpen((was) => !was) })}
        onKeyDown={(event) => {
          swatchProps?.onKeyDown?.(event)
          // The focus stays on the swatch while the picker is open: Escape closes the picker and goes no further
          // (a dialog around the field stays open).
          if (open && event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); close(true) }
        }}
      />
      <input
        {...av.props}
        aria-invalid={invalid || bad || undefined}
        className={cx('ds-input', `ds-input--${size}`, 'ds-input--mono', 'ds-colorfield__hex', 'ds-focusable', 'ds-greyable', 'ds-greyable--filled')}
      />
      {open ? (
        <Layer>
          <div
            ref={setPanel}
            id={pickerId}
            role="dialog"
            aria-label={swatchLabel}
            data-theme={scope.theme}
            className={cx(layerClassName('popover'), 'ds-color__panel', scope.media && 'ds-on-media')}
            onKeyDown={onPanelKeyDown}
            onMouseDown={(event) => { if (!(event.target instanceof HTMLInputElement)) event.preventDefault() }}
          >
            {presetsOnly ? null : (
              <>
                <div
                  {...area}
                  role="slider"
                  tabIndex={0}
                  aria-label={swatchLabel}
                  aria-valuemin={0}
                  aria-valuemax={100}
                  aria-valuenow={Math.round(hsv.s * 100)}
                  aria-valuetext={`${Math.round(hsv.s * 100)}% / ${Math.round(hsv.v * 100)}%`}
                  data-cut-part="area"
                  className="ds-color__area ds-focusable"
                  // ds-allow: inline-color the area is drawn from the current hue (data)
                  style={{ backgroundColor: hueColor }}
                  onKeyDown={(event) => nudge(event, 'area')}
                >
                  <span className="ds-color__area-dot" style={{ left: `${hsv.s * 100}%`, top: `${(1 - hsv.v) * 100}%` }} />
                </div>
                <div
                  {...strip}
                  role="slider"
                  tabIndex={0}
                  aria-label={swatchLabel}
                  aria-valuemin={0}
                  aria-valuemax={360}
                  aria-valuenow={Math.round(hsv.h)}
                  data-cut-part="hue"
                  className="ds-color__hue ds-focusable"
                  onKeyDown={(event) => nudge(event, 'strip')}
                >
                  <span className="ds-color__hue-dot" style={{ left: `${(hsv.h / 360) * 100}%` }} />
                </div>
              </>
            )}
            {presets && presets.length > 0 ? (
              <div className="ds-color__presets" role="group" aria-label={swatchLabel}>
                {presets.map((preset) => (
                  <button
                    key={preset.value}
                    type="button"
                    data-cut-part="preset"
                    data-cut-part-key={preset.value}
                    className="ds-color__preset ds-focusable"
                    aria-label={`${preset.name} ${preset.value}`}
                    aria-pressed={normalizeHex(preset.value) === normal}
                    title={`${preset.name} ${preset.value}`}
                    // ds-allow: inline-color a preset swatch shows its own colour (data)
                    style={{ backgroundColor: preset.value }}
                    onClick={() => { pick(preset.value); close(true) }}
                  />
                ))}
              </div>
            ) : null}
          </div>
        </Layer>
      ) : null}
    </span>
  )
  if (!framed) return <>{control}{av.reason}{av.tooltip}</>
  return (
    <Field label={label} htmlFor={inputId} help={help} errorText={errorText} invalid={invalid || bad} inline={inline} reason={av.reason}>
      {control}
      {av.tooltip}
    </Field>
  )
}
