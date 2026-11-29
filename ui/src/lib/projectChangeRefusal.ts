// A project change (New, Open, a recent project, opening from the shell, recovering a recording that lives in another project,
// dropping media to create a project, the guided sample) that the engine REFUSES because the old project's background work is
// still stopping: code `job_cancel_pending`. The engine has already waited for the work; this is the rare stuck case. Every place
// that changes the project shows the refusal the same way: the engine's own sentence and next step, and ONE "Try again" that
// repeats exactly the refused change (same project, same recording, same dropped files). No automatic retry loop.
// Other refusals are not this one: they keep each place's own behaviour.

export const JOB_CANCEL_PENDING = 'job_cancel_pending'

export interface RefusalError {
  code?: string
  message?: string
  cause?: string
  suggested_action?: string
}

/** What a person reads: the engine's sentence and its next action, as the engine gives them (only capitalised and ended with a full stop). */
export interface ProjectChangeRefusal {
  message: string
  next: string | null
}

/** Repeats the refused change. Resolves with the refusal again when the engine refuses once more, and with null when the change went
 * through or ended another way (that other end shows itself where the change was made). */
export type RetryChange = () => Promise<ProjectChangeRefusal | null>

const sentence = (text: string): string => {
  const trimmed = text.trim().replace(/\s+/g, ' ')
  if (!trimmed) return ''
  const capital = trimmed[0].toUpperCase() + trimmed.slice(1)
  return /[.!?]$/.test(capital) ? capital : `${capital}.`
}

/** The refusal to show, or null when `error` is any other refusal. */
export function projectChangeRefusal(error: RefusalError | null | undefined): ProjectChangeRefusal | null {
  if (error?.code !== JOB_CANCEL_PENDING) return null
  return {
    message: sentence(error.message ?? 'The project change is waiting for background work to stop') ,
    next: error.suggested_action ? sentence(error.suggested_action) : null,
  }
}

// ----- the app-level place (opening from the shell, recovery, drop, the guided sample): one refusal at a time -----

export interface PublishedRefusal { refusal: ProjectChangeRefusal; retry: RetryChange }
type Listener = (value: PublishedRefusal | null) => void
const listeners = new Set<Listener>()
let current: PublishedRefusal | null = null

export function publishProjectChangeRefusal(value: PublishedRefusal | null): void {
  current = value
  for (const listener of listeners) listener(current)
}

export function subscribeProjectChangeRefusal(listener: Listener): () => void {
  listeners.add(listener)
  listener(current)
  return () => { listeners.delete(listener) }
}
