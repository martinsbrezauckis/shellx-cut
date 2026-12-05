import { callVerb, type Asset, type VerbArgs } from './client'

export function replaceSourceArgs(clip: { id: string }, assetId: string, asset: Asset | undefined, available = true): VerbArgs['edit.replace'] {
  const args: VerbArgs['edit.replace'] = { target_clip: clip.id, asset: assetId }
  const probe = asset?.probe as { kind?: unknown; duration_ms?: unknown } | null | undefined
  if (available && probe?.kind === 'image' && probe.duration_ms == null) {
    args.fill_still_slot = true
    args.link_audio = false
  }
  return args
}

export async function checkedReplaceSourceArgs(clip: { id: string }, assetId: string, asset: Asset | undefined): Promise<VerbArgs['edit.replace']> {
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
