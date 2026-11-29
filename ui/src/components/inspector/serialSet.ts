// components/inspector/serialSet — the small queue behind the Inspector's whole-value SET
// edits (edit.transform and edit.crop each replace the clip's whole vector).
//
// WHY A QUEUE: every row commits ONE field but the verb carries ALL of them. Built from a
// React state that has not re-rendered yet, two quick edits (one row twice, or two rows)
// would each start from the same old vector and the second would silently undo the first:
// a lost update. Here the latest vector lives in this object, not in a render:
//   - a commit builds its vector from the latest one (so edits of two rows add up),
//   - commits are sent strictly in the order they were made, one at a time,
//   - a commit that is still waiting when a newer one arrives is skipped: the newer vector
//     already holds its value (SET verbs), so the NEWEST value wins and nothing is lost,
//   - a seed that arrives while a send is in flight (the project's echo of an older edit)
//     waits until the queue is idle, so the screen never jumps back.
// A failed send puts the last confirmed vector back and tells the caller (it shows the
// sentence); the following queued vectors still go out in order.
//
// Pure TypeScript, no React: the hooks in useClipProp.ts own one queue per selected clip and
// the behaviour is proved by its unit test.

export interface SerialSet<T> {
  /** The latest vector, including edits that are still waiting to be sent. */
  get(): T
  /** Re-seed from the project (selection change, a refreshed clip). Waits while a send runs. */
  seed(value: T): void
  /** Change the latest vector with `patch` and queue it; resolves true when this edit (or a
   *  newer one that replaced it) was saved, false when the engine refused it. */
  commit(patch: (current: T) => T, label: string): Promise<boolean>
}

export function createSerialSet<T>(
  initial: T,
  send: (value: T, label: string) => Promise<boolean>,
  onChange: (value: T) => void,
): SerialSet<T> {
  let latest = initial
  let confirmed = initial
  let newest = 0
  let pending = 0
  let deferredSeed: { value: T } | null = null
  let tail: Promise<unknown> = Promise.resolve()

  const apply = (value: T) => { latest = value; confirmed = value; onChange(value) }

  return {
    get: () => latest,
    seed(value) {
      if (pending > 0) { deferredSeed = { value }; return }
      apply(value)
    },
    commit(patch, label) {
      const next = patch(latest)
      latest = next
      onChange(next)
      const mine = ++newest
      pending += 1
      const run = tail.then(async () => {
        // A newer edit is already queued with a whole vector that includes this value.
        if (mine !== newest) return true
        let ok = false
        try { ok = await send(next, label) } catch { ok = false }
        if (ok) confirmed = next
        else { latest = confirmed; onChange(confirmed) }
        return ok
      })
      tail = run.catch(() => undefined).then(() => {
        pending -= 1
        if (pending === 0 && deferredSeed) { const seed = deferredSeed.value; deferredSeed = null; apply(seed) }
      })
      return run
    },
  }
}
