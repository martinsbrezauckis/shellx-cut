import { desktopRelayHello } from './desktopRelayHello'
import { desktopRelayIdentity, desktopSnapshot, isTauri } from './tauri'
import { privateEditorSession, reportEditorConnectionFailure } from './editorSession'
import { captureWithRoute } from './snapshotRouting'
export const UI_RELAY_ARGUMENT_KEYS = ['request_id', 'expected_revision'] as const

// events.ts — WS events client with auto-reconnect (public verb contract "events").
// Role: single shared connection to GET /api/events; typed event union
// mirroring server::events::Event; exponential-backoff reconnect (0.5s→8s)
// so a restarted cutd picks the UI back up without a reload. Also the UI side of the
// ui-bridge relay: announces this tab as the UI client (ui_hello on every
// open — registration must not depend on a later ui_state push, which is
// dropped while the socket is still CONNECTING), answers screenshot_request
// frames via lib/capture (the ui.screenshot verb, UI contract verification
// primitive), and forwards ui_command frames (ui.open/playhead/select) to subscribers. Callers: App.tsx, panels.
// Deps: WebSocket, lib/capture (lazy import — capture lib loads on demand).

import { outputFolderStatusFrom, type OutputFolderStatus } from './outputFolderStatus'
import type { FixAction, JudgeEnvelope, OpRecord, RenderReceipt } from './client'
import type { ExportChecks } from './exportChecks'
import type { ReceiptCheckOutcome } from './receiptModel'
import type { ColorReport, EncodeReport } from './encodeReport'
import { acceptDoctorEvent, type DoctorReport } from './doctor'
import type { UiObservableState } from '../app/uiControlState'

/** Server→client events — mirrors server/src/events.rs exactly, plus the
 * ui_command relay frame (ui_bridge.rs) that agents drive via ui.open /
 * ui.playhead / ui.select. Every current server command carries a request_id;
 * older frames remain parseable but cannot be falsely acknowledged. */
export type CutEvent =
  | { type: 'event_gap'; missed_events: number }
  | {
    type: 'op_applied'
    op: OpRecord
    /** Revision after this durable operation, for gap-aware sync pulls. */
    revision?: string
    /** Revision the sender observed before this durable operation. */
    from_revision?: string
    delta?: { kind: string; count: number }
  }
  | { type: 'job_progress'; job_id: string; kind: string; display_name?: string; progress: number; message?: string; terminal?: boolean }
  | { type: 'render_done'; job_id: string; render_id: string; ok: boolean; path?: string }
  | { type: 'receipt_ready'; receipt: RenderReceipt }
  | { type: 'ui_state'; state: unknown }
  | { type: 'project_changed'; open: boolean; name?: string }
  // The export destination changed (a person's choice or an agent's
  // project.set_output_dir); `status` is what project.get_output_dir returns.
  | { type: 'output_folder_changed'; status: OutputFolderStatus }
  | { type: 'ui_command'; verb: 'ui.open' | 'ui.playhead' | 'ui.select' | 'ui.preview' | 'ui.view' | 'ui.dismiss_note' | 'ui.theme' | 'ui.keymap' | 'ui.update' | 'ui.highlight' | 'ui.focus_window' | 'preview.voiceover.playback'; args: Record<string, unknown>; request_id?: number }
  // The environment doctor's capabilities changed (startup scan, refresh,
  // or a completed system.fetch_tool) — the wizard + status-bar chip re-render.
  | { type: 'doctor_updated'; report: DoctorReport }
  | { type: 'chat_updated'; conversation_id: string; state?: string; turn_id?: string }

export type ConnectionState = 'connecting' | 'open' | 'closed'
export type UiCommandVerb = Extract<CutEvent, { type: 'ui_command' }>['verb']

export interface UiCommandResult {
  request_id: number
  verb: UiCommandVerb
  applied: boolean
  requested: Record<string, unknown>
  state: UiObservableState
  surface?: string
  selector?: string
  changed?: boolean
  keymap?: unknown
  update?: unknown
  in_front?: boolean
  attention_requested?: boolean
  focused?: boolean | null
  visible?: boolean | null
  minimized?: boolean | null
  reason?: string
  /** Exact durable identity echoed only after Preview seeks and begins playback. */
  voiceover_playback?: { request_id: string; request_fingerprint: string; bridge_epoch: number }
  error?: {
    code: 'invalid_args' | 'not_found' | 'conflict' | 'no_ui_client'
    message: string
    /** The reason in plain words (a greyed control's sentence); the server uses it as the refusal's cause. */
    cause?: string
    suggested_action?: string
  }
}

