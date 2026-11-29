// doctor.ts — typed client mirror of the environment doctor (system.*).
// Role: the UI's view of `system.doctor` (capability cards) + `system.fetch_tool`
// (consented download job). 1:1 with app/server/src/doctor.rs DoctorReport /
// Card and schema/verbs.json — if those change, change this in the same commit.
// The wizard, the Settings>Environment panel, and the status-bar chip ALL read
// this ONE shape (the shellX provider-model-card pattern). Callers: panels/
// Environment/*, statusbar/, App.tsx. Deps: lib/client (callVerb).

import type { RequirementsSection } from './requirementsModel'
export type { RequirementTool } from './requirementsModel'
import { callVerb } from './client'
import { errorText } from './jobFailureText'

/** Card status (mirror doctor.rs CardStatus, lowercase serde). 'unknown' is the
 *  HONEST middle state a timed-out/errored probe degrades to (readiness tri-state) — neither
 *  presence nor absence confirmed; rendered neutrally as "Couldn't verify —
 *  Re-scan", never as a confident OK/MISSING/Ready badge. */
export type CardStatus = 'ok' | 'missing' | 'degraded' | 'unknown'

/** Resolution rung for tool cards (mirror doctor.rs CardSource, kebab serde). */
export type CardSource = 'env' | 'bundled-or-appdata' | 'path' | 'missing'

/** One capability card. `details` is free-form per kind (the UI renders the
 *  fields it knows; agents read whatever they need). */
export interface DoctorCard {
  id: string
  kind: 'tool' | 'perception' | 'judge' | 'disk' | 'matte' | 'service' | string
  status: CardStatus
  source?: CardSource
  version?: string
  hint?: string
  details: Record<string, unknown>
}

/**
 * The Environment card's visible status. Judge cards intentionally require the
 * provider admission result in addition to ordinary doctor-card discovery:
 * `found` means the CLI was located, whereas `judge_ready` admits it to
 * `verify.judge`. An older or interrupted Doctor response without that explicit
 * admission field remains neutral rather than presenting an installed CLI as a
 * ready render reviewer. `details.chat` is deliberately not read here; Agent
 * Chat has its own provider-capability and session checks below.
 */
export function environmentCardStatus(card: DoctorCard): CardStatus {
  if (card.kind !== 'judge' || card.details?.judge_ready === true) return card.status
  if (card.status === 'missing' || card.status === 'unknown') return card.status
  return card.details?.judge_ready === false ? 'degraded' : 'unknown'
}

/** The full env report — cached server-side, refreshable, WS-pushed on change. */
export interface DoctorReport {
  schema: string
  scanned_at: string
  os: string
  arch: string
  app_version: string
  /** Fixed facts, no device/permission probe. Older engines omit the field. */
  availability?: {
    pause?: boolean
    camera?: boolean
    live_timer?: boolean
    microphone_choice?: boolean
    source_preview?: boolean
    managed_motion?: boolean
  }
  addr?: string
  cards: DoctorCard[]
  /** true when the ESSENTIAL deps (ffmpeg) are ok — false surfaces the wizard. */
  essential_ok: boolean
  /** What needs what (schema/requirements.json); absent from older engines. */
  requirements?: RequirementsSection
}

/** The job result shape from a completed system.fetch_tool. */
export interface FetchOutcome {
  tool: string
  installed_dir: string
  version?: string | null
  sha256: string
  source_url: string
  bytes: number
  ffmpeg_ok_after: boolean
  /** What the downloaded build cannot do, if anything (e.g. Stabilize). */
  limitation?: string | null
}

type DoctorReply = ReturnType<typeof callVerb<'system.doctor'>>
const doctorFlights: { read?: DoctorReply; scan?: DoctorReply } = {}
let latestDoctor: DoctorReport | null = null
let doctorEventRevision = 0

