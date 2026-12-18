import type { Asset } from '../../lib/clientModel'
import type { DoctorReport } from '../../lib/doctor'

export interface MediaReadinessProbe {
  kind?: string
  duration_ms?: number
  width?: number
  height?: number
  fps?: number
  has_audio?: boolean
  /** Set by the proxy job: how much of the source really decodes. `warning`
   *  is a plain sentence when the file is cut off or damaged. */
  decode_check?: { warning?: string }
  /** Nominal rate (ffprobe r_frame_rate) and whether it differs from the
   *  average: a variable-frame-rate clip, as phones record. */
  nominal_fps?: number
  variable_frame_rate?: boolean
}

export interface MediaReadinessAsset extends Pick<Asset, 'path' | 'portable_overlay'> {
  id: string
  film?: string
  proxy?: string
  transcript?: string
  perception?: string
  probe: MediaReadinessProbe
  offline: boolean
  changed?: boolean
  used: number
}

export type MediaCapabilityState = 'ready' | 'unavailable' | 'unknown'
export type MediaDimensionState =
  | 'changed'
  | 'ready'
  | 'partial'
  | 'pending'
  | 'unavailable'
  | 'unknown'
  | 'source-fallback'
  | 'not-needed'

export interface MediaCapabilitySummary {
  speech: MediaCapabilityState
  perception: MediaCapabilityState
  optionalServicesReady: number
  optionalServicesTotal: number
}

export interface MediaHealthDimension {
  state: MediaDimensionState
  value: string
  detail: string
}

export type MediaReadinessLevel =
  | 'missing'
  | 'changed'
  | 'large-source'
  | 'source'
  | 'proxy-ready'
  | 'ready'

export interface ReadinessBadge {
  label: string
  tone: 'bad' | 'warn' | 'good' | 'neutral'
  title: string
}

export interface AssetReadiness {
  level: MediaReadinessLevel
  label: string
  hint: string
  needsAction: boolean
  badges: ReadinessBadge[]
}

export interface MediaHealthSummary {
  total: number
  videos: number
  offline: number
  changed: number
  usedOffline: number
  sourceOnly: number
  heavySource: number
  proxyReady: number
  filmstripMissing: number
  needsAction: number
  firstOffline: string | null
  /** The tone of the health line's dot, which always agrees with its title: missing = red, source = amber (a large clip may stutter), ready = green, empty = neutral. */
  level: 'missing' | 'source' | 'ready' | 'empty'
  title: string
  hint: string
  analysis: 'ready' | 'partial' | 'incomplete' | 'unavailable' | 'unknown' | 'not-needed'
  dimensions: {
    source: MediaHealthDimension
    edit: MediaHealthDimension
    proxy: MediaHealthDimension
    speech: MediaHealthDimension
    perception: MediaHealthDimension
    services: MediaHealthDimension
  }
}

const s = (count: number) => (count === 1 ? '' : 's')

/** What an asset is, for the labels a person reads:
 *  - `footage`: video that plays from an editing proxy, or from its original file
 *    until one is made (Proxy ready / Source playback / 4K source / 8K source);
 *  - `title`: a title or shape movie Cut draws, including its packaged copy;
 *    it plays as drawn and never has a proxy;
 *  - `generated`: a clip made by a generator (`assets/generated/`); a video one
 *    plays like footage;
 *  - `image`, `audio`: stills and sound; no proxy is needed. */
export type AssetMediaKind = 'footage' | 'title' | 'generated' | 'image' | 'audio'

const DRAWN_TITLE = /[\\/]titles[\\/]title_[^\\/]+\.mov$/i
const GENERATED = /[\\/]assets[\\/]generated[\\/]/i

type MediaIdentity = Pick<Asset, 'path' | 'probe' | 'portable_overlay'>

export function assetMediaKind(asset: MediaIdentity): AssetMediaKind {
  // Packaging replaces the filename with a hash. Only the engine can identify
  // a packaged overlay, even if its probe is missing.
  if (asset.portable_overlay === true) return 'title'
  const kind = (asset.probe as MediaReadinessProbe | undefined)?.kind
  if (kind === 'image') return 'image'
  if (kind === 'audio') return 'audio'
  if (DRAWN_TITLE.test(asset.path)) return 'title'
  return GENERATED.test(asset.path) ? 'generated' : 'footage'
}

/** Cut can rebuild only its local title files. Packaged copies need relinking. */
export function canRedrawTitle(asset: MediaIdentity): boolean {
  return DRAWN_TITLE.test(asset.path) && assetMediaKind(asset) === 'title'
}

function needsRelink(asset: MediaReadinessAsset): boolean {
  return asset.offline && (asset.changed || !canRedrawTitle(asset))
}

