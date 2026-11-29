// Find a phrase across every transcribed file, in order, and say where the first match is.
// (Before WP20 only the first file was searched, so a phrase in the second file read "no matches".)

export interface SearchHit { asset: string; count: number; atMs: number }

/** `search` asks the engine about one file and returns its match count and first match
 * time, or null when that file has no usable answer (no transcript, a refusal). */
export async function firstSearchMatch(
  assets: readonly string[],
  search: (asset: string) => Promise<{ count: number; firstAtMs: number | null } | null>,
): Promise<SearchHit | null> {
  for (const asset of assets) {
    const result = await search(asset)
    if (result && result.count > 0 && result.firstAtMs !== null) return { asset, count: result.count, atMs: result.firstAtMs }
  }
  return null
}