function isOlderDoctor(report: DoctorReport): boolean {
  if (!latestDoctor) return false
  const delta = Date.parse(report.scanned_at) - Date.parse(latestDoctor.scanned_at)
  if (delta !== 0) return delta < 0
  // Engine RFC3339 timestamps retain nanoseconds; Date.parse drops digits
  // after milliseconds. Compare the padded fractions when those times tie.
  const fraction = (stamp: string) => (stamp.match(/\.(\d+)(?:Z|[+-]\d{2}:\d{2})$/)?.[1] ?? '').padEnd(9, '0')
  return fraction(report.scanned_at) < fraction(latestDoctor.scanned_at)
}

/** Keep every setup surface on the newest scan. An accepted event also retires
 * flights started before it: a later refresh must ask the engine again, while
 * existing borrowers settle with the current report instead of the old reply. */
export function acceptDoctorEvent(report: DoctorReport): boolean {
  if (isOlderDoctor(report)) return false
  latestDoctor = report
  ++doctorEventRevision
  delete doctorFlights.read
  delete doctorFlights.scan
  return true
}

/** Ask the engine for the doctor report. The first scan on a machine with the
 * captions and perception tools installed can take many seconds, and several
 * panels ask on start-up. A browser keeps only a few connections to the engine,
 * so identical requests are shared: a read joins any scan already in flight and
 * a forced re-scan joins another re-scan, but never a plain read. */
export function callDoctor(refresh = false): DoctorReply {
  const shared = refresh ? doctorFlights.scan : doctorFlights.scan ?? doctorFlights.read
  if (shared) return shared
  const key = refresh ? 'scan' : 'read'
  const eventRevision = doctorEventRevision
  const flight: DoctorReply = callVerb('system.doctor', refresh ? { refresh: true } : {}).then((reply) => {
    if (!reply.ok) return reply
    const report = reply.result as DoctorReport | null
    if (!report || typeof report.scanned_at !== 'string' || !Array.isArray(report.cards)) return reply
    if (eventRevision === doctorEventRevision && !isOlderDoctor(report)) latestDoctor = report
    return { ...reply, result: latestDoctor ?? report }
  }).finally(() => {
    if (doctorFlights[key] === flight) delete doctorFlights[key]
  })
  doctorFlights[key] = flight
  return flight
}

/** Fetch the doctor report. `refresh` forces a re-scan (else cached read). */
export async function fetchDoctor(refresh = false): Promise<DoctorReport | null> {
  const r = await callDoctor(refresh)
  return r.ok ? (r.result as DoctorReport) : null
}

/** Read-only ShellX Motion discovery and distribution-management posture.
 *
 * A local source/PATH/npm runtime is never represented as a managed install.
 * Lifecycle actions remain unavailable until the backend admits a verified,
 * immutable manifest plus a matching platform artifact (MOTION-DIST-01). */
export interface MotionManagementStatus {
  schema: 'shellx-cut/motion-management-status@1'
  readOnly: true
  runtime: {
    status: 'discovered-unmanaged' | 'unverified' | 'not-discovered'
    engine: { name: string; version: string } | null
    cli: { name: string; version: string } | null
    platform: string | null
    provenance: {
      execution: 'source' | 'packed'
      managedDistribution: 'unmanaged'
      distributionQualification: 'unverified'
      cleanHostQualification: 'unverified'
    } | null
  }
  connector: {
    catalog: 'verified' | 'not-verified'
    descriptor: 'verified' | 'not-verified'
    capabilityId: string
    descriptorRevision: number | null
    descriptorFingerprint: string | null
    availability: string | null
    availableOnRuntime: boolean
    execution: 'unqualified' | 'not-executed'
  }
  distribution: {
    status: 'blocked'
    blocker: { id: 'MOTION-DIST-01'; message: string }
    manifest: { status: 'absent'; candidate: null; version: null }
    artifact: { platform: string; status: 'absent'; version: null }
    installed: { status: 'not-managed'; candidate: null; version: null }
    actions: Record<'install' | 'repair' | 'update' | 'remove', { available: false; prerequisite: 'MOTION-DIST-01' }>
  }
}

/** Re-run the bounded Motion discovery route. This never installs, updates,
 * repairs, removes, signs in, or executes a connector. */