/** Video that plays from a proxy (footage and generated clips; never a title). */
export function isVideoAsset(asset: MediaReadinessAsset): boolean {
  return (asset.probe.kind ?? 'video') === 'video' && assetMediaKind(asset) !== 'title'
}

function isHighResolution({ width = 0, height = 0 }: MediaReadinessProbe): boolean {
  return width >= 3840 || height >= 2160 || width * height >= 3840 * 2160
}

// A wide or tall frame can trigger the warning without matching a standard format.
function resolutionLabel({ width = 0, height = 0 }: MediaReadinessProbe): string {
  const long = Math.max(width, height)
  const short = Math.min(width, height)
  if (short === 4320 && (long === 7680 || long === 8192)) return '8K source'
  if (short === 2160 && (long === 3840 || long === 4096)) return '4K source'
  return 'High resolution'
}

export function isLargeSourcePlayback(asset: MediaReadinessAsset): boolean {
  if (!isVideoAsset(asset) || asset.proxy) return false
  return isHighResolution(asset.probe) || (asset.probe.fps ?? 0) >= 50
}

export function mediaCapabilitiesFromDoctor(
  doctor: DoctorReport | null | undefined,
): MediaCapabilitySummary {
  const perception = doctor?.cards.find((card) => card.id === 'perception')
  const services = doctor?.cards.filter((card) => card.kind === 'service') ?? []
  const perceptionState: MediaCapabilityState = !perception || perception.status === 'unknown'
    ? 'unknown'
    : perception.status === 'missing'
      ? 'unavailable'
      : 'ready'
  const speechState: MediaCapabilityState = !perception || perception.status === 'unknown'
    ? 'unknown'
    : perception.details.stt_ready === true || perception.details.stt_online_transcription_ready === true
      ? 'ready'
      : 'unavailable'

  return {
    speech: speechState,
    perception: perceptionState,
    optionalServicesReady: services.filter((card) => card.status === 'ok').length,
    optionalServicesTotal: services.length,
  }
}

/** The engine's warning that only part of the file can be read, if any. */
export function decodeWarning(asset: Pick<MediaReadinessAsset, 'probe'>): string | null {
  const warning = asset.probe.decode_check?.warning
  return typeof warning === 'string' && warning.trim() ? warning.trim() : null
}

/** A short neutral badge for a variable-frame-rate clip, or null. */
export function variableRateBadge(asset: Pick<MediaReadinessAsset, 'probe'>): ReadinessBadge | null {
  if (asset.probe.variable_frame_rate !== true) return null
  const avg = asset.probe.fps
  const nominal = asset.probe.nominal_fps
  const rates = avg && nominal
    ? ` (${avg.toFixed(2)} fps on average, ${Number(nominal.toFixed(2))} fps nominal)`
    : ''
  return {
    label: 'Variable frame rate',
    tone: 'neutral',
    title: `This clip has a variable frame rate${rates}, as phones record. Exports place each frame at its real time.`,
  }
}

export function assetReadiness(asset: MediaReadinessAsset): AssetReadiness {
  const base = sourceReadiness(asset)
  const vfr = asset.offline || asset.changed ? null : variableRateBadge(asset)
  const readiness = vfr ? { ...base, badges: [...base.badges, vfr] } : base
  const warning = asset.offline || asset.changed ? null : decodeWarning(asset)
  if (!warning) return readiness
  // A cut-off file still edits, but the person must know before exporting.
  return {
    ...readiness,
    hint: warning,
    needsAction: true,
    badges: [{ label: 'File cut off', tone: 'bad', title: warning }, ...readiness.badges],
  }
}