type EventListener = (ev: CutEvent) => void
type StatusListener = (s: ConnectionState) => void
type ScreenshotRequest = { type: 'screenshot_request'; request_id: number }

function recordFrom(v: unknown): Record<string, unknown> | null {
  if (v === null || typeof v !== 'object' || Array.isArray(v)) return null
  const out: Record<string, unknown> = {}
  for (const [key, value] of Object.entries(v)) out[key] = value
  return out
}

function stringField(v: Record<string, unknown>, name: string): string | undefined {
  const value = v[name]
  return typeof value === 'string' ? value : undefined
}

function numberField(v: Record<string, unknown>, name: string): number | undefined {
  const value = v[name]
  return typeof value === 'number' ? value : undefined
}

function booleanField(v: Record<string, unknown>, name: string): boolean | undefined {
  const value = v[name]
  return typeof value === 'boolean' ? value : undefined
}

function recordArrayFrom(v: unknown): Record<string, unknown>[] {
  return Array.isArray(v) ? v.map(recordFrom).filter((item) => item !== null) : []
}

/** Preserve the structured judge payload carried by receipt_ready. The former
 * decoder rebuilt only the deterministic receipt fields and silently dropped
 * `judge`, so a completed AI review disappeared until a later full resync. */
function judgeEnvelopeFrom(v: unknown): JudgeEnvelope | undefined {
  const obj = recordFrom(v)
  if (!obj) return undefined
  const out: JudgeEnvelope = {}
  const schema = stringField(obj, 'schema')
  const status = stringField(obj, 'status')
  const notRunReason = stringField(obj, 'not_run_reason')
  const reason = stringField(obj, 'reason')
  if (schema) out.schema = schema
  if (status) out.status = status
  if (notRunReason) out.not_run_reason = notRunReason
  if (reason) out.reason = reason

  const review = recordFrom(obj.review)
  const verdict = review ? stringField(review, 'verdict') : undefined
  if (review && (verdict === 'pass' || verdict === 'fail' || verdict === 'needs_review')) {
    out.review = {
      ...review,
      verdict,
      issues: recordArrayFrom(review.issues).map((issue) => ({ ...issue })),
    }
  } else if (obj.review === null) {
    out.review = null
  }
  const backend = recordFrom(obj.backend)
  if (backend) out.backend = { ...backend }
  const cli = recordFrom(obj.cli)
  if (cli) out.cli = { ...cli }
  return out
}

/** Validate enough of one repair action for status-bar consumers. Invalid
 * entries are dropped instead of turning an untrusted event into a UI crash. */
function fixActionFrom(v: unknown): FixAction | null {
  const obj = recordFrom(v)
  if (!obj) return null
  const check = stringField(obj, 'check')
  const fixVerb = stringField(obj, 'fix_verb')
  const rationale = stringField(obj, 'rationale')
  const fixArgs = recordFrom(obj.fix_args)
  const autoFixable = booleanField(obj, 'auto_fixable')
  if (!check || !fixVerb || !rationale || !fixArgs || autoFixable == null) return null
  return {
    check,
    fix_verb: fixVerb,
    fix_args: fixArgs,
    targets: recordArrayFrom(obj.targets).map((target) => ({ ...target })),
    measured: obj.measured,
    rationale,
    auto_fixable: autoFixable,
  }
}

function screenshotRequestFrom(v: unknown): ScreenshotRequest | null {
  const obj = recordFrom(v)
  if (!obj || obj.type !== 'screenshot_request') return null
  const requestId = numberField(obj, 'request_id')
  return requestId == null ? null : { type: 'screenshot_request', request_id: requestId }
}

function opEffectFrom(v: unknown): { track?: string; [k: string]: unknown } | null {
  const obj = recordFrom(v)
  if (!obj) return null
  const out: { track?: string; [k: string]: unknown } = {}
  for (const [key, value] of Object.entries(obj)) {
    if (key === 'track') {
      if (typeof value === 'string') out.track = value
    } else {
      out[key] = value
    }
  }
  return out
}