export async function fetchMotionManagementStatus(): Promise<MotionManagementStatus | null> {
  const r = await callVerb('system.motion_status', {})
  return r.ok ? (r.result as MotionManagementStatus) : null
}

/** Kick a tool download. FFmpeg: only from the person's own Download choice
 *  next to its consent text, which passes their agreement. The Microsoft
 *  Visual C++ runtime has no consent argument: its Install button names
 *  Microsoft's licence beside it, and Windows asks for permission itself.
 *  Returns the job id to poll, or null on a verb-level error. */
export async function fetchTool(tool: 'ffmpeg' | 'vc-runtime'): Promise<SetupStart> {
  return setupStart(await callVerb('system.fetch_tool', tool === 'ffmpeg' ? { tool, accept_license: true } : { tool }))
}

/** A setup verb's answer: its job, or the engine's refusal in plain words
 *  (e.g. captions refusing up front without the Microsoft runtime). */
export type SetupStart = { job_id: string } | { refused: string; requirement?: string } | null

function setupStart(r: { ok: boolean; result?: unknown; error?: { message?: string; suggested_action?: string; requirement?: { id?: string } } | null }): SetupStart {
  if (r.ok) return r.result as { job_id: string }
  return r.error?.message ? { refused: errorText(r.error, ''), ...(r.error.requirement?.id ? { requirement: r.error.requirement.id } : {}) } : null
}

/** The Microsoft Visual C++ runtime card (Windows only) when it is MISSING:
 *  captions and the other Python features cannot be installed until it is. */
export function missingVcRuntime(report: DoctorReport | null): DoctorCard | null {
  const card = report?.cards.find((c) => c.id === 'vc-runtime')
  return card && card.status === 'missing' ? card : null
}

/** How to get ffmpeg + ffprobe on this machine (doctor ffmpeg card
 *  `details.setup`, mirror of cut_media::tool_setup::FfmpegSetupGuide). */
export interface FfmpegSetupGuide {
  route: 'builtin_download' | 'homebrew' | 'package_manager' | 'choose_build'
  fetch_available: boolean
  steps: string[]
  commands: { label: string; command: string }[]
  help_url: string | null
  custom_build: string
  /** The built-in download and the consent text shown before it starts. */
  download?: FfmpegDownloadOffer | null
}

/** Mirror of cut_media::tool_setup::DownloadOffer. */
export interface FfmpegDownloadOffer {
  publisher: string
  publisher_url: string
  version: string
  size_bytes: number
  size_is_exact: boolean
  license: string
  license_url: string
  source_url: string
  limitation: string | null
  consent: string
}

/** The setup guide carried by an ffmpeg/ffprobe card, or null when absent. */
export function ffmpegSetupGuide(card: DoctorCard | null | undefined): FfmpegSetupGuide | null {
  const setup = card?.details?.setup
  if (!setup || typeof setup !== 'object') return null
  const guide = setup as Partial<FfmpegSetupGuide>
  if (!Array.isArray(guide.steps) || !Array.isArray(guide.commands)) return null
  return setup as FfmpegSetupGuide
}

/** Show the step-by-step setup for a confirmed missing ffmpeg: where there is
 *  no download, or where another way exists beside it (Homebrew on a Mac).
 *  Unknown/ok cards never show it. */
export function needsManualFfmpegSetup(card: DoctorCard): boolean {
  if (card.id !== 'ffmpeg') return false
  const guide = ffmpegSetupGuide(card)
  if (guide === null) return false
  // A degraded build (e.g. the macOS download without vid.stab) keeps the
  // steps to the complete build where there are any.
  if (card.status === 'degraded') return guide.commands.length > 0 && unavailableFeatures(card).length > 0
  return card.status === 'missing' && (!guide.fetch_available || guide.commands.length > 0)
}

/** What a present-but-incomplete ffmpeg cannot do, in plain words, from the
 *  card's capability facts (only confirmed `false` values count). */
export function unavailableFeatures(card: DoctorCard): string[] {
  const d = card.details ?? {}
  const out: string[] = []
  if (d.can_stabilize === false) out.push('Stabilize')
  if (d.can_burn_captions === false) out.push('captions burned into exports')
  if (d.can_color_manage === false) out.push('color-managed export')
  return out
}