function sourceReadiness(asset: MediaReadinessAsset): AssetReadiness {
  const kind = asset.probe.kind ?? 'video'
  if (needsRelink(asset)) {
    return {
      level: 'missing', label: 'Missing source', hint: 'Relink this file before preview or export.', needsAction: true,
      badges: [{ label: 'Missing source', tone: 'bad', title: 'The original file is missing. Relink it before preview or export.' }],
    }
  }
  if (asset.changed) {
    return {
      level: 'changed', label: 'Changed',
      hint: 'This file changed on disk. Relink it or use the new file before preview or export.',
      needsAction: true,
      badges: [{ label: 'Changed', tone: 'warn', title: 'This file changed since it was added to the project.' }],
    }
  }
  if (assetMediaKind(asset) === 'title') {
    const hint = !canRedrawTitle(asset)
      ? 'A title included in this project. It needs no proxy.'
      : asset.offline
        ? 'Its picture file is missing; Cut draws it again from the title\'s settings before the next exact frame or render.'
        : 'A title Cut draws. It plays as drawn and needs no proxy; if its file goes missing, Cut draws it again.'
    return {
      level: 'ready',
      label: 'Title',
      hint,
      needsAction: false,
      badges: [{ label: 'Title', tone: 'neutral', title: hint }],
    }
  }

  if (kind === 'video' && asset.proxy) {
    return {
      level: 'proxy-ready',
      label: 'Proxy ready',
      hint: 'Smooth editing media is available. Final export still uses the original source.',
      needsAction: false,
      badges: [{ label: 'Proxy ready', tone: 'good', title: 'Smooth editing media is available for this clip.' }],
    }
  }

  if (isLargeSourcePlayback(asset)) {
    const highResolution = isHighResolution(asset.probe)
    const label = highResolution ? resolutionLabel(asset.probe) : 'High frame rate'
    const title = highResolution
      ? 'High-resolution source playback can stutter without a proxy.'
      : 'High-frame-rate source playback can stutter without a proxy.'
    return {
      level: 'large-source',
      label,
      hint: 'This clip may stutter during preview. Turn on proxies for future imports, or re-import it with proxies if playback lags.',
      needsAction: true,
      badges: [{ label, tone: 'warn', title }],
    }
  }

  if (kind === 'video') {
    return {
      level: 'source',
      label: 'Source playback',
      hint: 'This clip is using the original file for preview. Final export quality is unchanged.',
      needsAction: false,
      badges: [{ label: 'Source playback', tone: 'neutral', title: 'This clip previews from the original source file.' }],
    }
  }

  const what = kind === 'image' ? 'A still image' : kind === 'audio' ? 'Sound only' : 'This asset'
  return {
    level: 'ready',
    label: 'Ready',
    hint: `${what}: ready for editing. No proxy is needed.`,
    needsAction: false,
    badges: [{ label: 'Ready', tone: 'good', title: `${what}: ready for editing. No proxy is needed.` }],
  }
}

