// Empty state (design contract "Empty state", 8.5; GREYING.md sections 1 P3 and 4):
// what a place shows when the thing it is for is missing. ONE sentence that says
// how to begin, an optional second line, and the STARTING ACTION: the owner's rule
// is "if You have empty field where can be clip You would not show menu for clip
// editing and grey it out ... possibly there should be import menu instead if
// nothing other to show". It is the larger form of the group sentence that
// `AvailabilityGroup blocked="replace"` draws with the Reason line.
//
//   <EmptyState variant="no-content" title="No media yet"
//     text="Import media to begin."
//     action={<Button variant="primary">Import media</Button>} />        a button
//   action={<MenuButton label="Import" ...>}                             a button that opens a menu
//   <EmptyState answer={useControl(...)} group="inspector-clip-tools" />  the sentence from the rule
//
// THE SENTENCE: `text` is written by the place; or, for a thing that is missing
// by a rule, `answer` (the grey answer of lib/availability): then the sentence is
// the rule's words and the element carries the same data-cut-availability-*
// attributes and the group id as the Reason line, so the agent reads the same
// thing (ui.state.controls) and the same test finds it. A component never holds a
// sentence of its own.
//
// FORMS (what the place gives it):
//   panel  a panel or a big region: centred icon, title, sentence, actions in a row.
//   rail   a narrow column (Inspector, Review rail, a drawer): same order, smaller,
//          the actions stretch to the full width.
//   lane   one row inside a timeline lane or a short strip: icon, ONE sentence,
//          the action at its end; the sentence takes two lines at most.
//
// SIZE RULES (the two roadmap defects `empty-hint-vertical-1366` and
// `empty-hint-over-audio-line` come from a hint laid over the WHOLE timeline
// panel, centred in a box that also holds the ruler and the track lines):
//  1. It never positions itself (no absolute, no inset 0): it fills the box its
//     PLACE gives it. The place decides the box, and the box holds no track line,
//     divider or other row of its own: the hint sits BETWEEN lines, never on one.
//  2. It is never taller than that box: its content is centred with auto margins,
//     so when the box is shorter than the content the content starts at the top
//     (nothing is cut off above) and the box scrolls; use `lane` for a box that
//     is one row high.
//  3. Long words wrap (overflow-wrap anywhere), a lane's sentence is clamped to two
//     lines with the whole sentence in its title, and the actions wrap.
//  4. `backed` gives it the panel's own surface, for a place that cannot give it a
//     line-free box (a hint over a drawn timeline): then the lines stop at its edge
//     instead of running through the words.
//
// error: could not load; the action is Retry; announced (role status). The other
// variants are plain text, nothing to announce.

import { CircleAlert, CloudOff, Inbox, MousePointerClick } from 'lucide-react'
import type { HTMLAttributes, ReactNode, Ref } from 'react'
import type { GreyAnswer } from '../../lib/availability/types'
import { cx } from '../base'

export type EmptyVariant = 'no-content' | 'no-selection' | 'offline' | 'error'
export type EmptyForm = 'panel' | 'rail' | 'lane'

export interface EmptyStateProps extends Omit<HTMLAttributes<HTMLDivElement>, 'title'> {
  ref?: Ref<HTMLDivElement>
  variant?: EmptyVariant
  form?: EmptyForm
  /** Replaces the variant's icon; `false` draws none. */
  icon?: ReactNode | false
  /** A short heading (panel and rail only). */
  title?: string
  /** The one sentence that says how to begin. */
  text?: string
  /** The sentence from a rule instead of `text`: the missing thing's reason. */
  answer?: GreyAnswer
  /** With `answer` for a group: the group's id (data-cut-availability-group) and the id of the sentence for aria-describedby. */
  group?: string
  /** An optional second line (smaller, quieter). */
  detail?: string
  /** The starting action: a Button, or a button that opens a menu. */
  action?: ReactNode
  /** A second action; the design allows two, the owner's rule asks for one. */
  secondaryAction?: ReactNode
  /** The panel's own surface behind it (rule 4). */
  backed?: boolean
}

const VARIANT_ICON = {
  'no-content': Inbox,
  'no-selection': MousePointerClick,
  offline: CloudOff,
  error: CircleAlert,
} as const

export function EmptyState({
  variant = 'no-content', form = 'panel', icon, title, text, answer, group, detail, action, secondaryAction, backed, className, id, ...rest
}: EmptyStateProps) {
  const Glyph = VARIANT_ICON[variant]
  const sentence = answer?.reason ?? text
  const data = answer ? {
    'data-cut-availability-reason': group ?? '',
    'data-cut-availability-group': group,
    'data-cut-availability': answer.state,
    'data-cut-availability-rule': answer.rule,
    'data-cut-availability-next-label': answer.next?.label,
    'data-cut-availability-next-surface': answer.next?.surface,
  } : undefined
  const glyph = icon === false ? null : (icon ?? <Glyph className="ds-icon" aria-hidden="true" focusable="false" />)
  return (
    <div
      role={variant === 'error' ? 'status' : undefined}
      {...data}
      {...rest}
      id={id}
      className={cx('ds-empty', `ds-empty--${variant}`, `ds-empty--${form}`, backed && 'ds-empty--backed', className)}
      data-ds-empty={variant}
    >
      <div className="ds-empty__body">
        {glyph ? <span className="ds-empty__icon">{glyph}</span> : null}
        <div className="ds-empty__words">
          {title && form !== 'lane' ? <strong className="ds-empty__title">{title}</strong> : null}
          {sentence ? <span className="ds-empty__text" title={form === 'lane' ? sentence : undefined}>{sentence}</span> : null}
          {detail && form !== 'lane' ? <span className="ds-empty__detail">{detail}</span> : null}
        </div>
        {action || secondaryAction ? <div className="ds-empty__actions">{action}{secondaryAction}</div> : null}
      </div>
    </div>
  )
}
