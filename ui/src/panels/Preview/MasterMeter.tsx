// panels/Preview/MasterMeter — master output level meter (Audio Monitoring v2a).
//
// Role: a real dBFS level meter driven by a Web Audio AnalyserNode tapped off the
// timeline-audio <audio> element (the SAME full mix export.audio produces, so the
// meter reads the EXACT export level — WYSIWYG, never a JS re-mix). The AnalyserNode
// is created in Preview/index.tsx (it owns the <audio> + the play gesture that
// unlocks the AudioContext); this component only VISUALISES it.
//
// Design: the rAF metering loop lives HERE and repaints the shared Meter with
// `paintMeter` / `nextPeakHold` (ds/feedback) and the data-* attributes — it never
// calls setState, so a 60 fps meter does NOT re-render the Preview tree. Ballistics: instantaneous RMS
// for the bar, true-peak with a ~1.2 s peak-hold tick, a clip flag at ~0 dBFS.
//
// Verification hooks (Playwright): data-cut-meter-db (RMS dBFS), data-cut-meter-peak
// (held peak dBFS), data-cut-meter-clip (present when peak >= ~0 dBFS).

import { useEffect, useRef } from 'react'
import { Meter, nextPeakHold, paintMeter } from '../../ds/feedback'
import { blockLevels } from './meterMath'

export function MasterMeter({
  analyser,
  active,
}: {
  analyser: AnalyserNode | null
  active: boolean
}) {
  const rootRef = useRef<HTMLDivElement>(null)

  useEffect(() => {
    const root = rootRef.current
    if (!root) return
    const reset = () => {
      paintMeter(root, { level: -Infinity })
      root.setAttribute('data-cut-meter-db', '-inf')
      root.setAttribute('data-cut-meter-peak', '-inf')
      root.removeAttribute('data-cut-meter-clip')
    }
    if (!analyser || !active) {
      reset()
      return
    }
    const buf = new Float32Array(analyser.fftSize)
    let raf = 0
    let held = { db: -Infinity, until: 0 }
    const tick = () => {
      analyser.getFloatTimeDomainData(buf)
      const { rmsDb, peakDb, clip } = blockLevels(buf)
      // Peak-hold: jump up immediately, hold ~1.2 s, then let the new peak win.
      held = nextPeakHold(held, peakDb, performance.now())
      paintMeter(root, { level: rmsDb, peak: held.db, clipped: clip })
      root.setAttribute('data-cut-meter-db', isFinite(rmsDb) ? rmsDb.toFixed(1) : '-inf')
      root.setAttribute('data-cut-meter-peak', isFinite(held.db) ? held.db.toFixed(1) : '-inf')
      if (clip) root.setAttribute('data-cut-meter-clip', '')
      else root.removeAttribute('data-cut-meter-clip')
      raf = requestAnimationFrame(tick)
    }
    raf = requestAnimationFrame(tick)
    return () => cancelAnimationFrame(raf)
  }, [analyser, active])

  return (
    <Meter
      ref={rootRef}
      size="sm"
      className="pv-meter"
      label="Master output level"
      level={-Infinity}
      data-cut-meter
      data-cut-meter-db="-inf"
    />
  )
}
