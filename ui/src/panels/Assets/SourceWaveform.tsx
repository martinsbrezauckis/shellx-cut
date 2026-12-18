import {
  type KeyboardEvent,
  type PointerEvent,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from 'react'
import { getWaveform, type Waveform } from '../../lib/client'
import { formatTemporalTime as formatTime } from '../../lib/formatTemporalTime'
import { useCanvasTheme } from '../../lib/useCanvasTheme'

const SEEK_STEP_MS = 1_000
const SEEK_LARGE_STEP_MS = 5_000

interface SourceWaveformProps {
  /** Registered source whose existing media.waveform peaks are projected. */
  asset: string
  /** Measured source duration, in the Source Monitor's canonical milliseconds. */
  durationMs: number
  currentMs: number
  inMs: number
  outMs: number
  /** Update the real Source Monitor transport; this component owns no media state. */
  onSeek: (atMs: number) => void
}

function clamp(value: number, max: number): number {
  return Math.max(0, Math.min(max, Math.round(value)))
}

/**
 * A display-only projection of the server-owned audio peaks. Seeking changes
 * the actual Source Monitor media element through the parent callback; it does
 * not create a timeline lane, mixer state, or local edit mutation.
 */
export default function SourceWaveform({ asset, durationMs, currentMs, inMs, outMs, onSeek }: SourceWaveformProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null)
  const [wave, setWave] = useState<Waveform | null | undefined>(undefined)
  const [width, setWidth] = useState(0)
  const theme = useCanvasTheme()
  const sourceMs = Math.max(0, wave?.source_ms ?? durationMs)
  const isSeekable = sourceMs > 0
  const state = wave === undefined ? 'loading' : wave ? 'ready' : 'unavailable'

  useEffect(() => {
    let live = true
    setWave(undefined)
    // Reuse the timeline's default-resolution promise/cache for this asset;
    // opening Source Monitor must not decode the same audio a second time.
    void getWaveform(asset).then((next) => {
      if (live) setWave(next)
    })
    return () => {
      live = false
    }
  }, [asset])

  useLayoutEffect(() => {
    const canvas = canvasRef.current
    if (!canvas) return
    const measure = () => setWidth(Math.max(0, Math.round(canvas.getBoundingClientRect().width)))
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(canvas)
    return () => observer.disconnect()
  }, [])

  useLayoutEffect(() => {
    const canvas = canvasRef.current
    if (!canvas || width <= 0) return
    const dpr = typeof devicePixelRatio === 'number' ? devicePixelRatio : 1
    const height = 54
    canvas.width = Math.round(width * dpr)
    canvas.height = Math.round(height * dpr)
    const ctx = canvas.getContext('2d')
    if (!ctx) return
    ctx.clearRect(0, 0, canvas.width, canvas.height)
    if (!wave || wave.peaks.length === 0 || sourceMs <= 0) return

    ctx.save()
    ctx.scale(dpr, dpr)
    const position = (ms: number) => clamp((clamp(ms, sourceMs) / sourceMs) * width, width)
    const inX = position(inMs)
    const outX = position(Math.max(inMs, outMs))
    const mid = height / 2
    const amplitude = Math.max(1, mid - 4)

    const css = getComputedStyle(canvas)
    const color = (name: string) => css.getPropertyValue(name).trim() || css.color
    ctx.fillStyle = color('--green-bg')
    ctx.fillRect(inX, 0, Math.max(1, outX - inX), height)
    ctx.strokeStyle = color('--clip-strip-audio')
    ctx.lineWidth = 1
    ctx.beginPath()
    for (let x = 0; x < width; x += 1) {
      const from = Math.floor((x / width) * wave.peaks.length)
      const to = Math.max(from + 1, Math.ceil(((x + 1) / width) * wave.peaks.length))
      let peak = 0
      for (let index = from; index < to && index < wave.peaks.length; index += 1) {
        peak = Math.max(peak, wave.peaks[index] ?? 0)
      }
      const size = peak * amplitude
      ctx.moveTo(x + 0.5, mid - size)
      ctx.lineTo(x + 0.5, mid + size)
    }
    ctx.stroke()

    // A one-pixel gutter keeps the marks visible where they cross tall peaks.
    const marks = [Math.min(inX, width - 1), Math.min(outX, width - 1)]
    const playhead = Math.max(0, Math.min(position(currentMs) - 1, width - 2))
    ctx.fillStyle = color('--surface-3')
    for (const x of marks) ctx.fillRect(x - 1, 0, 3, height)
    ctx.fillRect(playhead - 1, 0, 4, height)
    ctx.fillStyle = color('--amber')
    for (const x of marks) ctx.fillRect(x, 0, 1, height)
    ctx.fillStyle = color('--ink')
    ctx.fillRect(playhead, 0, 2, height)
    ctx.restore()
  }, [currentMs, inMs, outMs, sourceMs, theme, wave, width])

  const seekAtPointer = (event: PointerEvent<HTMLDivElement>) => {
    if (!isSeekable) return
    const bounds = event.currentTarget.getBoundingClientRect()
    if (bounds.width <= 0) return
    onSeek(((event.clientX - bounds.left) / bounds.width) * sourceMs)
  }

  const seekWithKeyboard = (event: KeyboardEvent<HTMLDivElement>) => {
    if (!isSeekable) return
    let next: number | null = null
    if (event.key === 'Home') next = 0
    if (event.key === 'End') next = sourceMs
    if (event.key === 'ArrowLeft') next = currentMs - (event.shiftKey ? SEEK_LARGE_STEP_MS : SEEK_STEP_MS)
    if (event.key === 'ArrowRight') next = currentMs + (event.shiftKey ? SEEK_LARGE_STEP_MS : SEEK_STEP_MS)
    if (next === null) return
    event.preventDefault()
    onSeek(clamp(next, sourceMs))
  }

  const status = !isSeekable
    ? (state === 'loading'
      ? 'Waiting for source timing before seeking; wait for metadata to load or press Play.'
      : 'Source timing is unavailable so seeking is disabled; press Play or check the source file.')
    : state === 'loading'
      ? 'Loading audio waveform… Click or use Arrow keys (Shift + Arrow 5s) to seek.'
      : state === 'unavailable'
        ? 'No waveform could be drawn for this source. Click or use Arrow keys (Shift + Arrow 5s) to seek.'
        : 'Click to seek · Arrow keys move 1s · Shift + Arrow moves 5s'

  return (
    <section
      className="source-waveform"
      data-cut-source-waveform={asset}
      data-cut-source-waveform-state={state}
      aria-label="Source audio waveform"
    >
      <div
        className="source-waveform__control"
        data-cut-source-waveform-control
        role="slider"
        tabIndex={0}
        aria-label="Source waveform position"
        aria-describedby="source-waveform-help"
        aria-valuemin={0}
        aria-valuemax={sourceMs}
        aria-valuenow={clamp(currentMs, sourceMs)}
        aria-valuetext={formatTime(currentMs)}
        aria-disabled={!isSeekable}
        onPointerDown={seekAtPointer}
        onKeyDown={seekWithKeyboard}
      >
        <canvas ref={canvasRef} className="source-waveform__canvas" aria-hidden="true" />
      </div>
      <div className="source-waveform__legend" id="source-waveform-help">
        <span>Audio waveform</span>
        <span className="source-waveform__range">Amber marks show In and Out · Thick line is current</span>
        <span className="source-waveform__status" data-cut-source-waveform-status aria-live="polite">{status}</span>
      </div>
    </section>
  )
}