function opRecordFrom(v: unknown): OpRecord | null {
  const obj = recordFrom(v)
  const actorObj = obj ? recordFrom(obj.actor) : null
  if (!obj || !actorObj) return null
  const opId = stringField(obj, 'op_id')
  const ts = stringField(obj, 'ts')
  const verb = stringField(obj, 'verb')
  const actorKind = stringField(actorObj, 'kind')
  const actorName = stringField(actorObj, 'name')
  const actorVia = stringField(actorObj, 'via')
  const statusValue = stringField(obj, 'status')
  const status = statusValue === 'applied' || statusValue === 'rejected' ? statusValue : null
  if (!opId || !ts || !verb || !actorName || !actorVia || !status) return null
  if (actorKind !== 'agent' && actorKind !== 'human' && actorKind !== 'system') return null

  const out: OpRecord = {
    op_id: opId,
    ts,
    actor: { kind: actorKind, name: actorName, via: actorVia },
    verb,
    args: obj.args,
    status,
  }
  const rationale = stringField(obj, 'rationale')
  if (rationale) out.rationale = rationale
  const effects = Array.isArray(obj.effects) ? obj.effects.map(opEffectFrom).filter((item) => item !== null) : []
  if (effects.length > 0) out.effects = effects
  const inverseObj = recordFrom(obj.inverse)
  const inverseVerb = inverseObj ? stringField(inverseObj, 'verb') : undefined
  if (inverseObj && inverseVerb) out.inverse = { verb: inverseVerb, args: inverseObj.args }
  return out
}

function exportChecksFrom(v: unknown): ExportChecks | undefined {
  const obj = recordFrom(v)
  if (!obj) return undefined
  if (obj.schema_version !== 1 || obj.catalog_version !== 1) return undefined
  const phase = obj.phase === 'before_export' || obj.phase === 'finished_file' ? obj.phase : undefined
  const atOp = stringField(obj, 'at_op')
  if (!phase || atOp === undefined || !Array.isArray(obj.entries)) return undefined
  const renderId = stringField(obj, 'render_id')
  const entries = recordArrayFrom(obj.entries) as unknown as ExportChecks['entries']
  return {
    schema_version: 1,
    catalog_version: 1,
    phase,
    at_op: atOp,
    ...(renderId !== undefined ? { render_id: renderId } : {}),
    entries,
  }
}

export function renderReceiptFrom(v: unknown): RenderReceipt | null {
  const obj = recordFrom(v)
  if (!obj) return null
  const renderId = stringField(obj, 'render_id')
  const ts = stringField(obj, 'ts')
  const outputPath = stringField(obj, 'output_path')
  const outputHash = stringField(obj, 'output_hash')
  const durationMs = numberField(obj, 'duration_ms')
  const preset = stringField(obj, 'preset')
  const atOp = stringField(obj, 'at_op')
  const pass = booleanField(obj, 'pass')
  if (!renderId || !ts || !outputPath || !outputHash || durationMs == null || !preset || !atOp || pass == null) return null
  const judge = obj.judge === null ? null : judgeEnvelopeFrom(obj.judge)
  const fixActions = recordArrayFrom(obj.fix_actions).map(fixActionFrom).filter((action) => action !== null)
  const encode = encodeReportFrom(obj.encode)
  const outcome = checkOutcomeFrom(obj.outcome)
  const exportChecks = exportChecksFrom(obj.export_checks)
  return {
    render_id: renderId,
    ts,
    output_path: outputPath,
    output_hash: outputHash,
    duration_ms: durationMs,
    preset,
    at_op: atOp,
    checks: recordArrayFrom(obj.checks).map((check) => ({
      name: stringField(check, 'name') ?? 'check',
      pass: booleanField(check, 'pass') ?? false,
      details: check.details,
      evidence: check.evidence,
    })),
    pass,
    ...(judge !== undefined ? { judge } : {}),
    ...(fixActions.length > 0 ? { fix_actions: fixActions } : {}),
    ...(encode ? { encode } : {}),
    ...(outcome ? { outcome } : {}),
    ...(exportChecks ? { export_checks: exportChecks } : {}),
  }
}

