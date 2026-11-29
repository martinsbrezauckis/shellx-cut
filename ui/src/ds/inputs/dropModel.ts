// The pure part of the Drop zone: does a file match an `accept` list (the native
// <input accept> grammar: extensions ".mp4", types "video/*", "image/png")? No React, no DOM.

export interface FileLike { name: string; type: string }

/** True when `accept` is empty or any of its comma-separated rules matches the file. */
export function matchesAccept(file: FileLike, accept: string | undefined): boolean {
  const rules = (accept ?? '').split(',').map((rule) => rule.trim().toLowerCase()).filter(Boolean)
  if (rules.length === 0) return true
  const name = file.name.toLowerCase()
  const type = file.type.toLowerCase()
  return rules.some((rule) => {
    if (rule.startsWith('.')) return name.endsWith(rule)
    if (rule.endsWith('/*')) return type.startsWith(rule.slice(0, -1))
    return type === rule
  })
}

/** Split dropped files into the ones the zone takes and the ones it refuses. */
export function sortFiles<F extends FileLike>(files: readonly F[], accept: string | undefined): { accepted: F[]; rejected: F[] } {
  const accepted: F[] = []
  const rejected: F[] = []
  for (const file of files) (matchesAccept(file, accept) ? accepted : rejected).push(file)
  return { accepted, rejected }
}
