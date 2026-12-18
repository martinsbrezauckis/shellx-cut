// DropZone.tsx — desktop drag-drop media import (issue: "tried to drop an image
// on the timeline and could not").
//
// Role: listens to the native shell's OS file-drop (lib/tauri.onFileDrop) and
// imports each dropped file via media.import, showing a full-window hint while a
// drag is over the window. With no project open, the first supported file creates
// a sensibly named project; the first video/audio becomes the timeline through
// the normal import chain, while a first still is placed for five seconds.
// No-op outside Tauri (a browser origin has no real filesystem paths to hand the
// engine). Mounted once by App.
//
// The op_applied WS event from each import auto-updates the timeline; onChanged
// is a belt-and-braces resync for the auto-place (mirrors the topbar Import).

import { useEffect, useRef, useState } from 'react'
import { callVerb, type JobRecord, type Project, type ProjectEntry } from './lib/client'
import { isTauri, onFileDrop } from './lib/tauri'
import { getGenerateProxies } from './lib/proxyPref'
import { projectChangeRefusal, publishProjectChangeRefusal, type ProjectChangeRefusal } from './lib/projectChangeRefusal'
import { humanFailureMessage, publishUserActionFailure, publishUserActionMessage, TOOL_MISSING } from './lib/userActionFeedback'
import {
  availableProjectName,
  planDrop,
  projectNameFromMediaPath,
  supportedMediaKind,
} from './lib/projectBootstrap'
import { Icon } from './icons'
import { Spinner } from './ds/base'
import { Notice, toast } from './ds/feedback'
import './dropzone.css'

const FIRST_STILL_DURATION_MS = 5_000
const FIRST_IMPORT_TIMEOUT_MS = 45_000

type ImportResult = { asset_id?: string; job_id?: string }

async function waitForImport(jobId: string): Promise<JobRecord | null> {
  const deadline = Date.now() + FIRST_IMPORT_TIMEOUT_MS
  for (;;) {
    const status = await callVerb('jobs.status', { job_id: jobId })
    if (!status.ok || !status.result) return null
    if (status.result.state === 'done' || status.result.state === 'failed') return status.result
    if (Date.now() >= deadline) return null
    await new Promise((resolve) => window.setTimeout(resolve, 250))
  }
}