/** The download offer to show beside the Download button, if any. */
export function ffmpegDownloadOffer(card: DoctorCard): FfmpegDownloadOffer | null {
  const offer = ffmpegSetupGuide(card)?.download
  return offer && typeof offer.consent === 'string' ? offer : null
}

/** Informational advice for the runnable FFmpeg in use; never a setup gate. */
export function ffmpegVersionAdvice(card: DoctorCard): { message: string; upgrade: string } | null {
  if (card.id !== 'ffmpeg' || (card.status !== 'ok' && card.status !== 'degraded')) return null
  const advice = card.details?.version_advice as { message?: unknown; upgrade?: unknown } | null
  return advice && typeof advice.message === 'string' && typeof advice.upgrade === 'string'
    ? { message: advice.message, upgrade: advice.upgrade }
    : null
}

/** True only when the doctor has CONFIRMED ffmpeg or ffprobe is absent (either
 *  one stops import, preview and export). Unknown means the probe timed out or
 *  could not verify; do not present that as missing. */
export function isFfmpegMissing(report: DoctorReport | null | undefined): boolean {
  return !!report?.cards.some((card) => (card.id === 'ffmpeg' || card.id === 'ffprobe') && card.status === 'missing')
}

/** Provision the Python perception sidecar (system.setup_perception). Mirrors
 *  fetchTool's start-and-return-job-id shape so EnvCards polls it identically.
 *  warm_model:true pulls the model in the SAME job (first transcription warm).
 *  The job is LONG (downloads uv, a Python runtime, torch, the model — several
 *  minutes); the caller must poll without a timeout assumption. Returns the job
 *  id to poll, or null on a verb-level error. */
export async function setupPerception(): Promise<SetupStart> {
  return setupStart(await callVerb('system.setup_perception', { warm_model: true }))
}

/** Provision an AI background-removal (matte) runtime (system.setup_matte).
 *  Two tiers, lifted 1:1 from panels/Matte (the clip-contextual drawer):
 *    • 'rvm'       — the default ~14 MB RVM model (free, on-device).
 *    • 'matanyone' — the MatAnyone2 PREMIUM tier (cleaner edges + pick the
 *      subject). It is NON-COMMERCIAL (NTU S-Lab License 1.0), so the verb
 *      REQUIRES `accept_noncommercial:true` — passing it here IS the consent,
 *      mirroring the drawer's "installing accepts it" affordance.
 *  Both return a {job_id} (no path) per schema, so EnvCards polls them with the
 *  same runJob helper as ffmpeg/perception. Returns the job id, or null on a
 *  verb-level error. */
export async function setupMatte(tier: 'rvm' | 'matanyone'): Promise<SetupStart> {
  const args =
    tier === 'matanyone'
      ? { model: 'matanyone' as const, accept_noncommercial: true }
      : { model: 'rvm' as const }
  return setupStart(await callVerb('system.setup_matte', args))
}

/** The recommended STT (transcription) models the engine ships first-class
 *  (system.set_stt_model). The stack is intentionally THREE-MODEL: (1) word-level
 *  transcript editing needs tight timings, so Parakeet v3 remains the fast default;
 *  (2) smaller/weak European languages use Canary-1B-v2 plus MMS_FA forced alignment
 *  for word timestamps; (3) Whisper large-v3 remains the compatibility fallback.
 *  Any other onnx-asr/whisperx id is accepted (advanced) and downloads on first use. */
export const STT_MODELS: { id: string; label: string }[] = [
  { id: 'nemo-parakeet-tdt-0.6b-v3', label: 'Parakeet v3' },
  { id: 'nemo-canary-1b-v2', label: 'Canary-1B-v2 + MMS_FA' },
  { id: 'whisperx-large-v3', label: 'Whisper large-v3' },
]

/** The default STT model id the engine resets to (clear:true / no override). */
export const STT_DEFAULT_MODEL = 'nemo-parakeet-tdt-0.6b-v3'

