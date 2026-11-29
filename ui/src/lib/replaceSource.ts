import { callVerb, mediaClipTimelineDurationMs, type Asset, type VerbArgs } from './client'

type Clip = { id: string; src_in_ms: number; src_out_ms: number; speed?: number; speed_ramp?: { points?: Array<{ at_ms: number; factor: number }>; segments?: number; timebase_fps?: number | null } | null }

// Match the engine's expanded ramp timing, including its frame-grid rounding.
export function replacementSlotDuration(clip: Clip): number {
  const ramp = clip.speed_ramp
  if (!ramp) return mediaClipTimelineDurationMs(clip)
  const points = ramp.points ?? []
  const count = ramp.segments ?? 0
  const span = Math.max(0, clip.src_out_ms - clip.src_in_ms)
  if (count < 2 || count > 120 || !points.length) return 0
  let total = 0
  for (let i = 0; i < count; i++) {
    const a = Math.floor(i * span / count), b = Math.floor((i + 1) * span / count)
    if (b <= a) continue
    const mid = Math.floor((a + b) / 2)
    let factor = points[0].factor
    for (let j = 1; j < points.length; j++) {
      const left = points[j - 1], right = points[j]
      if (mid < right.at_ms) {
        if (mid > left.at_ms) factor = left.factor + (right.factor - left.factor) * (mid - left.at_ms) / (right.at_ms - left.at_ms)
        break
      }
      factor = right.factor
    }
    if (!Number.isFinite(factor) || factor <= 0) return 0
    const duration = (b - a) / factor
    total += ramp.timebase_fps ? duration : Math.round(duration)
  }
  const fps = ramp.timebase_fps
  return fps && Number.isFinite(fps) && fps > 0 ? Math.round(Math.max(1, Math.round(total * fps / 1000)) * 1000 / fps) : total
}

export function replaceSourceArgs(clip: Clip, assetId: string, asset: Asset | undefined, available = true): VerbArgs['edit.replace'] {
  const args: VerbArgs['edit.replace'] = { target_clip: clip.id, asset: assetId }
  const probe = asset?.probe as { kind?: unknown; duration_ms?: unknown } | null | undefined
  if (available && probe?.kind === 'image' && probe.duration_ms == null) {
    const duration = replacementSlotDuration(clip)
    if (duration > 0) {
      args.source_out_ms = duration
      // A picture has no sound; retain the existing audio on its own track.
      args.link_audio = false
    }
  }
  return args
}

export async function checkedReplaceSourceArgs(clip: Clip, assetId: string, asset: Asset | undefined): Promise<VerbArgs['edit.replace']> {
  const probe = asset?.probe as { kind?: unknown; duration_ms?: unknown } | null | undefined
  if (probe?.kind !== 'image' || probe.duration_ms != null) return replaceSourceArgs(clip, assetId, asset)
  try {
    const result = await callVerb('media.check', { asset: assetId })
    const row = result.ok ? result.result?.assets?.find((item) => item.asset === assetId) : undefined
    return replaceSourceArgs(clip, assetId, asset, !!row?.exists && row.readable !== false)
  } catch {
    return replaceSourceArgs(clip, assetId, asset, false)
  }
}
