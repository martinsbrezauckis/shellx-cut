import { desktopRules } from './desktopRules'
import { editingRules } from './editingRules'
import { recordSettingsRules } from './recordSettingsRules'
import { commonGreyRules } from './grey/common'
import { drawersGreyRules } from './grey/drawers'
import { generateGreyRules } from './grey/generate'
import { inspectorGreyRules } from './grey/inspector'
import { libraryGreyRules } from './grey/library'
import { previewGreyRules } from './grey/preview'
import { recordGreyRules } from './grey/record'
import { reviewGreyRules } from './grey/review'
import { settingsGreyRules } from './grey/settings'
import { shellGreyRules } from './grey/shell'
import { timelineGreyRules } from './grey/timeline'
import { topbarGreyRules } from './grey/topbar'
import { transcriptGreyRules } from './grey/transcript'
import type { AvailabilityAnswer, GreyAnswer, GreyConditions, GreyRule } from './types'

/** Every greying rule, one list. Each package owns its own file so parallel
 * lanes never edit the same rule file; this join is fixed. */
export const greyRules: readonly GreyRule[] = [
  ...commonGreyRules,
  ...topbarGreyRules, ...shellGreyRules, ...timelineGreyRules, ...previewGreyRules,
  ...inspectorGreyRules, ...drawersGreyRules, ...recordGreyRules, ...reviewGreyRules,
  ...settingsGreyRules, ...libraryGreyRules, ...transcriptGreyRules, ...generateGreyRules,
]

const byId = new Map(greyRules.map(rule => [rule.id, rule]))
const hideIds = new Set([...desktopRules, ...editingRules, ...recordSettingsRules].map(rule => rule.id))

export function greyRuleFor(id: string): GreyRule {
  const rule = byId.get(id)
  if (rule) return rule
  if (hideIds.has(id)) throw new Error(`Availability rule ${id} is a hiding rule, not a greying rule; use <Availability rule="${id}">`)
  throw new Error(`Unknown availability rule: ${id}`)
}

/** The pure answer for one control or group. Every id is checked (a typo
 * throws even while its condition is false); the first condition that
 * definitely holds decides; nothing definite means ready. */
export function greyAnswer(conditions: GreyConditions = {}): { state: 'ready' } | GreyAnswer {
  let decided: GreyAnswer | null = null
  for (const [id, holds] of Object.entries(conditions)) {
    const rule = greyRuleFor(id)
    if (decided || holds !== true) continue
    decided = { state: rule.state, rule: rule.id, reason: rule.sentence, ...(rule.next ? { next: { ...rule.next } } : {}) }
  }
  return decided ?? { state: 'ready' }
}

/** The DOM id of a group's reason line (the controls' aria-describedby). */
export const groupReasonId = (group: string) => `cut-availability-${group}`

/** Narrow an answer to its greyed form (or null when it can run). */
export function greyedPart(answer: AvailabilityAnswer | { state: 'ready' } | GreyAnswer): GreyAnswer | null {
  return (answer.state === 'not-now' || answer.state === 'busy') && answer.rule
    ? { state: answer.state, rule: answer.rule, reason: answer.reason, ...(answer.next ? { next: answer.next } : {}) }
    : null
}
