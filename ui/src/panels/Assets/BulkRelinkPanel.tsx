import { useEffect, useMemo, useRef, useState } from 'react'
import { Availability, availabilitySentence, useAvailability, useControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { Checkbox } from '../../ds/controls'
import { Loading, Notice } from '../../ds/feedback'
import { callVerb, type PortableB5RelinkReceipt } from '../../lib/client'
import { mediaBasename } from '../../lib/mediaPath'
import { pickFolder } from '../../lib/tauri'

type Disposition = 'eligible_exact_hash' | 'ambiguous_exact_hash' | 'metadata_review' | 'metadata_insufficient' | 'metadata_mismatch' | 'ambiguous_metadata' | 'hash_unavailable' | 'no_match'
interface PreviewRow {
  asset: string
  expected_hash: string
  display_name: string
  disposition: Disposition
  diagnostics?: string[]
}
interface Preview {
  schema: 'shellx-cut/media-relink-preview/1'
  project_revision: string
  plan_hash: string
  scan: { files: number; directories: number }
  assets: PreviewRow[]
}
type Receipt = PortableB5RelinkReceipt

function requestId(): string {
  return `bulk-relink-${globalThis.crypto?.randomUUID?.() ?? `${Date.now()}-${Math.random().toString(16).slice(2)}`}`
}

function dispositionLabel(row: PreviewRow): string {
  if (row.disposition === 'eligible_exact_hash') return 'Exact match'
  if (row.disposition === 'ambiguous_exact_hash') return 'Several files match exactly. Relink this one yourself.'
  if (row.disposition === 'metadata_review') return 'Possible match. Check it with Relink source…'
  if (row.disposition === 'metadata_insufficient') return 'Too little is known about this file to check it.'
  if (row.disposition === 'metadata_mismatch') return 'A file was found but it does not match.'
  if (row.disposition === 'ambiguous_metadata') return 'Several files might match. Relink this one yourself.'
  if (row.disposition === 'hash_unavailable') return 'This file could not be checked for an exact match.'
  return 'No match found in this folder.'
}

/** Human-only B5 recovery surface.  It never renders selected folder paths. */
export default function BulkRelinkPanel({
  offlineCount,
  scopeKey,
  onProjectChanged,
  onRefresh,
  onReviewIndividually,
}: {
  offlineCount: number
  /** App project session plus current revision; a hard preview boundary. */
  scopeKey: string
  onProjectChanged?: () => void | Promise<void>
  onRefresh: () => Promise<void>
  onReviewIndividually?: (assetId: string) => void | Promise<void>
}) {
  const relinkAvailability = useAvailability('shell.desktop')
  const [phase, setPhase] = useState<'idle' | 'previewing' | 'ready' | 'applying' | 'done'>('idle')
  const [preview, setPreview] = useState<Preview | null>(null)
  const [root, setRoot] = useState<string | null>(null)
  const [selected, setSelected] = useState<Set<string>>(new Set())
  const [request, setRequest] = useState('')
  const [note, setNote] = useState<string | null>(null)
  const [receipt, setReceipt] = useState<Receipt | null>(null)
  const activeScope = useRef<string | null>(scopeKey)
  useEffect(() => {
    activeScope.current = scopeKey
    return () => { activeScope.current = null }
  }, [scopeKey])
  const eligible = useMemo(() => preview?.assets.filter((row) => row.disposition === 'eligible_exact_hash') ?? [], [preview])

  const start = async () => {
    setNote(null)
    setReceipt(null)
    if (relinkAvailability.state === 'absent') { setNote(availabilitySentence('shell.desktop')); return }
    const root = await pickFolder({ title: 'Find offline media — ShellX Cut' })
    if (activeScope.current !== scopeKey) return
    if (!root) return
    setPhase('previewing')
    try {
      const response = await callVerb('media.relink_preview', { root })
      if (activeScope.current !== scopeKey) return
      if (!response.ok || !response.result) { setNote('Cut could not check that folder. Try again.'); setPhase('idle'); return }
      const next = response.result as Preview
      setPreview(next)
      setRoot(root)
      setSelected(new Set(next.assets.filter((row) => row.disposition === 'eligible_exact_hash').map((row) => row.asset)))
      setRequest(requestId())
      setPhase('ready')
    } catch {
      if (activeScope.current !== scopeKey) return
      setNote('Cut could not check that folder. Try again.')
      setPhase('idle')
    }
  }

  const cancel = () => {
    if (phase === 'previewing' || phase === 'applying') return
    setPreview(null); setRoot(null); setSelected(new Set()); setRequest(''); setReceipt(null); setNote(null); setPhase('idle')
  }
  const apply = async () => {
    if (!preview || selected.size === 0) return
    setPhase('applying'); setNote(null)
    try {
      if (!root) { setNote('Choose the folder again.'); setPhase('idle'); return }
      const response = await callVerb('media.relink_apply', {
        root,
        plan_hash: preview.plan_hash,
        accept: [...selected],
        request_id: request,
        expected_revision: preview.project_revision,
        rationale: 'Grouped exact-hash offline-media recovery',
      })
      if (activeScope.current !== scopeKey) return
      if (!response.ok || !response.result) { setNote('No files were relinked. Try again.'); setPhase('ready'); return }
      setReceipt(response.result as Receipt)
      setPhase('done')
      await onProjectChanged?.()
      await onRefresh()
    } catch {
      if (activeScope.current !== scopeKey) return
      setNote('No files were relinked. Try again.')
      setPhase('ready')
    }
  }

  const ticked = useControl('media-relink-bulk-apply', { 'library.assets-nothing-ticked': phase === 'ready' && eligible.length > 0 && selected.size === 0 })
  return (
    <section className="assets__bulk-relink" data-cut-media-relink-bulk data-cut-media-relink-state={phase} data-cut-media-relink-scope={scopeKey}>
      <div className="assets__bulk-relink-copy">
        <strong>Recover missing media</strong>
        <span>{offlineCount} offline {offlineCount === 1 ? 'file' : 'files'} · exact copies only</span>
      </div>
      {phase === 'idle' && (
        <Availability
          rule="shell.desktop"
          replacement={<p className="assets__bulk-relink-note" data-cut-media-relink-desktop-note>Recovering missing files needs the desktop app.</p>}
        >
          <Button size="sm" data-cut-action="media-relink-bulk-open" data-cut-media-relink-bulk-open onClick={() => void start()}>Find files…</Button>
        </Availability>
      )}
      {(phase === 'previewing' || phase === 'applying') && <Loading size="sm" data-cut-media-relink-busy label={phase === 'previewing' ? 'Checking files' : 'Relinking selected files'} />}
      {note && <Notice tone="warning" className="assets__bulk-relink-note">{note}</Notice>}
      {preview && (phase === 'ready' || phase === 'done') && (
        <div className="assets__bulk-relink-preview" data-cut-media-relink-preview>
          <p>{preview.scan.files} files checked. Only exact copies can be relinked together. Possible matches are checked one file at a time.</p>
          {phase === 'ready' && eligible.length === 0 && <p>No exact match was found in this folder.</p>}
          <ul>
            {preview.assets.map((row) => {
              const selectable = row.disposition === 'eligible_exact_hash' && phase === 'ready'
              return <li key={row.asset} data-cut-media-relink-row={row.asset} data-cut-media-relink-disposition={row.disposition}>
                {selectable
                  ? <Checkbox data-cut-media-relink-accept={row.asset} checked={selected.has(row.asset)} label={mediaBasename(row.display_name)} onChange={() => setSelected((prior) => {
                    const next = new Set(prior); next.has(row.asset) ? next.delete(row.asset) : next.add(row.asset); return next
                  })} />
                  : <span>{mediaBasename(row.display_name)}</span>}
                <em>{dispositionLabel(row)}</em>
                {row.disposition === 'metadata_review' && phase === 'ready' && onReviewIndividually && (
                  <Button size="sm" variant="quiet" data-cut-media-relink-review={row.asset} onClick={() => void onReviewIndividually(row.asset)}>Relink source…</Button>
                )}
              </li>
            })}
          </ul>
          {phase === 'ready' && <div className="assets__bulk-relink-actions">
            <Button size="sm" data-cut-media-relink-cancel onClick={cancel}>Cancel</Button>
            {eligible.length > 0 && <Button size="sm" variant="primary" data-cut-action="media-relink-bulk-apply" data-cut-media-relink-apply availability={ticked} onClick={() => void apply()}>Relink {selected.size || ''} selected</Button>}
          </div>}
          {receipt && <Notice tone="success" className="assets__bulk-relink-success">Relinked {receipt.assets.length} files.</Notice>}
        </div>
      )}
    </section>
  )
}