export default function DropZone({
  project,
  onChanged,
  onProjectCreated,
}: {
  project: Project | null
  onChanged?: () => void
  onProjectCreated?: () => void
}) {
  const [over, setOver] = useState(false)
  const [msg, setMsg] = useState<string | null>(null)
  // Read latest project/onChanged via refs so we subscribe ONCE (re-subscribing
  // OS listeners on every project change risks duplicate/leaked handlers).
  const projectRef = useRef(project)
  projectRef.current = project
  const onChangedRef = useRef(onChanged)
  onChangedRef.current = onChanged
  const onProjectCreatedRef = useRef(onProjectCreated)
  onProjectCreatedRef.current = onProjectCreated
  const busyRef = useRef(false)
  // The card shows only what is running. How it ended is a toast: a result leaves by itself, a partial
  // import or a failure stays until dismissed (nothing may vanish unread).
  const finish = (tone: 'success' | 'warning' | 'error', text: string) => {
    setMsg(null)
    toast.show({ tone, text, sticky: tone !== 'success', attrs: { toast: { 'data-cut-drop-result': tone } } })
  }

  // Import the dropped paths. Resolves with the refusal when the engine refused to create the project because the old project's work
  // is still stopping (the same drop can be repeated), else null.
  const importDropped = async (paths: string[], announce: boolean): Promise<ProjectChangeRefusal | null> => {
    if (busyRef.current) {
      publishUserActionMessage('Finish the current import before dropping more media.', { source: 'drop', code: 'busy' })
      return null
    }
    const { media: mediaPaths, skippedNotice } = planDrop(paths)
    // Named, dismissible notice for every dropped item that is not imported
    // (folders, unsupported types): never a bare count that fades away.
    if (skippedNotice && announce) publishUserActionMessage(skippedNotice, { source: 'drop', code: 'not_imported', count: paths.length - mediaPaths.length })
    if (mediaPaths.length === 0) return null
    busyRef.current = true
    const openingProject = projectRef.current
    let createdName: string | null = null
    let createdProject: Project | null = null
    let firstReady = true
    let firstPlaced = false
    let ok = 0
    let firstError: string | null = null
    try {
      if (!openingProject) {
        setMsg('Creating a project from your media…')
        const listed = await callVerb('project.list', { sort: 'recent' })
        const existing = listed.ok
          ? (listed.result?.projects ?? []).map((entry: ProjectEntry) => entry.name)
          : []
        const base = projectNameFromMediaPath(mediaPaths[0])
        let name = availableProjectName(base, existing)
        let created = await callVerb('project.create', { name })
        // A stale/reconciled index can miss a folder that already exists.
        // Retry deterministic suffixes only for that exact conflict.
        for (let attempt = 2; !created.ok && created.error?.code === 'conflict' && attempt <= 20; attempt++) {
          name = availableProjectName(`${base} ${attempt}`, existing)
          created = await callVerb('project.create', { name })
        }
        if (!created.ok || !created.result?.project) {
          // The engine refused because the old project's work is still stopping: the cause, the next step and a Try again that drops
          // the same files again (see lib/projectChangeRefusal.ts). Any other refusal keeps the toast it always had.
          const refusal = projectChangeRefusal(created.error)
          if (refusal) {
            setMsg(null)
            if (announce) publishProjectChangeRefusal({ refusal, retry: () => importDropped(paths, false) })
            return refusal
          }
          finish('error', 'The project could not be created. Try again.')
          return null
        }
        createdName = name
        createdProject = created.result.project
      }

      const origin = (createdProject ?? openingProject)?.project_identity?.origin_path_sha256
      for (const [index, path] of mediaPaths.entries()) {
        setMsg(`${createdName ? `Creating “${createdName}”` : 'Importing media'} · ${index + 1} of ${mediaPaths.length}`)
        const imported = await callVerb('media.import', {
          path,
          proxy: getGenerateProxies(),
          rationale: createdName ? 'drop-to-create project import' : 'drag-drop import',
          expected_project_origin_sha256: origin,
        })
        if (!imported.ok) {
          firstError ??= humanFailureMessage(imported.error, 'The media could not be imported. Try again.')
          if (imported.error?.code === TOOL_MISSING) {
            publishUserActionFailure('media.import', imported, 'Import failed')
            firstReady = false
            break
          }
          if (createdName && index === 0) {
            firstReady = false
            break
          }
          continue
        }
        ok++

        // Only the first import needs a barrier. Its completed probe makes
        // the engine's first-clip auto-placement deterministic before later
        // imports start; it also lets us identify and place a still image.
        if (createdName && index === 0) {
          const result = imported.result as ImportResult | undefined
          const terminal = result?.job_id ? await waitForImport(result.job_id) : null
          firstReady = terminal?.state === 'done'
          if (!firstReady) {
            firstError ??= terminal?.error?.message ?? 'first media is still processing'
            break
          }
          if (createdProject && result?.asset_id && supportedMediaKind(path) === 'image') {
            const videoTrack = createdProject.tracks.find((track) => track.kind === 'video')?.id
            if (videoTrack) {
              const inserted = await callVerb('edit.insert', {
                asset: result.asset_id,
                track: videoTrack,
                at_ms: 0,
                duration_ms: FIRST_STILL_DURATION_MS,
                rationale: 'drop-to-create: first still becomes a five-second timeline',
                expected_project_origin_sha256: origin,
              })
              firstPlaced = inserted.ok
              if (!inserted.ok) firstError ??= humanFailureMessage(inserted.error, 'The first image could not be placed. Try again.')
            }
          } else if (createdProject) {
            // Timed first media should be auto-placed by the completed import
            // chain. Read it back instead of claiming placement from success
            // alone (a malformed/zero-duration source can finish unplaced).
            const state = await callVerb('project.state', {})
            firstPlaced = (!origin || state.result?.project_identity?.origin_path_sha256 === origin)
              && !!state.result?.tracks.some((track) =>
                track.clips.some((clip) => 'asset' in clip && clip.asset === result?.asset_id),
              )
            if (!firstPlaced) firstError ??= 'first media imported but was not placed on the timeline'
          }
        }
      }

      const partial = ok < mediaPaths.length || !firstReady || Boolean(firstError)
      const files = (n: number) => `${n} ${n === 1 ? 'file' : 'files'}`
      if (createdName) {
        finish(
          partial ? 'warning' : 'success',
          partial
            ? `“${createdName}” was created, but only ${ok} of ${mediaPaths.length} files were imported.${firstError ? ` ${firstError}` : ''}`
            : `Created “${createdName}” and imported ${files(ok)}.`,
        )
        onProjectCreatedRef.current?.()
      } else {
        finish(
          ok === mediaPaths.length ? 'success' : 'warning',
          ok === mediaPaths.length ? `Imported ${files(ok)}.` : `Imported ${ok} of ${files(mediaPaths.length)}. The rest could not be imported.${firstError ? ` ${firstError}` : ''}`,
        )
        onChangedRef.current?.()
      }
    } finally {
      busyRef.current = false
    }
    return null
  }

  useEffect(() => {
    if (!isTauri()) return
    const off = onFileDrop({
      onOver: () => setOver(true),
      onLeave: () => setOver(false),
      onPaths: async (paths) => {
        setOver(false)
        await importDropped(paths, true)
      },
    })
    return () => { off() }
  }, [])

  if (!over && !msg) return null
  return (
    <div
      className={`dz ${over ? 'dz--over' : ''}`}
      data-cut-dropzone={over ? 'over' : 'msg'}
      role="status"
      aria-live="polite"
    >
      <div className="dz__content">
        <Notice
          tone="neutral"
          form="compact"
          live="off"
          title={msg ?? (project ? 'Drop media to import' : 'Drop media to start a project')}
          icon={msg ? <Spinner /> : <Icon name="import" size={18} tone="asset" />}
        />
      </div>
    </div>
  )
}
