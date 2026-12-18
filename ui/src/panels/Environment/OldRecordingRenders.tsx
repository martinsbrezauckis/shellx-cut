import { useEffect, useRef, useState } from 'react'
import { callVerb } from '../../lib/client'
import type { RecordingRenderCachePreview } from '../../lib/clientResults'
import { revealRegisteredSource } from '../../lib/tauri'
import { Button } from '../../ds/controls'
import { Card } from '../../ds/containers'
import { useSettingsCardArrival } from './useSettingsCardArrival'
import { filesLabel, formatSize } from './recordingRenderSize'

export default function OldRecordingRenders({ hasProject }: { hasProject: boolean }) {
  const cardRef = useSettingsCardArrival<HTMLElement>(
    'old-recording-renders', 'Old recording renders', 'Review older versions', '[data-cut-old-recording-renders]',
  )
  const [preview, setPreview] = useState<RecordingRenderCachePreview | null>(null)
  const [busy, setBusy] = useState(false)
  const [review, setReview] = useState(false)
  const [message, setMessage] = useState('')
  const live = useRef(true)

  const refresh = async () => {
    if (!hasProject) return
    setBusy(true)
    try {
      const response = await callVerb('screen_record.render_cache_preview', {})
      if (!live.current) return
      if (response.ok && response.result) setPreview(response.result)
      else { setPreview(null); setMessage(response.error?.message ?? 'Old recording renders could not be checked. Nothing was removed.') }
    } catch {
      if (live.current) { setPreview(null); setMessage('Old recording renders could not be checked. Try again.') }
    } finally { if (live.current) setBusy(false) }
  }

  useEffect(() => {
    live.current = true
    void refresh()
    return () => { live.current = false }
    // The parent remounts this project-bound inventory on every project switch.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [hasProject])

  const remove = async () => {
    if (!preview || busy) return
    setBusy(true)
    setMessage('')
    try {
      const response = await callVerb('screen_record.render_cache_remove', { plan_id: preview.plan_id, confirm: true })
      if (!live.current) return
      if (response.ok && response.result) setMessage(response.result.results.map(item => item.message).join('; ') || 'No old recording renders needed removal.')
      else setMessage(response.error?.message ?? 'Nothing was removed. Refresh the list and try again.')
      setReview(false)
      await refresh()
    } catch {
      if (live.current) setMessage('Removal could not be confirmed. Refresh the list before trying again.')
    } finally { if (live.current) setBusy(false) }
  }

  const legacy = preview?.legacy
  const removable = preview?.removable_files ?? 0
  return <Card as="article" ref={cardRef} tabIndex={-1} className="settings-cache-lifecycle-cleanup" data-cut-old-recording-renders aria-label="Old recording renders" title={`Old recording renders: ${preview ? filesLabel(preview.files.length, preview.bytes) : 'not checked'}`}>
    <p>Only videos made for this recording by this editor can be removed. Original recordings and videos still used by clips are kept. Undo can rebuild a removed video with Update video.</p>
    <div className="settings-cache-lifecycle-actions">
      <Button data-cut-old-renders-refresh busy={busy} onClick={() => { setReview(false); void refresh() }}>{busy ? 'Checking…' : 'Refresh recording storage'}</Button>
      {removable > 0 && <Button data-cut-old-renders-remove onClick={() => setReview(true)}>Remove</Button>}
    </div>
    {preview && preview.files.length === 0 && <p data-cut-old-renders-none>No old recording renders were found.</p>}
    {preview && preview.files.length > 0 && removable === 0 && <p data-cut-old-renders-none>Nothing here can be removed safely. The files below are kept.</p>}
    {review && preview && <div data-cut-old-renders-review>
      <p>These are the only files that will be removed:</p>
      <ul>{preview.files.filter(file => file.removable).map(file => <li key={file.name}>{file.name} — {formatSize(file.bytes)}</li>)}</ul>
      <Button data-cut-old-renders-cancel onClick={() => setReview(false)}>Keep files</Button>
      <Button data-cut-old-renders-confirm busy={busy} onClick={() => void remove()}>{busy ? 'Removing…' : 'Remove listed files'}</Button>
    </div>}
    {preview?.files.some(file => !file.removable) && <ul data-cut-old-renders-kept aria-label="Recording renders kept">{preview.files.filter(file => !file.removable).map(file => <li key={file.name}>{file.name} — {formatSize(file.bytes)}{file.size_is_recorded ? ' (size when made)' : ''} — kept: {file.reason}</li>)}</ul>}
    {!!legacy?.files.length && <div data-cut-old-renders-legacy>
      <p>Older or unrecorded renders kept: {filesLabel(legacy.files.length, legacy.bytes)} (their recording cannot be proven). The editor will not remove them.{legacy.reveal_asset ? ' Use Show in folder to look at them by hand.' : ''}</p>
      {legacy.reveal_asset && <Button data-cut-old-renders-reveal-legacy onClick={() => { if (legacy.reveal_asset) void revealRegisteredSource(legacy.reveal_asset).then(reply => { if (live.current) setMessage(reply.message) }) }}>Show in folder</Button>}
    </div>}
    {message && <p role="status" data-cut-old-renders-status>{message}</p>}
  </Card>
}