function checkOutcomeFrom(v: unknown): ReceiptCheckOutcome | undefined {
  const obj = recordFrom(v)
  if (!obj) return undefined
  const verdict = stringField(obj, 'verdict')
  const summary = stringField(obj, 'summary')
  if (!summary || (verdict !== 'passed' && verdict !== 'problems' && verdict !== 'warnings' && verdict !== 'unmeasured')) return undefined
  const action = stringField(obj, 'action')
  const notApplicable = Array.isArray(obj.not_applicable)
    ? obj.not_applicable.filter((name): name is string => typeof name === 'string')
    : []
  return { verdict, summary, ...(action ? { action } : {}), ...(notApplicable.length ? { not_applicable: notApplicable } : {}) }
}

function encodeReportFrom(v: unknown): EncodeReport | undefined {
  const obj = recordFrom(v)
  if (!obj) return undefined
  const encoder = stringField(obj, 'encoder')
  const requested = booleanField(obj, 'hardware_requested')
  const used = booleanField(obj, 'hardware_used')
  if (!encoder || requested == null || used == null) return undefined
  const reason = stringField(obj, 'fallback_reason')
  const detail = stringField(obj, 'fallback_detail')
  const color = colorReportFrom(obj.color)
  const memoryNote = stringField(obj, 'memory_note')
  const threads = typeof obj.encoder_threads === 'number' ? obj.encoder_threads : undefined
  const pipeline = obj.pipeline === 'gpu' || obj.pipeline === 'standard' ? obj.pipeline : undefined
  const pipelineReason = stringField(obj, 'pipeline_reason')
  return {
    encoder,
    hardware_requested: requested,
    hardware_used: used,
    ...(reason ? { fallback_reason: reason } : {}),
    ...(detail ? { fallback_detail: detail } : {}),
    ...(color ? { color } : {}),
    ...(memoryNote ? { memory_note: memoryNote } : {}),
    ...(threads ? { encoder_threads: threads } : {}),
    ...(pipeline ? { pipeline } : {}),
    ...(pipelineReason ? { pipeline_reason: pipelineReason } : {}),
  }
}

function colorReportFrom(v: unknown): ColorReport | undefined {
  const obj = recordFrom(v)
  if (!obj) return undefined
  const output = stringField(obj, 'output')
  const transfer = stringField(obj, 'transfer')
  const processing = numberField(obj, 'processing_bit_depth')
  const file = numberField(obj, 'file_bit_depth')
  if (!output || processing == null || file == null) return undefined
  const sources = recordArrayFrom(obj.sources).flatMap((source) => {
    const asset = stringField(source, 'asset')
    const name = stringField(source, 'file')
    const handling = stringField(source, 'handling')
    if (!asset || !name || !handling) return []
    const srcTransfer = stringField(source, 'transfer')
    const bits = numberField(source, 'bit_depth')
    return [{ asset, file: name, handling, ...(srcTransfer ? { transfer: srcTransfer } : {}), ...(bits != null ? { bit_depth: bits } : {}) }]
  })
  const mdObj = recordFrom(obj.hdr10_metadata)
  const present = mdObj ? booleanField(mdObj, 'present_in_sources') : undefined
  const carried = mdObj ? booleanField(mdObj, 'carried') : undefined
  const masteringDisplay = mdObj ? stringField(mdObj, 'mastering_display') : undefined
  const maxCll = mdObj ? stringField(mdObj, 'max_cll') : undefined
  const hdr10Metadata = present != null && carried != null
    ? {
        present_in_sources: present,
        carried,
        ...(masteringDisplay ? { mastering_display: masteringDisplay } : {}),
        ...(maxCll ? { max_cll: maxCll } : {}),
      }
    : undefined
  const note = stringField(obj, 'note')
  return {
    output,
    ...(transfer ? { transfer } : {}),
    processing_bit_depth: processing,
    file_bit_depth: file,
    ...(hdr10Metadata ? { hdr10_metadata: hdr10Metadata } : {}),
    sources,
    ...(note ? { note } : {}),
  }
}

