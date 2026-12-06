// Recordings the person has not been told about yet, as one list: the app-wide
// notes from screen_record.pending (interrupted, saved while closing, failed),
// plus captures of the open project that still need recovery but have no note
// (for example from a version without notes). Pure, for tests.

export type RecoverySituation =
  | 'interrupted' | 'nothing_saved' | 'saved_on_close' | 'saved_not_added' | 'failed' | 'files_missing' | 'project_capture'

export interface RecoveryNotice {
  captureId: string
  projectPath: string | null
  projectName: string | null
  situation: RecoverySituation
  canRecover: boolean
  /** Sentence shown to the person. */
  message: string
  filesFolder: string | null
  recoveredExtentState?: 'not_measured' | 'measured'
  /** The numbers behind the "about N s" sentence in `message`, when the engine measured them. */
  recoveredMs?: number
  recordedMsAtLeast?: number
  recordedLongerUnknown?: boolean
}

const SITUATIONS = new Set<RecoverySituation>(['interrupted', 'nothing_saved', 'saved_on_close', 'saved_not_added', 'failed', 'files_missing'])
export const PAUSED_RECOVERY_MESSAGE = 'This recording was paused. This version of ShellX Cut cannot recover a paused recording yet. Its folder is kept.'

function text(value: unknown): string | null {
  return typeof value === 'string' && value.length > 0 ? value : null
}

function stripVerbatimInText(value: string): string {
  return value.replace(/\\\\\?\\UNC\\/g, '\\\\').replace(/\\\\\?\\([a-z]:\\)/gi, '$1')
}

interface RawCameraFile {
  name: string
  kind: string
  readable: boolean
  recovered?: boolean
}

const CAMERA_CONTROL_CHARS = /[\u0000-\u001f\u007f-\u009f]/

function isSafeCameraLeaf(name: string): boolean {
  return name.length > 0
    && name !== '.'
    && name !== '..'
    && !/[\\/:]/.test(name)
    && !CAMERA_CONTROL_CHARS.test(name)
}

