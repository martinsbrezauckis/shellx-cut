// panels/Assets — the imported-media tray (left sidebar "Assets" tab).
// Role: lists every asset in project.assets (each import lands here, live via
// the op_applied/job_progress project refresh in App) as a draggable card.
// Two placement paths, both one verb under the zero-local-mutation contract:
//   • DRAG a card onto the timeline → Timeline's onDrop computes the at_ms from
//     the drop x and track from drop y: plain overwrites, Alt inserts. Linked
//     picture and sound share one atomic placement and one undo step.
//   • The card's "Insert" button → edit.insert at the live playhead (ripple, so
//     downstream content shifts to keep AV sync) — the non-drag path.
// The card carries kind/duration/dimensions from the asset's probe and shows how
// many timeline clips already reference it (so re-using an asset is obvious).
// ADD-MEDIA AREA (header): "+ Import" opens the native OS picker. "Generate"
// jumps to the adjacent Generate tab (assets.generate, image/video from a prompt
// via the user's own codex/grok CLI). Both land the result here in the tray.
// Callers: panels/LeftPanel. Dependencies: lib/client (verbs + types), icons.

import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { callVerb, type Project } from '../../lib/client'
import { scopeMediaUrl } from '../../lib/mediaScope'
import { useMediaUrl } from '../../lib/MediaImage'
import { placeLinkedAV, planAssetInsertAtPlayhead } from '../../lib/placement'
import { ASSET_DRAG_DROP } from '../../lib/dnd'
import { useAssetCardDrag, type AssetCardDragItem } from '../../lib/useAssetCardDrag'
import { displayMediaPath, libraryIdFromAssetHash, mediaBasename } from '../../lib/mediaPath'
import { Availability, availabilitySentence, greyAnswer, useAvailability, useControl } from '../../lib/availability'
import { greyedPart } from '../../lib/availability/greyRules'
import { Button, IconButton, Switch, Badge } from '../../ds/controls'
import { Select, TextField } from '../../ds/inputs'
import { EmptyState, Notice, toast } from '../../ds/feedback'
import { Disclosure, List, Panel, Row } from '../../ds/containers'
import { confirmAction, pickMedia } from '../../lib/tauri'
import { getGenerateProxies, setGenerateProxies } from '../../lib/proxyPref'
import { openCutManual } from '../../lib/manual'
import { humanFailureMessage, publishUserActionFailure, TOOL_MISSING } from '../../lib/userActionFeedback'
import type { DoctorReport } from '../../lib/doctor'
import { Icon } from '../../icons'
import { OPEN_SURFACE_EVENT } from '../../ds/base'
import { useOfflineMedia } from '../../app/OfflineMediaContext'
import type { SourceNavigationState } from '../../app/useSourceNavigationController'
import { libraryMembershipBatches } from './libraryMembership'
import { importResultSentence } from './importResultSentence'
import { assetReadiness, mediaCapabilitiesFromDoctor, summarizeMediaReadiness, type MediaReadinessAsset } from './mediaReadiness'
import SourceMonitor, { type SourceMonitorAsset } from './SourceMonitor'
import AssetContextMenu, { type AssetContextMenuState } from './AssetContextMenu'
import BulkRelinkPanel from './BulkRelinkPanel'
import { useSmartBins, type SmartBinRow } from './useSmartBins'
import './assets.css'
import { Hint, HintBadge } from '../../components/Hint'

export interface AssetsProps {
  project: Project | null
  /** App-monotonic project session; invalidates project-local recovery UI. */
  projectScope: number
  doctor: DoctorReport | null
  /** Live playhead (timeline ms) — the target for the "Insert" button. */
  playheadMs: number
  /** Refresh the active sequence after cross-sequence Source Monitor navigation. */
  onProjectChanged?: () => void | Promise<void>
  onSequenceChanged?: () => void | Promise<void>
  /** Exact registered asset requested by a timeline or Source Monitor occurrence. */
  sourceNavigation?: SourceNavigationState | null
}

/** The fields we read off an asset's `probe` (media.probe result — see
 *  app/media/src/probe.rs). All optional so a half-probed asset still renders. */
interface ProbeView {
  kind?: string // "video" | "audio" | "image"
  duration_ms?: number
  width?: number
  height?: number
  fps?: number
  has_audio?: boolean
  decode_check?: { warning?: string }
  nominal_fps?: number
  variable_frame_rate?: boolean
}

interface AssetRow {
  id: string
  path: string
  film?: string
  proxy?: string
  transcript?: string
  perception?: string
  probe: ProbeView
}

/** Default image insert length (no intrinsic duration — edit.insert needs one). */
const IMAGE_DEFAULT_MS = 3000
const RECENT_WINDOW_MS = 30 * 24 * 60 * 60 * 1000
const LARGE_MIN_DIMENSION = 2160

type FilterChoice = 'all' | 'video' | 'audio' | 'image' | 'unused' | 'large' | 'missing' | 'recent' | 'attention'
/** Every old filter id stays reachable: it is carried by its entry of the one filter list. */
const FILTER_CHOICES = [
  { value: 'all', label: 'All', props: { 'data-cut-asset-kind-filter': 'all' } },
  { value: 'video', label: 'Video', props: { 'data-cut-asset-kind-filter': 'video' } },
  { value: 'audio', label: 'Audio', props: { 'data-cut-asset-kind-filter': 'audio' } },
  { value: 'image', label: 'Image', props: { 'data-cut-asset-kind-filter': 'image' } },
  { value: 'unused', label: 'Unused', title: 'Only assets not used by any timeline clip', props: { 'data-cut-asset-unused-filter': '' } },
  { value: 'large', label: '4K+', title: 'Only high-resolution clips, including 4K phone and camera footage', props: { 'data-cut-asset-resolution-filter': '' } },
  { value: 'missing', label: 'Missing', title: 'Only missing source files that need relinking', props: { 'data-cut-asset-offline-filter': '' } },
  { value: 'recent', label: 'Recent', title: 'Only files modified in the last 30 days', props: { 'data-cut-asset-recent-filter': '' } },
  { value: 'attention', label: 'Needs action', title: 'Only clips that need an action, such as relink or proxy attention', props: { 'data-cut-asset-attention-filter': '' } },
] as const

function sourceMonitorRequest(value: unknown): { asset: string; atMs: number } | null {
  if (typeof value !== 'object' || value === null) return null
  const asset = Reflect.get(value, 'asset')
  if (typeof asset !== 'string') return null
  const at = Number(Reflect.get(value, 'at_ms'))
  return { asset, atMs: Number.isFinite(at) ? Math.max(0, Math.round(at)) : 0 }
}

