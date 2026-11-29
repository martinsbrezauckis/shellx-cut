import type { OpRecord } from '../../lib/client'

export interface IndexedOperation {
  op: OpRecord
  index: number
}

export interface OperationGroup {
  key: string
  groupId: string | null
  entries: IndexedOperation[]
}

/** The durable group tag is a flattened effect detail, not a top-level field. */
export function operationGroupId(op: OpRecord): string | null {
  for (const effect of op.effects ?? []) {
    const value = effect.group_id
    if (typeof value === 'string' && value.trim()) return value
  }
  return null
}

/** Collapse only adjacent records with the same durable group tag. Reusing a
 * tag later must never reorder history or merge across intervening actions. */
export function groupOperations(ops: OpRecord[]): OperationGroup[] {
  const groups: OperationGroup[] = []
  for (const [index, op] of ops.entries()) {
    const groupId = operationGroupId(op)
    const previous = groups.at(-1)
    if (groupId && previous?.groupId === groupId) {
      previous.entries.push({ op, index })
      continue
    }
    groups.push({
      key: groupId ? `${groupId}:${op.op_id}` : op.op_id,
      groupId,
      entries: [{ op, index }],
    })
  }
  return groups
}

const editActionNames: Record<string, string> = {
  'edit.split': 'Split clip', 'edit.trim': 'Trim clip', 'edit.move': 'Move clip',
  'edit.ripple_delete': 'Ripple delete', 'edit.restore': 'Undo edit',
  'edit.crossfade': 'Add transition', 'edit.grade': 'Adjust color',
  'edit.transform': 'Transform clip', 'edit.matte': 'Remove background',
  'media.import': 'Import media', 'project.checkpoint': 'Save checkpoint',
  'transcript.remove_silences': 'Remove pauses',
  'transcript.remove_fillers': 'Remove filler words',
  'edit.trim_edges': 'Trim silent start and end',
  'project.package_create': 'Make a copy',
  'export.publish': 'Platform exports', 'render.storyboard': 'Timeline contact sheet',
}

export function editActionLabel(verb: string): string {
  if (editActionNames[verb]) return editActionNames[verb]
  const action = verb.split('.').slice(1).join(' ').replaceAll('_', ' ')
  return action ? action[0].toUpperCase() + action.slice(1) : verb
}

const RECORDING_ADDED = 'Recording added'
const CAMERA_ADDED = 'Camera added'
/** The note the engine wrote on the camera record of earlier 0.6.200 builds. */
const OLD_CAMERA_NOTE = 'auto: synchronized camera placement'
const RESTORED = 'Restored an earlier point'
const ROLLED_BACK = 'Rolled back a failed change'
/** What earlier builds wrote as the note of a restore: only an engine id, which a person cannot use. */
const OLD_RESTORE_NOTE = /^revert to \S+( \(from rebase guidance\))?$/i
const FIRST_IMPORT_GROUP = 'first-import-'
const FIRST_IMPORT_HEADING = 'First file added to the timeline'

function hasTrueEffectDetail(op: OpRecord, name: string): boolean {
  return (op.effects ?? []).some((effect) => effect[name] === true)
}

function hasEffectDetail(op: OpRecord, name: string): boolean {
  return (op.effects ?? []).some((effect) => effect[name] !== undefined && effect[name] !== null)
}

/** The plain name the record itself earns, or null when its verb names it.
 * Decided by the record's own effect detail: a finished recording is one
 * edit.insert record that carries `recording_landing`; the camera record of
 * earlier builds carries `atomic_camera_placement`. A plain edit.insert by a
 * person has neither and stays "Insert". */
function ownName(op: OpRecord): { label: string; note: string; hide?: RegExp } | null {
  if (op.verb === 'project.revert') {
    // The engine's internal rollback of a failed import: not a history step, its own plain name.
    if (hasTrueEffectDetail(op, 'rollback') || op.rationale?.trim() === ROLLED_BACK) return { label: ROLLED_BACK, note: ROLLED_BACK }
    // A restore: one history step (app/core/src/store.rs `revert`, effect detail `history_step`). A record of an earlier
    // build has no marker and an id as its note; it keeps the same plain name and hides that id, but keeps any other note.
    return { label: RESTORED, note: RESTORED, hide: OLD_RESTORE_NOTE }
  }
  if (hasEffectDetail(op, 'recording_landing')) return { label: RECORDING_ADDED, note: RECORDING_ADDED }
  if (hasEffectDetail(op, 'atomic_camera_placement')) return { label: CAMERA_ADDED, note: OLD_CAMERA_NOTE }
  return null
}

/** The name every place that shows a record uses (history rows, the undo
 * notice, the comparison list). Pass the record whenever you have it. */
export function operationLabel(op: OpRecord): string {
  return ownName(op)?.label ?? editActionLabel(op.verb)
}

/** True when the record's name already says everything its note says. */
function noteRepeatsName(op: OpRecord): boolean {
  const own = ownName(op)
  if (!own) return false
  const note = op.rationale?.trim()
  return !note || note.toLowerCase() === own.note.toLowerCase() || !!own.hide?.test(note)
}

/** The note to draw under a record's name: null when there is none or when it
 * only repeats the name. */
export function operationNote(op: OpRecord): string | null {
  if (noteRepeatsName(op)) return null
  return op.rationale?.trim() ? op.rationale : null
}

/** Whether a row should draw the "No note" placeholder: a record with its own
 * plain name has nothing left to add. */
export function operationNoteIsOptional(op: OpRecord): boolean {
  return ownName(op) !== null
}

export function operationGroupHeading(group: OperationGroup): string {
  const first = group.entries[0]?.op
  if (!first) return 'Grouped action'
  // The first import of a file shares one tag: the video, its sound and its
  // capture markers read as one entry, not as the engine's own sentence.
  if (group.groupId?.startsWith(FIRST_IMPORT_GROUP)) return FIRST_IMPORT_HEADING
  const actor = first.actor?.name?.trim() || first.actor?.kind || 'Cut'
  const rationale = first.rationale?.trim()
  if (rationale) return `${actor}: ${rationale}`
  const verbs = [...new Set(group.entries.map((entry) => entry.op.verb))]
  return `${actor}: ${verbs.map(editActionLabel).join(' + ')}`
}
