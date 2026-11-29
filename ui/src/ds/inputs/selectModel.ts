// The pure part of Select (Cut's own list control): how the option list is
// flattened, which option a key moves to, and how typing letters finds an
// option. No React, no DOM: ds-inputs-select-model.test.ts runs it in Node, and
// Select.tsx only wires events to these functions.
//
// Behaviour decided here (and written in HANDOFF.md):
// - Moving is clamped at the ends (no wrap), as the native lists of Windows and
//   macOS do, and as the WAI-ARIA select-only combobox example does.
// - Page keys move by a page: the number of rows the list shows, at least 1.
// - Type-ahead keeps a short buffer (TYPEAHEAD_MS). The same letter typed again
//   and again cycles through the options that start with it, as native lists do.
//   Matching ignores case and accents (a Latvian user typing "s" reaches "Šis").
// - Letters typed while the list is CLOSED change the value (like a native
//   select); they skip options that cannot be chosen now. While OPEN they only
//   move the highlight, and may rest on a greyed option so its reason is seen.

import type { ReactNode } from 'react'
import type { ControlAnswer } from '../../lib/availability/types'

export type SelectValue = string | number

/** One choice. `label` is plain text: it is the button's text, the type-ahead
 * target and the accessible name. `availability` is for an option that applies
 * but cannot be chosen now (its reason shows as the second line); an option that
 * never applies is simply not passed in. */
export interface SelectOption<V extends SelectValue = string> {
  value: V
  label: string
  icon?: ReactNode
  /** An optional second line under the label. */
  description?: string
  availability?: ControlAnswer
  /** Tooltip of the row (today's `<option title>`): drawn by the shared tooltip, never as a native `title`. */
  title?: string
  /** Props for this option's row (a data-cut-* id, a title): every option is its own addressable part. */
  props?: { className?: string; [name: `data-${string}`]: string | undefined; [name: `aria-${string}`]: string | undefined }
}
/** A heading and the options under it (today's `<optgroup label>`). */
export interface SelectGroup<V extends SelectValue = string> { group: string; options: readonly SelectOption<V>[] }
export interface SelectDivider { divider: true }
export type SelectEntry<V extends SelectValue = string> = SelectOption<V> | SelectGroup<V> | SelectDivider

export type SelectRow<V extends SelectValue = string> =
  | { kind: 'option'; option: SelectOption<V>; index: number; key: string }
  | { kind: 'group'; label: string; key: string }
  | { kind: 'divider'; key: string }

export const isGroup = <V extends SelectValue>(entry: SelectEntry<V>): entry is SelectGroup<V> => 'group' in entry
export const isDivider = <V extends SelectValue>(entry: SelectEntry<V>): entry is SelectDivider => 'divider' in entry

/** The rows to draw (groups and dividers between options) and the flat option
 * list the keyboard moves through. `index` of a row is its place in `options`. */
export function flattenEntries<V extends SelectValue>(entries: readonly SelectEntry<V>[]): { rows: SelectRow<V>[]; options: SelectOption<V>[] } {
  const rows: SelectRow<V>[] = []
  const options: SelectOption<V>[] = []
  const push = (option: SelectOption<V>) => {
    rows.push({ kind: 'option', option, index: options.length, key: `o${options.length}` })
    options.push(option)
  }
  entries.forEach((entry, position) => {
    if (isDivider(entry)) rows.push({ kind: 'divider', key: `d${position}` })
    else if (isGroup(entry)) {
      rows.push({ kind: 'group', label: entry.group, key: `g${position}` })
      for (const option of entry.options) push(option)
    } else push(entry)
  })
  return { rows, options }
}

/** True when the option can be chosen now (no answer, or a ready one). */
export const isChoosable = <V extends SelectValue>(option: SelectOption<V>): boolean => !option.availability || option.availability.state === 'ready'

/** Index of the option holding `value`, or -1 (a value that is not in the list). */
export function indexOfValue<V extends SelectValue>(options: readonly SelectOption<V>[], value: V | null | undefined): number {
  if (value === null || value === undefined) return -1
  return options.findIndex((option) => option.value === value)
}

