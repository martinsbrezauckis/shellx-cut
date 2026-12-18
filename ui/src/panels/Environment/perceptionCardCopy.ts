// perceptionCardCopy.ts — plain-language guidance and CTA labels for the
// Captions & transcription Doctor card in Settings > Environment.

import type { DoctorCard } from '../../lib/doctor'
import { personSafeHint } from './settingsModel'

export function isModelLanguageUnknown(card: DoctorCard): boolean {
  return card.id === 'perception' && card.details?.stt_runtime_ready === true
    && Array.isArray(card.details.stt_model_missing) && card.details.stt_model_missing.includes('language')
}

/** True when the captions Python runtime is installed but the active speech
 *  model (or companion aligner) is still missing from disk. */
export function isModelAwaitingDownload(card: DoctorCard): boolean {
  return (
    card.id === 'perception'
    && card.status === 'degraded'
    && card.details?.stt_runtime_ready === true
    && card.details?.stt_model_ready === false
  )
}

/** Guidance copy rendered under the Captions & transcription card when missing
 *  or degraded, distinguishing runtime setup from an undownloaded model. */
export function perceptionCardHint(card: DoctorCard): string {
  if (card.status === 'degraded') {
    const safeHint = personSafeHint(card)
    if (isModelLanguageUnknown(card)) return safeHint ?? 'The transcription language cannot be known before transcription. Choose another caption model or specify a language through the agent.'
    if (isModelAwaitingDownload(card)) {
      if (safeHint && /still to be downloaded/i.test(safeHint)) return safeHint
      const sizeHint = typeof card.details?.stt_model_size_hint === 'string'
        ? card.details.stt_model_size_hint.trim()
        : ''
      const sizeClause = sizeHint ? ` (${sizeHint})` : ''
      return `The selected speech model${sizeClause} is still to be downloaded for offline transcription. Choose Download model to fetch it.`
    }
    if (card.details?.stt_runtime_ready === false) {
      return safeHint ?? 'Captions tools are only partly installed. Choose Install captions to finish setting them up.'
    }
    return safeHint ?? 'Re-scan or choose Install captions to repair speech tools.'
  }
  return 'Install captions when you need transcripts, word edits, silence cleanup, or search.'
}

/** Tooltip for the perception card's primary setup/retry button. */
export function perceptionSetupTooltip(card: DoctorCard): string {
  if (isModelLanguageUnknown(card) && isModelAwaitingDownload(card)) {
    return 'Download the speech model. Captions with automatic language detection need an internet connection to align the words.'
  }
  return isModelAwaitingDownload(card)
    ? 'Download the selected speech model for offline captions and transcription'
    : 'Install captions and transcription tools (takes a few minutes)'
}

export function perceptionTierLabel(tier: string): string {
  return tier === 'full' ? 'Full captions and transcription' : tier
}
