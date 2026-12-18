// settingsCardTarget.ts: the one way to send a person to a card in Settings.
//
// A step button elsewhere in the editor ("Install captions", "Install video
// tools", "Set up this assistant") calls openSettingsCard(cardId). It opens the
// Settings destination that holds the card and remembers the card as the
// target. The card row announces itself when it mounts (or at once when it is
// already on screen) and takes the target: it scrolls into view, takes focus
// and is highlighted. There is no timer, so a slow drawer cannot lose the
// target. ui.open of a settings surface keeps working unchanged: it opens a
// destination and sets no target.

/** Settings destinations that hold cards (ids of `SettingsCategoryId`). */
export type SettingsCardCategory = 'health-recovery' | 'video-performance' | 'ai-transcription' | 'services-integrations' | 'storage-privacy'

/** Which destination holds a doctor card, or null for an unknown card id. */
export function settingsCategoryForCard(cardId: string): SettingsCardCategory | null {
  switch (cardId) {
    case 'old-recording-renders':
      return 'health-recovery'
    case 'ffmpeg':
    case 'ffprobe':
    case 'playback':
    case 'gpu-encode':
      return 'video-performance'
    case 'perception':
    case 'matte':
    case 'matte_premium':
    case 'vc-runtime':
      return 'ai-transcription'
    case 'dub':
    case 'diarize':
      return 'services-integrations'
    case 'update-checks':
    case 'disk':
      return 'storage-privacy'
    default:
      // Assistant cards (visual review and chat) are `judge.<provider>`.
      return cardId.startsWith('judge.') ? 'services-integrations' : null
  }
}

/** The `ui.open` surface id of a destination. */
export function settingsSurfaceForCard(cardId: string): string | null {
  const category = settingsCategoryForCard(cardId)
  return category ? `settings-${category}` : null
}

export const SETTINGS_CARD_TARGET_EVENT = 'cut:settings-card-target'

let pending: string | null = null

/** The card waiting to be shown, if any (for tests and the status read). */
export function pendingSettingsCard(): string | null {
  return pending
}

/** A card row calls this when it mounts or when the target changes: true once,
 *  for the row whose id is the target, and the target is cleared. */
export function takeSettingsCardTarget(cardId: string): boolean {
  if (pending !== cardId) return false
  pending = null
  return true
}

export function clearSettingsCardTarget(): void {
  pending = null
}

interface EventTargetLike {
  dispatchEvent: (event: Event) => boolean
}

/** Opens Settings at the card. Returns false when the card id is unknown (the
 *  caller keeps its own fallback). Rows already on screen react to the event;
 *  rows that mount after the destination opens find the target when they mount. */
export function openSettingsCard(cardId: string, target?: EventTargetLike): boolean {
  const surface = settingsSurfaceForCard(cardId)
  if (!surface) return false
  const bus: EventTargetLike | undefined = target ?? (typeof document !== 'undefined' ? document : undefined)
  pending = cardId
  bus?.dispatchEvent(new CustomEvent('cut:open-ui-surface', { detail: { id: surface } }))
  bus?.dispatchEvent(new CustomEvent(SETTINGS_CARD_TARGET_EVENT, { detail: { cardId } }))
  return true
}
