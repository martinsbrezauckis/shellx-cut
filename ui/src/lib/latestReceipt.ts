// lib/latestReceipt.ts — the newest saved render receipt of the open project.
//
// A render's receipt is written to the project folder, but the `receipt_ready`
// event fires only once, while the app is open. A project that is opened again
// (or the app after a restart) must read it back from the engine, or Review >
// Render history & checks says "No render history yet" over a project that has
// receipts. Callers: App.tsx (reconnect and project switch).

import type { RenderReceipt } from './client'
import { renderReceiptFrom } from './events'

/** The reply of a `verify.checks {}` call, as far as this module reads it. */
export interface LatestReceiptReply {
  ok: boolean
  result?: unknown
}

/** The newest receipt, or null when the project has none yet, no project is
 * open, or the engine answered something unreadable. Never throws: the receipt
 * is optional, and its absence must not stop the caller's other work. */
export async function readLatestReceipt(call: () => Promise<LatestReceiptReply>): Promise<RenderReceipt | null> {
  try {
    const reply = await call()
    return reply.ok ? renderReceiptFrom(reply.result) : null
  } catch {
    return null
  }
}

/** The list with the receipt added once: a receipt already shown (same render)
 * is kept as it is. */
export function withReceipt(list: RenderReceipt[], receipt: RenderReceipt): RenderReceipt[] {
  return list.some((existing) => existing.render_id === receipt.render_id) ? list : [...list, receipt]
}