export function doctorReportFrom(v: unknown): DoctorReport | null {
  const obj = recordFrom(v)
  if (!obj) return null
  const schema = stringField(obj, 'schema')
  const scannedAt = stringField(obj, 'scanned_at')
  const os = stringField(obj, 'os')
  const arch = stringField(obj, 'arch')
  const appVersion = stringField(obj, 'app_version')
  const essentialOk = booleanField(obj, 'essential_ok')
  if (!schema || !scannedAt || !os || !arch || !appVersion || essentialOk == null) return null
  const fixed = recordFrom(obj.availability)
  return {
    ...(fixed ? { availability: {
      pause: booleanField(fixed, 'pause'),
      camera: booleanField(fixed, 'camera'),
      live_timer: booleanField(fixed, 'live_timer'),
      microphone_choice: booleanField(fixed, 'microphone_choice'),
      source_preview: booleanField(fixed, 'source_preview'),
      managed_motion: booleanField(fixed, 'managed_motion'),
    } } : {}),
    schema,
    scanned_at: scannedAt,
    os,
    arch,
    app_version: appVersion,
    addr: stringField(obj, 'addr'),
    cards: recordArrayFrom(obj.cards).map((card) => ({
      id: stringField(card, 'id') ?? 'unknown',
      kind: stringField(card, 'kind') ?? 'service',
      status: card.status === 'ok' || card.status === 'missing' || card.status === 'degraded' || card.status === 'unknown' ? card.status : 'unknown',
      source: card.source === 'env' || card.source === 'bundled-or-appdata' || card.source === 'path' || card.source === 'missing' ? card.source : undefined,
      version: stringField(card, 'version'),
      hint: stringField(card, 'hint'),
      details: recordFrom(card.details) ?? {},
    })),
    essential_ok: essentialOk,
  }
}

export function cutEventFrom(v: unknown): CutEvent | null {
  const obj = recordFrom(v)
  if (!obj) return null
  switch (obj.type) {
    case 'event_gap': return Number.isSafeInteger(obj.missed_events) && Number(obj.missed_events) > 0 ? { type: 'event_gap', missed_events: Number(obj.missed_events) } : null
    case 'op_applied': {
      const op = opRecordFrom(obj.op)
      if (!op) return null
      const revision = stringField(obj, 'revision')
      const fromRevision = stringField(obj, 'from_revision')
      const delta = recordFrom(obj.delta)
      const kind = delta ? stringField(delta, 'kind') : undefined
      const count = delta ? numberField(delta, 'count') : undefined
      return {
        type: 'op_applied',
        op,
        ...(revision ? { revision } : {}),
        ...(fromRevision ? { from_revision: fromRevision } : {}),
        ...(kind && count != null ? { delta: { kind, count } } : {}),
      }
    }
    case 'job_progress': {
      const jobId = stringField(obj, 'job_id')
      const kind = stringField(obj, 'kind')
      const progress = numberField(obj, 'progress')
      if (!jobId || !kind || progress == null) return null
      const message = stringField(obj, 'message')
      const displayName = stringField(obj, 'display_name')
      return {
        type: 'job_progress',
        job_id: jobId,
        kind,
        progress,
        ...(displayName ? { display_name: displayName } : {}),
        ...(message ? { message } : {}),
        ...(obj.terminal === true ? { terminal: true } : {}),
      }
    }
    case 'render_done': {
      const jobId = stringField(obj, 'job_id')
      const renderId = stringField(obj, 'render_id')
      const ok = booleanField(obj, 'ok')
      if (!jobId || !renderId || ok == null) return null
      const path = stringField(obj, 'path')
      return { type: 'render_done', job_id: jobId, render_id: renderId, ok, ...(path ? { path } : {}) }
    }
    case 'receipt_ready': {
      const receipt = renderReceiptFrom(obj.receipt)
      return receipt ? { type: 'receipt_ready', receipt } : null
    }
    case 'ui_state':
      return { type: 'ui_state', state: obj.state }
    case 'project_changed': {
      const open = booleanField(obj, 'open')
      if (open == null) return null
      const name = stringField(obj, 'name')
      return { type: 'project_changed', open, ...(name ? { name } : {}) }
    }
    case 'ui_command': {
      const verb = stringField(obj, 'verb')
      const args = recordFrom(obj.args) ?? {}
      const requestId = numberField(obj, 'request_id')
      switch (verb) {
        case 'ui.open':
        case 'ui.playhead':
        case 'ui.select':
        case 'ui.preview':
        case 'ui.view':
        case 'ui.dismiss_note':
        case 'ui.theme':
        case 'ui.keymap':
        case 'ui.update':
        case 'ui.highlight':
        case 'ui.focus_window':
        case 'preview.voiceover.playback':
          return { type: 'ui_command', verb, args, ...(requestId == null ? {} : { request_id: requestId }) }
        default:
          return null
      }
    }
    case 'output_folder_changed': {
      const status = outputFolderStatusFrom(obj.status)
      return status ? { type: 'output_folder_changed', status } : null
    }
    case 'doctor_updated': {
      const report = doctorReportFrom(obj.report)
      return report ? { type: 'doctor_updated', report } : null
    }
    case 'chat_updated': {
      const conversation_id = stringField(obj, 'conversation_id')
      if (!conversation_id) return null
      const state = stringField(obj, 'state')
      const turn_id = stringField(obj, 'turn_id')
      return {
        type: 'chat_updated',
        conversation_id,
        ...(state ? { state } : {}),
        ...(turn_id ? { turn_id } : {}),
      }
    }
    default:
      return null
  }
}