/** Languages Parakeet v3 covers (NVIDIA model card — 25 European). Shown in the
 *  picker so a user knows when their language needs the Whisper tier instead. */
export const STT_V3_LANGUAGES =
  'Bulgarian, Croatian, Czech, Danish, Dutch, English, Estonian, Finnish, French, ' +
  'German, Greek, Hungarian, Italian, Latvian, Lithuanian, Maltese, Polish, ' +
  'Portuguese, Romanian, Russian, Slovak, Slovenian, Spanish, Swedish, Ukrainian'

/** Persist the chosen transcription model (system.set_stt_model). Pass null/''
 *  to RESET to the built-in default (clear:true). The choice applies to the NEXT
 *  uncached perception run. Returns ok. */
export async function setSttModel(model: string | null): Promise<boolean> {
  const r = await callVerb('system.set_stt_model', model ? { model } : { clear: true })
  return r.ok
}

// ---------------------------------------------------------------------------
// Card grouping + presentation helpers (shared by wizard + settings)
// ---------------------------------------------------------------------------

/** Human label + one-line role for a card id (UI copy lives here, not inline). */
export function cardLabel(card: DoctorCard): { title: string; role: string } {
  switch (card.id) {
    case 'ffmpeg':
      return { title: 'Video processing', role: 'Import, preview, export, and extract frames' }
    case 'ffprobe':
      return { title: 'Media inspection', role: 'Read clip duration, size, codecs, and audio tracks' }
    case 'vc-runtime':
      return { title: 'Microsoft Visual C++ runtime', role: 'Windows needs it for captions and the other local AI tools' }
    case 'perception':
      return { title: 'Captions and transcription', role: 'Word edits, captions, silence cleanup, and search' }
    case 'matte':
      return { title: 'Background removal', role: 'Cut out a subject without a green screen' }
    case 'matte_premium':
      return { title: 'Cleaner background removal', role: 'Sharper edges and click-to-pick subject selection' }
    case 'dub':
      return { title: 'AI dubbing', role: 'Re-voice translated speech as a new audio track' }
    case 'diarize':
      return { title: 'Speaker labels', role: 'Mark who speaks when in a transcript' }
    case 'disk':
      return { title: 'Download space', role: 'Room for optional tools, models, and cached media' }
    case 'gpu-encode':
      return { title: 'Faster exports', role: 'Use GPU encoding when this machine supports it' }
    default:
      if (card.id.startsWith('judge.')) {
        const prov = card.id.slice('judge.'.length)
        const legacy = card.details?.legacy === true
        return {
          title: `Assistant: ${prov}${legacy ? ' (legacy)' : ''}`,
          role: 'Chat edits and visual review through your own subscription (no API key)',
        }
      }
      return { title: card.id, role: '' }
  }
}

/** readiness tri-state: should the first-run wizard AUTO-POP? ONLY when an essential tool is
 *  CONFIRMED missing (the ffmpeg card status is exactly 'missing') — NEVER on an
 *  UNVERIFIED ('unknown') probe-timeout, which must not nag the user with a "one
 *  essential tool is missing" modal that sticks until a manual re-scan. Kept
 *  DECOUPLED from `essential_ok` (the broader "can we edit at all" gate) so a
 *  future change there can't silently re-introduce auto-popping on a slow probe.
 *  The server already keeps `essential_ok` TRUE on an unverified ffmpeg, so this
 *  is belt-and-suspenders that also documents the precise auto-pop condition. */
export function shouldAutoPopWizard(report: DoctorReport | null): boolean {
  return isFfmpegMissing(report)
}

/** Does this card have a one-click fix action in the UI? The ffmpeg and ffprobe
 *  cards share system.fetch_tool, and only where the engine reports a
 *  built-in download (Windows/Linux x86_64 and Apple silicon). Other platforms
 *  use the Doctor-provided install guidance, so we never render a dead button.
 *  Readiness tri-state: only on a CONFIRMED missing/degraded card — NOT on
 *  'unknown'. A download that itself lacks a feature (the macOS build has no
 *  vid.stab) is offered only when ffmpeg is missing: it cannot fix a degraded
 *  build. */
