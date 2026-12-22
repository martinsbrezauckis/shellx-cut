// panels/Projects — the recent-projects LEFT-SIDEBAR TAB: open projects in
// the left sidebar as a tab"). Lists recent projects (project.list), reopens any one
// FULLY as it was (project.open → App's project-switch hard reset), with new-project +
// forget + search. Replaces the old right-side Projects drawer; "New project" lives
// here now (the topbar "New" button was removed — create is under Projects).
//
// Missing projects are Rows that say why they cannot open (a visible reason line) but are NOT
// auto-removed; Forget drops the index entry only (never deletes files). The open project
// has Close project (project.close) on its row and in its menu; Delete waits for it.
//
// Callers: panels/LeftPanel (the 'projects' tab). Deps: lib/client, ./projects.css.

import { useCallback, useEffect, useRef, useState } from 'react'
import { callVerb, type PortableB5RelinkReceipt, type ProjectEntry } from '../../lib/client'
import { confirmAction, isTauri, pickFolder, pickProjectPackage, showMessage } from '../../lib/tauri'
import { publishUserActionMessage } from '../../lib/userActionFeedback'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { Icon } from '../../icons'
import { Button, IconButton } from '../../ds/controls'
import { Menu } from '../../ds/overlays'
import { TextField } from '../../ds/inputs'
import { EmptyState, Loading, Notice } from '../../ds/feedback'
import { List, Panel, Row } from '../../ds/containers'
import ProjectContextMenu, { type ProjectContextMenuState } from './ProjectContextMenu'
import PortableCopy from './PortableCopy'
import ReceivedPackage from './ReceivedPackage'
import ProjectChangeRefusalNotice from '../../components/ProjectChangeRefusalNotice'
import { projectChangeRefusal, type ProjectChangeRefusal, type RetryChange } from '../../lib/projectChangeRefusal'
import './projects.css'

export interface ProjectsPanelProps {
  /** Hard-reset + reload after a reopen/create (App.onProjectSwitched). */
  onReopen: () => void
  /** Display name of the currently-open project (for portable copy). */
  currentName: string | null
  /** Current project state, used to invalidate the list identity after a switch. */
  currentProjectOpen: boolean
  /** True when this tab is the active one (drives a refresh on (re)activation). */
  active: boolean
  /** Current durable B5 evidence, reconstructed by project.state after reopen. */
  b5Receipt?: PortableB5RelinkReceipt | null
  /** Project session plus revision invalidate a portable preview synchronously. */
  projectScope: number
  projectRevision?: string | null
}

/** ms → "3m04s" / "45s" (whole-project duration). */
function fmtDur(ms?: number): string {
  if (!ms) return ''
  const s = Math.round(ms / 1000)
  return s >= 60 ? `${Math.floor(s / 60)}m${String(s % 60).padStart(2, '0')}s` : `${s}s`
}

/** A last-opened timestamp → a short relative label ("just now", "2h ago"). */
function fmtAgo(ms: number): string {
  if (!ms) return ''
  const sec = Math.max(0, (Date.now() - ms) / 1000)
  if (sec < 60) return 'just now'
  const min = sec / 60
  if (min < 60) return `${Math.floor(min)}m ago`
  const hr = min / 60
  if (hr < 24) return `${Math.floor(hr)}h ago`
  const day = hr / 24
  if (day < 30) return `${Math.floor(day)}d ago`
  return `${Math.floor(day / 30)}mo ago`
}

/**
 * Run a project change. When the engine refuses because it would cancel a
 * running job someone asked for (`jobs_running`), say what would be cancelled and
 * repeat the change only if the person agrees. Nothing is cancelled otherwise.
 */
async function changeProject(
  run: (cancelRunningJobs: boolean) => Promise<{ ok: boolean; error?: { code?: string; message?: string; cause?: string; suggested_action?: string } | null; warnings?: Array<{ code: string; message: string }> }>,
) {
  let r = await run(false)
  if (!r.ok && r.error?.code === 'jobs_running') {
    const go = await confirmAction(
      `${r.error.message}.\n\n${r.error.cause}\n\nCancel them and continue? The canceled work is lost and must be started again.`,
      { title: 'Work is still running', okLabel: 'Cancel it and continue', cancelLabel: 'Keep working here' },
    )
    if (!go) return { ok: false, error: r.error, warnings: [], cancelledByChoice: true }
    r = await run(true)
  }
  return { ok: r.ok, error: r.error, warnings: r.warnings ?? [], cancelledByChoice: false }
}

