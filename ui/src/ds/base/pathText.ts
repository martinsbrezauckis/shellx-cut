// ds/base/pathText.ts — how a stored path is SHOWN to a person.
//
// On Windows the engine stores canonical paths, which carry the extended prefix (`\\?\C:\…`, for a network share
// `\\?\UNC\server\share\…`). A person reads the plain form; the stored value itself is never changed here: what goes back
// to the engine, what is compared and what is saved keep the stored form. Pure, no imports: the shared controls and the
// app's own helpers (lib/mediaPath) both use it.
export function displayPath(path: string): string {
  if (path.startsWith('\\\\?\\UNC\\')) return '\\\\' + path.slice(8)
  if (/^\\\\\?\\[a-z]:\\/i.test(path)) return path.slice(4)
  return path
}