/**
 * One auto-reconnecting WS client for the whole app. Construct once in
 * App.tsx; panels subscribe/unsubscribe on mount/unmount.
 */
export class EventsClient {
  private ws: WebSocket | null = null
  private announcedSocket: WebSocket | null = null
  private listeners = new Set<EventListener>()
  private statusListeners = new Set<StatusListener>()
  private connectionState: ConnectionState = 'connecting'
  private backoffMs = 500
  private closedByUser = false
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null
  private registrationTimer: ReturnType<typeof setTimeout> | null = null
  private findingSession = false

  /** ws(s)://<host>/api/events — same origin (cutd serves us / vite proxies). */
  private url(): string {
    const proto = location.protocol === 'https:' ? 'wss:' : 'ws:'
    return `${proto}//${location.host}/api/events`
  }

  /** Open the connection (idempotent). */
  connect(): void {
    if (this.ws || this.findingSession || this.closedByUser) return
    this.emitStatus('connecting')
    if (isTauri()) {
      this.findingSession = true
      void privateEditorSession().then(session => {
        this.findingSession = false
        if (!this.closedByUser && !this.ws) this.connectWithSession(session)
      }).catch(() => {
        this.findingSession = false
        if (!this.closedByUser && !this.ws) {
          this.emitStatus('closed')
          this.scheduleReconnect()
        }
      })
      return
    }
    this.connectWithSession(null)
  }

