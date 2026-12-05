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
import { activeMediaScope } from '../lib/mediaScope'
import {
  offlineMediaMaps,
  type MediaCheckResult,
} from '../lib/offlineMedia'
import { mediaBasename } from '../lib/mediaPath'
import { HealthRequests, changedApprovalStillCurrent, hasCompleteHealth, relinkedSnapshot, relinkReplyBelongsToCurrentProject, rowsForProject, type ChangedApproval, type HealthSnapshot } from './offlineMediaBookkeeping'
import { isTauri, pickMedia } from '../lib/tauri'
import { publishUserActionDone, publishUserActionHint, publishUserActionMessage, runUserVerb } from '../lib/userActionFeedback'
import { Dialog } from '../ds/overlays'
import { Button } from '../ds/controls'

interface OfflineMediaContextValue {
  offlineAssetIds: ReadonlySet<string>
  changedAssetIds: ReadonlySet<string>
  changedCauseByAsset: Readonly<Record<string, { cause?: string; suggested_action?: string }>>
  modifiedMs: ReadonlyMap<string, number>
  checking: boolean
  healthKnown: boolean
  relinkingAssetId: string | null
  refresh: () => Promise<void>
  relinkAsset: (assetId: string) => Promise<boolean>
  acceptChangedAsset: (assetId: string) => void
}

const EMPTY_IDS = new Set<string>()
const EMPTY_MODIFIED = new Map<string, number>()

