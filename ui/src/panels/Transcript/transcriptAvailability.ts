// The pure conditions of the Transcript panel's greying and empty places (WP20).
// Every function answers only what is DEFINITELY true: an unknown fact (the
// captions check has not answered, the speech check is still running) never
// greys a control; the action then refuses with its own reason (P6 of the
// greying contract). The rules themselves are in lib/availability/grey/transcript.ts
// and common.ts; the components feed these objects to useControl / AvailabilityGroup.

import type { GreyConditions } from '../../lib/availability/types'
import { transcriptEmptyState } from '../../lib/noTranscript'
import type { ChapterAssetAvailability } from './chapterNavigationModel'
import type { Aggressiveness } from './model'

/** What the pane shows instead of words. `words` = the header and the word views are drawn. */
export type TranscriptPlace =
  | 'no-project'
  | 'no-media'
  | 'checking'
  | 'install'
  | 'transcribing'
  | 'no-words'
  | 'words'

export function transcriptPlace(input: {
  hasProject: boolean
  hasAssets: boolean
  hasWords: boolean
  /** null while the captions check has not answered. */
  captionsReady: boolean | null
  transcribingNow: boolean
}): TranscriptPlace {
  if (!input.hasProject) return 'no-project'
  if (!input.hasAssets) return 'no-media'
  if (input.hasWords) return 'words'
  // The captions and job states keep their one definition (lib/noTranscript).
  const empty = transcriptEmptyState({ captionsReady: input.captionsReady, transcribingNow: input.transcribingNow })
  return empty === 'empty' ? 'no-words' : empty
}

/** Tools menu: one condition blocks every item while a pass or a speech action runs. */
export function toolsGroupConditions(busy: boolean): GreyConditions {
  return { 'operation.running': busy }
}

/** Transcribe (this clip's file, or the empty state's button). */
export function transcribeConditions(input: { hasTarget: boolean; captionsReady: boolean | null; changed?: boolean }): GreyConditions {
  return {
    'selection.no-clip': !input.hasTarget,
    'source.changed': input.changed === true,
    // false is a definite "not installed"; null (not answered yet) stays usable.
    'captions.not-installed': input.captionsReady === false,
  }
}

export function pauseConditions(aggr: '' | Aggressiveness): GreyConditions {
  return { 'transcript.pause-amount': aggr === '' }
}

/** One doctor card of an optional speech service: ready, missing, or not answered yet. */
export type SpeechServiceState = 'ready' | 'missing' | 'unknown'

export function speechServiceState(card: { status?: string } | null | undefined): SpeechServiceState {
  if (!card) return 'unknown'
  return card.status === 'ok' ? 'ready' : 'missing'
}

/** Label speakers / Dub audio. The project identity and the service check lasting a moment never grey (they refuse after the click). */
export function speechConditions(input: { hasSource: boolean; service: SpeechServiceState; changed?: boolean }): GreyConditions {
  return {
    'transcript.speech-pick-source': !input.hasSource,
    'source.changed': input.changed === true,
    'transcript.speech-setup': input.service === 'missing',
  }
}

/** Preserve the engine's changed-source refusal if a file changes after the last health check. */
export function changedSourceConflictText(error: { code?: string; message?: string; suggested_action?: string } | null | undefined): string | null {
  if (error?.code !== 'conflict' || error.message !== 'This media file changed since it was added to this project') return null
  const action = error.suggested_action?.trim() || 'Relink this source or use the new file.'
  return `${error.message}. ${action}`
}

/** The speakers-and-dubbing section says it once when BOTH services are missing (a service check still running never counts). */
export function speechGroupConditions(diarize: SpeechServiceState, dub: SpeechServiceState): GreyConditions {
  return { 'transcript.speech-setup': diarize === 'missing' && dub === 'missing' }
}

/** Add to reel: the reel is locked to one file. */
export function reelAddConditions(input: { reelAsset: string | null; selectionAsset: string | null }): GreyConditions {
  return { 'transcript.reel-other-source': input.reelAsset !== null && input.selectionAsset !== null && input.reelAsset !== input.selectionAsset }
}

/** Chapters: the source file's state decides for the whole list. */
export function chapterGroupConditions(availability: ChapterAssetAvailability): GreyConditions {
  return {
    'transcript.source-checking': availability === 'checking',
    'source.offline': availability === 'offline',
    'source.changed': availability === 'changed',
    'transcript.source-unknown': availability === 'unknown',
  }
}

/** The file to use for the speech actions: the chosen one, else the only transcribed file. */
export function speechSourceAsset(chosen: string | null, assetIds: readonly string[]): string | null {
  return chosen ?? (assetIds.length === 1 ? assetIds[0] : null)
}

/** Plain-words notes for the header (the same sentence for every route). */
export const transcriptNotes = {
  noMatches: 'No matches.',
  matches: (n: number) => `${n} match${n === 1 ? '' : 'es'}`,
  pauses: (cuts: number) => `Pauses removed: ${cuts} cuts.`,
  fillers: (cuts: number) => `Filler words removed: ${cuts} cuts.`,
  retakes: (cuts: number) => `Retakes removed: ${cuts} cuts.`,
  chapters: (n: number) => `${n} chapter${n === 1 ? '' : 's'} found.`,
  noChapters: 'No chapters were found.',
  nothingTranscribed: 'Nothing is transcribed yet.',
  captionsDone: 'Captions generated.',
  chaptersFailed: (reason: string) => `Could not find chapters: ${reason}`,
  reelFailed: (reason: string) => `Could not assemble the reel: ${reason}`,
  reelBuilt: (spans: number, duration: string) => `Reel built: ${spans} span${spans === 1 ? '' : 's'}, ${duration}.`,
} as const

/** Why the Clip view has no words: nothing is selected, the selected clip has no speech to hear, or it simply has no words yet. */
export type ClipWordsEmpty = 'no-selection' | 'no-sound' | 'no-words'

/** `selectedClipId`: the selected clip, or null. `asset`: the file it plays (null for a title, a shape or a caption).
 * `hasAudio`: the file's probe says whether it carries sound (null = not probed: never claimed silent). */
export function clipWordsEmpty(input: { selectedClipId: string | null; asset: string | null; hasAudio: boolean | null }): ClipWordsEmpty {
  if (!input.selectedClipId) return 'no-selection'
  if (!input.asset || input.hasAudio === false) return 'no-sound'
  return 'no-words'
}

/** The Clip view's empty sentence for each case (the step in `no-words` is the Tools menu's existing "Transcribe clip"). */
export const CLIP_WORDS_EMPTY_SENTENCE: Record<ClipWordsEmpty, string> = {
  'no-selection': 'Select a clip on the timeline to see its words.',
  'no-sound': 'This clip has no sound, so it has no words.',
  'no-words': 'This clip has no words yet. Choose Tools, then Transcribe clip.',
}