export function hasFetchAction(card: DoctorCard, os: string, arch: string): boolean {
  // Microsoft's runtime: the engine says when its own download applies.
  if (card.id === 'vc-runtime') return card.status === 'missing' && card.details?.fetch_available === true
  if (card.id !== 'ffmpeg' && card.id !== 'ffprobe') return false
  if (card.id === 'ffmpeg' && card.details?.download_would_not_change_selection === true) return false
  if (ffmpegVersionAdvice(card)) {
    return (os === 'windows' || os === 'linux') && arch === 'x86_64'
      && (ffmpegSetupGuide(card)?.fetch_available ?? true)
  }
  if (card.status !== 'missing' && (card.id !== 'ffmpeg' || card.status !== 'degraded')) return false
  // The engine says where its download exists; older reports fall back to the
  // platform pair the registry has always served.
  const guide = ffmpegSetupGuide(card)
  if (guide) {
    if (!guide.fetch_available) return false
    return card.status === 'missing' || !guide.download?.limitation
  }
  return (os === 'windows' || os === 'linux') && arch === 'x86_64'
}

/** Does this card have the "Install captions" action? The perception card maps
 *  to system.setup_perception when it is missing OR degraded (e.g. a partial
 *  venv). NOT on 'unknown' (readiness tri-state: don't push setup off an unverified probe).
 *  Everything else is informational. */
export function hasSetupAction(card: DoctorCard): boolean {
  return (
    card.kind === 'perception' &&
    card.id === 'perception' &&
    (card.status === 'missing' || card.status === 'degraded')
  )
}

export type PremiumMatteAvailability = 'missing' | 'ready' | 'hardware-unavailable' | 'unverified' | 'unavailable'

/** Present the actual Premium card without treating every unavailable rung as absent. */
export function premiumMatteAvailability(card: Pick<DoctorCard, 'status' | 'details'> | null | undefined): PremiumMatteAvailability {
  if (!card) return 'unverified'
  if (card.details?.installed !== true && card.details?.setup_supported === false) return 'hardware-unavailable'
  if (card.status === 'ok') return 'ready'
  if (card.status === 'missing') return 'missing'
  if (card.status === 'unknown') return 'unverified'
  if (card.status === 'degraded' && card.details?.installed === true && card.details?.cuda_available === false) {
    return 'hardware-unavailable'
  }
  return 'unavailable'
}

/** Premium installs only when confirmed missing; base RVM keeps its repair route. */
export function hasMatteSetupAction(card: DoctorCard): boolean {
  if (card.kind !== 'matte') return false
  if (card.id === 'matte_premium') return premiumMatteAvailability(card) === 'missing'
  return card.id === 'matte' && (card.status === 'missing' || card.status === 'degraded')
}

// ---------------------------------------------------------------------------
// Chat-agent state — the agent.chat multi-agent selection dropdown
// ---------------------------------------------------------------------------

/** The coding-agent CLIs that Doctor reports for `agent.chat`. */
export const CHAT_AGENTS = ['claude', 'codex', 'grok', 'antigravity'] as const
export type ChatAgentName = (typeof CHAT_AGENTS)[number]

/** Per-agent chat readiness, folded onto the `judge.<provider>` card by the
 *  backend as `details.chat` (doctor.rs `chat_agent_block`). Drives the
 *  AgentChat selector's 4-LEVEL badge: ABSENT (`!installed` → "install") → DISABLED (`!wired`) →
 *  PRESENT-but-UNAUTH (`authenticated !== 'yes'` → "needs login") → READY.
 *  `authenticated` is BEST-EFFORT: 'yes' = a confirmed session, 'no' = no
 *  credentials, 'unknown' = a creds FILE exists but its session can't be
 *  verified headlessly — deliberately NOT counted as ready, so the dropdown
 *  never shows a false green. `posture` truthfully reports each provider's
 *  launch boundary. */
export interface ChatAgentState {
  installed: boolean
  resolved: string | null
  wired: boolean
  authenticated: 'yes' | 'no' | 'unknown'
  auth_detail: string
  /** The resolved executable successfully advertised every required Agent Chat
   * capability flag. Provider version text is informational only. */
  capability_verified: boolean
  ready: boolean
  posture: string | null
}

