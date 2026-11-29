// How Settings words a count of files and their size (roadmap item
// old-renders-card-size-wording): "1 file" / "N files", and the size in KB or
// MB below 0.1 GB, so a small size never reads "0.004 GB".

/** "12 KB", "0.4 MB", "4 MB", "0.2 GB", "1.5 GB". */
export function formatSize(bytes: number): string {
  const n = Number.isFinite(bytes) && bytes > 0 ? bytes : 0
  if (n >= 1e8) return `${trim(n / 1e9)} GB`
  if (n >= 1e5) return `${trim(n / 1e6)} MB`
  if (n >= 1e3) return `${Math.round(n / 1e3)} KB`
  return `${Math.round(n)} bytes`
}

function trim(value: number): string {
  const text = value.toFixed(1)
  return text.endsWith('.0') ? text.slice(0, -2) : text
}

/** "1 file", "2 files, 4 MB". No size is printed for zero files. */
export function filesLabel(count: number, bytes: number): string {
  const noun = `${count} file${count === 1 ? '' : 's'}`
  return count > 0 ? `${noun}, ${formatSize(bytes)}` : noun
}