export function summarizeMediaReadiness(
  assets: MediaReadinessAsset[],
  capabilities: MediaCapabilitySummary = {
    speech: 'unknown',
    perception: 'unknown',
    optionalServicesReady: 0,
    optionalServicesTotal: 0,
  },
): MediaHealthSummary {
  const total = assets.length
  const videos = assets.filter(isVideoAsset)
  const offlineRows = assets.filter(needsRelink)
  const changedRows = assets.filter((asset) => asset.changed && !asset.offline)
  const availableVideos = videos.filter((asset) => !asset.offline && !asset.changed)
  const sourceOnlyRows = availableVideos.filter((asset) => !asset.proxy)
  const heavySourceRows = sourceOnlyRows.filter(isLargeSourcePlayback)
  const proxyReadyRows = availableVideos.filter((asset) => !!asset.proxy)
  const filmstripMissing = videos.filter((asset) => !asset.film).length
  const usedOffline = offlineRows.filter((asset) => asset.used > 0).length
  const needsAction = assets.filter((asset) => assetReadiness(asset).needsAction).length
  const available = total - offlineRows.length - changedRows.length
  // A title has no speech or picture to analyze: it is not counted as waiting for analysis.
  const analysisRows = assets.filter((asset) => (asset.probe.kind ?? 'video') !== 'image' && assetMediaKind(asset) !== 'title' && !asset.offline && !asset.changed)
  const speechReady = analysisRows.filter((asset) => !!asset.transcript).length
  const perceptionReady = analysisRows.filter((asset) => !!asset.perception).length
  const analysisDimension = (
    ready: number,
    capability: MediaCapabilityState,
    name: string,
  ): MediaHealthDimension => {
    const eligible = analysisRows.length
    if (eligible === 0) {
      return { state: 'not-needed', value: 'Not needed', detail: `No available audio or video needs ${name}.` }
    }
    if (ready === eligible) {
      return { state: 'ready', value: `${ready}/${eligible}`, detail: `${name} is ready for every available audio and video file.` }
    }
    if (ready > 0) {
      return { state: 'partial', value: `${ready}/${eligible}`, detail: `${name} is done for some available files.` }
    }
    if (capability === 'unavailable') {
      return { state: 'unavailable', value: 'Not installed', detail: `${name} is not installed on this computer.` }
    }
    if (capability === 'unknown') {
      return { state: 'unknown', value: 'Not checked', detail: `${name} has not been checked yet.` }
    }
    return { state: 'pending', value: 'Not done yet', detail: `${name} is ready, but nothing has been done yet.` }
  }
  const speech = analysisDimension(speechReady, capabilities.speech, 'Speech')
  const perception = analysisDimension(perceptionReady, capabilities.perception, 'Captions and transcription')
  const analysisStates = [speech.state, perception.state]
  const analysis = analysisRows.length === 0
    ? 'not-needed'
    : analysisStates.every((state) => state === 'ready')
      ? 'ready'
      : analysisStates.some((state) => state === 'partial' || state === 'ready')
        ? 'partial'
        : analysisStates.every((state) => state === 'unavailable')
          ? 'unavailable'
          : analysisStates.some((state) => state === 'pending')
            ? 'incomplete'
            : 'unknown'
  // Amber only when something needs attention. A video that simply plays from its original file needs nothing: that is "ready".
  const level = total === 0 ? 'empty' : offlineRows.length > 0 ? 'missing' : changedRows.length > 0 || heavySourceRows.length > 0 ? 'source' : 'ready'
  const title =
    total === 0
      ? 'No media imported'
      : offlineRows.length > 0 && changedRows.length > 0
        ? `${offlineRows.length + changedRows.length} sources need attention · ${offlineRows.length} missing, ${changedRows.length} changed`
      : offlineRows.length > 0
        ? `${available === 0 ? 'Editing blocked' : 'Editing limited'} · ${offlineRows.length} source${s(offlineRows.length)} missing`
        : changedRows.length > 0
          ? `${changedRows.length} source${s(changedRows.length)} changed on disk`
        : heavySourceRows.length > 0
          ? `Editing works · ${heavySourceRows.length} large clip${s(heavySourceRows.length)} may stutter`
          : 'Editing ready'
  const hint =
    total === 0
      ? 'Import media to begin editing.'
      : offlineRows.length > 0
        ? 'Relink missing files before preview or export.'
        : changedRows.length > 0
          ? 'Relink changed files or use the new file before preview or export.'
        : heavySourceRows.length > 0
          ? 'Turn on proxies for future imports, or re-import large clips with proxies if playback lags.'
          : sourceOnlyRows.length > 0
            ? 'Editing uses the original files.'
            : 'Details are below.'

  const proxyState: MediaHealthDimension = availableVideos.length === 0
    ? { state: 'not-needed', value: 'Not needed', detail: 'No video assets need editing proxies.' }
    : proxyReadyRows.length === availableVideos.length
      ? { state: 'ready', value: `${proxyReadyRows.length}/${availableVideos.length}`, detail: 'Every available video has an editing proxy.' }
      : proxyReadyRows.length > 0
        ? { state: 'partial', value: `${proxyReadyRows.length}/${availableVideos.length}`, detail: 'Some available videos use source playback.' }
        : { state: 'source-fallback', value: 'Source', detail: 'Videos remain editable from their original files.' }
  const services: MediaHealthDimension = capabilities.optionalServicesTotal === 0
    ? { state: 'unknown', value: 'Not reported', detail: 'Optional tools have not been reported yet.' }
    : capabilities.optionalServicesReady === capabilities.optionalServicesTotal
      ? { state: 'ready', value: `${capabilities.optionalServicesReady}/${capabilities.optionalServicesTotal}`, detail: 'All optional tools are ready.' }
      : capabilities.optionalServicesReady > 0
        ? { state: 'partial', value: `${capabilities.optionalServicesReady}/${capabilities.optionalServicesTotal}`, detail: 'Some optional tools are ready.' }
        : { state: 'unavailable', value: `0/${capabilities.optionalServicesTotal}`, detail: 'Optional tools are not ready; editing is unaffected.' }

  return {
    total,
    videos: videos.length,
    offline: offlineRows.length,
    changed: changedRows.length,
    usedOffline,
    sourceOnly: sourceOnlyRows.length,
    heavySource: heavySourceRows.length,
    proxyReady: proxyReadyRows.length,
    filmstripMissing,
    needsAction,
    firstOffline: offlineRows[0]?.id ?? null,
    level,
    title,
    hint,
    analysis,
    dimensions: {
      source: {
        state: changedRows.length > 0 && offlineRows.length === 0 ? 'changed' : offlineRows.length + changedRows.length === 0 ? 'ready' : available > 0 ? 'partial' : 'unavailable',
        value: `${available}/${total}`,
        detail: offlineRows.length + changedRows.length === 0 ? 'Every source file is available.' : 'Relink missing or changed source files, or use the new file, before preview or export.',
      },
      edit: {
        state: changedRows.length > 0 && offlineRows.length === 0 ? 'changed' : offlineRows.length + changedRows.length === 0 ? 'ready' : available > 0 ? 'partial' : 'unavailable',
        value: `${available}/${total}`,
        detail: offlineRows.length + changedRows.length === 0 ? 'Every asset is available for editing.' : 'Only checked source files can be previewed or exported.',
      },
      proxy: proxyState,
      speech,
      perception,
      services,
    },
  }
}