/** One row for the agent-selection dropdown: the agent name + its chat state.
 *  Null means the doctor has not established this provider's state. */
export interface ChatAgentOption {
  name: ChatAgentName
  state: ChatAgentState | null
}

/** Extract the chat agents from a doctor report, in
 *  preference order, reading each `judge.<provider>` card's `details.chat`.
 *  Populates the AgentChat selector. A report missing a card or its chat block
 *  yields `state:null` (the agent remains unverified). */
export function chatAgentsFrom(report: DoctorReport | null): ChatAgentOption[] {
  return CHAT_AGENTS.map((name) => {
    const card = report?.cards.find((c) => c.id === `judge.${name}`)
    const chat = card?.details?.chat
    const state =
      chat && typeof chat === 'object' ? (chat as unknown as ChatAgentState) : null
    return { name, state }
  })
}

/** The readiness badge for one agent (drives both the dropdown rows and the
 *  selector trigger). `kind` keys the colour class; `label` is the chip text;
 *  `hint` is the remediation copy (a login command / install note, '' for
 *  ready). Mirrors the containment state returned by system.doctor. */
export interface ChatAgentBadge {
  kind: 'ready' | 'login' | 'install' | 'disabled' | 'unknown'
  label: string
  hint: string
}

export function chatAgentBadge(name: ChatAgentName, state: ChatAgentState | null, loading = false): ChatAgentBadge {
  if (!state) {
    return loading
      ? { kind: 'unknown', label: 'Checking', hint: `Checking ${name} availability` }
      : { kind: 'unknown', label: 'Unverified', hint: `Could not verify ${name}; reopen to check again` }
  }
  if (!state.installed) {
    return { kind: 'install', label: 'Install', hint: `${name} is not installed on this machine` }
  }
  if (!state.wired || !state.capability_verified) {
    return {
      kind: 'disabled',
      label: 'Disabled',
      hint: `${name} cannot enforce Cut's native-tool denial contract`,
    }
  }
  // PRESENT. Only surface "Needs login" when the session is CONFIRMED absent
  // ('no'). When it can't be verified ('unknown' — e.g. grok has NO safe
  // non-interactive status check, and its creds file persists across token
  // expiry), show the CLI as AVAILABLE: blocking a working agent behind a false
  // "needs login" is worse than letting the CLI's own auth prompt fire on first
  // call, which is exactly what happens during a first-run scan.
  if (state.authenticated === 'no') {
    const login = name === 'antigravity' ? 'agy' : `${name} login`
    return { kind: 'login', label: 'Needs login', hint: `run \`${login}\`` }
  }
  // 'yes' = confirmed session → Ready; 'unknown' = present but unverifiable →
  // Available (the CLI signs in on first call if the session has lapsed).
  return state.authenticated === 'yes'
    ? { kind: 'ready', label: 'Ready', hint: '' }
    : { kind: 'ready', label: 'Available', hint: 'signs in on first call if needed' }
}

/** Display the backend's launch posture. Disabled providers are warning-styled
 *  because selecting them cannot launch an edit. */
export function chatAgentPosture(state: ChatAgentState | null): { text: string; warn: boolean } | null {
  if (!state?.posture) return null
  const warn = state.posture.startsWith('disabled:')
  return { text: warn ? `⚠ ${state.posture}` : state.posture, warn }
}

/** Group order for the settings/wizard render (tools, perception, background
 *  removal, then the optional AI services, judges, disk) — stable, scannable.
 *  The `matte` bucket (kind:'matte' → the RVM + MatAnyone2 cards) was previously
 *  DROPPED: the hub never surfaced background-removal install, so it lived only
 *  in the clip-contextual Matte drawer. Now it has an always-on home here too.
 *  The `services` bucket (kind:'service' → dub/diarize) is OPTIONAL + often
 *  REMOTE — rendered with the neutral Unknown styling ("not reachable" ≠ a red
 *  error), no install action (configured via the endpoint env var, not a verb). */
