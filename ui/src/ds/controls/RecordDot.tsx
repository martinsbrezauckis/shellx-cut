// RecordDot: the red mark of a capture (owner decision 2026-11-26: recording is
// shown as a red dot with its WORD and timer, never a red fill). `idle` is a
// steady dot (the Record button), `live` pulses slowly (the pulse stops under
// reduced motion), `paused` is the same dot as a ring. Decorative: the word
// next to it carries the meaning.

import { cx } from '../base'

export type RecordDotState = 'idle' | 'live' | 'paused'
export type RecordDotSize = 'sm' | 'md' | 'lg'

export function RecordDot({ state = 'idle', size = 'md', className }: { state?: RecordDotState; size?: RecordDotSize; className?: string }) {
  return (
    <span
      aria-hidden="true"
      data-ds-recdot={state}
      className={cx('ds-recdot', size !== 'md' && `ds-recdot--${size}`, state === 'live' && 'ds-recdot--pulse', state === 'paused' && 'ds-recdot--ring', className)}
    />
  )
}
