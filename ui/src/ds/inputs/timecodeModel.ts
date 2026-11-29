// The pure part of the Timecode field: HH:MM:SS:FF as a number of frames, digit entry
// from the right (Premiere and Resolve), and reading a pasted timecode. No React, no DOM.
//
// Decisions (HANDOFF.md):
// - Non-drop timecode only. The frame count per second is the rounded rate (29.97 shows
//   as 30), exactly as the timeline's own SMPTE readout (`timecodeSmpte`) does.
// - A time is held as milliseconds outside; the field converts through whole frames.
// - Digit entry fills from the right: typing 1 2 3 shows 00:00:01:23. At most eight digits.
//   A group that is too large rolls over into the next one when the entry is read
//   (typing 99 frames at 30 fps gives 3 s 9 frames), as the editors do.

export const MAX_DIGITS = 8

export const nominalFps = (fps: number): number => Math.max(1, Math.round(Number.isFinite(fps) && fps > 0 ? fps : 30))

export const framesFromMs = (ms: number, fps: number): number => Math.max(0, Math.round((ms * fps) / 1000))
export const msFromFrames = (frames: number, fps: number): number => Math.round((Math.max(0, frames) * 1000) / fps)

const pad2 = (n: number) => String(n).padStart(2, '0')

/** HH:MM:SS:FF for a frame count. */
export function formatFrames(frames: number, fps: number): string {
  const rate = nominalFps(fps)
  const total = Math.max(0, Math.floor(frames))
  const ff = total % rate
  const ss = Math.floor(total / rate) % 60
  const mm = Math.floor(total / (rate * 60)) % 60
  const hh = Math.floor(total / (rate * 3600))
  return `${pad2(hh)}:${pad2(mm)}:${pad2(ss)}:${pad2(ff)}`
}

export const formatMs = (ms: number, fps: number): string => formatFrames(framesFromMs(ms, fps), fps)

/** The digits typed so far as the eight-character display (filled from the right). */
export function formatDigits(digits: string): string {
  const padded = digits.padStart(MAX_DIGITS, '0').slice(-MAX_DIGITS)
  return `${padded.slice(0, 2)}:${padded.slice(2, 4)}:${padded.slice(4, 6)}:${padded.slice(6, 8)}`
}

/** The frame count of typed digits (groups roll over). */
export function framesFromDigits(digits: string, fps: number): number {
  const padded = digits.padStart(MAX_DIGITS, '0').slice(-MAX_DIGITS)
  const [hh, mm, ss, ff] = [0, 2, 4, 6].map((at) => Number(padded.slice(at, at + 2)))
  return ((hh * 60 + mm) * 60 + ss) * nominalFps(fps) + ff
}

/** The digits that display the given frame count (used when an edit starts from the shown time). */
export const digitsOfFrames = (frames: number, fps: number): string => formatFrames(frames, fps).replace(/:/g, '')

/** A pasted or typed timecode: "01:02:03:04", "2:03:04", "12:05" (seconds:frames), "7". Separators : ; . are equal.
 * Returns null when it is not made of numbers. */
export function parseTimecode(text: string, fps: number): number | null {
  const parts = text.trim().split(/[:;.]/)
  if (parts.length === 0 || parts.length > 4 || parts.some((part) => !/^\d{1,3}$/.test(part.trim()))) return null
  const numbers = parts.map((part) => Number(part.trim()))
  while (numbers.length < 4) numbers.unshift(0)
  const [hh, mm, ss, ff] = numbers
  return ((hh * 60 + mm) * 60 + ss) * nominalFps(fps) + ff
}
