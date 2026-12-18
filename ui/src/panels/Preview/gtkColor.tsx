import { useLayoutEffect, useState, type CSSProperties, type RefObject } from 'react'
import { useLiveColor } from './liveColor'
import type { DeckSlot } from './baseDeckPlan'
import type { PausedSource } from './pausedColor'
import { rememberPlayingFilter, usesPausedBaseCanvas } from './pausedBaseFrame'

// WebKitGTK can deliver already rounded RGB instead of YUV planes. Measure
// the conversion on this webview, once, using synthetic limited BT.709
// samples. Never infer a bias from an editor's picture or read it back.
const clamp = (x: number) => Math.min(1, Math.max(0, x))
function patches() {
  const values = []
  for (let y = 24; y <= 232; y += 16) {
    for (let u = -64; u <= 64; u += 32) {
      for (let v = -64; v <= 64; v += 32) {
        const l = (y - 16) / 219
        const rgb = [l + 1.5748 * v / 224, l - (0.1873243 * u + 0.4681243 * v) / 224, l + 1.8556 * u / 224]
        values.push({ y, u: u + 128, v: v + 128, rgb: rgb.map(x => clamp(x) * 255) })
      }
    }
  }
  return values
}

// A single native compositor gain preserves black. Fit only interior
// samples and reject inconsistent or already accurate conversions.
export function gtkGain(samples: number[][]): number | undefined {
  const reference = patches()
  if (samples.length !== reference.length) return
  const pairs = []
  let xy = 0, xx = 0
  for (const [i, { rgb }] of reference.entries()) {
    for (let c = 0; c < 3; c++) {
      const x = samples[i]?.[c], y = rgb[c]
      if (!Number.isInteger(x) || x < 0 || x > 255 || Math.abs(x - y) > 7) return
      if (x <= 8 || x >= 247) continue
      xy += x * y
      xx += x * x
      pairs.push({ x, y })
    }
  }
  const gain = xy / xx
  if (!Number.isFinite(gain) || Math.abs(gain - 1) * 255 > 7) return
  let before = 0, after = 0
  for (const { x, y } of pairs) {
    before += Math.abs(y - x)
    after += Math.abs(y - Math.round(gain * x))
  }
  return before > pairs.length && after < before * 0.7 ? gain : undefined
}

function calibrate() {
  const values = patches()
  const width = 4 * values.length
  const data = new Uint8Array(width * 6)
  for (const [i, { y, u, v }] of values.entries()) {
    for (let j = 0; j < 4; j++) data.fill(y, width * j + i * 4, width * j + i * 4 + 4)
    for (let j = 4; j < 6; j++) data.set([u, v, u, v], width * j + i * 4)
  }
  const canvas = document.createElement('canvas')
  canvas.width = width
  canvas.height = 4
  const ctx = canvas.getContext('2d', { willReadFrequently: true })
  if (!ctx) return
  const sample = new VideoFrame(data, {
    format: 'NV12', codedWidth: width, codedHeight: 4, timestamp: 0,
    colorSpace: { matrix: 'bt709', primaries: 'bt709', transfer: 'bt709', fullRange: false },
  })
  try {
    ctx.drawImage(sample, 0, 0)
    const row = ctx.getImageData(0, 2, width, 1).data
    return gtkGain(values.map((_, i) => Array.from(row.subarray(16 * i + 8, 16 * i + 11))))
  } finally { sample.close() }
}

let measured: number | null | undefined
export function matchesGtkFrame(frame: VideoFrame) {
  return frame.format === 'BGRX' && frame.colorSpace?.matrix === 'rgb' && frame.colorSpace.fullRange === true
    && frame.colorSpace.primaries === 'bt709' && frame.colorSpace.transfer === 'bt709'
}

function matches(video: HTMLVideoElement) {
  // Avoid touching the decoder on the large-original recovery path.
  if (!video.videoWidth || !video.videoHeight || video.videoWidth * video.videoHeight > 4096 * 2160) return false
  const frame = new VideoFrame(video)
  try { return matchesGtkFrame(frame) } finally { frame.close() }
}

function useGtkColor(ref: RefObject<HTMLVideoElement | null>, source: string | undefined) {
  const [active, setActive] = useState<string>()
  useLayoutEffect(() => {
    const element = ref.current
    if (!element || !source || typeof VideoFrame === 'undefined') return
    const clear = () => setActive(undefined)
    const check = () => {
      if (element.readyState < 2 || element.error || element.currentSrc !== element.src) return clear()
      try {
        if (!matches(element)) return clear()
        if (measured === undefined) measured = calibrate() ?? null
        if (measured) setActive(source)
      } catch { clear() }
    }
    const reset = ['loadstart', 'emptied', 'error']
    const ready = ['loadeddata', 'resize']
    for (const name of reset) element.addEventListener(name, clear)
    for (const name of ready) element.addEventListener(name, check)
    check()
    return () => {
      for (const name of reset) element.removeEventListener(name, clear)
      for (const name of ready) element.removeEventListener(name, check)
      clear()
    }
  }, [ref, source])
  if (!source || active !== source || !measured) return
  return `brightness(${measured})`
}

export function usePreviewColor(
  ref: RefObject<HTMLVideoElement | null>, slot: DeckSlot | null, mediaSrc: string | undefined,
  source: PausedSource | undefined, playing: boolean, style?: CSSProperties,
) {
  const colorRef = useLiveColor(ref, slot, mediaSrc, source, style)
  const video = slot?.video
  const gtk = useGtkColor(ref, source?.gtk709 && source.assetId === video?.assetId && video?.kind === 'source'
    && !style?.filter && (style?.opacity ?? 1) === 1 && typeof document !== 'undefined' && usesPausedBaseCanvas()
    ? video.src : undefined)
  useLayoutEffect(() => {
    if (playing && ref.current && video) rememberPlayingFilter(ref.current, video.assetId, gtk)
  }, [ref, video, playing, gtk])
  const display = gtk ? { ...style, filter: gtk } : style
  const layer = colorRef && <canvas ref={colorRef} className="pv-base" aria-hidden="true"
    data-cut-live-color="bt709" style={style} />
  return { layer, display }
}
