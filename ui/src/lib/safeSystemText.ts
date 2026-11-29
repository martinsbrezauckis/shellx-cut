// A system or engine sentence made safe to show a person and to hand to an agent in `ui.state`: safe by construction. One helper,
// used wherever such a text leaves the page's own words (the record key's `detail` and `reason`, the preview monitor's media
// problem, an update's version). It deliberately OVER-REDACTS in three ways:
//   1. from the first thing that looks like a rooted path, EVERYTHING after it is dropped (a path may hold spaces; we cannot know
//      where it ends), and no part of the path is kept, not even the file name (a file name can itself be personal);
//   2. it also takes things that only look like paths: `http://host` (a drive-like `p:/`), a lone ` / `, `and/or/else`, `MP4/MOV/AVI`;
//   3. only a closing `(os error <digits>)` of the original survives the cut, so the system's own code stays readable.
// Order: control characters and escape sequences out, spaces collapsed, the path cut, then the length bound (default 160, "…" when cut).
// The rule is a plain scan, not a pattern: nothing depends on what stands before a root except where `firstPathStart` says so.

const ANSI = /\u001b\[[0-9;?]*[ -/]*[@-~]|\u001b\][^\u0007\u001b]*(?:\u0007|\u001b\\)?|\u001b[@-Z\\-_]/g
const CONTROLS = /[\u0000-\u001f\u007f-\u009f\u2028\u2029]/g

const isAlnum = (ch: string | undefined) => ch !== undefined && /[A-Za-z0-9]/.test(ch)
const isLetter = (ch: string | undefined) => ch !== undefined && /[A-Za-z]/.test(ch)
const isSeparator = (ch: string | undefined) => ch === '/' || ch === '\\'
const VARIABLES = ['$home', '${home}', '%userprofile%', '%appdata%', '%localappdata%', '%temp%', '%tmp%']

/** The index where the first rooted path starts, or -1. See the rules a to g in the tests; the first match in the text wins. */
export function firstPathStart(text: string): number {
  const lower = text.toLowerCase()
  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i]
    // (a) a drive root: a letter, a colon, a separator
    if (isLetter(ch) && text[i + 1] === ':' && isSeparator(text[i + 2])) return i
    if (ch === '\\') {
      // (b) UNC, \\?\ , \\wsl$\ , \\wsl.localhost\  and (c) a relative Windows path (no drive root came before: the scan is in order)
      if (text[i + 1] === '\\' || isAlnum(text[i + 1])) return i
    }
    if (ch === '/') {
      // (d) a slash at the start or not preceded by a letter or digit
      if (i === 0 || !isAlnum(text[i - 1])) return i
      // (e) a slash after a letter or digit inside an unbroken run that holds two or more slashes
      let from = i
      let to = i
      while (from > 0 && !/\s/.test(text[from - 1])) from -= 1
      while (to < text.length && !/\s/.test(text[to])) to += 1
      if ((text.slice(from, to).match(/\//g) ?? []).length >= 2) return i
    }
    // (f) ~/ or ~\
    if (ch === '~' && isSeparator(text[i + 1])) return i
    // (g) the home and profile variables, in any case
    if ((ch === '$' || ch === '%') && VARIABLES.some((name) => lower.startsWith(name, i))) return i
  }
  return -1
}

/** Cuts the first rooted path and all that follows; a closing `(os error N)` is kept. */
function cutPath(text: string): string {
  const start = firstPathStart(text)
  if (start < 0) return text
  // Text directly before the path stays attached to the cut (`path=…`); a quote or a colon that opened the path is dropped, and a space is kept.
  let before = text.slice(0, start)
  let dropped = false
  for (;;) {
    const trimmed = before.replace(/[:"'`]$/, '')
    const next = trimmed === before ? before.trimEnd() : trimmed
    if (next === before) break
    if (trimmed !== before) dropped = true
    before = next
  }
  const attached = !dropped && start > 0 && !/\s/.test(text[start - 1])
  const code = /\(os error \d+\)\s*$/.exec(text)?.[0].trim()
  const cut = before ? `${before}${attached ? '' : ' '}…` : '…'
  return code ? `${cut} ${code}` : cut
}

export function safeSystemText(text: string | null | undefined, max = 160): string {
  if (text == null) return ''
  const cleaned = text
    .replace(ANSI, ' ')
    .replace(CONTROLS, ' ')
    .replace(/ {2,}/g, ' ')
    .trim()
  const cut = cutPath(cleaned)
  const chars = Array.from(cut)
  return chars.length <= max ? cut : `${chars.slice(0, Math.max(0, max - 1)).join('').trimEnd()}…`
}

/** The same, for a field that may be absent: null stays null, and a text that cleans to nothing becomes null. */
export function safeSystemTextOrNull(text: string | null | undefined, max = 160): string | null {
  return text == null ? null : safeSystemText(text, max) || null
}
