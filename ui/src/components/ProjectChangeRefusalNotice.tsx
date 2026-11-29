// The ONE way a refused project change is shown: the engine's sentence and next step in a shared notice, and a single accent
// "Try again" that repeats exactly that change. While the retry runs the button is greyed with its reason. Used inline by the
// Projects list and by the app banner (ProjectChangeRefusalBanner) for every other place.

import { useEffect, useRef, useState } from 'react'
import { Button } from '../ds/controls'
import { Notice } from '../ds/feedback'
import { useControl } from '../lib/availability'
import type { ProjectChangeRefusal, RetryChange } from '../lib/projectChangeRefusal'

export default function ProjectChangeRefusalNotice({ refusal, retry, form = 'inline', onRefused, onDone }: {
  refusal: ProjectChangeRefusal
  retry: RetryChange
  form?: 'inline' | 'banner'
  /** The engine refused again: show this refusal now. */
  onRefused?: (next: ProjectChangeRefusal) => void
  /** The change went through or ended another way: this notice has nothing more to say. */
  onDone?: () => void
}) {
  const [busy, setBusy] = useState(false)
  const mounted = useRef(true)
  useEffect(() => { mounted.current = true; return () => { mounted.current = false } }, [])
  const answer = useControl('project-change-retry', { 'operation.running': busy })
  const again = async () => {
    if (busy) return
    setBusy(true)
    try {
      const next = await retry()
      if (next) onRefused?.(next)
      else onDone?.()
    } finally {
      if (mounted.current) setBusy(false)
    }
  }
  return (
    <Notice
      tone="warning"
      form={form}
      live="assertive"
      data-cut-project-change-refusal
      actions={<Button size="sm" variant="secondary" data-cut-action="project-change-retry" availability={answer} onClick={() => void again()}>Try again</Button>}
    >
      <span data-cut-project-change-message>{refusal.message}</span>
      {refusal.next ? <> <span data-cut-project-change-next>{refusal.next}</span></> : null}
    </Notice>
  )
}
