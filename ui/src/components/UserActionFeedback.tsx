// components/UserActionFeedback.tsx — the one subscriber of the person's action feedback.
// Role: every message a person's own action raises (a verb failed, a greyed control was
// activated, a drop was partly imported) arrives as the `cut:user-action-feedback` event; this
// component turns each into a shared toast (ds/feedback) and draws the app's one ToastHost.
// A failure stays until dismissed, a refusal reason is a neutral toast that leaves by itself, the
// same message again is one toast with a counter (the toast family's rules, not repeated here).
// It also publishes what is shown as `ui.state.notices` (path-free: no text).
// Callers: App.tsx (mounted once). Today's `data-cut-user-action-*` hooks come from
// USER_ACTION_FEEDBACK_ATTRS, so the browser tests and agents that read them keep working.

import { useEffect, useRef } from 'react'
import { toast, toastFromFeedback, ToastHost, useToasts, type ToastInput } from '../ds/feedback'
import { USER_ACTION_FEEDBACK_EVENT, type UserActionFeedbackDetail } from '../lib/userActionFeedback'
import { usePublishedUiNotices, type UiNotice } from '../lib/uiNotices'

/** A message the app keeps on screen until it is dismissed, by code. */
const PERSISTENT_FEEDBACK_CODES: ReadonlySet<string> = new Set(['project_list_rebuilt'])
const KEPT_DETAILS = 64

/** The `ui.state.notices` entry for the shown message (path-free: no text). */
export function actionFeedbackNotice(feedback: UserActionFeedbackDetail | null): UiNotice[] {
  if (!feedback) return []
  return [{
    kind: 'action_feedback',
    source: feedback.source ?? 'app',
    code: feedback.code ?? null,
    setup_surface: feedback.setupSurface ?? null,
    ...(typeof feedback.count === 'number' ? { count: feedback.count } : {}),
  }]
}

/** The toast for one message: the shared mapping, plus the ONE step the raising lane gave (it wins over the setup step). */
export function toastForFeedback(detail: UserActionFeedbackDetail): ToastInput {
  const base = toastFromFeedback(detail, { setupAction: 'Open setup', persistentCodes: PERSISTENT_FEEDBACK_CODES })
  // A "done" note or a hint is not a failure: its own tone, and it leaves by itself.
  const input: ToastInput = detail.tone && !detail.persistent
    ? { ...base, tone: detail.tone, key: `${detail.tone}|${detail.message}` }
    : base
  if (!detail.step) return input
  return { ...input, attrs: detail.step.actionId ? { ...input.attrs, action: { ...input.attrs?.action, 'data-cut-action': detail.step.actionId } } : input.attrs, action: { label: detail.step.label, onClick: detail.step.run }, key: `${input.key ?? input.text}|${detail.step.label}` }
}

export default function UserActionFeedback() {
  // The toast queue knows ids; the notices need what raised each message.
  const details = useRef(new Map<string, UserActionFeedbackDetail>())
  const snapshot = useToasts()

  useEffect(() => {
    const onFeedback = (event: Event) => {
      if (!(event instanceof CustomEvent) || !event.detail?.message) return
      const detail = event.detail as UserActionFeedbackDetail
      const id = toast.show(toastForFeedback(detail))
      details.current.set(id, detail)
      while (details.current.size > KEPT_DETAILS) {
        const oldest = details.current.keys().next().value
        if (oldest === undefined) break
        details.current.delete(oldest)
      }
    }
    document.addEventListener(USER_ACTION_FEEDBACK_EVENT, onFeedback)
    return () => document.removeEventListener(USER_ACTION_FEEDBACK_EVENT, onFeedback)
  }, [])

  usePublishedUiNotices('action-feedback', snapshot.visible.flatMap((item) => actionFeedbackNotice(details.current.get(item.id) ?? null)))

  return <ToastHost dismissLabel="Dismiss message" />
}
