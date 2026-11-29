import { useLayoutEffect, useRef, useState } from 'react'
import { Availability, useControl } from '../../lib/availability'
import { EmptyState, type EmptyForm } from '../../ds/feedback'
import { RULER_H } from './layout'

interface TimelineEmptyStateProps {
  hasProject: boolean
  hasTracks: boolean
  /** Kept for the caller: the Preview owns the one Import media action; a file dropped on the lanes still lands (the box takes no presses). */
  onImport?: () => void
}

/** Below this box height the sentence sits in one row (icon and words). */
const PANEL_MIN_HEIGHT = 140

/** The empty timeline: ONE quiet sentence, in a box of its own (the lane area right of
 * the track names, below the ruler) so no track line or divider crosses the words. It
 * draws no button: the one starting action of an empty project is the Preview's (accent),
 * as the one of "no project" is. The box paints the panel's own surface (`backed`) and
 * takes no presses (a file dropped on the lanes still lands there). Roadmap: empty-hint-vertical-1366, empty-hint-over-audio-line. */
export default function TimelineEmptyState({ hasProject, hasTracks }: TimelineEmptyStateProps) {
  const answer = useControl('timeline-start', {
    'project.none': !hasProject,
    'project.no-media': hasProject && !hasTracks,
  })
  const box = useRef<HTMLDivElement | null>(null)
  const [form, setForm] = useState<EmptyForm>('panel')
  const visible = !hasProject || !hasTracks
  useLayoutEffect(() => {
    const element = box.current
    if (!element) return
    const measure = () => setForm(element.clientHeight >= PANEL_MIN_HEIGHT ? 'panel' : 'lane')
    measure()
    const observer = new ResizeObserver(measure)
    observer.observe(element)
    return () => observer.disconnect()
  }, [visible])
  if (!visible || answer.state === 'ready') return null

  const frame = (children: React.ReactNode) => (
    <div className="tl-empty-box" ref={box} style={{ top: RULER_H }} data-cut-timeline-empty>{children}</div>
  )

  // No project: ONE starting action for the whole screen, and it is the Preview's (center). The timeline keeps its sentence, quiet, without a second button.
  if (!hasProject) {
    return frame(<EmptyState variant="no-content" form={form} backed answer={answer} group="timeline-start" />)
  }
  return (
    <Availability
      rule="shell.desktop"
      replacement={frame(<EmptyState variant="no-content" form={form} backed text="Importing files needs the desktop app." data-cut-import-desktop-note="" />)}
    >
      {frame(
        <EmptyState
          variant="no-content" form={form} backed answer={answer} group="timeline-start"
        />,
      )}
    </Availability>
  )
}