  private connectWithSession(session: string | null): void {
    const ws = session ? new WebSocket(this.url(), 'cut-private-v1') : new WebSocket(this.url())
    this.ws = ws
    let sessionReady = session === null
    const announce = async () => {
      // Register as THE UI client immediately — ui.screenshot / ui.state /
      // ui_command relay all target sockets that announced themselves.
      // (Piggybacking on the first ui_state push raced the CONNECTING state
      // and could leave the tab unregistered → no_ui_client errors.)
      const hello = await desktopRelayHello(desktopRelayIdentity, identity => {
        if (this.ws === ws && ws.readyState === WebSocket.OPEN) {
          ws.send(JSON.stringify({ type: 'ui_hello', desktop_identity: identity }))
        }
      })
      if (this.ws !== ws || ws.readyState !== WebSocket.OPEN) return
      ws.send(JSON.stringify(hello))
      this.announcedSocket = ws
      // App's ref callback records this only once React has committed the real
      // [data-cut-app-root]. Re-send it after reconnects; the server gate is
      // one-shot, and the initial ui_hello frame keeps this inside the existing
      // registered-UI WebSocket contract.
      if (this.cutAppMounted) ws.send(JSON.stringify({ type: 'ui_mounted' }))
      // Replay the last known UI state right after announcing — a mount-time push
      // that raced this socket's CONNECTING state was dropped, leaving the server
      // with no ui_state (ui.state → no_ui_client). Sending it here closes the
      // first-state race so ui.state works on the first call.
      if (this.lastUiState) {
        ws.send(JSON.stringify({ type: 'ui_state', state: this.lastUiState }))
      }
      // UI and engine ship in one bundle; older protocol peers are unsupported.
      this.registrationTimer = setTimeout(() => {
        if (this.ws === ws) ws.close()
      }, 2000)
    }
    ws.onopen = () => {
      if (session) {
        ws.send(JSON.stringify({ type: 'session_auth', session }))
        this.registrationTimer = setTimeout(() => {
          if (this.ws === ws) ws.close()
        }, 2000)
      } else {
        return announce()
      }
    }
    ws.onmessage = (m) => {
      try {
        const ev = JSON.parse(String(m.data))
        if (!sessionReady) {
          if (ev?.type === 'session_ready') {
            sessionReady = true
            if (this.registrationTimer) clearTimeout(this.registrationTimer)
            this.registrationTimer = null
            void announce()
          } else {
            if (ev?.type === 'connection_refused') {
              reportEditorConnectionFailure(typeof ev.error?.message === 'string'
                ? ev.error.message : 'This private Cut connection could not be authenticated. Restart Cut and try again.')
            }
            ws.close()
          }
          return
        }
        if (this.ws === ws && ev?.type === 'ui_registered' && typeof ev.desktop === 'boolean') {
          if (this.registrationTimer) clearTimeout(this.registrationTimer)
          this.registrationTimer = null
          if (this.connectionState !== 'open') {
            this.backoffMs = 500
            this.emitStatus('open')
          }
          return
        }
        if (this.ws === ws && ev?.type === 'ui_state_error') {
          console.warn('Cut could not share window state:', ev.error?.message, ev.error?.cause, ev.error?.suggested_action)
          return
        }
        const screenshotReq = screenshotRequestFrom(ev)
        if (screenshotReq) {
          // Bridge round-trip, not a broadcast event — answer it here.
          this.answerScreenshot(screenshotReq)
          return
        }
        const event = cutEventFrom(ev)
        if (!event) return
        if (event.type === 'doctor_updated' && !acceptDoctorEvent(event.report)) return
        this.listeners.forEach((l) => l(event))
      } catch {
        // Non-JSON frames are ignored — the stream contract is JSON-only.
      }
    }
    ws.onclose = () => {
      if (this.ws !== ws) return
      if (this.registrationTimer) clearTimeout(this.registrationTimer)
      this.registrationTimer = null
      this.announcedSocket = null
      this.ws = null
      this.emitStatus('closed')
      this.scheduleReconnect()
    }
    ws.onerror = () => {
      // onclose follows; nothing to do here.
    }
  }

  /**
   * Answer a relayed ui.screenshot request with a picture and route notes,
   * then send screenshot_result with the correlation id.
   *
   * Reliability contract for the ui.screenshot primitive:
   * - ONE bounded retry after a short settle: the observed failure class is a
   *   transient resource-load rejection inside html-to-image (a poster/font
   *   finishing or failing mid-serialize), which a second pass typically
   *   clears. Exactly two attempts — a capture that fails twice must FAIL, not
   *   hang the verb toward its timeout.
   * - On final failure an EXPLICIT, STRUCTURED error frame is sent:
   *   {code, stage, message, attempts} — never the old String(err), which
   *   collapsed html-to-image's Event rejection into "[object Event]".
   */
  private answerScreenshot(req: { request_id: number }): void {
    void (async () => {
      try {
        const capture = await import('./capture')
        let cap: Awaited<ReturnType<typeof capture.captureApp>>
        try {
          cap = await captureWithRoute(isTauri() ? async () => { await capture.waitForNativePreview(); return desktopSnapshot() } : null, capture.captureApp, capture.verifyNativePreview)
        } catch (firstErr) {
          await new Promise((resolve) => setTimeout(resolve, 300))
          try {
            cap = await captureWithRoute(isTauri() ? async () => { await capture.waitForNativePreview(); return desktopSnapshot() } : null, capture.captureApp, capture.verifyNativePreview)
          } catch (finalErr) {
            const described = capture.describeCaptureError(finalErr)
            const first = capture.describeCaptureError(firstErr)
            this.ws?.send(
              JSON.stringify({
                type: 'screenshot_result',
                request_id: req.request_id,
                error: {
                  code: 'capture_failed',
                  stage: described.stage,
                  message: described.message,
                  attempts: 2,
                  // Both attempts reported when they failed differently —
                  // a flapping stage is itself diagnostic signal.
                  ...(first.message !== described.message ? { first_attempt: first.message } : {}),
                },
              }),
            )
            return
          }
        }
        this.ws?.send(
          JSON.stringify({
            type: 'screenshot_result',
            request_id: req.request_id,
            png_base64: cap.png_base64,
            notes: cap.notes,
            ...("preview_frame_unverified" in cap && cap.preview_frame_unverified ? { preview_frame_unverified: true } : {}),
          }),
        )
      } catch (err) {
        // Last-resort guard (send/import failure): still answer, still typed.
        this.ws?.send(
          JSON.stringify({
            type: 'screenshot_result',
            request_id: req.request_id,
            error: { code: 'capture_failed', stage: 'unknown', message: String(err), attempts: 0 },
          }),
        )
      }
    })()
  }