export function groupCards(cards: DoctorCard[]): {
  tools: DoctorCard[]
  perception: DoctorCard[]
  matte: DoctorCard[]
  services: DoctorCard[]
  judges: DoctorCard[]
  disk: DoctorCard[]
} {
  return {
    tools: cards.filter((c) => c.kind === 'tool'),
    perception: cards.filter((c) => c.kind === 'perception'),
    matte: cards.filter((c) => c.kind === 'matte'),
    services: cards.filter((c) => c.kind === 'service'),
    judges: cards.filter((c) => c.kind === 'judge'),
    disk: cards.filter((c) => c.kind === 'disk'),
  }
}

// ---------------------------------------------------------------------------
// Env health severity — shared by the status-bar chip + the topbar Setup dot
// ---------------------------------------------------------------------------

/** Env health SEVERITY rung (no UI copy — just the verdict). 'unknown' while the
 *  first doctor scan is still in flight. */
export type EnvHealthLevel = 'unknown' | 'ok' | 'degraded' | 'missing'

/** Collapse the doctor report to one health rung, missing-essential first:
 *  missing ESSENTIAL dep (ffmpeg → red) > any degraded REQUIRED card (amber) > ok (green);
 *  optional extras (see isOptionalCard) never count.
 *  The single source of truth for BOTH the status-bar env chip and the topbar
 *  Setup button's nudge dot, so the two can never disagree. */
export function envHealthLevel(doctor: DoctorReport | null): EnvHealthLevel {
  if (!doctor) return 'unknown'
  if (!doctor.essential_ok) return 'missing'
  // A DEGRADED card OR an UNVERIFIED one (readiness tri-state: a probe that timed out) both
  // warrant the amber "needs a look" nudge — neither is a confident failure, but
  // both ask the user to re-scan / act. essential_ok already stays TRUE on an
  // unverified ffmpeg, so a slow probe never shows red (missing) here.
  // EXCEPTION: OPTIONAL remote services (kind:'service' → dub/diarize) are
  // normally ABSENT on a plain editing box, so their Unknown ("not reachable") is
  // the EXPECTED state — it must NOT paint the global env chip / Setup dot amber
  // for everyone who never runs them. They surface their own neutral OPTIONAL
  // chip inside the Environment panel instead; the global nudge stays green.
  if (doctor.cards.some((c) => !isOptionalCard(c) && (c.status === 'degraded' || c.status === 'unknown'))) {
    return 'degraded'
  }
  return 'ok'
}

/**
 * Cards for OPTIONAL extras: the remote services (dub, diarize), the render
 * judges (a coding-agent CLI that may be installed but not signed in), the
 * background-removal tools and the GPU encoder. Core editing, export and
 * captions work without them, so an optional card that is not ready must not
 * paint the global "Setup needs attention" chip or the Setup dot. The required
 * set is what is left: FFmpeg and FFprobe, the captions runtime and the disk.
 */
export function isOptionalCard(card: { id: string; kind: string }): boolean {
  return card.kind === 'service' || card.kind === 'judge' || card.kind === 'matte' || card.id === 'gpu-encode'
}

/** The optional extras that are not ready, for a quiet "available" note (never a warning). */
export function optionalExtrasNote(doctor: DoctorReport | null): string | null {
  if (!doctor) return null
  const open = doctor.cards.filter((card) => isOptionalCard(card) && card.status !== 'ok')
  return open.length ? `Optional extras you can set up: ${open.map((card) => card.id).join(', ')}.` : null
}

/** Explain the existing download and the control that can change the choice. */
export function ffmpegInstalledDownloadHint(card: DoctorCard): string {
  const reason = (card.details?.selection as { reason?: unknown } | undefined)?.reason
  if (reason === 'environment') return 'Cut’s download is already installed. Remove the SHELLX_CUT_FFMPEG setting to allow another choice.'
  if (reason === 'chosen') return 'Cut’s download is already installed. Under Faster exports, use automatic, then choose a suitable video tool.'
  return 'Cut’s download is already installed. Under Faster exports, choose a suitable video tool.'
}
