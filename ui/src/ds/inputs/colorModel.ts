// The pure part of the Color field: reading a hex colour and converting between hex and
// hue / saturation / value for the picker. No React, no DOM.
// A colour is written "#RRGGBB" (upper case) everywhere the field reports one.
// #rgb is accepted and widened; the leading # is optional when typing.

export interface Rgb { r: number; g: number; b: number }
export interface Hsv { h: number; s: number; v: number }

/** "#RRGGBB" (upper case) for "#rgb", "rgb", "#rrggbb" or "rrggbb"; null otherwise. */
export function normalizeHex(text: string): string | null {
  const match = /^#?([0-9a-fA-F]{3}|[0-9a-fA-F]{6})$/.exec(text.trim())
  if (!match) return null
  const digits = match[1].length === 3 ? [...match[1]].map((c) => c + c).join('') : match[1]
  return `#${digits.toUpperCase()}`
}

export function hexToRgb(hex: string): Rgb | null {
  const normal = normalizeHex(hex)
  if (!normal) return null
  return { r: parseInt(normal.slice(1, 3), 16), g: parseInt(normal.slice(3, 5), 16), b: parseInt(normal.slice(5, 7), 16) }
}

const byte = (n: number) => Math.max(0, Math.min(255, Math.round(n)))
export function rgbToHex({ r, g, b }: Rgb): string {
  return `#${[r, g, b].map((n) => byte(n).toString(16).padStart(2, '0')).join('').toUpperCase()}`
}

/** h 0..360, s and v 0..1. */
export function rgbToHsv({ r, g, b }: Rgb): Hsv {
  const rr = r / 255
  const gg = g / 255
  const bb = b / 255
  const max = Math.max(rr, gg, bb)
  const min = Math.min(rr, gg, bb)
  const delta = max - min
  let h = 0
  if (delta > 0) {
    if (max === rr) h = ((gg - bb) / delta) % 6
    else if (max === gg) h = (bb - rr) / delta + 2
    else h = (rr - gg) / delta + 4
    h *= 60
    if (h < 0) h += 360
  }
  return { h, s: max === 0 ? 0 : delta / max, v: max }
}

export function hsvToRgb({ h, s, v }: Hsv): Rgb {
  const hue = ((h % 360) + 360) % 360
  const c = v * s
  const x = c * (1 - Math.abs(((hue / 60) % 2) - 1))
  const m = v - c
  const [r, g, b] = hue < 60 ? [c, x, 0] : hue < 120 ? [x, c, 0] : hue < 180 ? [0, c, x] : hue < 240 ? [0, x, c] : hue < 300 ? [x, 0, c] : [c, 0, x]
  return { r: byte((r + m) * 255), g: byte((g + m) * 255), b: byte((b + m) * 255) }
}

export const hexToHsv = (hex: string): Hsv | null => {
  const rgb = hexToRgb(hex)
  return rgb ? rgbToHsv(rgb) : null
}
export const hsvToHex = (hsv: Hsv): string => rgbToHex(hsvToRgb(hsv))