  /** Exponential backoff 0.5s → 8s cap. */
  private scheduleReconnect(): void {
    if (this.closedByUser || this.reconnectTimer) return
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null
      this.connect()
    }, this.backoffMs)
    this.backoffMs = Math.min(this.backoffMs * 2, 8000)
  }

  /** Permanently close (page teardown). */
  close(): void {
    this.closedByUser = true
    if (this.reconnectTimer) clearTimeout(this.reconnectTimer)
    if (this.registrationTimer) clearTimeout(this.registrationTimer)
    this.registrationTimer = null
    this.ws?.close()
    this.ws = null
  }

  /** Subscribe to events; returns the unsubscribe function. */
  subscribe(l: EventListener): () => void {
    this.listeners.add(l)
    return () => this.listeners.delete(l)
  }

  /** Same event listener API, named to avoid confusion with RxJS subscribe(). */
  onEvent(l: EventListener): () => void {
    return this.subscribe(l)
  }

  /** Subscribe to connection-state changes and immediately replay the current state. */
  onStatus(l: StatusListener): () => void {
    // Do not retain a listener that throws during its initial replay. Later
    // transition delivery deliberately keeps its existing direct propagation.
    l(this.connectionState)
    this.statusListeners.add(l)
    return () => this.statusListeners.delete(l)
  }

  /** Answer a ui_command only after App has committed and read back the
   * resulting state. This is deliberately not automatic in onmessage. */
  answerUiCommand(result: UiCommandResult): void {
    if (this.ws?.readyState !== WebSocket.OPEN) return
    this.ws.send(JSON.stringify({
      type: 'ui_command_result',
      ...result,
      ts: new Date().toISOString(),
    }))
  }

  /** Send a page refusal on this registered connection so the engine can
   * identify whether the desktop window or an ordinary page observed it. */
  reportCspViolation(violation: unknown): boolean {
    if (this.ws?.readyState !== WebSocket.OPEN || this.announcedSocket !== this.ws) return false
    this.ws.send(JSON.stringify({ type: 'csp_violation', violation }))
    return true
  }

  private emitStatus(s: ConnectionState): void {
    this.connectionState = s
    this.statusListeners.forEach((l) => l(s))
  }

  /**
   * Push this UI client's state to the server (panels open, playhead,
   * selection) — the data behind the ui.state verb. Call on every relevant
   * UI state change; cheap (one small frame).
   */
  pushUiState(state: UiObservableState): void {
    // Cache the latest desired state so a push that races the CONNECTING socket
    // (App's mount effect fires before onopen) is REPLAYED after ui_hello — else
    // the server has no ui_state and the first ui.state verb returns no_ui_client
    // until some later UI change happens to push again.
    this.lastUiState = state
    if (this.ws?.readyState === WebSocket.OPEN && this.announcedSocket === this.ws) {
      this.ws.send(JSON.stringify({ type: 'ui_state', state }))
    }
  }

  /** Record the first committed real Cut app root without blocking that paint. */
  reportCutAppMounted(): void {
    if (this.cutAppMounted) return
    this.cutAppMounted = true
    if (this.ws?.readyState === WebSocket.OPEN && this.announcedSocket === this.ws) {
      this.ws.send(JSON.stringify({ type: 'ui_mounted' }))
    }
  }

  /** The most recent ui_state pushed — replayed on (re)connect after ui_hello so
   *  the server always has this client's current view state. */
  private lastUiState: UiObservableState | null = null
  /** True only after React committed [data-cut-app-root] in this UI document. */
  private cutAppMounted = false
}

/** App-wide singleton (constructed at module load, connected by App.tsx). */
export const events = new EventsClient()