export const OfflineMediaContext = createContext<OfflineMediaContextValue>({
  offlineAssetIds: EMPTY_IDS,
  changedAssetIds: EMPTY_IDS,
  changedCauseByAsset: {},
  modifiedMs: EMPTY_MODIFIED,
  checking: false,
  healthKnown: false,
  relinkingAssetId: null,
  refresh: async () => undefined,
  relinkAsset: async () => false,
  acceptChangedAsset: () => undefined,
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
  const [accepting, setAccepting] = useState<ChangedApproval | null>(null)
  const [conflictCause, setConflictCause] = useState<Record<string, { cause?: string; suggested_action?: string }>>({})
  const requests = useRef(new HealthRequests())
  const currentProject = useRef(project)
  currentProject.current = project
  const assetCount = Object.keys(project?.assets ?? {}).length
  const projectOrigin = project?.project_identity?.origin_path_sha256

  useEffect(() => { setConflictCause({}) }, [projectOrigin])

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

  useEffect(() => {
    if (accepting && !changedApprovalStillCurrent(accepting, project)) setAccepting(null)
  }, [accepting, project])

  useEffect(() => {
    const onChangedConflict = (event: Event) => {
      const detail = event instanceof CustomEvent ? event.detail as { asset?: string; cause?: string; suggested_action?: string; mediaScope?: string } : null
      if (detail?.mediaScope !== activeMediaScope()) return
      if (detail.asset && currentProject.current?.assets[detail.asset]) {
        setConflictCause((old) => ({ ...old, [detail.asset!]: { cause: detail.cause, suggested_action: detail.suggested_action } }))
      }
      void refresh()
    }
    document.addEventListener('cut:media-changed-conflict', onChangedConflict)
    return () => document.removeEventListener('cut:media-changed-conflict', onChangedConflict)
  }, [refresh])

  const maps = useMemo(() => offlineMediaMaps(rowsForProject(snapshot, project)), [project, snapshot])
  const healthKnown = hasCompleteHealth(snapshot, project) && !(confirmingRelink && maps.offlineAssetIds.size === 0 && maps.changedAssetIds.size === 0)

  const relinkAsset = useCallback(async (assetId: string) => {
    if (!project || relinkingAssetId) return false
    const asset = project.assets[assetId]
    const expectedOrigin = project.project_identity?.origin_path_sha256
    if (!asset || !expectedOrigin) return false
    const requestScope = activeMediaScope()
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
    if (requestScope !== activeMediaScope()) return false
    setRelinkingAssetId(assetId)
    const response = await runUserVerb(
      'media.relink',
      { asset: assetId, path: paths[0], expected_origin_path_sha256: expectedOrigin, rationale: 'user: relink offline source' },
      `Could not relink ${mediaBasename(asset.path)}.`,
    )
    setRelinkingAssetId(null)
    if (!response?.ok) return false
    if (requestScope !== activeMediaScope()) return false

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

  const acceptChangedAsset = useCallback((assetId: string) => {
    if (!project?.assets[assetId] || !project.project_identity?.origin_path_sha256 || !maps.changedAssetIds.has(assetId) || relinkingAssetId) return
    const asset = project.assets[assetId]
    setAccepting({ project, assetId, path: asset.path, hash: asset.hash })
  }, [maps.changedAssetIds, project, relinkingAssetId])

  const confirmChangedAsset = useCallback(async () => {
    if (!changedApprovalStillCurrent(accepting, currentProject.current)) { setAccepting(null); return }
    const assetId = accepting!.assetId
    const asset = currentProject.current!.assets[assetId]
    if (relinkingAssetId) return
    const requestScope = activeMediaScope()
    setRelinkingAssetId(assetId)
    const response = await runUserVerb('media.relink', {
      asset: assetId, use_current_path: true, expected_origin_path_sha256: accepting!.project.project_identity?.origin_path_sha256, rationale: 'user: confirmed changed source in place',
    }, `Could not use the new ${mediaBasename(asset.path)}.`)
    setRelinkingAssetId(null)
    if (!response?.ok) return
    if (!relinkReplyBelongsToCurrentProject(accepting!.project, currentProject.current, requestScope, activeMediaScope())) { setAccepting(null); return }
    setAccepting(null)
    setConflictCause((old) => { const next = { ...old }; delete next[assetId]; return next })
    requests.current.invalidate()
    setConfirmingRelink(true)
    setSnapshot((current) => relinkedSnapshot(current, accepting!.project, assetId))
    const warning = response.warnings?.[0]?.message
    publishUserActionDone(warning ? `Using the new ${mediaBasename(asset.path)}. ${warning}` : `Using the new ${mediaBasename(asset.path)}.`)
    await onProjectChanged()
    await refresh()
  }, [accepting, onProjectChanged, refresh, relinkingAssetId])

  const value = useMemo<OfflineMediaContextValue>(() => ({
    ...maps,
    changedCauseByAsset: Object.fromEntries([...maps.changedAssetIds].map((id) => [id, conflictCause[id] ?? maps.changedCauseByAsset[id]])),
    checking,
    healthKnown,
    relinkingAssetId,
    refresh,
    relinkAsset,
    acceptChangedAsset,
  }), [acceptChangedAsset, checking, conflictCause, healthKnown, maps, refresh, relinkAsset, relinkingAssetId])

  const acceptedAsset = changedApprovalStillCurrent(accepting, project) ? project!.assets[accepting!.assetId] : null
  return <OfflineMediaContext.Provider value={value}>
    {children}
    {acceptedAsset && <Dialog title={`Use the new ${mediaBasename(acceptedAsset.path)}?`} role="alertdialog" size="sm"
      busy={relinkingAssetId === accepting?.assetId} busyLabel="Checking the new file"
      onClose={() => setAccepting(null)}
      data-cut-changed-confirm={accepting?.assetId}
      closeProps={{ 'data-cut-action': 'changed-cancel' }}
      footer={<><Button variant="quiet" data-autofocus data-cut-action="changed-cancel" data-cut-changed-cancel onClick={() => setAccepting(null)}>Cancel</Button>
        <Button variant="primary" busy={relinkingAssetId === accepting?.assetId} data-cut-action="use-new-file-confirm" data-cut-changed-use-confirm onClick={() => void confirmChangedAsset()}>Use the new file</Button></>}>
      <p>This replaces the old version in this project and clears its old transcript, proxy, and thumbnails. Your timeline cuts stay in place.</p>
      <p>If the new file is shorter, cuts that extend beyond its end may need trimming. Cut will warn you and continue.</p>
    </Dialog>}
  </OfflineMediaContext.Provider>
}

export function useOfflineMedia(): OfflineMediaContextValue {
  return useContext(OfflineMediaContext)
}