/** `4.2s` / `1:03` short duration for a card. */
function shortDur(ms?: number): string {
  if (!ms || ms <= 0) return '—'
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)}s`
  const m = Math.floor(ms / 60_000)
  const s = Math.round((ms % 60_000) / 1000)
  return `${m}:${String(s).padStart(2, '0')}`
}

function binCriteriaLabel(b: SmartBinRow): string {
  return [
    b.kind && b.kind,
    b.text && `name "${b.text}"`,
    b.unused === true && 'unused',
    b.unused === false && 'on timeline',
    (b.min_width || b.min_height) && '4K+',
    b.offline === true && 'missing',
    b.offline === false && 'online',
    b.modified_after_ms != null && 'recent',
    b.modified_before_ms != null && 'before date',
  ].filter(Boolean).join(' · ') || 'saved filter'
}


/** Glyph per media kind — icon-only, no external assets (theme-coloured). */
function KindIcon({ kind }: { kind?: string }) {
  if (kind === 'audio') return <Icon name="audioClip" size={18} />
  if (kind === 'image') return <Icon name="image" size={18} />
  // video (default)
  return <Icon name="video" size={18} />
}

/** Thumb geometry (px) — matches .assets__thumb in assets.css. */
const THUMB_W = 64
const THUMB_H = 36

/** HOVER-SCRUB thumbnail: video assets show a real frame sliced from the
 *  whole-asset filmstrip strip (built at import, same technique as the
 *  Timeline's "frames in the time bar"); moving the mouse across it scrubs
 *  the strip — hover-x fraction → strip position. The strip's natural size is
 *  measured once via Image() (frame count stays server-side); non-video or
 *  strip-less assets keep the kind glyph. */
function AssetThumb({ assetId, kind, film }: { assetId: string; kind?: string; film?: string }) {
  const [stripW, setStripW] = useState<number | null>(null)
  const [frac, setFrac] = useState(0.15) // resting poster position
  const resource = (film ? scopeMediaUrl(`/${film}`) : '') || null
  const url = useMediaUrl(resource) || null
  useEffect(() => {
    if (!url) return
    let alive = true
    const img = new window.Image()
    img.onload = () => {
      if (alive && img.naturalHeight > 0) setStripW(img.naturalWidth * (THUMB_H / img.naturalHeight))
    }
    img.src = url
    return () => {
      alive = false
    }
  }, [url])
  if (!url || kind !== 'video') {
    return (
      <span className={`assets__icon assets__icon--${kind ?? 'video'}`}>
        <KindIcon kind={kind} />
      </span>
    )
  }
  const x = stripW ? -frac * Math.max(0, stripW - THUMB_W) : 0
  return (
    <Hint
      className="assets__thumb"
      data-cut-asset-thumb={assetId}
      data-cut-thumb-frac={frac.toFixed(2)}
      tip="Hover to scrub through the clip"
      onMouseMove={(e) => {
        const r = e.currentTarget.getBoundingClientRect()
        setFrac(Math.min(1, Math.max(0, (e.clientX - r.left) / r.width)))
      }}
      onMouseLeave={() => setFrac(0.15)}
      style={{
        backgroundImage: `url(${url})`,
        backgroundSize: 'auto 100%',
        backgroundPosition: `${x}px 0`,
      }}
    />
  )
}

export default function Assets({ project, projectScope, doctor, playheadMs, onProjectChanged, onSequenceChanged, sourceNavigation }: AssetsProps) {
  const importAvailability = useAvailability('shell.desktop')
  // One busy state per action: `importing` is the long import job; `busy` is the asset a short add or remove runs on.
  const [importing, setImporting] = useState(false)
  const [busy, setBusy] = useState<string | null>(null)
  /** A result sentence, shown as a toast (the old grey note under the list). */
  const say = useCallback((text: string, tone: 'info' | 'success' | 'error' = 'info') => {
    toast.show({ tone, text, attrs: { text: { 'data-cut-asset-note': true } } })
  }, [])
  const [sourceMonitorId, setSourceMonitorId] = useState<string | null>(null)
  const [sourceMonitorAtMs, setSourceMonitorAtMs] = useState(0)
  const sourceMonitorOpenTimer = useRef<number | null>(null)
  const [assetMenu, setAssetMenu] = useState<AssetContextMenuState | null>(null)
  const openSourceMonitor = useCallback((assetId: string, atMs = 0) => {
    if (sourceMonitorOpenTimer.current !== null) window.clearTimeout(sourceMonitorOpenTimer.current)
    // Linux/Wayland can deliver the tail of a process-bound native click after
    // the React click handler has returned. Keep the new blocking backdrop out
    // of that input sequence; otherwise the same human click can dismiss the
    // Source Monitor immediately after opening it.
    sourceMonitorOpenTimer.current = window.setTimeout(() => {
      sourceMonitorOpenTimer.current = null
      setSourceMonitorAtMs(atMs)
      setSourceMonitorId(assetId)
    }, 120)
  }, [])
  const closeSourceMonitor = useCallback(() => {
    if (sourceMonitorOpenTimer.current !== null) {
      window.clearTimeout(sourceMonitorOpenTimer.current)
      sourceMonitorOpenTimer.current = null
    }
    setSourceMonitorId(null)
  }, [])
  useEffect(() => () => {
    if (sourceMonitorOpenTimer.current !== null) window.clearTimeout(sourceMonitorOpenTimer.current)
  }, [])
  // "Generate proxies" toggle (persisted) — off = heavy files import instantly.
  const [proxiesOn, setProxiesOn] = useState<boolean>(getGenerateProxies())
  const dropAsset = useCallback((item: AssetCardDragItem, clientX: number, clientY: number, alt: boolean, shift: boolean) => {
    document.dispatchEvent(new CustomEvent(ASSET_DRAG_DROP, {
      detail: { asset: item.asset, kind: item.kind, clientX, clientY, alt, shift },
    }))
  }, [])
  const { ghost, startPointerDrag, startMouseDrag, preventNativeDrag } = useAssetCardDrag(dropAsset)
  const {
    offlineAssetIds: offline,
    changedAssetIds: changed,
    modifiedMs,
    checking: offlineChecking,
    healthKnown,
    refresh: refreshOfflineNow,
    relinkAsset,
    acceptChangedAsset,
    relinkingAssetId,
  } = useOfflineMedia()
  const assetCount = Object.keys(project?.assets ?? {}).length

  const assetRows = useMemo<AssetRow[]>(() => (
    Object.entries(project?.assets ?? {})
      .map(([id, a]) => ({
        id,
        path: a.path,
        film: a.filmstrip,
        proxy: a.proxy,
        transcript: a.transcript,
        perception: a.perception,
        probe: (a.probe ?? {}) as ProbeView,
      }))
  ), [project])

  const sourceMonitorAsset = useMemo<SourceMonitorAsset | null>(() => {
    const row = sourceMonitorId ? assetRows.find((asset) => asset.id === sourceMonitorId) : null
    if (!row || offline.has(row.id) || changed.has(row.id) || (row.probe.kind !== 'video' && row.probe.kind !== 'audio' && row.probe.kind !== 'image')) return null
    return {
      id: row.id,
      name: mediaBasename(row.path),
      kind: row.probe.kind,
      durationMs: Math.max(0, row.probe.duration_ms ?? 0),
      hasAudio: row.probe.kind === 'video' ? row.probe.has_audio : undefined,
      proxy: row.probe.kind === 'image' ? undefined : row.proxy,
    }
  }, [assetRows, changed, offline, sourceMonitorId])

  useEffect(() => {
    const openFromSearch = (event: Event) => {
      const request = event instanceof CustomEvent ? sourceMonitorRequest(event.detail) : null
      if (!request) return
      const row = assetRows.find((asset) => asset.id === request.asset)
      if (!row || (row.probe.kind !== 'video' && row.probe.kind !== 'audio' && row.probe.kind !== 'image')) return
      if (offline.has(row.id) || changed.has(row.id)) {
        say(changed.has(row.id) ? 'This source changed on disk. Relink it or use the new file first.' : 'Relink this source first.')
        return
      }
      openSourceMonitor(row.id, request.atMs)
    }
    document.addEventListener('cut:open-source-monitor', openFromSearch)
    return () => document.removeEventListener('cut:open-source-monitor', openFromSearch)
  }, [assetRows, changed, offline, openSourceMonitor, say])

  // assetId → number of timeline clips referencing it (re-use indicator).
  const usage = useMemo(() => {
    const m = new Map<string, number>()
    for (const t of project?.tracks ?? []) {
      for (const c of t.clips ?? []) {
        const asset = (c as { asset?: string }).asset
        if (asset) m.set(asset, (m.get(asset) ?? 0) + 1)
      }
    }
    return m
  }, [project])

  // SMART BINS: saved searches over this tray (media.bin_*). The filter
  // controls below share the SAME criteria semantics as the engine's bin match
  // (kind = probe kind, text = basename substring, unused = no timeline refs,
  // 4K+ = probed dimensions, missing = fs check, recent = source mtime),
  // so "save current filter as bin" is exact, not approximate.
  const [filterText, setFilterText] = useState('')
  const [filterKind, setFilterKind] = useState<'' | 'video' | 'audio' | 'image'>('')
  const [filterUnused, setFilterUnused] = useState(false)
  const [filterLarge, setFilterLarge] = useState(false)
  const [filterOffline, setFilterOffline] = useState(false)
  const [filterRecent, setFilterRecent] = useState(false)
  const [filterNeedsAction, setFilterNeedsAction] = useState(false)
  const [libraryIds, setLibraryIds] = useState<Set<string>>(new Set())
  const [activeBin, setActiveBin] = useState<string | null>(null)
  const originDigest = project?.project_identity?.origin_path_sha256 ?? null
  const binIntentRef = useRef({ projectScope, originDigest })
  const binLiveRef = useRef(false)
  binIntentRef.current = { projectScope, originDigest }
  useEffect(() => {
    binLiveRef.current = true
    return () => { binLiveRef.current = false }
  }, [])
  const { bins, status: binStatus, reload: reloadBins, removeLocal: removeBinLocal } = useSmartBins(projectScope, originDigest, !!project)
  useEffect(() => {
    setActiveBin(null)
  }, [projectScope, originDigest])

  /** Apply a bin: copy its query into the filter controls (visible + editable). */
  const applyBin = (bin: (typeof bins)[number] | null) => {
    setActiveBin(bin?.name ?? null)
    setFilterText(bin?.text ?? '')
    setFilterKind((bin?.kind as typeof filterKind) ?? '')
    setFilterUnused(bin?.unused ?? false)
    setFilterLarge(!!bin?.min_width || !!bin?.min_height)
    setFilterOffline(bin?.offline === true)
    setFilterRecent(bin?.modified_after_ms != null || bin?.modified_before_ms != null)
    setFilterNeedsAction(false)
  }

  const saveBin = async () => {
    if (!filterText && !filterKind && !filterUnused && !filterLarge && !filterOffline && !filterRecent) return
    const name = window.prompt('Save this filter as a smart bin — name:')?.trim()
    if (!name) return
    const intent = binIntentRef.current
    const recentAfter = Date.now() - RECENT_WINDOW_MS
    const r = await callVerb('media.bin_save', {
      name,
      ...(filterKind ? { kind: filterKind } : {}),
      ...(filterText ? { text: filterText } : {}),
      ...(filterUnused ? { unused: true } : {}),
      ...(filterLarge ? { min_width: LARGE_MIN_DIMENSION, min_height: LARGE_MIN_DIMENSION } : {}),
      ...(filterOffline ? { offline: true } : {}),
      ...(filterRecent ? { modified_after_ms: recentAfter } : {}),
      rationale: 'user: save Assets filter as smart bin',
    })
    if (!binLiveRef.current || binIntentRef.current.projectScope !== intent.projectScope || binIntentRef.current.originDigest !== intent.originDigest) return
    if (r.ok) say(`Saved bin "${name}".`, 'success')
    else say('The bin could not be saved. Try again.', 'error')
    if (r.ok) {
      setActiveBin(name)
      await reloadBins()
    }
  }

  const deleteBin = async (name: string) => {
    const r = await callVerb('media.bin_delete', { name, rationale: 'user: delete smart bin' })
    if (r.ok) {
      removeBinLocal(name)
      if (activeBin === name) applyBin(null)
    }
    if (r.ok) say(`Deleted bin "${name}".`, 'success')
    else say('The bin could not be deleted. Try again.', 'error')
  }

  const readinessRows = useMemo<MediaReadinessAsset[]>(() => (
    assetRows.map((row) => ({
      ...row,
      offline: offline.has(row.id),
      changed: changed.has(row.id),
      used: usage.get(row.id) ?? 0,
    }))
  ), [assetRows, changed, offline, usage])

  const readinessById = useMemo(() => (
    new Map(readinessRows.map((row) => [row.id, assetReadiness(row)]))
  ), [readinessRows])

  const projectLibraryIds = useMemo(() => Object.values(project?.assets ?? {})
    .map((asset) => libraryIdFromAssetHash(asset.hash))
    .filter((id): id is string => !!id)
    .sort(), [project])
  const projectLibraryKey = projectLibraryIds.join('\0')

  useEffect(() => {
    if (!projectLibraryKey) {
      setLibraryIds(new Set())
      return
    }
    let alive = true
    const refresh = () => {
      const batches = libraryMembershipBatches(projectLibraryIds)
      void Promise.all(batches.map((ids) => callVerb('library.list', {
        ids,
        offset: 0,
        limit: ids.length,
      }))).then((results) => {
        if (!alive || results.some((result) => !result.ok || !result.result)) return
        setLibraryIds(new Set(results.flatMap((result) => (
          result.result?.items.map((item) => item.id) ?? []
        ))))
      }).catch(() => { /* Library availability does not block project media. */ })
    }
    refresh()
    document.addEventListener('cut:library-changed', refresh)
    return () => {
      alive = false
      document.removeEventListener('cut:library-changed', refresh)
    }
  }, [projectLibraryIds, projectLibraryKey])

  const mediaCapabilities = useMemo(() => mediaCapabilitiesFromDoctor(doctor), [doctor])
  const mediaHealth = useMemo(
    () => summarizeMediaReadiness(readinessRows, mediaCapabilities),
    [readinessRows, mediaCapabilities],
  )
  const mediaDimensions = useMemo(() => ([
    ['source', 'Source', mediaHealth.dimensions.source],
    ['edit', 'Edit', mediaHealth.dimensions.edit],
    ['proxy', 'Proxy', mediaHealth.dimensions.proxy],
    ['speech', 'Speech', mediaHealth.dimensions.speech],
    ['perception', 'Captions & transcription', mediaHealth.dimensions.perception],
    ['services', 'Optional', mediaHealth.dimensions.services],
  ] as const), [mediaHealth.dimensions])

  const firstOfflineRow = useMemo(() => (
    mediaHealth.firstOffline ? assetRows.find((row) => row.id === mediaHealth.firstOffline) ?? null : null
  ), [assetRows, mediaHealth.firstOffline])
  const firstChangedRow = useMemo(() => assetRows.find((row) => changed.has(row.id)) ?? null, [assetRows, changed])

  const activeBinMatchIds = useMemo(() => {
    const bin = activeBin ? bins.find((b) => b.name === activeBin) : null
    return bin?.matches ? new Set(bin.matches) : null
  }, [activeBin, bins])

  const items = useMemo(() => {
    const text = filterText.trim().toLowerCase()
    const recentAfter = Date.now() - RECENT_WINDOW_MS
    return assetRows
      .filter(({ id, path, probe }) => {
        if (activeBinMatchIds && !activeBinMatchIds.has(id)) return false
        if (filterKind && (probe.kind ?? null) !== filterKind) return false
        if (text && !mediaBasename(path).toLowerCase().includes(text)) return false
        if (filterUnused && (usage.get(id) ?? 0) > 0) return false
        if (filterLarge) {
          const w = probe.width ?? 0
          const h = probe.height ?? 0
          if (w < LARGE_MIN_DIMENSION || h < LARGE_MIN_DIMENSION) return false
        }
        if (filterOffline && !offline.has(id)) return false
        if (filterRecent && (modifiedMs.get(id) ?? 0) < recentAfter) return false
        if (filterNeedsAction && !readinessById.get(id)?.needsAction) return false
        return true
      })
      .sort((x, y) => x.id.localeCompare(y.id))
  }, [activeBinMatchIds, assetRows, filterText, filterKind, filterUnused, filterLarge, filterOffline, filterRecent, filterNeedsAction, modifiedMs, offline, readinessById, usage])

  const revealedAssetId = sourceNavigation?.destination === 'project' ? sourceNavigation.assetId : null

  // A reveal deliberately clears all local filters/smart-bin state: a truthful
  // exact result is more useful than leaving the registered asset hidden.
  useEffect(() => {
    if (!revealedAssetId) return
    const exists = assetRows.some((asset) => asset.id === revealedAssetId)
    if (!exists) {
      say('This source is no longer in the project.')
      return
    }
    setFilterText('')
    setFilterKind('')
    setFilterUnused(false)
    setFilterLarge(false)
    setFilterOffline(false)
    setFilterRecent(false)
    setFilterNeedsAction(false)
    setActiveBin(null)
    say('Showing the source you chose.')
  }, [assetRows, revealedAssetId, sourceNavigation?.nonce, say])

  useEffect(() => {
    if (!revealedAssetId || !items.some((asset) => asset.id === revealedAssetId)) return
    const frame = window.requestAnimationFrame(() => {
      const card = Array.from(document.querySelectorAll<HTMLElement>('[data-cut-asset-card]'))
        .find((element) => element.dataset.cutAssetCard === revealedAssetId)
      card?.scrollIntoView({ block: 'nearest', behavior: 'smooth' })
      card?.focus({ preventScroll: true })
    })
    return () => window.cancelAnimationFrame(frame)
  }, [items, revealedAssetId, sourceNavigation?.nonce])

  /** Import media INTO the project AND mirror it into the GLOBAL library, marked as a
   *  project asset (upload inside the asset bar adds to the global library and
   *  marked as a project asset"). Browse = the native OS picker — no path typing. */
  const importPaths = async (paths: string[]) => {
    const list = paths.map((p) => p.trim()).filter(Boolean)
    if (!list.length) return
    setImporting(true)
    let imported = 0
    let libraryMisses = 0
    const refused: { message?: string; suggested_action?: string }[] = []
    for (const path of list) {
      const r = await callVerb('media.import', {
        path, proxy: getGenerateProxies(), rationale: 'user import from Assets',
        expected_project_origin_sha256: project?.project_identity?.origin_path_sha256,
      })
      if (r.ok) {
        imported++
        const res = r.result as { asset_id?: string; job_id?: string }
        if (res?.asset_id) {
          // Mirror into the global library, tagged with the project name. A Library
          // failure must not roll back a successful project import, but awaiting the
          // result keeps the cross-surface badge truthful instead of racing list().
          const libraryResult = await callVerb('library.add', {
            asset: res.asset_id,
            source: 'user',
            tags: project?.name ? [project.name] : [],
          }).catch(() => null)
          const libraryId = libraryResult?.ok ? libraryResult.result?.item.id : null
          if (libraryId) {
            setLibraryIds((current) => new Set(current).add(libraryId))
          } else {
            libraryMisses++
          }
        }
      } else {
        if (r.error?.code === TOOL_MISSING) {
          publishUserActionFailure('media.import', r, 'Import failed')
          break
        }
        refused.push({ message: r.error?.message || `Could not import ${mediaBasename(path)}.`, suggested_action: r.error?.suggested_action })
      }
    }
    setImporting(false)
    const sentence = importResultSentence(imported, refused, libraryMisses)
    if (sentence) say(sentence, refused.length ? 'error' : 'success')
  }

  /** Browse for media with the native OS picker (desktop). */
  const browseImport = async () => {
    if (importAvailability.state === 'absent') {
      say(availabilitySentence('shell.desktop'))
      return
    }
    const paths = await pickMedia()
    if (paths.length) await importPaths(paths)
  }

  // Imports are not auto-placed by this panel: the person places each clip by
  // dropping it or with the Insert button. The FIRST import still becomes the
  // timeline (engine auto-place); the rest wait in the Assets tray.

  /** Add an asset to the base timeline at the playhead. Video-with-audio is
   *  placed as a linked video/audio pair so preview and export stay audible.
   *  Overlay tracks remain explicit: Alt-drag onto the timeline or drop on an
   *  existing overlay lane. */
  const insertAtPlayhead = async (assetId: string, probe: ProbeView) => {
    if (busy) return
    setBusy(assetId)
    const kind = probe.kind ?? 'video'
    const plan = planAssetInsertAtPlayhead({
      asset: assetId,
      kind,
      at_ms: Math.max(0, Math.round(playheadMs)),
      duration_ms: probe.kind === 'image' ? IMAGE_DEFAULT_MS : undefined,
    })
    const res = await placeLinkedAV({
      ...plan,
      project,
    })
    setBusy(null)
    const where = res.audioLinked ? `${res.videoTrack} + ${res.audioTrack}` : (res.videoTrack ?? res.audioTrack ?? '')
    if (res.ok) say(`Added on ${where || 'the base timeline'}.`, 'success')
    else say('The clip could not be added. Try again.', 'error')
  }

  /** Remove an asset from the project (media.remove). SAFE: if any timeline clip
   *  still uses it we don't even call the verb — we tell the user to delete those
   *  clips first (the server would refuse with the same message anyway). The
   *  SOURCE file on disk is kept; only the regenerable proxy/thumbnails go. Not
   *  undoable (re-import to restore) → a confirm gate. */
  const removeAsset = async (assetId: string, name: string, used: number) => {
    if (busy) return
    // Defence only: the Remove controls are grey while clips use the asset.
    if (used > 0) return
    if (
      !await confirmAction(
        `Remove "${name}" from this project?\n\n` +
          `Its proxy and thumbnails are deleted (regenerable). The SOURCE file on disk is kept. ` +
          `This is not undoable — re-import to restore.`,
        { title: 'Remove project asset?', okLabel: 'Remove asset', cancelLabel: 'Keep asset' },
      )
    )
      return
    setBusy(assetId)
    const r = await callVerb('media.remove', {
      asset: assetId,
      rationale: 'user: remove asset from project (Assets tray)',
      expected_project_origin_sha256: project?.project_identity?.origin_path_sha256,
    })
    setBusy(null)
    if (r.ok) say(`Removed "${name}". The source file is kept.`, 'success')
    else say(humanFailureMessage(r.error, 'The media could not be removed. Try again.'), 'error')
  }

  const hasProject = !!project
  const hasAssets = items.length > 0
  const assetMenuRow = assetMenu ? assetRows.find((asset) => asset.id === assetMenu.assetId) ?? null : null
  const assetMenuUsed = assetMenuRow ? usage.get(assetMenuRow.id) ?? 0 : 0
  // The one filter choice shows exactly one of the old toggles; applying a saved bin may combine several: the first one found is shown.
  const filterChoice: FilterChoice = filterKind || (filterUnused ? 'unused' : filterLarge ? 'large' : filterOffline ? 'missing' : filterRecent ? 'recent' : filterNeedsAction ? 'attention' : 'all')
  const chooseFilter = (value: FilterChoice) => {
    setFilterKind(value === 'video' || value === 'audio' || value === 'image' ? value : '')
    setFilterUnused(value === 'unused')
    setFilterLarge(value === 'large')
    setFilterOffline(value === 'missing')
    setFilterRecent(value === 'recent')
    setFilterNeedsAction(value === 'attention')
    setActiveBin(null)
  }
  const anyFilter = !!(filterText || filterKind || filterUnused || filterLarge || filterOffline || filterRecent)
  const clearFilters = () => {
    setFilterText(''); setFilterKind(''); setFilterUnused(false); setFilterLarge(false)
    setFilterOffline(false); setFilterRecent(false); setFilterNeedsAction(false); setActiveBin(null)
  }
  const openProjects = () => document.dispatchEvent(new CustomEvent(OPEN_SURFACE_EVENT, { detail: { id: 'projects' } }))
  const header = (
    <>
      <Switch
        label="Proxies"
        data-cut-proxy-toggle
        checked={proxiesOn}
        tooltip="Generate the editing proxy on import. Turn it off for heavy files so they import at once: editing then uses the source, final render quality is the same, and smooth playback waits for a proxy."
        onChange={(e) => {
          setProxiesOn(e.target.checked)
          setGenerateProxies(e.target.checked)
        }}
      />
      <Availability rule="shell.desktop">
        <Button
          size="sm"
          className="assets__import"
          data-cut-action="import-asset"
          busy={importing}
          tooltip="Browse for a video, audio, or image; also keep it in your Library"
          onClick={() => void browseImport()}
        >
          {importing ? 'Importing' : '+ Import'}
        </Button>
      </Availability>
      {/* Generated-media placement: Generate has its own Library-adjacent tab; this is a shortcut. */}
      <Button
        size="sm"
        className="assets__generate"
        data-cut-action="generate-asset"
        icon={<Icon name="effect" size={14} tone="brand" />}
        tooltip="Create an image or short video from a prompt with your chosen local agent"
        onClick={() => document.dispatchEvent(new CustomEvent('cut:open-generate', { detail: { tab: 'media' } }))}
      >
        Generate
      </Button>
    </>
  )
  const title = (
    <>
      Assets
      <span className="assets__count" data-cut-asset-count={items.length}>
        {items.length === assetCount
          ? `${items.length} item${items.length === 1 ? '' : 's'}`
          : `${items.length} of ${assetCount}`}
      </span>
    </>
  )

  // The thing this panel works on is missing: one sentence and the way to begin, no controls.
  const noProject = (
    <EmptyState
      data-cut-assets-no-project
      group="assets-project"
      answer={greyedPart(greyAnswer({ 'project.none': true })) ?? undefined}
      action={<Button variant="secondary" data-cut-action="assets-open-projects" onClick={openProjects}>Open Projects</Button>}
    />
  )

  return (
    <>
    <Panel
      title={hasProject ? title : 'Assets'}
      variant="flush"
      actions={hasProject ? header : undefined}
      replacement={hasProject ? undefined : noProject}
      className="assets"
      data-panel="assets"
      data-cut-panel="assets"
      bodyClassName="assets__body"
    >
      {/* The filter row and the saved bins belong to the project (a failed bin read must show with no media too). */}
      {hasProject && (
        <div className="assets__filters" data-cut-asset-filters>
          <TextField
            variant="search"
            size="sm"
            className="assets__filter-input"
            data-cut-asset-filter
            aria-label="Filter by name"
            placeholder="filter by name…"
            value={filterText}
            onChange={(e) => { setFilterText(e.target.value); setActiveBin(null) }}
            onClear={() => { setFilterText(''); setActiveBin(null) }}
            clearProps={{ 'data-cut-action': 'asset-filter-clear' } as never}
          />
          {/* ONE filter control on the search row (like the bins of the large editors); Clear filters is the way out of an empty result. */}
          <Select
            size="sm"
            fit="widest"
            className="assets__filter-choice"
            data-cut-action="asset-filter-choice"
            data-cut-asset-filter-choice
            aria-label="Show"
            value={filterChoice}
            options={FILTER_CHOICES}
            onChange={(value) => chooseFilter(value)}
          />
          {/* Save bin belongs to an active filter: it is not drawn until there is one. */}
          {anyFilter && (
            <Button size="sm" variant="quiet" data-cut-action="bin-save" tooltip="Save the current filter as a smart bin; membership stays live" onClick={() => void saveBin()}>★ save bin</Button>
          )}
          {binStatus === 'unavailable' && (
            <Notice tone="warning" form="inline" data-cut-bin-unavailable actions={<Button size="sm" data-cut-action="bin-retry" onClick={() => void reloadBins()}>Try again</Button>}>
              Smart bins could not be loaded.
            </Notice>
          )}
          {bins.length > 0 && (
            <span className="assets__bins" role="group" aria-label="Smart bins" data-cut-bins={bins.length}>
              {bins.map((b) => (
                <span key={b.name} className={`assets__bin${activeBin === b.name ? ' assets__bin--on' : ''}`} data-cut-bin={b.name} {...(activeBin === b.name ? { 'data-cut-bin-active': b.name } : {})}>
                  <Button
                    size="sm" variant="quiet" className="assets__chip"
                    pressed={activeBin === b.name}
                    data-cut-bin-open={b.name}
                    tooltip={`Smart bin — ${binCriteriaLabel(b)}`}
                    onClick={() => applyBin(activeBin === b.name ? null : b)}
                  >
                    {b.name} <span className="assets__bin-count" data-cut-bin-count={b.match_count}>{b.match_count}</span>
                  </Button>
                  {/* The delete handle belongs to the chosen bin only. */}
                  {activeBin === b.name && (
                    <IconButton size="xs" label={`Delete smart bin ${b.name}`} tooltip="Delete this smart bin (assets are untouched)" icon={<Icon name="close" size={14} />} data-cut-action="bin-delete" data-cut-bin-delete={b.name} onClick={() => void deleteBin(b.name)} />
                  )}
                </span>
              ))}
            </span>
          )}
        </div>
      )}
      {hasProject && (
        <Availability rule="shell.desktop">
          <Button
            size="sm"
            variant="quiet"
            block
            className="assets__timeline-import"
            data-cut-import-otio
            data-cut-action="import-otio"
            icon={<Icon name="import" size={14} />}
            tooltip="Import an OpenTimelineIO .otio file and preview it before replacing this timeline"
            onClick={() => document.dispatchEvent(new CustomEvent('cut:import-otio'))}
          >
            Import timeline (.otio)
          </Button>
        </Availability>
      )}
      {hasProject && assetCount > 0 && (
        <MediaHealthStrip
          mediaHealth={mediaHealth}
          mediaDimensions={mediaDimensions}
          offlineChecking={offlineChecking}
          healthKnown={healthKnown}
          firstOfflineRow={firstOfflineRow}
          firstChangedRow={firstChangedRow}
          relinkingAssetId={relinkingAssetId}
          relinkAsset={relinkAsset}
          acceptChangedAsset={acceptChangedAsset}
          refreshOfflineNow={refreshOfflineNow}
          projectScope={projectScope}
          revision={project?.project_revision ?? ''}
          onProjectChanged={onProjectChanged}
        />
      )}
      {hasProject && assetCount === 0 && (
        <Availability
          rule="shell.desktop"
          replacement={<EmptyState data-cut-import-desktop-note text="Importing files needs the desktop app." />}
        >
          <EmptyState
            data-cut-import-cta-place
            answer={greyedPart(greyAnswer({ 'project.no-media': true })) ?? undefined}
            action={<Button variant="secondary" data-cut-action="import-cta" data-cut-import-cta onClick={() => void browseImport()}>Import media</Button>}
          />
        </Availability>
      )}
      {hasProject && assetCount > 0 && !hasAssets && (
        <EmptyState
          data-cut-asset-filter-empty
          text="Nothing matches these filters."
          action={<Button data-cut-action="asset-filters-clear" onClick={clearFilters}>Clear filters</Button>}
        />
      )}
      {hasAssets && (
        <List label="Assets" className="assets__list">
          {items.map(({ id, path, film, probe }) => {
            const used = usage.get(id) ?? 0
            const libraryId = libraryIdFromAssetHash(project?.assets[id]?.hash)
            return (
              <AssetCard
                key={id}
                id={id}
                path={path}
                film={film}
                probe={probe}
                used={used}
                isOffline={offline.has(id)}
                isChanged={changed.has(id)}
                readiness={healthKnown || offline.has(id) || changed.has(id) ? readinessById.get(id) : undefined}
                inLibrary={!!libraryId && libraryIds.has(libraryId)}
                selected={id === revealedAssetId}
                importing={importing}
                busy={busy === id}
                relinking={relinkingAssetId === id}
                onPointerDown={(e) => startPointerDrag(e, { asset: id, kind: probe.kind ?? 'video', name: mediaBasename(path) })}
                onMouseDown={(e) => startMouseDrag(e, { asset: id, kind: probe.kind ?? 'video', name: mediaBasename(path) })}
                onDragStart={preventNativeDrag}
                onContextMenu={(event) => {
                  event.preventDefault()
                  if (importing) { say(availabilitySentence('operation.running')); return }
                  setAssetMenu({ x: event.clientX, y: event.clientY, assetId: id })
                }}
                onMenuButton={(rect) => {
                  if (importing) { say(availabilitySentence('operation.running')); return }
                  setAssetMenu({ x: rect.right, y: rect.bottom + 2, assetId: id })
                }}
                onOpenSource={() => openSourceMonitor(id)}
                onInsert={() => void insertAtPlayhead(id, probe)}
                onRelink={() => void relinkAsset(id)}
                onUseNew={() => acceptChangedAsset(id)}
                onRemove={() => void removeAsset(id, mediaBasename(path), used)}
              />
            )
          })}
        </List>
      )}
      {hasAssets && (
        <p className="assets__hint" data-cut-asset-hint>
          Drag to overwrite; Alt-drag to insert. Drop on an overlay lane to place on top.
        </p>
      )}
    </Panel>
    {assetMenu && (
      <AssetContextMenu
        menu={assetMenu}
        asset={assetMenuRow && {
          id: assetMenuRow.id,
          name: mediaBasename(assetMenuRow.path),
          kind: assetMenuRow.probe.kind,
          offline: offline.has(assetMenuRow.id),
          changed: changed.has(assetMenuRow.id),
          used: assetMenuUsed,
        }}
        importing={importing}
        onOpenSource={(assetId) => openSourceMonitor(assetId)}
        onAddAtPlayhead={(assetId) => {
          const asset = assetRows.find((candidate) => candidate.id === assetId)
          if (asset) void insertAtPlayhead(asset.id, asset.probe)
        }}
        onRelink={(assetId) => { void relinkAsset(assetId) }}
        onUseNew={acceptChangedAsset}
        onRemove={(assetId) => {
          const asset = assetRows.find((candidate) => candidate.id === assetId)
          if (asset) void removeAsset(asset.id, mediaBasename(asset.path), usage.get(asset.id) ?? 0)
        }}
        onClose={() => setAssetMenu(null)}
      />
    )}
    {/* floating drag ghost (portal to body so panel overflow never clips it) */}
    {ghost && createPortal(
      <div className="assets__ghost" data-cut-asset-ghost style={{ left: ghost.x + 12, top: ghost.y + 12 }}>
        <span className={`assets__icon assets__icon--${ghost.kind}`}><KindIcon kind={ghost.kind} /></span>
        <span className="assets__ghost-name">{ghost.name}</span>
      </div>,
      document.body,
    )}
    {sourceMonitorAsset && project && (
      <SourceMonitor
        key={`${sourceMonitorAsset.id}:${sourceMonitorAtMs}`}
        asset={sourceMonitorAsset}
        project={project}
        playheadMs={playheadMs}
        initialMs={sourceMonitorAtMs}
        onProjectChanged={onProjectChanged}
        onSequenceChanged={onSequenceChanged}
        onClose={closeSourceMonitor}
      />
    )}
    </>
  )
}

interface AssetCardProps {
  id: string
  path: string
  film?: string
  probe: ProbeView
  used: number
  isOffline: boolean
  isChanged: boolean
  readiness: ReturnType<typeof assetReadiness> | undefined
  inLibrary: boolean
  selected: boolean
  importing: boolean
  busy: boolean
  relinking: boolean
  onPointerDown: (e: React.PointerEvent<HTMLElement>) => void
  onMouseDown: (e: React.MouseEvent<HTMLElement>) => void
  onDragStart: (e: React.DragEvent<HTMLElement>) => void
  onContextMenu: (e: React.MouseEvent<HTMLElement>) => void
  onMenuButton: (rect: DOMRect) => void
  onOpenSource: () => void
  onInsert: () => void
  onRelink: () => void
  onUseNew: () => void
  onRemove: () => void
}

/** One asset card: a Row with its own buttons. A missing source can still be added (the timeline shows an
 * offline clip); Open in Source Monitor is not drawn for it, Relink is. */
function AssetCard(props: AssetCardProps) {
  const { id, path, film, probe, used, isOffline, isChanged, readiness, inLibrary, selected, importing, busy, relinking } = props
  const dims = probe.width && probe.height ? `${probe.width}×${probe.height}` : null
  const name = mediaBasename(path)
  const stop = (e: React.PointerEvent) => e.stopPropagation()
  const add = useControl('insert-asset', { 'operation.running': importing })
  const remove = useControl('remove-asset', { 'operation.running': importing, 'library.assets-in-use': used > 0 })
  const canOpen = (probe.kind === 'video' || probe.kind === 'audio' || probe.kind === 'image') && !isOffline
  const openSource = useControl('open-source-monitor', { 'source.changed': isChanged })
  return (
    <Row
      rowKey={id}
      role="group"
      className={`assets__card${isOffline ? ' assets__card--offline' : ''}${readiness?.needsAction ? ' assets__card--attention' : ''}`}
      data-cut-asset-card={id}
      {...(selected ? { 'data-cut-asset-selected': id } : {})}
      data-cut-asset-kind={probe.kind ?? 'video'}
      data-cut-asset-readiness={readiness?.level}
      {...(isOffline ? { 'data-cut-asset-offline': id } : {})}
      {...(isChanged ? { 'data-cut-asset-changed': id } : {})}
      {...(readiness?.needsAction ? { 'data-cut-asset-needs-action': id } : {})}
      selected={selected}
      tabIndex={selected ? -1 : undefined}
      onPointerDown={props.onPointerDown}
      onMouseDown={props.onMouseDown}
      onContextMenu={props.onContextMenu}
      onDragStart={props.onDragStart}
      tooltip={isOffline
        ? `${displayMediaPath(path)}\nThe source file is unavailable or cannot be checked. Relink it before preview or export.`
        : `${displayMediaPath(path)}\n${readiness?.hint ?? 'Drag onto the timeline, or use Add at playhead.'}\nDrag onto the timeline, or use Add at playhead.`}
      leading={isChanged ? <Icon name="warning" size={20} /> : <AssetThumb assetId={id} kind={probe.kind} film={film} />}
      primary={<Hint describe={false} className="assets__name" tip={name}>{name}</Hint>}
      secondary={(
        <span className="assets__sub">
          {isOffline && <Badge status="error" className="assets__offline">offline</Badge>}
          <span className="assets__kind">{probe.kind ?? 'video'}</span>
          <span className="assets__dot">·</span>
          <span className="assets__dur">{isChanged ? '—' : shortDur(probe.duration_ms)}</span>
          {!isChanged && dims && <><span className="assets__dot">·</span><span className="assets__dims">{dims}</span></>}
          {used > 0 && <Hint className="assets__used" tip={`${used} clip${used === 1 ? '' : 's'} on the timeline`}>on timeline ×{used}</Hint>}
          {inLibrary && <Badge className="assets__library-badge" data-cut-asset-in-library>In Library</Badge>}
          {readiness?.badges.map((badge) => (
            <HintBadge
              key={badge.label}
              status={badge.tone === 'bad' ? 'error' : badge.tone === 'warn' ? 'review' : badge.tone === 'good' ? 'success' : 'neutral'}
              data-cut-asset-readiness-badge={badge.label}
              tip={badge.title}
            >
              {badge.label}
            </HintBadge>
          ))}
        </span>
      )}
      actions={(
        <>
          {(isOffline || isChanged) && (
            <Button size="sm" data-cut-action="relink-asset" data-cut-asset-relink={id} busy={relinking} tooltip={isChanged ? 'Choose the original or a replacement file.' : 'Browse to the moved source file.'} onPointerDown={stop} onClick={props.onRelink}>Relink…</Button>
          )}
          {isChanged && <Button size="sm" variant="secondary" data-cut-action="use-new-file" data-cut-asset-use-new={id} busy={relinking} onPointerDown={stop} onClick={props.onUseNew}>Use the new file</Button>}
          {canOpen && (
            <IconButton size="sm" label={`Open ${name} in Source monitor`} tooltip="Open in Source monitor" availability={openSource} icon={<Icon name="screenPlay" size={14} />} data-cut-action="open-source-monitor" data-cut-source-monitor-open={id} onPointerDown={stop} onClick={props.onOpenSource} />
          )}
          <Button size="sm" data-cut-action="insert-asset" availability={add} busy={busy ? 'quiet' : false} tooltip="Adds the asset on the base timeline at the playhead. Drag to overwrite; Alt-drag to insert. Drop on an overlay lane to place video on top." onPointerDown={stop} onClick={props.onInsert}>Add at playhead</Button>
          <IconButton size="sm" label={`More actions for ${name}`} icon={<Icon name="moreH" size={14} />} data-cut-asset-menu-button={id} aria-haspopup="menu" onPointerDown={stop} onClick={(event) => props.onMenuButton(event.currentTarget.getBoundingClientRect())} />
          <IconButton size="sm" label={`Remove ${name} from project`} icon={<Icon name="trash" size={14} />} availability={remove} tooltip="Remove from project (deletes proxy and thumbnails; keeps the source file)" data-cut-action="remove-asset" data-cut-asset-remove={id} onPointerDown={stop} onClick={props.onRemove} />
        </>
      )}
    />
  )
}

interface MediaHealthStripProps {
  mediaHealth: ReturnType<typeof summarizeMediaReadiness>
  mediaDimensions: readonly (readonly [string, string, { state: string; value: string; detail: string }])[]
  offlineChecking: boolean
  healthKnown: boolean
  firstOfflineRow: AssetRow | null
  firstChangedRow: AssetRow | null
  relinkingAssetId: string | null
  relinkAsset: (assetId: string) => unknown
  acceptChangedAsset: (assetId: string) => void
  refreshOfflineNow: () => Promise<void>
  projectScope: number
  revision: string
  onProjectChanged?: () => void | Promise<void>
}

/** One line of summary; the six readiness tiles, the counts and the recovery sit under Details, which opens by
 * itself when a source is missing. Relink (the first missing source) is never hidden. */
function MediaHealthStrip({ mediaHealth, mediaDimensions, offlineChecking, healthKnown, firstOfflineRow, firstChangedRow, relinkingAssetId, relinkAsset, acceptChangedAsset, refreshOfflineNow, projectScope, revision, onProjectChanged }: MediaHealthStripProps) {
  const [open, setOpen] = useState(mediaHealth.offline + mediaHealth.changed > 0)
  const attentionCount = mediaHealth.offline + mediaHealth.changed
  useEffect(() => { if (attentionCount > 0) setOpen(true) }, [attentionCount])
  if (!healthKnown) return (
    <section className="assets__health" data-cut-media-health data-cut-media-health-checking={offlineChecking ? 'true' : 'false'}>
      <strong data-cut-media-health-title>{offlineChecking ? 'Checking source files' : 'Source files have not been checked'}</strong>
      {!offlineChecking && <Button size="sm" data-cut-media-health-refresh onClick={() => void refreshOfflineNow()}>Check sources</Button>}
    </section>
  )
  // One line while everything is fine; it takes room (hint, Relink) only when something needs attention.
  const attention = mediaHealth.offline > 0 || mediaHealth.needsAction > 0 || mediaHealth.heavySource > 0
  return (
    <section
      className={`assets__health assets__health--${mediaHealth.level}`}
      data-cut-media-health
      data-cut-media-health-status={mediaHealth.level}
      data-cut-media-health-offline-count={mediaHealth.offline}
      data-cut-media-health-changed-count={mediaHealth.changed}
      data-cut-media-health-checking={offlineChecking ? 'true' : 'false'}
    >
      {attention ? (
        <>
      <div className="assets__health-main">
        <span className="assets__health-dot" aria-hidden="true" />
        <div className="assets__health-copy">
          <strong data-cut-media-health-title>{mediaHealth.title}</strong>
          <span data-cut-media-health-hint>{mediaHealth.hint}</span>
        </div>
        {firstOfflineRow && (
          <Button
            size="sm"
            variant="secondary"
            data-cut-media-health-relink-first={firstOfflineRow.id}
            busy={relinkingAssetId === firstOfflineRow.id}
            tooltip="Browse to the moved source file"
            onClick={() => void relinkAsset(firstOfflineRow.id)}
          >
            Relink
          </Button>
        )}
        {firstChangedRow && <><Button size="sm" variant="secondary" data-cut-action="media-health-relink-first" data-cut-media-health-relink-changed={firstChangedRow.id} busy={relinkingAssetId === firstChangedRow.id} onClick={() => void relinkAsset(firstChangedRow.id)}>Relink…</Button>
          <Button size="sm" variant="secondary" data-cut-action="use-new-file" data-cut-media-health-use-new={firstChangedRow.id} onClick={() => acceptChangedAsset(firstChangedRow.id)}>Use the new file</Button></>}
      </div>
      <Disclosure variant="details" title="Details" open={open} onOpenChange={setOpen} data-cut-media-health-advanced-toggle containerProps={{ 'data-cut-media-health-advanced': true }}>
        <div className="assets__health-actions">
          <Button size="sm" data-cut-media-health-refresh busy={offlineChecking} tooltip="Check whether source files are still there" onClick={() => void refreshOfflineNow()}>{offlineChecking ? 'Checking' : 'Refresh'}</Button>
          <Button size="sm" variant="quiet" data-cut-media-health-manual aria-label="About media health" tooltip="Open the Media Health manual section" onClick={() => openCutManual('cut.left.media_health')}>?</Button>
        </div>
        <div className="assets__health-dimensions" role="list" aria-label="Media readiness">
          {mediaDimensions.map(([key, label, dimension]) => (
            <Hint as="div" describe={false}
              key={key}
              role="listitem"
              className={`assets__health-dimension assets__health-dimension--${dimension.state}`}
              data-cut-informational="true"
              data-cut-media-health-dimension={key}
              data-cut-media-health-dimension-state={dimension.state}
              aria-label={`${label}: ${dimension.value}. ${dimension.detail}`}
              tip={dimension.detail}
            >
              <span>{label}</span>
              <strong>{dimension.value}</strong>
            </Hint>
          ))}
        </div>
        {mediaHealth.offline > 0 && (
          <BulkRelinkPanel
            key={`${projectScope}:${revision}`}
            offlineCount={mediaHealth.offline}
            scopeKey={`${projectScope}:${revision}`}
            onProjectChanged={onProjectChanged}
            onRefresh={refreshOfflineNow}
            onReviewIndividually={(assetId) => { void relinkAsset(assetId) }}
          />
        )}
        <dl className="assets__health-counts">
          <div><dt>Assets</dt><dd>{mediaHealth.total}</dd></div>
          <div><dt>Videos</dt><dd>{mediaHealth.videos}</dd></div>
          <div><dt>Missing</dt><dd>{mediaHealth.offline}{mediaHealth.usedOffline > 0 ? ` (${mediaHealth.usedOffline} on timeline)` : ''}</dd></div>
          <div><dt>Changed</dt><dd>{mediaHealth.changed}</dd></div>
          <div><dt>Source playback</dt><dd>{mediaHealth.sourceOnly}</dd></div>
          <div><dt>Large source clips</dt><dd>{mediaHealth.heavySource}</dd></div>
          <div><dt>Proxy ready</dt><dd>{mediaHealth.proxyReady}</dd></div>
          <div><dt>Needs action</dt><dd>{mediaHealth.needsAction}</dd></div>
          <div><dt>Filmstrips pending</dt><dd>{mediaHealth.filmstripMissing}</dd></div>
          <div><dt>Analysis</dt><dd>{mediaHealth.analysis}</dd></div>
        </dl>
      </Disclosure>
        </>
      ) : (
        <Disclosure
          variant="details"
          keepMounted
          title={<span className="assets__health-line"><span className="assets__health-dot" aria-hidden="true" /><strong data-cut-media-health-title>{mediaHealth.title}</strong></span>}
          open={open}
          onOpenChange={setOpen}
          data-cut-media-health-advanced-toggle
          containerProps={{ 'data-cut-media-health-advanced': true }}
        >
          <p className="assets__health-hint"><span data-cut-media-health-hint>{mediaHealth.hint}</span></p>
        <div className="assets__health-actions">
          <Button size="sm" data-cut-media-health-refresh busy={offlineChecking} tooltip="Check whether source files are still there" onClick={() => void refreshOfflineNow()}>{offlineChecking ? 'Checking' : 'Refresh'}</Button>
          <Button size="sm" variant="quiet" data-cut-media-health-manual aria-label="About media health" tooltip="Open the Media Health manual section" onClick={() => openCutManual('cut.left.media_health')}>?</Button>
        </div>
        <div className="assets__health-dimensions" role="list" aria-label="Media readiness">
          {mediaDimensions.map(([key, label, dimension]) => (
            <Hint as="div" describe={false}
              key={key}
              role="listitem"
              className={`assets__health-dimension assets__health-dimension--${dimension.state}`}
              data-cut-informational="true"
              data-cut-media-health-dimension={key}
              data-cut-media-health-dimension-state={dimension.state}
              aria-label={`${label}: ${dimension.value}. ${dimension.detail}`}
              tip={dimension.detail}
            >
              <span>{label}</span>
              <strong>{dimension.value}</strong>
            </Hint>
          ))}
        </div>
        {mediaHealth.offline > 0 && (
          <BulkRelinkPanel
            key={`${projectScope}:${revision}`}
            offlineCount={mediaHealth.offline}
            scopeKey={`${projectScope}:${revision}`}
            onProjectChanged={onProjectChanged}
            onRefresh={refreshOfflineNow}
            onReviewIndividually={(assetId) => { void relinkAsset(assetId) }}
          />
        )}
        <dl className="assets__health-counts">
          <div><dt>Assets</dt><dd>{mediaHealth.total}</dd></div>
          <div><dt>Videos</dt><dd>{mediaHealth.videos}</dd></div>
          <div><dt>Missing</dt><dd>{mediaHealth.offline}{mediaHealth.usedOffline > 0 ? ` (${mediaHealth.usedOffline} on timeline)` : ''}</dd></div>
          <div><dt>Changed</dt><dd>{mediaHealth.changed}</dd></div>
          <div><dt>Source playback</dt><dd>{mediaHealth.sourceOnly}</dd></div>
          <div><dt>Large source clips</dt><dd>{mediaHealth.heavySource}</dd></div>
          <div><dt>Proxy ready</dt><dd>{mediaHealth.proxyReady}</dd></div>
          <div><dt>Needs action</dt><dd>{mediaHealth.needsAction}</dd></div>
          <div><dt>Filmstrips pending</dt><dd>{mediaHealth.filmstripMissing}</dd></div>
          <div><dt>Analysis</dt><dd>{mediaHealth.analysis}</dd></div>
        </dl>
      </Disclosure>
      )}
    </section>
  )
}