export const MOVE_KEYS = ['ArrowDown', 'ArrowUp', 'Home', 'End', 'PageDown', 'PageUp'] as const

/** Where a movement key takes the highlight. Clamped at both ends. `from` -1
 * (nothing highlighted) goes to the first option on a downward key and to the
 * last on an upward one. */
export function moveIndex(count: number, from: number, key: string, page = 10): number {
  if (count <= 0) return -1
  const last = count - 1
  const step = Math.max(1, Math.floor(page))
  switch (key) {
    case 'ArrowDown': return from < 0 ? 0 : Math.min(last, from + 1)
    case 'ArrowUp': return from < 0 ? last : Math.max(0, from - 1)
    case 'Home': return 0
    case 'End': return last
    case 'PageDown': return from < 0 ? 0 : Math.min(last, from + step)
    case 'PageUp': return from < 0 ? last : Math.max(0, from - step)
    default: return from
  }
}

/** What a key does on the CLOSED button: open the list (the highlight starts on
 * the chosen option; Home and End start on the first and the last), or nothing
 * (letters are handled by the type-ahead). Space and Enter open; so do the arrows,
 * Alt+Down and the page keys. */
export function closedKeyAction(key: string): 'open' | 'open-first' | 'open-last' | null {
  if (key === 'Enter' || key === ' ' || key === 'ArrowDown' || key === 'ArrowUp') return 'open'
  if (key === 'PageDown' || key === 'PageUp') return 'open'
  if (key === 'Home') return 'open-first'
  if (key === 'End') return 'open-last'
  return null
}

// ---- type-ahead ------------------------------------------------------------

/** How long a typed letter stays in the buffer (native lists use about a second). */
export const TYPEAHEAD_MS = 700

export interface TypeBuffer { text: string; at: number }
export const emptyBuffer: TypeBuffer = { text: '', at: Number.NEGATIVE_INFINITY }

/** Lower case without accents, so "s" finds "Šis" and "e" finds "Éclair". */
export function fold(text: string): string {
  return text.normalize('NFD').replace(/[̀-ͯ]/g, '').toLocaleLowerCase()
}

/** A printable character that belongs to type-ahead (Space only inside a word,
 * i.e. when the buffer is not empty: an empty-buffer Space opens or chooses). */
export function isTypeAheadKey(event: { key: string; ctrlKey?: boolean; metaKey?: boolean; altKey?: boolean }, buffer: TypeBuffer, now: number): boolean {
  if (event.key.length !== 1) return false
  if (event.ctrlKey || event.metaKey) return false
  if (event.key === ' ') return buffer.text !== '' && now - buffer.at < TYPEAHEAD_MS
  return true
}

/** The buffer after one more character; an old buffer starts over. */
export function pushChar(buffer: TypeBuffer, char: string, now: number): TypeBuffer {
  const fresh = now - buffer.at >= TYPEAHEAD_MS
  return { text: (fresh ? '' : buffer.text) + char, at: now }
}

/** The option the buffer points to, searching forward from `from` and wrapping
 * once. A buffer of one letter or one repeated letter ("s", "sss") cycles: each press moves to the
 * NEXT option that starts with the letter. Otherwise the search starts AT `from`
 * so that typing more letters keeps the same option while it still matches.
 * Returns -1 when nothing matches. `skip` leaves options out (a closed list
 * cannot land on a greyed one). */
export function findByTypeAhead<V extends SelectValue>(
  options: readonly SelectOption<V>[],
  buffer: string,
  from: number,
  skip: (option: SelectOption<V>) => boolean = () => false,
): number {
  const needle = fold(buffer)
  if (!needle || options.length === 0) return -1
  const cycling = [...needle].every((char) => char === needle[0])
  const target = cycling ? needle[0] : needle
  const begin = cycling || from < 0 ? from + 1 : from
  for (let step = 0; step < options.length; step += 1) {
    const index = (((begin + step) % options.length) + options.length) % options.length
    const option = options[index]
    if (!skip(option) && fold(option.label).startsWith(target)) return index
  }
  return -1
}
