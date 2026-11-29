// The app-level place for a refused project change that has no panel of its own to show it in: opening from the shell or at
// launch, recovering a recording in another project, dropping media to create a project, the guided sample. A banner row under
// the top bar, like the odd project size notice. One refusal at a time.

import { useEffect, useRef, useState } from 'react'
import { publishProjectChangeRefusal, subscribeProjectChangeRefusal, type PublishedRefusal } from '../lib/projectChangeRefusal'
import { usePublishedUiNotices } from '../lib/uiNotices'
import ProjectChangeRefusalNotice from './ProjectChangeRefusalNotice'

export default function ProjectChangeRefusalBanner({ projectKey, onVisibleChange }: {
  /** The open project's identity: when it changes the refused change happened some other way, so the banner goes. */
  projectKey: string | null
  onVisibleChange?: (visible: boolean) => void
}) {
  const [shown, setShown] = useState<PublishedRefusal | null>(null)
  useEffect(() => subscribeProjectChangeRefusal(setShown), [])
  const first = useRef(true)
  useEffect(() => {
    if (first.current) { first.current = false; return }
    publishProjectChangeRefusal(null)
  }, [projectKey])
  useEffect(() => {
    onVisibleChange?.(shown !== null)
    return () => onVisibleChange?.(false)
  }, [shown, onVisibleChange])
  // An agent reads the same refusal in ui.state.notices (structured: the code, not the sentence).
  usePublishedUiNotices('project-change-refusal', shown ? [{ kind: 'action_feedback', source: 'project.change', code: 'job_cancel_pending', setup_surface: null }] : [])
  if (!shown) return null
  return (
    <ProjectChangeRefusalNotice
      form="banner"
      refusal={shown.refusal}
      retry={shown.retry}
      onRefused={(next) => publishProjectChangeRefusal({ refusal: next, retry: shown.retry })}
      onDone={() => publishProjectChangeRefusal(null)}
    />
  )
}
