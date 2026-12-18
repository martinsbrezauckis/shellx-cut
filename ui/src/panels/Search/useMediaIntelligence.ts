import { useCallback, useEffect, useRef, useState } from 'react'
import {
  callVerb,
  type JobRecord,
  type MediaEvidenceHit,
  type MediaIntelligenceStatusResult,
  type Project,
} from '../../lib/client'
import { MAX_CHAT_EVIDENCE_ATTACHMENTS } from '../../lib/evidenceAttachments'
import { evidenceKinds, type EvidenceMode, type EvidenceScope } from './model'

interface RebuildState {
  jobId: string
  progress: number
  message: string
  cancelling: boolean
}

interface SearchNotice {
  tone: 'success' | 'info' | 'warning'
  text: string
  empty?: boolean
}

const errorMessage = (error: unknown): string => (
  error instanceof Error && error.message ? error.message : 'server unreachable'
)

const jobRequestFailed = (reason: unknown) => ({
  ok: false as const, error: { message: errorMessage(reason) },
})

export function useMediaIntelligence(project: Project | null, projectScope = 0) {
  const generation = useRef(projectScope)
  generation.current = projectScope
  const hasProject = project !== null
  const projectOrigin = project?.project_identity?.origin_path_sha256
  const [status, setStatus] = useState<MediaIntelligenceStatusResult | null>(null)
  const [statusBusy, setStatusBusy] = useState(false)
  const [query, setQuery] = useState('')
  const [mode, setModeState] = useState<EvidenceMode>('all')
  const [scope, setScopeState] = useState<EvidenceScope>('all_project_media')
  const [hits, setHits] = useState<MediaEvidenceHit[]>([])
  const [searchedQuery, setSearchedQuery] = useState('')
  const [nextCursor, setNextCursor] = useState<string | null>(null)
  const [resultIndexId, setResultIndexId] = useState<string | null>(null)
  const [searching, setSearching] = useState(false)
  const [rebuild, setRebuild] = useState<RebuildState | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [coverageError, setCoverageError] = useState<string | null>(null)
  const [notice, setNotice] = useState<SearchNotice | null>(null)
  const [starting, setStarting] = useState(false)
  const [selected, setSelected] = useState<Set<string>>(() => new Set())

  const refreshStatus = useCallback(async (quiet = false) => {
    const requestScope = projectScope
    if (!hasProject) {
      setStatus(null)
      return
    }
    setCoverageError(null)
    if (!quiet) setStatusBusy(true)
    try {
      const response = await callVerb('media.intelligence_status', {})
      if (generation.current !== requestScope) return
      if (!response.ok || !response.result) {
        setCoverageError(response.error?.message ?? 'Could not read search coverage.')
        return
      }
      setStatus(response.result)
    } catch (reason) {
      if (generation.current === requestScope) setCoverageError(errorMessage(reason))
    } finally {
      if (!quiet && generation.current === requestScope) setStatusBusy(false)
    }
  }, [hasProject, projectScope, projectOrigin])

  useEffect(() => {
    setStatus(null)
    setStatusBusy(false)
    setCoverageError(null)
    setStarting(false)
    setQuery('')
    setModeState('all')
    setScopeState('all_project_media')
    setSearching(false)
    setResultIndexId(null)
    setHits([])
    setSearchedQuery('')
    setNextCursor(null)
    setSelected(new Set())
    setError(null)
    setNotice(null)
    setRebuild(null)
    if (hasProject) void refreshStatus()
  }, [hasProject, projectOrigin, refreshStatus])

  useEffect(() => {
    if (!rebuild) return
    let stopped = false
    const requestScope = projectScope
    const poll = async () => {
      const response = await callVerb('jobs.status', { job_id: rebuild.jobId }).catch(jobRequestFailed)
      if (stopped || generation.current !== requestScope) return
      if (!response.ok || !response.result) {
        setError(response.error?.message ?? 'Could not read search preparation progress.')
        setRebuild(null)
        return
      }
      const job: JobRecord = response.result
      if (job.state === 'done') {
        setRebuild(null)
        setError(null)
        setNotice({ tone: 'success', text: 'Search evidence is ready.' })
        await refreshStatus(true)
        return
      }
      if (job.state === 'failed') {
        const cancelled = job.outcome === 'cancelled'
        setRebuild(null)
        setNotice(cancelled ? { tone: 'info', text: 'Search preparation cancelled.' } : null)
        setError(cancelled ? null : job.error?.message ?? 'Search preparation failed.')
        await refreshStatus(true)
        return
      }
      setRebuild((current) => current && current.jobId === job.job_id ? {
        ...current,
        progress: job.progress,
        message: job.message?.trim() || (job.state === 'queued' ? 'Waiting for analysis capacity…' : 'Preparing cited evidence…'),
      } : current)
    }
    void poll()
    const timer = window.setInterval(() => { void poll() }, 600)
    return () => {
      stopped = true
      window.clearInterval(timer)
    }
  }, [rebuild?.jobId, refreshStatus, projectScope])

  const prepare = useCallback(async () => {
    if (!project || starting || rebuild) return
    setStarting(true)
    const requestScope = projectScope
    setError(null)
    setNotice(null)
    try {
      const response = await callVerb('media.intelligence_rebuild', {})
      if (generation.current !== requestScope) return
      if (!response.ok || !response.result?.job_id) {
        setError(response.error?.message ?? 'Could not start search preparation.')
        return
      }
      setRebuild({ jobId: response.result.job_id, progress: 0, message: 'Preparing cited evidence…', cancelling: false })
    } catch (reason) {
      if (generation.current === requestScope) setError(errorMessage(reason))
    } finally {
      if (generation.current === requestScope) setStarting(false)
    }
  }, [project, starting, rebuild, projectScope])

  const cancelPrepare = useCallback(async () => {
    if (!rebuild || rebuild.cancelling) return
    const requestScope = projectScope
    setError(null)
    setRebuild((current) => current ? { ...current, cancelling: true } : current)
    const response = await callVerb('jobs.cancel', { job_id: rebuild.jobId }).catch(jobRequestFailed)
    if (generation.current !== requestScope) return
    if (!response.ok) {
      setError(response.error?.message ?? 'Cancellation is still pending.')
      setRebuild((current) => current ? { ...current, cancelling: false } : current)
    }
  }, [rebuild, projectScope])

  const runSearch = useCallback(async (cursor?: string) => {
    const requestScope = projectScope
    const text = query.trim()
    if (!text) {
      setError('Describe a moment or type words that were spoken.')
      return
    }
    if (!status?.index_id) {
      setError('Prepare search evidence first.')
      return
    }
    const retry = cursor ? ' Choose Load more to try again.' : ' Choose Search to try again.'
    setSearching(true)
    setError(null)
    setNotice(null)
    try {
      const response = await callVerb('media.intelligence_search', {
        query: text,
        kinds: evidenceKinds(mode),
        scope,
        limit: 30,
        cursor,
      })
      if (generation.current !== requestScope) return
      if (!response.ok || !response.result) {
        setError((response.error?.message ?? 'Search failed.') + retry)
        return
      }
      setHits((current) => cursor ? [...current, ...response.result!.hits] : response.result!.hits)
      setSearchedQuery(text)
      setNextCursor(response.result.next_cursor ?? null)
      setResultIndexId(response.result.index_id)
      if (!cursor) setSelected(new Set())
      const notices = [...response.result.warnings]
      if (response.result.stale_excluded > 0) notices.push('Changed evidence was excluded. Refresh search to include it.')
      const empty = response.result.count === 0 && !cursor
      setNotice(notices.length || empty ? { tone: notices.length ? 'warning' : 'info', text: notices.join(' '), empty } : null)
    } catch (reason) {
      if (generation.current === requestScope) setError(errorMessage(reason) + retry)
    } finally {
      if (generation.current === requestScope) setSearching(false)
    }
  }, [mode, query, scope, status?.index_id, projectScope])

  const clearResults = useCallback(() => {
    setHits([])
    setSearchedQuery('')
    setNextCursor(null)
    setResultIndexId(null)
    setSelected(new Set())
    setNotice(null)
  }, [])

  const setMode = useCallback((value: EvidenceMode) => {
    setModeState(value)
    clearResults()
  }, [clearResults])

  const setScope = useCallback((value: EvidenceScope) => {
    setScopeState(value)
    clearResults()
  }, [clearResults])

  const toggleSelected = useCallback((evidenceId: string) => {
    setSelected((current) => {
      const next = new Set(current)
      if (next.has(evidenceId)) next.delete(evidenceId)
      else if (next.size < MAX_CHAT_EVIDENCE_ATTACHMENTS) next.add(evidenceId)
      return next
    })
  }, [])

  return {
    status, statusBusy, coverageError, refreshStatus,
    query, setQuery, mode, setMode, scope, setScope,
    hits, searchedQuery, nextCursor, resultIndexId, searching, runSearch, clearResults,
    starting, rebuild, prepare, cancelPrepare,
    error, notice, selected, toggleSelected,
  }
}