function explainProjectError(
  error: { code?: string; message?: string; suggested_action?: string } | null | undefined,
  fallback: string,
): string {
  const message = error?.message ?? error?.code ?? fallback
  return [message, error?.suggested_action].filter(Boolean).join(' · ')
}

export default function ProjectsPanel({ onReopen, currentName, currentProjectOpen, active, b5Receipt = null, projectScope, projectRevision = null }: ProjectsPanelProps) {
  const [loading, setLoading] = useState(true)
  const [projects, setProjects] = useState<ProjectEntry[]>([])
  const [currentProjectId, setCurrentProjectId] = useState<string | null>(null)
  const [err, setErr] = useState<string | null>(null)
  const [listFailed, setListFailed] = useState(false)
  // The engine refused a project change because the old project's work is still stopping: its sentence, its next step, and the
  // one change to repeat (same project, same name): see lib/projectChangeRefusal.ts. Cleared by the next change that starts.
  const [refused, setRefused] = useState<{ refusal: ProjectChangeRefusal; retry: RetryChange } | null>(null)
  const [q, setQ] = useState('')
  // Which project change runs now (one at a time); the control that started it shows its own busy state.
  const [running, setRunning] = useState<'create' | 'open' | 'folder' | 'close' | 'clear' | null>(null)
  const busy = running !== null
  const [newName, setNewName] = useState('')
  const [folderPath, setFolderPath] = useState('')
  const [receivedPackage, setReceivedPackage] = useState<string | null>(null)
  const [projectMenu, setProjectMenu] = useState<ProjectContextMenuState | null>(null)
  const newRef = useRef<HTMLInputElement | null>(null)
  const loadRequest = useRef(0)

  const load = useCallback(async () => {
    const request = ++loadRequest.current
    setLoading(true)
    // The old list's open identity is unverified until this request succeeds.
    setCurrentProjectId(null)
    setProjectMenu(null)
    setErr(null)
    setListFailed(false)
    const r = await callVerb('project.list', { sort: 'recent' })
    if (request !== loadRequest.current) return
    if (r.ok && r.result) {
      setProjects(r.result.projects)
      setCurrentProjectId(r.result.current_project_id)
    }
    else {
      setErr(explainProjectError(r.error, 'Projects could not be loaded.'))
      setListFailed(true)
    }
    setLoading(false)
  }, [])
  // A global F9 can create a recording project while Projects stays active.
  // Refresh then as well as when the tab is opened so the new project is listed.
  useEffect(() => {
    if (active) void load()
  }, [active, currentName, currentProjectOpen, projectScope, projectRevision, load])

  // Each change returns the refusal when the engine refused it for the stopping work (and keeps it for Try again), else null.
  const openProject = useCallback(
    async (path: string): Promise<ProjectChangeRefusal | null> => {
      setRunning('open')
      setErr(null)
      setListFailed(false)
      const r = await changeProject((cancel) => callVerb('project.open', cancel ? { path, cancel_running_jobs: true } : { path }))
      let refusal: ProjectChangeRefusal | null = null
      if (r.ok) {
        onReopen()
        // Something the open changed (a format larger than Cut makes was
        // reduced): say it where the person sees it, not only to agents.
        for (const warning of r.warnings ?? []) publishUserActionMessage(warning.message, { source: 'project.open', code: warning.code })
      } else if (r.cancelledByChoice) setErr(null)
      else if ((refusal = projectChangeRefusal(r.error))) setRefused({ refusal, retry: () => openProject(path) })
      else if (r.error?.message?.includes('is not a ShellX Cut project')) setErr('That folder is not a ShellX Cut project. Choose a .cutproj project folder.')
      else setErr(explainProjectError(r.error, 'The project could not be opened.'))
      // The notice of an earlier refusal stays (greyed) while its retry runs, and goes with the outcome.
      if (!refusal) setRefused(null)
      setRunning(null)
      return refusal
    },
    [onReopen],
  )
  const reopen = useCallback(
    async (p: ProjectEntry) => {
      if (p.missing || busy) return
      await openProject(p.path)
    },
    [busy, openProject],
  )

  const openFolder = useCallback(async () => {
    if (busy) return
    if (isTauri()) {
      setRunning('folder')
      const path = await pickFolder({ title: 'Open a project folder — ShellX Cut' })
      if (!path) {
        setRunning(null)
        return
      }
      await openProject(path)
      return
    }
    const path = folderPath.trim()
    if (path) await openProject(path)
  }, [busy, folderPath, openProject])

  const chooseReceivedPackage = useCallback(async () => {
    if (busy) return
    try {
      const path = await pickProjectPackage()
      if (path) setReceivedPackage(path)
    } catch {
      setErr('The project package chooser could not open. Try again or restart Cut.')
    }
  }, [busy])

  const createProject = useCallback(async (name: string): Promise<ProjectChangeRefusal | null> => {
    setRunning('create')
    setErr(null)
    // Omit technical format settings: the first video adopts its own geometry
    // and frame rate. Experts can deliberately change the timeline later.
    const r = await changeProject((cancel) => callVerb('project.create', cancel ? { name, cancel_running_jobs: true } : { name }))
    let refusal: ProjectChangeRefusal | null = null
    if (r.ok) {
      setNewName('')
      onReopen()
    } else if (r.cancelledByChoice) {
      setErr(null)
    } else if ((refusal = projectChangeRefusal(r.error))) {
      setRefused({ refusal, retry: () => createProject(name) })
    } else {
      setErr(explainProjectError(r.error, 'The project could not be created.'))
    }
    if (!refusal) setRefused(null)
    setRunning(null)
    return refusal
  }, [onReopen])
  const create = useCallback(async () => {
    const name = newName.trim()
    if (!name || busy) return
    await createProject(name)
  }, [newName, busy, createProject])

  // Close the open project (the project is saved first). Running work someone
  // asked for is named and cancelled only after the person agrees, as for Open.
  const closeProjectNow = useCallback(async (): Promise<ProjectChangeRefusal | null> => {
    setRunning('close')
    setErr(null)
    const r = await changeProject((cancel) => callVerb('project.close', cancel ? { cancel_running_jobs: true } : {}))
    let refusal: ProjectChangeRefusal | null = null
    if (r.ok) onReopen()
    else if (r.cancelledByChoice) setErr(null)
    else if ((refusal = projectChangeRefusal(r.error))) setRefused({ refusal, retry: closeProjectNow })
    else setErr(explainProjectError(r.error, 'The project could not be closed.'))
    if (!refusal) setRefused(null)
    setRunning(null)
    void load()
    return refusal
  }, [load, onReopen])
  const closeProject = useCallback(async () => {
    if (busy) return
    await closeProjectNow()
  }, [busy, closeProjectNow])

  // Forget drops the index entry only - never deletes files on disk.
  const forget = useCallback(
    async (p: ProjectEntry) => {
      await callVerb('project.forget', { id: p.id })
      void load()
    },
    [load],
  )

  // Bulk registry hygiene: forget EVERY entry whose .cutproj is gone from disk
  // (the server re-checks each path at call time - a project on a remounted
  // drive survives). Never deletes files; only the greyed-out ghosts vanish.
  const clearMissing = useCallback(async () => {
    if (busy) return
    setRunning('clear')
    await callVerb('project.forget', { missing: true })
    setRunning(null)
    void load()
  }, [busy, load])

  // Delete PERMANENTLY removes the ShellX Cut project folder. Confirm
  // first - it's destructive. Source media linked from outside the project is never
  // touched by the verb; the server also refuses to delete the currently-open one.
  const del = useCallback(
    async (p: ProjectEntry) => {
      if (!await confirmAction(
        `Delete "${p.name}" permanently?\n\nThis removes the ShellX Cut project from this machine. Original media files are not deleted. This cannot be undone.`,
        { title: 'Delete project permanently?', okLabel: 'Delete project', cancelLabel: 'Keep project' },
      )) return
      const r = await callVerb('project.delete', { id: p.id })
      if (!r.ok) await showMessage(
        explainProjectError(r.error, 'The project could not be deleted.'),
        { title: 'Project was not deleted', kind: 'error' },
      )
      void load()
    },
    [load],
  )

  const needle = q.trim().toLowerCase()
  // A retained list has no verified identity while its refresh is pending or
  // failed. Hide its rows and menu so their actions use only a fresh list.
  const listReady = !loading && !listFailed
  const shown = !listReady ? [] : needle ? projects.filter((p) => p.name.toLowerCase().includes(needle)) : projects
  const missingCount = listReady ? projects.filter((p) => p.missing).length : 0
  const projectMenuTarget = projectMenu ? projects.find((project) => project.id === projectMenu.projectId) ?? null : null
  const nameEmpty = !newName.trim()
  const createAnswer = useControl('projects-create', { 'library.projects-name-empty': nameEmpty })
  const folderPathAnswer = useControl('projects-open-path', { 'field.required-missing': !folderPath.trim() })
  const clearAnswer = useControl('projects-clear-missing', { 'operation.running': missingCount > 0 && busy })

  const header = (
    <>
      {missingCount > 0 && (
        <Button
          size="sm"
          variant="quiet"
          data-cut-action="projects-clear-missing"
          data-cut-projects-clear-missing={missingCount}
          availability={clearAnswer}
          busy={running === 'clear'}
          tooltip="Remove the entries whose project folder no longer exists. Nothing on disk is deleted; a project on a disconnected drive comes back once the drive does."
          onClick={() => void clearMissing()}
        >
          Clear missing ({missingCount})
        </Button>
      )}
      <span className="pj-count" data-cut-projects-count={projects.length}>{projects.length}</span>
    </>
  )

  return (
    <Panel title="Projects" variant="flush" actions={header} className="projects-panel" data-cut-panel="projects" data-cut-projects bodyClassName="pj-body" bodyProps={{ 'data-cut-projects-list': 'true' } as never}>
      <AvailabilityGroup id="projects-change-running" conditions={{ 'operation.running': busy }} blocked="grey">
        {/* New project */}
        <div className="pj-new" data-cut-projects-new>
          <TextField prose
            ref={newRef}
            className="pj-input"
            data-cut-projects-newname
            aria-label="New project name"
            placeholder="New project name…"
            help="Your first video sets the timeline size and frame rate."
            value={newName}
            onChange={(e) => setNewName(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') void create()
            }}
          />
          <Button
            variant="cut"
            className="pj-create-btn"
            data-cut-action="projects-create"
            data-cut-projects-create
            availability={createAnswer}
            busy={running === 'create'}
            onClick={() => void create()}
          >
            Create project
          </Button>
        </div>

        {isTauri() ? (
          <><Button
            variant="secondary"
            data-cut-action="projects-open-folder"
            data-cut-projects-open-folder
            busy={running === 'folder' || running === 'open'}
            onClick={() => void openFolder()}
          >Open project folder…</Button>
          <Button variant="secondary" data-cut-action="project-package-receive" data-cut-package-receive-open
            onClick={() => { void chooseReceivedPackage() }}>Open project package…</Button></>
        ) : (
          <div className="pj-open-path" data-cut-projects-browser-folder>
            <TextField
              prose
              data-cut-projects-folder-path
              aria-label="Project folder path"
              placeholder="Path to a .cutproj folder…"
              value={folderPath}
              onChange={(event) => setFolderPath(event.target.value)}
              onKeyDown={(event) => { if (event.key === 'Enter') void openFolder() }}
            />
            <Button
              variant="secondary"
              data-cut-action="projects-open-path"
              data-cut-projects-open-path
              availability={folderPathAnswer}
              busy={running === 'open'}
              onClick={() => void openFolder()}
            >Open folder</Button>
          </div>
        )}

        {projects.length > 4 && (
          <TextField
            variant="search"
            className="pj-search"
            data-cut-projects-search
            aria-label="Search projects"
            placeholder="Search projects…"
            value={q}
            onChange={(e) => setQ(e.target.value)}
            onClear={() => setQ('')}
            clearProps={{ 'data-cut-action': 'projects-search-clear' } as never}
          />
        )}

        {loading && <Loading label="Loading projects" data-cut-projects-loading />}
        {refused && (
          <ProjectChangeRefusalNotice
            refusal={refused.refusal}
            retry={refused.retry}
            onRefused={(next) => setRefused((current) => (current ? { ...current, refusal: next } : current))}
            onDone={() => setRefused(null)}
          />
        )}
        {err && (
          <Notice tone="error" data-cut-projects-error actions={listFailed ? <Button size="sm" data-cut-action="projects-retry" onClick={() => void load()}>Reload list</Button> : undefined}>{err}</Notice>
        )}
        {!loading && !err && shown.length === 0 && (
          <EmptyState
            data-cut-projects-empty
            text={projects.length === 0
              ? 'No projects yet. Name one above, or drop a video or image anywhere to start.'
              : 'No project matches your search.'}
          />
        )}

        <List label="Projects" lazy className="pj-list">
          {shown.map((p) => (
            <ProjectRow
              key={p.id}
              project={p}
              isCurrent={p.id === currentProjectId}
              onReopen={() => void reopen(p)}
              onForget={() => void forget(p)}
              onDelete={() => void del(p)}
              onCloseProject={() => void closeProject()}
              onMenu={(x, y) => setProjectMenu({ x, y, projectId: p.id })}
            />
          ))}
        </List>
      </AvailabilityGroup>

      <PortableCopy
        key={`${projectScope}:${projectRevision ?? ''}`}
        projectName={currentName}
        b5Receipt={b5Receipt}
        scopeKey={`${projectScope}:${projectRevision ?? ''}`}
        onOpenCopy={(path) => { void openProject(path) }}
        onOpenPackage={setReceivedPackage}
      />

      {receivedPackage && <ReceivedPackage initialPath={receivedPackage} onClose={() => setReceivedPackage(null)}
        onOpen={(path) => { void openProject(path) }} />}

      {projectMenu && listReady && (
        <ProjectContextMenu
          menu={projectMenu}
          project={projectMenuTarget && {
            id: projectMenuTarget.id,
            name: projectMenuTarget.name,
            missing: projectMenuTarget.missing,
            current: projectMenuTarget.id === currentProjectId,
          }}
          busy={busy}
          onReopen={(projectId) => {
            const project = projects.find((candidate) => candidate.id === projectId)
            if (project) void reopen(project)
          }}
          onForget={(projectId) => {
            const project = projects.find((candidate) => candidate.id === projectId)
            if (project) void forget(project)
          }}
          onDelete={(projectId) => {
            const project = projects.find((candidate) => candidate.id === projectId)
            if (project) void del(project)
          }}
          onCloseProject={() => void closeProject()}
          onClose={() => setProjectMenu(null)}
        />
      )}
    </Panel>
  )
}