function publicCameraFileName(rawName: string, index: number): string {
  const leaf = rawName.replace(/^\.camera-staging\//, '')
  return isSafeCameraLeaf(leaf) ? leaf : `camera file ${index + 1}`
}

function parseCameraFiles(value: unknown): RawCameraFile[] {
  if (!Array.isArray(value)) return []
  const files: RawCameraFile[] = []
  for (const item of value) {
    if (!item || typeof item !== 'object') continue
    const entry = item as Record<string, unknown>
    const rawName = text(entry.name)
    if (!rawName) continue
    const name = publicCameraFileName(rawName, files.length)
    const kind = text(entry.kind) ?? (entry.readable === true ? 'camera (not finalized)' : 'unreadable')
    const readable = typeof entry.readable === 'boolean' ? entry.readable : entry.recovered === true || kind === 'camera (not finalized)'
    const recovered = typeof entry.recovered === 'boolean' ? entry.recovered : undefined
    files.push({ name, kind, readable, ...(recovered === undefined ? {} : { recovered }) })
  }
  return files
}

function cameraOfferSentence(files: readonly RawCameraFile[], existingMessage: string, filesFolder: string | null, canRecover: boolean): string {
  if (files.length === 0) return ''
  const parts: string[] = []
  if (files.some((file) => file.readable) && !existingMessage.includes('camera (not finalized)')) {
    parts.push('Includes camera (not finalized).')
  }
  if (files.some((file) => !file.readable) && !existingMessage.toLowerCase().includes('unreadable camera file')) {
    parts.push('An unreadable camera file was kept and cannot be added to the timeline.')
  }
  if (canRecover && filesFolder && !existingMessage.includes('Camera files are kept')) {
    parts.push('Camera files are kept with the take.')
  }
  return parts.join(' ')
}

/** Decode `screen_record.pending` safely; malformed rows are dropped. */
export function pendingNotices(result: unknown): RecoveryNotice[] {
  const rows = (result as { recordings?: unknown } | null)?.recordings
  if (!Array.isArray(rows)) return []
  return rows.flatMap((row): RecoveryNotice[] => {
    if (!row || typeof row !== 'object' || Array.isArray(row)) return []
    const r = row as Record<string, unknown>
    const captureId = text(r.capture_id)
    const rawMessage = text(r.message)
    const situation = r.situation as RecoverySituation
    if (!captureId || !rawMessage || !SITUATIONS.has(situation)) return []
    const canRecover = r.can_recover === true
    const filesFolder = text(r.files_folder)
    const messageClean = stripVerbatimInText(rawMessage)
    const paused = !canRecover && messageClean === PAUSED_RECOVERY_MESSAGE
    const extra = paused ? '' : cameraOfferSentence(parseCameraFiles(r.camera_files), messageClean, filesFolder, canRecover)
    const message = extra ? `${messageClean} ${extra}` : messageClean
    return [{
      captureId,
      projectPath: text(r.project_path),
      projectName: text(r.project_name),
      situation,
      canRecover,
      message,
      filesFolder,
      ...(!paused && (r.recovered_extent_state === 'not_measured' || r.recovered_extent_state === 'measured')
        ? { recoveredExtentState: r.recovered_extent_state }
        : {}),
      ...(!paused && typeof r.recovered_ms === 'number' && typeof r.recorded_ms_at_least === 'number'
        ? { recoveredMs: r.recovered_ms, recordedMsAtLeast: r.recorded_ms_at_least, recordedLongerUnknown: r.recorded_longer_unknown === true }
        : {}),
    }]
  })
}

const PROJECT_CAPTURE_STATES = new Set(['owner_ambiguous', 'interrupted', 'recovered', 'quarantined'])

/** The engine's fixed sentence for a log that failed a check; nothing else of the fact is shown. */
function journalProblemSentence(value: unknown): string | null {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return null
  return text((value as { notice?: unknown }).notice)
}

/** Open-project captures, including refusals even if another project's note shares their id. */
export function projectCaptureNotices(recoveryStatus: unknown, known: ReadonlySet<string>): RecoveryNotice[] {
  const rows = (recoveryStatus as { captures?: unknown } | null)?.captures
  if (!Array.isArray(rows)) return []
  return rows.flatMap((row): RecoveryNotice[] => {
    if (!row || typeof row !== 'object' || Array.isArray(row)) return []
    const r = row as { capture_id?: unknown; state?: unknown; recoverable?: unknown; message?: unknown; journal_problem?: unknown; camera_files?: unknown; camera_kept_after_recovery?: unknown; receipt?: { recovered_segments?: unknown } | null }
    const captureId = text(r.capture_id)
    if (!captureId) return []
    const refusal = r.recoverable === false ? text(r.message) : null
    if (refusal) return [{
      captureId, projectPath: null, projectName: null, situation: 'project_capture',
      canRecover: false, message: stripVerbatimInText(refusal), filesFolder: null,
    }]
    if (known.has(captureId)) return []
    if (r.camera_kept_after_recovery === true && r.recoverable === false && /^[A-Za-z0-9_-]{1,128}$/.test(captureId)) return [{
      captureId, projectPath: null, projectName: null, situation: 'project_capture', canRecover: false, filesFolder: null,
      message: `This take was already added to the timeline. Its camera files are in the Camera folder of take ${captureId} in the project's recording cache.`,
    }]
    const journalSentence = journalProblemSentence(r.journal_problem)
    if (!PROJECT_CAPTURE_STATES.has(String(r.state))) {
      // A log that cannot be read or was cut off is a state of its own: say
      // so instead of leaving the recording out of the list.
      return journalSentence ? [{
        captureId, projectPath: null, projectName: null, situation: 'project_capture',
        canRecover: r.recoverable === true, message: journalSentence, filesFolder: null,
      }] : []
    }
    // An engine that reports `recoverable` is trusted; without it, an
    // interrupted capture whose receipt kept nothing has nothing to offer.
    const recoverable = typeof r.recoverable === 'boolean'
      ? r.recoverable
      : !(r.state === 'interrupted' && r.receipt?.recovered_segments === 0)
    if (!recoverable) {
      return journalSentence ? [{
        captureId, projectPath: null, projectName: null, situation: 'project_capture',
        canRecover: false, message: journalSentence, filesFolder: null,
      }] : []
    }
    const base = 'A recording in this project was interrupted. What was saved can be added to the timeline.'
    const cameraFiles = parseCameraFiles(r.camera_files)
    const extraParts: string[] = []
    if (cameraFiles.some((file) => file.readable)) {
      extraParts.push('Includes camera (not finalized).')
    }
    if (cameraFiles.some((file) => !file.readable)) {
      extraParts.push('An unreadable camera file was kept in the recording folder and cannot be added to the timeline.')
    }
    return [{
      captureId,
      projectPath: null,
      projectName: null,
      situation: 'project_capture',
      canRecover: true,
      message: [base, ...extraParts, ...(journalSentence ? [journalSentence] : [])].join(' '),
      filesFolder: null,
    }]
  })
}

function endSentence(value: string): string {
  const trimmed = value.trim()
  if (!trimmed) return ''
  const capped = capitalize(trimmed)
  return /[.!?]$/.test(capped) ? capped : `${capped}.`
}

/** The person-facing result of screen_record.recover or its refusal. */
export function recoverOutcome(reply: { ok: boolean; result?: unknown; error?: { message?: string; cause?: string | null; suggested_action?: string | null } }): string {
  if (reply.ok) {
    const rawMessage = text((reply.result as { message?: unknown } | undefined)?.message)
    const base = stripVerbatimInText(rawMessage ?? 'The recording was added to the end of the timeline.')
    const skipped = (reply.result as { skipped_files?: unknown } | undefined)?.skipped_files
    const left = Array.isArray(skipped) && skipped.length > 0 ? ` Some files were not used: ${skipped.filter((item) => typeof item === 'string').join('; ')}.` : ''
    const cameraFiles = parseCameraFiles((reply.result as { camera_files?: unknown } | undefined)?.camera_files)
    const cameraNotes: string[] = []
    if (cameraFiles.some((file) => file.recovered ?? file.readable) && !base.includes('camera (not finalized)')) {
      cameraNotes.push('Includes camera (not finalized).')
    }
    if (
      cameraFiles.some((file) => !(file.recovered ?? file.readable))
      && !base.toLowerCase().includes('unreadable camera file')
      && !base.includes('could not be read')
    ) {
      cameraNotes.push('An unreadable camera file was kept (not added to the timeline).')
    }
    const extra = cameraNotes.length > 0 ? ` ${cameraNotes.join(' ')}` : ''
    return base + left + extra
  }
  const message = reply.error?.message ?? 'The recording could not be recovered.'
  const cause = text(reply.error?.cause)
  const action = text(reply.error?.suggested_action)
  const parts = [endSentence(message)]
  if (cause) {
    const cleanCause = stripVerbatimInText(cause)
    if (!message.toLowerCase().includes(cleanCause.toLowerCase())) parts.push(endSentence(cleanCause))
  }
  if (action) parts.push(endSentence(action))
  return parts.join(' ')
}

function capitalize(value: string): string {
  return value ? value[0].toUpperCase() + value.slice(1) : value
}

/** Clip IDs returned when `screen_record.recover` places a recording on the timeline. */
export function recoveredClipIds(result: unknown): string[] | undefined {
  const ids = (result as { clip_ids?: unknown } | null)?.clip_ids
  if (!Array.isArray(ids)) return undefined
  const valid = ids.filter((id): id is string => typeof id === 'string' && id.length > 0)
  return valid.length > 0 ? valid : undefined
}

/** All clip IDs currently on any track of a `project.state` reply, or null when tracks are absent. */
export function timelineClipIds(projectState: unknown): Set<string> | null {
  const tracks = (projectState as { tracks?: unknown } | null)?.tracks
  if (!Array.isArray(tracks)) return null
  const ids = new Set<string>()
  for (const track of tracks) {
    const clips = (track as { clips?: unknown } | null)?.clips
    if (!Array.isArray(clips)) continue
    for (const clip of clips) {
      const id = (clip as { id?: unknown } | null)?.id
      if (typeof id === 'string' && id.length > 0) ids.add(id)
    }
  }
  return ids
}
