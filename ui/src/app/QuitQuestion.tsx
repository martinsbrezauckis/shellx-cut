// Asked by the desktop shell when the app is closed or quit while an export
// runs (see quit_question.rs in the shell). The question stays in this window
// until the person answers; ui.state reports it as `overlays.quit_question`.

import { useEffect, useRef, useState } from 'react'
import { acknowledgeQuitQuestion, answerQuitQuestion, onQuitJobsQuestion, type QuitJobsQuestion } from '../lib/tauri'
import { callVerb } from '../lib/client'
import { Button } from '../ds/controls'
import { Dialog } from '../ds/overlays'
import {
  KEEP_WORKING, LIVE_PROGRESS_FRESH_MS, QUIT_AND_STOP, STOPPING_BEFORE_QUIT, agentListing, answerForKey,
  liveFromStatus, questionJobs, quitQuestionView, statedPercent, type LiveProgress,
} from './quitQuestionModel'

type Reading = { value: LiveProgress; at: number }

export default function QuitQuestion() {
  const [question, setQuestion] = useState<QuitJobsQuestion | null>(null)
  const [stopping, setStopping] = useState(false)
  // The work keeps running while the person reads: its progress is read again
  // every second, and a number that is no longer current is not shown.
  const [live, setLive] = useState<Record<string, Reading>>({})
  const [now, setNow] = useState(() => Date.now())
  const keepRef = useRef<HTMLButtonElement | null>(null)
  // The question as the answer routes see it: the first answer wins (Esc, the scrim and the buttons share one path).
  const questionRef = useRef<QuitJobsQuestion | null>(null)
  questionRef.current = question

  useEffect(() => onQuitJobsQuestion(
    (asked) => {
      setStopping(false)
      const at = Date.now()
      setLive(Object.fromEntries(questionJobs(asked)
        .map((job) => [job.job_id, { value: statedPercent(job), at }] as const)))
      setNow(at)
      setQuestion(asked)
      void acknowledgeQuitQuestion()
    },
    // The shell ended the question (the work finished meanwhile): nothing
    // is asked or being stopped any more.
    () => {
      setQuestion(null)
      setStopping(false)
    },
  ), [])

  useEffect(() => {
    if (!question) return undefined
    const ids = questionJobs(question).map((job) => job.job_id)
    let cancelled = false
    const read = async () => {
      for (const id of ids) {
        const value = liveFromStatus(await callVerb('jobs.status', { job_id: id }).catch(() => ({ ok: false })))
        if (cancelled) return
        if (value !== null) setLive((current) => ({ ...current, [id]: { value, at: Date.now() } }))
      }
      if (!cancelled) setNow(Date.now())
    }
    const timer = window.setInterval(() => { void read() }, 1_000)
    return () => {
      cancelled = true
      window.clearInterval(timer)
    }
  }, [question])

  useEffect(() => {
    if (!question) return undefined
    keepRef.current?.focus()
    // Esc keeps working wherever the focus is (the window may have just been
    // brought to the front with nothing focused inside the question).
    const onKey = (event: KeyboardEvent) => {
      if (answerForKey(event.key) !== 'keep') return
      event.preventDefault()
      if (questionRef.current === null) return
      questionRef.current = null
      setQuestion(null)
      void answerQuitQuestion(false)
    }
    document.addEventListener('keydown', onKey)
    return () => document.removeEventListener('keydown', onKey)
  }, [question])

  if (!question && !stopping) return null
  const progressOf = (id: string): LiveProgress => {
    const reading = live[id]
    return reading && now - reading.at <= LIVE_PROGRESS_FRESH_MS ? reading.value : null
  }
  const view = question ? quitQuestionView(question, progressOf) : null
  // ui.state reads this attribute: the same live value as the visible lines,
  // one entry per job record (a JSON array, so no message is ever split).
  const listed = question ? questionJobs(question).map((job) => agentListing(job, progressOf(job.job_id))) : []
  const answer = (stop: boolean) => {
    if (questionRef.current === null) return
    questionRef.current = null
    setQuestion(null)
    setStopping(stop)
    void answerQuitQuestion(stop)
  }
  // One dialog for both moments: the question, then (after "Quit and stop it") the line that says the work
  // is being stopped. While it stops the dialog is busy and cannot be closed.
  return (
    <Dialog
      role="alertdialog"
      size="sm"
      title={view ? view.title : 'Quitting ShellX Cut'}
      initialFocusRef={keepRef}
      busy={stopping}
      busyLabel={stopping ? STOPPING_BEFORE_QUIT : undefined}
      onClose={() => answer(false)}
      closeProps={{ 'data-cut-quit-close': '' }}
      data-cut-quit-question={question ? '' : undefined}
      data-cut-quitting={stopping ? '' : undefined}
      data-cut-quit-question-message={question?.message}
      data-cut-quit-question-running={question ? JSON.stringify(listed) : undefined}
      footer={view ? (
        <>
          <Button variant="danger" data-cut-quit-stop onClick={() => answer(true)}>{QUIT_AND_STOP}</Button>
          <Button variant="primary" ref={keepRef} data-cut-quit-keep onClick={() => answer(false)}>{KEEP_WORKING}</Button>
        </>
      ) : undefined}
    >
      {view && (
        <>
          <ul className="quit-question-running">
            {view.running.map((job, index) => <li key={`${index}:${job}`} data-cut-quit-question-job>{job}</li>)}
          </ul>
          <p className="quit-question-consequence">{view.consequence}</p>
        </>
      )}
    </Dialog>
  )
}
