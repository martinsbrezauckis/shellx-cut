// The text a person reads when a background job fails: the plain reason the
// engine gave, followed by the next step it suggests. Every surface that shows
// a failed job (the status bar, Transcript Tools, Health and Recovery) uses
// this one function, so they all show the same words.

import type { JobRecord } from './jobModel'

const LEADING_TOOL_NAMES = new Set([
  'ffmpeg', 'ffprobe', 'ffplay',
  'python', 'python3', 'pip', 'pip3', 'uv',
  'git', 'node', 'npm', 'npx', 'tsx',
  'cargo', 'rustc', 'rustfmt', 'clippy',
  'brew', 'winget', 'choco', 'apt', 'dnf', 'pacman',
  'curl', 'wget', 'tar',
  'whisper', 'whisperx', 'yt-dlp', 'mkvmerge',
  'cutd', 'tauri', 'playwright', 'chromium',
])

/** Capitalize only an ordinary leading word; preserve tool names and tokens
 *  with dots, slashes, underscores, or digits (paths, filenames, codes). */
export function formatSentenceStart(text: string): string {
  const trimmed = text.trim()
  if (!trimmed) return ''
  const firstToken = trimmed.split(/\s/, 1)[0]
  const bareToken = firstToken.replace(/[.,:;!?…]+$/, '')
  if (
    !bareToken
    || /[/\\_.:=\d]/.test(bareToken)
    || LEADING_TOOL_NAMES.has(bareToken.toLowerCase())
  ) {
    return trimmed
  }
  return trimmed[0].toUpperCase() + trimmed.slice(1)
}

export function formatSentence(text: string): string {
  const trimmed = text.trim().replace(/\.{2,}$/, '.')
  if (!trimmed) return ''
  const capital = formatSentenceStart(trimmed)
  return /[.!?…]$/.test(capital) ? capital : `${capital}.`
}

export function dedupeSentences(parts: readonly string[]): string {
  const seen = new Set<string>()
  return parts
    .filter(Boolean)
    .join(' ')
    .split(/(?<=[.!?])\s+/)
    .filter((part) => {
      const key = part.trim().replace(/[.!?]+$/, '').toLocaleLowerCase()
      if (!key || seen.has(key)) return false
      seen.add(key)
      return true
    })
    .join(' ')
}

export function jobFailureText(record: JobRecord, fallback: string): string {
  return errorText(record.error, fallback)
}

/** Presentation only: the original cause and suggested_action remain available
 * to agents. A failed analysis is not proof that tools are missing unless the
 * diagnostic actually names a missing dependency. */
export function captionsFailureText(error: { message?: string | null; cause?: string | null } | null | undefined): string | null {
  const message = error?.message ?? ''
  if (!/perception sidecar|Captions and transcription are not installed/i.test(message)) return null
  if (/not installed|not found|failed to run/i.test(message) || /ModuleNotFoundError|No module named/i.test(error?.cause ?? '')) {
    return 'The captions tools are not installed completely. Install or repair them in Settings > AI & transcription.'
  }
  return 'The captions tools could not finish. Check or repair them in Settings > AI & transcription, then try again.'
}

/** The same words for an error a verb returned before any job started. */
export function errorText(
  error: { message?: string | null; cause?: string | null; suggested_action?: string | null } | null | undefined,
  fallback: string,
): string {
  const captions = captionsFailureText(error)
  if (captions) return captions
  const message = error?.message?.trim() ?? ''
  const action = error?.suggested_action?.trim() ?? ''
  const reason = message ? formatSentence(message) : fallback
  if (!action) return reason
  return dedupeSentences([reason, formatSentence(action)])
}

/** An engine refusal as one line for a person: its message, then its next step
 *  (CutError.suggested_action) after " · ". Without a next step: the message alone.
 *  Both parts are the engine's own words; the code is never part of this line. */
export function messageWithNextStep(
  error: { message?: string | null; suggested_action?: string | null } | null | undefined,
  fallback: string,
): string {
  const message = error?.message?.trim() || fallback
  const action = error?.suggested_action?.trim()
  return action ? `${message} · ${action}` : message
}
