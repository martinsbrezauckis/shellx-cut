// The plain sentences of the timeline's clip layer and its gestures (refusals,
// failures, notes). Place text, not greying rules: a refusal after the click, a
// key with no button, a failure of a verb. They name a clip by its NAME and
// never by an id, a track or an engine word; timelineSentences.test.ts pins
// that. The greying rules (grey/timeline.ts, grey/common.ts) carry the rest.

import type { LaidItem } from './layout'
import { greyAnswer } from '../../lib/availability/greyRules'
import { runUserVerb, type UserActionStep } from '../../lib/userActionFeedback'

/** The sentence of a greying rule, for the places that refuse without a control (a key, a drag). One condition, one sentence. */
export function ruleSentence(ruleId: string): string {
  const answer = greyAnswer({ [ruleId]: true })
  return answer.state === 'ready' ? '' : answer.reason
}

/** asset id -> the file name a person knows (the Timeline builds it once). */
export type ClipNames = ReadonlyMap<string, string>

const MAX_NAME = 32

function short(text: string): string {
  const t = text.trim().replace(/\s+/g, ' ')
  return t.length > MAX_NAME ? `${t.slice(0, MAX_NAME - 1)}…` : t
}

/** "The clip “talking_head.mp4”", "The caption “Hello”", or "The clip" when it has no name. */
export function clipPhrase(
  item: Pick<LaidItem, 'kind' | 'asset' | 'label'> | undefined,
  names?: ClipNames,
): string {
  if (!item) return 'The clip'
  if (item.kind === 'caption') return item.label.trim() ? `The caption “${short(item.label)}”` : 'The caption'
  const name = item.asset ? names?.get(item.asset) : undefined
  return name ? `The clip “${short(name)}”` : 'The clip'
}

/** "<thing> could not be <done>. Try again." */
export function couldNotBe(thing: string, done: string): string {
  return `${thing} could not be ${done}. Try again.`
}

/** Look a clip up by id in the laid items. */
export function clipPhraseById(
  id: string,
  items: readonly Pick<LaidItem, 'id' | 'kind' | 'asset' | 'label'>[],
  names?: ClipNames,
): string {
  return clipPhrase(items.find((i) => i.id === id), names)
}

export const SENTENCES = {
  detachDuplicate: 'Detach the duplicate linked clip first.',
  unlockLinked: 'Unlock the track of the linked clip first.',
  playheadOntoClip: 'Move the playhead onto a clip first.',
  playheadOntoThisClip: 'Move the playhead onto this clip first.',
  leftLocked: 'Clips on locked tracks were left in place.',
  dropSameKind: 'Drop it on a track of the same kind.',
  selectOneToSlip: 'Select one clip to slip it.',
  twoClipsFirst: 'Put two clips side by side first.',
  noEarlierMarker: 'There is no earlier marker.',
  noLaterMarker: 'There is no later marker.',
  mediaNotPlaced: 'The media could not be placed. Try again.',
  crossfadeNotChanged: 'The crossfade could not be changed. Try again.',
  markerNotAdded: 'The marker could not be added. Try again.',
  projectNotSaved: 'The project could not be saved. Try again.',
  linkedNotMoved: 'The linked clip could not be moved. Try again.',
  linkedStartNotTrimmed: 'The linked clip could not be trimmed. Try again.',
  editNotRolled: 'The edit could not be rolled. Try again.',
  selectionNotSaved: 'The selection could not be saved. Try again.',
  gifNotMade: 'The GIF could not be made. Try again.',
  savedToAssets: 'Saved to Assets.',
  gifSaved: 'GIF saved to Assets.',
  gifSavedFirst30: 'GIF saved to Assets (first 30 seconds).',
  videoTrackAdded: 'Video track added.',
  audioTrackAdded: 'Audio track added.',
  waitProjectLoading: 'Wait for the project to finish loading.',
  selectTwoToSync: 'Select two or more clips to sync.',
  syncNotMeasured: 'The audio sync could not be measured. Try again.',
  audioNotDetached: 'The audio could not be detached. Try again.',
  placeVideoBeside: 'Place another video clip beside this one.',
  splitEditNotApplied: 'The audio cut could not be applied. Try again.',
  noGapBeside: 'There is no gap beside this clip. Delete a clip to open one, or use Replace.',
  gapNotFilled: 'The footage could not be fitted to the gap. Try again.',
  selectToNest: 'Select two or more neighboring clips on one track to nest.',
  notNested: 'The selection could not be nested. Try again.',
  addBeatsFirst: 'Add a music bed with beats first.',
  beatCutsNotMade: 'The cuts to the beat could not be made. Try again.',
  multicamNotSwitched: 'The multicam switch could not be made. Try again.',
  trimmedStart: 'Trimmed the clip start to the playhead.',
  trimmedEnd: 'Trimmed the clip end to the playhead.',
} as const

export const trackAdded = (kind: 'video' | 'audio') => (kind === 'video' ? SENTENCES.videoTrackAdded : SENTENCES.audioTrackAdded)
export const trimmedTo = (side: 'start' | 'end') => (side === 'start' ? SENTENCES.trimmedStart : SENTENCES.trimmedEnd)

/** True when a sentence carries something a person must never read. */
export function leaksCode(text: string): boolean {
  return /\b[a-z]+\.[a-z_]+\b/.test(text) // a dotted verb or code name
    || /\blinked-media\b|\bcandidates?\b|\bengine\b|\bverb\b|\bundefined\b|\bnull\b/i.test(text)
    || /\b(?:c|v|a|clip|track)[-_]?\d+[a-z]?\b/i.test(text.replace(/“[^”]*”/g, '')) // an id-shaped word outside a quoted name
}

/** The step of a locked-track refusal: [Unlock track], the same action as the track header's lock button.
 * The label is the one the rule `track.locked` carries (grey/common.ts); no second label is written here. */
export function unlockTrackStep(trackId: string, name: string = trackId): UserActionStep | undefined {
  const answer = greyAnswer({ 'track.locked': true })
  const label = answer.state === 'ready' ? undefined : answer.next?.label
  if (!label) return undefined
  return { label, run: () => { void runUserVerb('edit.track_lock', { track: trackId, on: false, rationale: `unlock track ${trackId}` }, `Could not unlock track ${name}.`) } }
}