/** One recent project. A Row with its own buttons: the row opens the project (as the old card button did); a
 * missing folder greys the row's opening with the reason inline, Forget and Delete stay reachable. */
function ProjectRow({ project: p, isCurrent, onReopen, onForget, onDelete, onCloseProject, onMenu }: {
  project: ProjectEntry
  isCurrent: boolean
  onReopen: () => void
  onForget: () => void
  onDelete: () => void
  onCloseProject: () => void
  onMenu: (x: number, y: number) => void
}) {
  const open = useControl('project-open', { 'library.projects-folder-missing': !!p.missing })
  const del = useControl('project-delete', { 'library.projects-delete-open': isCurrent })
  const meta = [fmtAgo(p.last_opened_ms), p.duration_ms ? fmtDur(p.duration_ms) : '', p.clip_count != null ? `${p.clip_count} clip${p.clip_count === 1 ? '' : 's'}` : ''].filter(Boolean).join(' · ')
  return (
    <Row
      rowKey={p.id}
      className={`pj-card${p.missing ? ' pj-card--missing' : ''}${isCurrent ? ' pj-card--current' : ''}`}
      selected={isCurrent}
      role="group"
      data-cut-project-card={p.id}
      data-cut-project-missing={p.missing ? 'true' : 'false'}
      // The ROW is never disabled (its More menu stays an ordinary control): only the row's own action, opening the
      // project, is greyed (`primaryAvailability`). A click anywhere on a usable row still opens it, as before.
      data-cut-action="project-open"
      data-cut-project-open={p.id}
      primaryAvailability={open}
      reasonPlace="inline"
      onActivate={p.missing ? undefined : onReopen}
      tooltip={p.missing ? undefined : `Reopen ${p.name}`}
      onContextMenu={(event) => {
        event.preventDefault()
        onMenu(event.clientX, event.clientY)
      }}
      primary={<span className="pj-open"><span data-cut-project-name>{p.name}{isCurrent && <span className="pj-badge pj-badge--current">open</span>}</span></span>}
      secondary={<span data-cut-project-meta>{meta}</span>}
      actions={(
        <>
          {isCurrent && (
            <Button size="sm" data-cut-action="project-close" data-cut-project-close={p.id} onClick={onCloseProject}>Close project</Button>
          )}
          {/* Forget and Delete live in the row's own menu, on every row, always in view. */}
          <Menu
            side="bottom"
            align="end"
            label={`More for ${p.name}`}
            trigger={<IconButton size="sm" label={`More for ${p.name}`} icon={<Icon name="moreH" size={14} />} aria-haspopup="menu" data-cut-action="project-more" data-cut-project-more={p.id} />}
            items={[
              { label: 'Remove from list', icon: <Icon name="close" size={14} />, onSelect: onForget, 'data-cut-action': 'project-forget', 'data-cut-project-forget': p.id },
              { type: 'separator' },
              { label: 'Delete project…', danger: true, icon: <Icon name="trash" size={14} />, availability: del, onSelect: onDelete, 'data-cut-action': 'project-delete', 'data-cut-project-delete': p.id },
            ]}
          />
        </>
      )}
    />
  )
}
