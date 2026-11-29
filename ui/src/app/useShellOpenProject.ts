// A project named when the app is launched (`ShellX Cut <folder>.cutproj`), or
// by a second launch that the shell turned into "bring this window forward and
// open it" (one window per user). Opening follows the Projects panel's rule:
// work someone asked for is never cancelled without asking.

import { useEffect } from 'react'
import { callVerb } from '../lib/client'
import { confirmAction, onShellOpenProject, takeLaunchProject } from '../lib/tauri'
import { publishUserActionMessage } from '../lib/userActionFeedback'
import { projectChangeRefusal, publishProjectChangeRefusal, type ProjectChangeRefusal, type RetryChange } from '../lib/projectChangeRefusal'

type OpenReply = {
  ok: boolean
  error?: { code?: string; message?: string; cause?: string; suggested_action?: string } | null
  warnings?: Array<{ code: string; message: string }>
}

export interface ShellOpenEffects {
  open: (path: string, cancelRunningJobs: boolean) => Promise<OpenReply>
  confirm: (text: string, opts: { title: string; okLabel: string; cancelLabel: string }) => Promise<boolean>
  tell: (message: string, code?: string) => void
  /** The engine refused because the old project's work is still stopping: the refusal and the retry of this same open (the banner shows both). */
  refused?: (refusal: ProjectChangeRefusal, retry: RetryChange) => void
}

/** One attempt: what happened, and the refusal when the engine refused for the stopping work. */
async function attempt(path: string, effects: ShellOpenEffects, announce: boolean): Promise<{ outcome: 'opened' | 'kept' | 'failed'; refusal: ProjectChangeRefusal | null }> {
  let reply = await effects.open(path, false)
  if (!reply.ok && reply.error?.code === 'jobs_running') {
    const go = await effects.confirm(
      `${reply.error.message}.\n\n${reply.error.cause}\n\nCancel them and continue? The canceled work is lost and must be started again.`,
      { title: 'Work is still running', okLabel: 'Cancel it and continue', cancelLabel: 'Keep working here' },
    )
    if (!go) return { outcome: 'kept', refusal: null }
    reply = await effects.open(path, true)
  }
  if (!reply.ok) {
    const refusal = projectChangeRefusal(reply.error)
    if (refusal && effects.refused) {
      // The same open again (same path), shown with the engine's sentence and next step; the banner keeps the retry greyed while it runs.
      if (announce) effects.refused(refusal, async () => (await attempt(path, effects, false)).refusal)
      return { outcome: 'failed', refusal }
    }
    const reason = reply.error?.message ?? reply.error?.code ?? 'unknown error'
    effects.tell(`The project could not be opened: ${reason}.${reply.error?.suggested_action ? ` ${reply.error.suggested_action}` : ''}`)
    return { outcome: 'failed', refusal: null }
  }
  for (const warning of reply.warnings ?? []) effects.tell(warning.message, warning.code)
  return { outcome: 'opened', refusal: null }
}

/** Open `path`; returns what happened, for tests and logs. */
export async function openProjectFromShell(path: string, effects: ShellOpenEffects): Promise<'opened' | 'kept' | 'failed'> {
  return (await attempt(path, effects, true)).outcome
}

const EFFECTS: ShellOpenEffects = {
  open: (path, cancel) => callVerb('project.open', cancel ? { path, cancel_running_jobs: true } : { path }) as Promise<OpenReply>,
  confirm: (text, opts) => confirmAction(text, opts),
  tell: (message, code) => publishUserActionMessage(message, { source: 'project.open', ...(code ? { code } : {}) }),
  refused: (refusal, retry) => publishProjectChangeRefusal({ refusal, retry }),
}

export function useShellOpenProject(): void {
  useEffect(() => {
    let cancelled = false
    void takeLaunchProject().then((path) => {
      if (path && !cancelled) void openProjectFromShell(path, EFFECTS)
    })
    const off = onShellOpenProject((path) => { void openProjectFromShell(path, EFFECTS) })
    return () => {
      cancelled = true
      off()
    }
  }, [])
}
