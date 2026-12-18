import { useEffect, useState } from 'react'
import InspectorSection from '../../components/inspector/InspectorSection'
import { callVerb, type RecordingZoomListResult, type RecordingTakeRefreshResult } from '../../lib/client'
import { openSettingsCard } from '../../lib/settingsCardTarget'
import { videoUpdateStatus } from './recordingZoomModel'
import { runUserVerb } from '../../lib/userActionFeedback'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { Loading, Notice } from '../../ds/feedback'
import { failureText } from './inspectorFeedback'
import RecordingZoomControls, { type ZoomPatch } from './RecordingZoomControls'
import { RecordingZoomList, RecordingZoomRedo, RecordingZoomRefresh } from './RecordingZoomParts'
import './recording-zoom.css'

interface RecordingZoomSectionProps {
  clip: string
  revision?: string | null
  timelineAtPlayhead: number | null
  /** Offered as the step after "Move the playhead onto this clip first." */
  onGoToClipStart?: () => void
}

const PLAYHEAD_NOTE = 'Move the playhead onto this clip first.'

export default function RecordingZoomSection({ clip, revision, timelineAtPlayhead, onGoToClipStart }: RecordingZoomSectionProps) {
  const [data, setData] = useState<RecordingZoomListResult | null>(null)
  const [selected, setSelected] = useState('')
  const [busy, setBusy] = useState(false)
  const [note, setNote] = useState('')
  const [confirm, setConfirm] = useState(false)
  const [job, setJob] = useState<string | null>(null)
  const [progress, setProgress] = useState(0)
  const [renderResult, setRenderResult] = useState('')
  // The video update is a render of many seconds: only then do the zoom edits
  // wait (quick edits are never greyed; a second click is ignored while one runs).
  const [updating, setUpdating] = useState(false)
  const [loadFailed, setLoadFailed] = useState(false)
  const [reloadTick, setReloadTick] = useState(0)
  const refreshAnswer = useControl('recording-zoom-refresh')

  useEffect(() => { setRenderResult('') }, [clip])

  useEffect(() => {
    if (busy) return
    let live = true
    void callVerb('screen_record.zoom_list', { clip }).then((response) => {
      if (!live) return
      if (response.ok && response.result) {
        const result = response.result
        setData(result)
        setSelected((id) => result.segments.some((segment) => segment.id === id)
          ? id : result.segments[0]?.id ?? '')
        setLoadFailed(false)
      } else {
        setLoadFailed(true)
      }
    }).catch(() => { if (live) setLoadFailed(true) })
    return () => { live = false }
  }, [clip, revision, busy, reloadTick])

  useEffect(() => {
    if (!job) return
    let live = true
    const timer = setInterval(() => {
      void callVerb('jobs.status', { job_id: job }).then((response) => {
        if (!live) return
        if (!response.ok || response.result?.state === 'failed') {
          setNote(response.ok && response.result?.outcome === 'cancelled'
            ? data?.missing_video ? 'Update canceled. The video is still missing.' : 'Update canceled. The earlier video stays.'
            : failureText(response, 'The video could not be updated. Try again.'))
          setJob(null)
          setUpdating(false)
          setBusy(false)
        } else if (response.result) {
          setProgress(response.result.progress)
          if (response.result.state === 'done') {
            const result = response.result.result as Partial<RecordingTakeRefreshResult> | null
            setRenderResult(videoUpdateStatus(result?.earlier_render, data?.missing_video))
            setJob(null)
            setUpdating(false)
            setBusy(false)
          }
        }
      })
    }, 600)
    return () => { live = false; clearInterval(timer) }
  }, [job, data?.missing_video])

  const perform = async (action: () => Promise<unknown>) => {
    if (busy) return
    setBusy(true)
    setNote('')
    setRenderResult('')
    try {
      const result = await action()
      if (result && typeof result === 'object' && 'ok' in result && !result.ok) {
        const error = 'error' in result ? result.error : null
        setNote(error && typeof error === 'object' && 'message' in error
          ? failureText(result as Parameters<typeof failureText>[0], 'The zoom could not be changed. Try again.') : 'The zoom could not be changed. Try again.')
      }
    } catch {
      setNote('The zoom could not be changed. Try again.')
    } finally {
      setBusy(false)
    }
  }

  const update = (patch: ZoomPatch) => void perform(async () => {
    const response = await runUserVerb('screen_record.zoom_update', {
      clip, id: selected, ...patch,
    }, 'Could not change this zoom.')
    if (!response?.ok) setNote(response ? failureText(response, 'The zoom could not be changed. Try again.') : 'The zoom could not be changed. Try again.')
  })

  const refresh = () => {
    if (busy) return
    setBusy(true)
    setUpdating(true)
    setNote('')
    setRenderResult('')
    void runUserVerb('screen_record.take_refresh', { clip }, 'The video could not be updated. Try again.')
      .then((response) => {
        if (response?.ok && response.result) {
          setJob(response.result.job_id)
        } else {
          setBusy(false)
          setUpdating(false)
          setNote(response ? failureText(response, 'The video could not be updated. Try again.') : 'The video could not be updated. Try again.')
        }
      }).catch(() => {
        setBusy(false)
        setUpdating(false)
        setNote('The video could not be updated. Try again.')
      })
  }

  const segment = data?.segments.find((item) => item.id === selected)

  return (
    <InspectorSection title="Zoom" sectionKey="recording-zoom">
      <div className="insp__group">
        {renderResult && (
          <>
            <p role="status" className="insp__hint" data-cut-earlier-render>{renderResult}</p>
            <Button data-cut-action="recording-zoom-review-versions" variant="link" size="sm"
              onClick={() => openSettingsCard('old-recording-renders')}>Review old versions</Button>
          </>
        )}
        {note && (
          <Notice
            tone="warning"
            form="inline"
            live="polite"
            actions={note === PLAYHEAD_NOTE && onGoToClipStart
              ? <Button data-cut-action="recording-zoom-go-to-clip" size="sm" onClick={() => { setNote(''); onGoToClipStart() }}>Go to clip start</Button>
              : undefined}
          >{note}</Notice>
        )}
        <RecordingZoomRefresh
          stale={data?.stale ?? false}
          missingVideo={data?.missing_video ?? false}
          updating={updating}
          progress={progress}
          refresh={refresh}
          availability={refreshAnswer}
        />
        {!data && !loadFailed && <Loading label="Reading the zooms…" size="sm" />}
        {!data && loadFailed && (
          <Notice
            tone="warning"
            form="inline"
            actions={<Button data-cut-action="recording-zoom-reload" size="sm" onClick={() => { setLoadFailed(false); setReloadTick((n) => n + 1) }}>Try again</Button>}
          >The zooms could not be read.</Notice>
        )}
        {data && (
          <div className="insp__zoom-fields insp__group">
            <RecordingZoomList segments={data.segments} selected={selected} select={setSelected} />
            {/* While the video is rebuilt (seconds) every zoom edit waits under ONE line; quick edits never grey. */}
            <AvailabilityGroup id="recording-zoom-edit" conditions={{ 'inspector.zoom-updating': updating }} blocked="grey">
              <ZoomEditArea
                segment={segment}
                durationMs={data.duration_ms}
                confirm={confirm}
                setConfirm={setConfirm}
                update={update}
                remove={() => void perform(() => runUserVerb('screen_record.zoom_remove', {
                  clip, id: selected,
                }, 'The zoom could not be deleted. Try again.'))}
                add={() => {
                  // The playhead changes with every move: the button stays ready and the click answers.
                  if (timelineAtPlayhead === null) { setNote(PLAYHEAD_NOTE); return }
                  void perform(() => runUserVerb('screen_record.zoom_add', {
                    clip, timeline_ms: timelineAtPlayhead, duration_ms: 2000, scale: 2,
                  }, 'The zoom could not be added. Try again.'))
                }}
                redo={() => void perform(() => runUserVerb('screen_record.zoom_auto', {
                  clip, keep_manual: true,
                }, 'The zooms could not be redone. Try again.'))}
              />
            </AvailabilityGroup>
          </div>
        )}
      </div>
    </InspectorSection>
  )
}

// Inside the group the answer is the group's while the video updates, and the track lock's on a locked track.
function ZoomEditArea({ segment, durationMs, confirm, setConfirm, update, remove, add, redo }: {
  segment: RecordingZoomListResult['segments'][number] | undefined
  durationMs: number
  confirm: boolean
  setConfirm: (confirm: boolean) => void
  update: (patch: ZoomPatch) => void
  remove: () => void
  add: () => void
  redo: () => void
}) {
  const controlsAnswer = useControl('recording-zoom-controls')
  const addAnswer = useControl('recording-zoom-add')
  const redoAnswer = useControl('recording-zoom-redo')
  return (
    <>
      {segment && (
        <RecordingZoomControls
          key={segment.id}
          segment={segment}
          durationMs={durationMs}
          availability={controlsAnswer}
          update={update}
          remove={remove}
        />
      )}
      <Button data-cut-action="recording-zoom-add" availability={addAnswer} onClick={add}>Add zoom here</Button>
      <RecordingZoomRedo confirm={confirm} setConfirm={setConfirm} availability={redoAnswer} redo={redo} />
    </>
  )
}
