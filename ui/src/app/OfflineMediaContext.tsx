import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react'
import { callVerb, type Project } from '../lib/client'
import {
  offlineMediaMaps,
  type MediaCheckResult,
} from '../lib/offlineMedia'
import { mediaBasename } from '../lib/mediaPath'
import { HealthRequests, hasCompleteHealth, relinkedSnapshot, rowsForProject, type HealthSnapshot } from './offlineMediaBookkeeping'
import { isTauri, pickMedia } from '../lib/tauri'
import { publishUserActionDone, publishUserActionHint, publishUserActionMessage, runUserVerb } from '../lib/userActionFeedback'

interface OfflineMediaContextValue {
  offlineAssetIds: ReadonlySet<string>
  modifiedMs: ReadonlyMap<string, number>
  checking: boolean
  healthKnown: boolean
  relinkingAssetId: string | null
  refresh: () => Promise<void>
  relinkAsset: (assetId: string) => Promise<boolean>
}

const EMPTY_IDS = new Set<string>()
const EMPTY_MODIFIED = new Map<string, number>()

export const OfflineMediaContext = createContext<OfflineMediaContextValue>({
  offlineAssetIds: EMPTY_IDS,
  modifiedMs: EMPTY_MODIFIED,
  checking: false,
  healthKnown: false,
  relinkingAssetId: null,
  refresh: async () => undefined,
  relinkAsset: async () => false,
})

export function OfflineMediaProvider({
  project,
  onProjectChanged,
  children,
}: {
  project: Project | null
  onProjectChanged: () => void | Promise<void>
  children: ReactNode
}) {
  const [snapshot, setSnapshot] = useState<HealthSnapshot>({ project: null, rows: [] })
  const [checking, setChecking] = useState(false)
  const [confirmingRelink, setConfirmingRelink] = useState(false)
  const [relinkingAssetId, setRelinkingAssetId] = useState<string | null>(null)
  const requests = useRef(new HealthRequests())
  const currentProject = useRef(project)
  currentProject.current = project
  const assetCount = Object.keys(project?.assets ?? {}).length

  const refresh = useCallback(async () => {
    const current = currentProject.current
    if (!current || Object.keys(current.assets).length === 0) {
      requests.current.invalidate()
      setSnapshot({ project: current, rows: [] })
      setChecking(false)
      return
    }
    setChecking(true)
    const result = await requests.current.check(current, () => currentProject.current, async () => {
      try {
        const response = await callVerb('media.check', {})
        if (!response.ok) return null
        return (response.result as MediaCheckResult | undefined)?.assets ?? null
      } catch { return null }
    })
    if (result.snapshot) {
      setSnapshot(result.snapshot)
      setConfirmingRelink(false)
    }
    // A later request owns the checking indicator; project changes schedule one in the effect.
    if (result.current) setChecking(false)
  }, [])

  useEffect(() => {
    void refresh()
    return () => { requests.current.invalidate() }
  }, [refresh, project, assetCount])

  const maps = useMemo(() => offlineMediaMaps(rowsForProject(snapshot, project)), [project, snapshot])
  const healthKnown = hasCompleteHealth(snapshot, project) && !(confirmingRelink && maps.offlineAssetIds.size === 0)

  const relinkAsset = useCallback(async (assetId: string) => {
    if (!project || relinkingAssetId) return false
    const asset = project.assets[assetId]
    if (!asset) return false
    if (!isTauri()) {
      publishUserActionHint('Open the desktop app to browse for the moved source file.')
      return false
    }
    let paths: string[]
    try {
      paths = await pickMedia()
    } catch {
      publishUserActionMessage('Could not open the media picker.')
      return false
    }
    if (!paths.length) return false
    setRelinkingAssetId(assetId)
    const response = await runUserVerb(
      'media.relink',
      { asset: assetId, path: paths[0], rationale: 'user: relink offline source' },
      `Could not relink ${mediaBasename(asset.path)}.`,
    )
    setRelinkingAssetId(null)
    if (!response?.ok) return false

    requests.current.invalidate()
    setConfirmingRelink(true)
    setSnapshot((current) => relinkedSnapshot(current, project, assetId))
    const warning = response.warnings?.[0]?.message
    publishUserActionDone(
      warning ? `Relinked ${mediaBasename(asset.path)}. ${warning}` : `Relinked ${mediaBasename(asset.path)}.`,
    )
    await onProjectChanged()
    await refresh()
    return true
  }, [onProjectChanged, project, refresh, relinkingAssetId])

  const value = useMemo<OfflineMediaContextValue>(() => ({
    ...maps,
    checking,
    healthKnown,
    relinkingAssetId,
    refresh,
    relinkAsset,
  }), [checking, healthKnown, maps, refresh, relinkAsset, relinkingAssetId])

  return <OfflineMediaContext.Provider value={value}>{children}</OfflineMediaContext.Provider>
}

export function useOfflineMedia(): OfflineMediaContextValue {
  return useContext(OfflineMediaContext)
}
