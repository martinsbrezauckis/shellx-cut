// components/inspector/InspectorSection — the ONE collapsible titled section of
// the Inspector's section stack. Each tool group (Transform, Cropping, Speed,
// Effects…) lives in one of these so the Properties tab reads as a uniform stack.
//
// It draws the shared Disclosure (ds/containers): a header button (chevron,
// title, a summary that stays visible when folded) and, beside it, the section
// RESET arrow. The old round bypass dot is gone: in every section that used it
// the dot did what Reset does (it cleared the values and could not turn them
// back on), so a first-time user expecting an on/off switch lost their values.
//
// Purely structural: the section fires nothing itself (agent-native: verbs stay
// the only writers); `onReset` is the caller's verb call.
//
// GREYING: the header is never greyed (folding is reading, also on a locked
// track). The reset is greyed with the rule `inspector.nothing-to-reset` when the
// caller says `atDefault`, and takes the lock answer when the section sits in the
// track-locked group (an answer from `useControl` inside a greyed group is the
// group's). `resetAvailability` lets a caller give its own answer instead.
//
// MODULE SCOPE: like every Inspector primitive, declared at top level so it never
// remounts its children mid-interaction (matches PropertyRow's invariant).
// `data-cut-section-collapsed` is still stamped on the section (mirrored from the
// Disclosure's open state): browser tests of both Inspector lanes read it.
//
// Deps: ds/containers (Disclosure), ds/controls (IconButton), lib/availability.
// Callers: panels/Inspector.

import { createContext, useContext, useState, type ReactNode } from 'react'

/** Optional external store keeping Inspector section open states across per-clip remounts. */
export interface InspectorSectionOpenStore {
  getOpen: (sectionKey: string, defaultOpen: boolean) => boolean
  setOpen: (sectionKey: string, open: boolean) => void
}

export const InspectorSectionOpenContext = createContext<InspectorSectionOpenStore | null>(null)
import { Icon } from '../../icons'
import { Disclosure } from '../../ds/containers'
import { IconButton } from '../../ds/controls'
import { useControl, type ControlAnswer } from '../../lib/availability'

/** Props for one collapsible Inspector section. */
export interface InspectorSectionProps {
  /** Section title (e.g. "Transform"). */
  title: string
  /** Optional hover explanation for a domain-specific section title. */
  titleHint?: string
  /** data-cut-* selector stem for the gate + agent (e.g. "transform"). Stamps
   *  `data-cut-section`, `data-cut-section-toggle`, `data-cut-section-reset`. */
  sectionKey: string
  /** Concise current-state/capability text that remains visible when collapsed. */
  summary?: ReactNode
  /** Optional semantic tone for an applied or blocked summary. */
  summaryTone?: 'neutral' | 'active' | 'warning'
  /** Start collapsed? Default expanded (the common tools are open by default). */
  defaultCollapsed?: boolean
  /** When provided, draw the section RESET (↺): clears every property in the
   *  section back to its default (the caller fires the clearing verb(s)). */
  onReset?: () => void
  /** The section is already at its defaults: the reset is greyed with a reason. */
  atDefault?: boolean
  /** The caller's own answer for the reset (replaces the one built from `atDefault`). */
  resetAvailability?: ControlAnswer
  /** Section body — the rows/chips it groups. */
  children: ReactNode
}

/**
 * A collapsible Inspector section with an optional reset. MODULE SCOPE (see header).
 * Holds only its own open state; the reset is the caller's verb.
 */
export default function InspectorSection({
  title,
  titleHint,
  sectionKey,
  summary,
  summaryTone = 'neutral',
  defaultCollapsed = false,
  onReset,
  atDefault = false,
  resetAvailability,
  children,
}: InspectorSectionProps) {
  const openStore = useContext(InspectorSectionOpenContext)
  const [localOpen, setLocalOpen] = useState(!defaultCollapsed)
  const open = openStore ? openStore.getOpen(sectionKey, !defaultCollapsed) : localOpen
  const setOpen = (next: boolean) => {
    if (openStore) openStore.setOpen(sectionKey, next)
    else setLocalOpen(next)
  }
  const resetAnswer = useControl('inspector-section-reset', { 'inspector.nothing-to-reset': atDefault })

  return (
    <Disclosure
      title={title}
      wrapTitle
      summary={summary}
      summaryTone={summaryTone}
      tooltip={titleHint}
      open={open}
      onOpenChange={setOpen}
      data-cut-section-toggle={sectionKey}
      containerProps={{
        className: 'insp-section',
        'data-cut-section': sectionKey,
        'data-cut-section-collapsed': open ? 'false' : 'true',
      }}
      actions={onReset ? (
        <IconButton
          size="xs"
          label={`Reset ${title}`}
          icon={<Icon name="reset" size={14} />}
          data-cut-action="inspector-section-reset"
          data-cut-section-reset={sectionKey}
          availability={resetAvailability ?? resetAnswer}
          onClick={onReset}
        />
      ) : null}
    >
      {children}
    </Disclosure>
  )
}
