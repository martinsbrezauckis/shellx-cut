import { messageWithNextStep } from '../lib/jobFailureText'
import { displayMediaPath } from '../lib/mediaPath'
// topbar — 54px app top bar:
//   ✕ ShellX CUT · project.cutproj      [jobs chip]      [Render] [Export]
// Role: brand mark (the canonical traced ShellX X — shared with
// branding/shellx-cut-icon.svg — in ink with the editor-blue playhead
// strike, 20px inline SVG per ), project identity, a live jobs chip
// (seeded via jobs.list so a tab opened mid-render still shows it; folded
// from WS job_progress/render_done after), and the two primary actions:
// Render → render.final{preset, profile?}, Export ▾ → export.xml{format} /
// export.srt. Render carries two small pickers: preset (quality tier,
// default standard) and footage profile (default auto = omit the arg — the
// server default applies and auto-detect PROPOSES in the receipt).
// Both buttons dispatch verbs and report ONLY what the envelope returned
// (transient mono note; no toasts — receipts stay first-class in the rail).
// Callers: App.tsx. Deps: lib/client (verbs), lib/events (jobs), topbar.css.

import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { exportRefusalMessage, RECORDING_EXPORT_REFUSED } from './exportRefusal'
import { callVerb, type PregateReport, type Project, type StoryboardResult } from '../lib/client'
import { envHealthLevel, isFfmpegMissing, type DoctorReport } from '../lib/doctor'
import type { WorkspaceMode } from '../layout/useLayout'
import { RES_PRESETS } from '../lib/formatPresets'
import { oddProjectSize } from '../lib/oddProjectSize'
import { publishUserActionMessage } from '../lib/userActionFeedback'
import { applyExportOutputDirResult, getStoredOutputDir, refreshOutputFolder, setStoredOutputDir, withAuthorizedOutputPath } from '../lib/exportDestination'
import { useOutputFolderStatus } from '../lib/useOutputFolder'
import { activeJobLabel, activeJobProgress } from '../lib/jobPresentation'
import {
  openVideoToolsGuide,
  openVideoToolsSettings,
  recheckVideoTools,
} from '../lib/videoToolsSetup'
import { isTauri, pickFolder, pickOtio } from '../lib/tauri'
import { exportSaveAsWithCurrentFolder } from './exportSaveAs'
import { publishRenameIndexWarning } from './projectRenameFeedback'
import { Availability, availabilitySentence, useAvailability, useControl } from '../lib/availability'
import { Button, IconButton, SplitButton } from '../ds/controls/index'
import { TextField } from '../ds/inputs/index'
import { Menu, Popover } from '../ds/overlays/index'
import { Notice, toast } from '../ds/feedback/index'
import { RenderOptions } from './RenderOptions'
import { ExportMenu } from './ExportMenu'
import { keepHdrConditions } from './keepHdrConditions'
import DirectorModal from '../director/DirectorModal'
import RenderQueueModal from './RenderQueueModal'
import type { RenderQueueOwner } from './useRenderQueueOwner'
import OtioImportModal, { type OtioImportPreview } from './OtioImportModal'
import { BrandMark, Icon } from '../icons'
import ThemeToggle from '../components/ThemeToggle'
import UpdateButton from './UpdateButton'
import StoryboardOverlay from './StoryboardOverlay'
import PreflightWarning from './PreflightWarning'
import ExportWarningNotice, { type ExportWarningNoticeState } from './ExportWarningNotice'
import { refreshedReport, runVideoPreflightAction, withResourceRisks } from './videoPreflight'
import { createExportCheckActionHandler } from '../components/exportChecks/actions'
import { dispatchVerb, seekPlayhead } from '../panels/Review/shared'
import SequenceSwitcher from './SequenceSwitcher'
import { useTopbarJobs } from './useTopbarJobs'
import { WorkspaceModeTabs } from './WorkspaceModeTabs'
import { keepHdrAvailability, type ExportColorMode } from './hdrExport'
import {
  ASYNC_RENDER_IDS,
  EXPORT_OPTIONS,
  type Aspect,
  type FileFormat,
  type Loudness,
  type Preset,
  type Profile,
  type ReframePreset,
} from './model'
import './topbar.css'
import { HintBadge } from '../components/Hint'

export interface TopBarProps {
  project: Project | null
  renderQueueOwner: RenderQueueOwner
  /** Open the music-bed drawer (drives audio.add_music). */
  onOpenMusic?: () => void
  /** Open the audio mixer drawer (level via edit.gain, mute/solo via flags). */
  onOpenMixer?: () => void
  onOpenProjects?: () => void
  onOpenLibrary?: () => void
  onOpenClips?: () => void
  onOpenAutopilot?: () => void
  onOpenAssemble?: () => void
  /** open the Recipes drawer (recipe.list / describe / run). */
  onOpenRecipes?: () => void
  /** Q2: open the Region-mask drawer (drives edit.add_mask — on-canvas blur/pixelate/black). */
  onOpenMask?: () => void
  /** 0.5.0: open the title drawer (drives title.add). */
  onOpenTitle?: () => void
  /** toggle the left review-comment rail (`]`). */
  onToggleComments?: () => void
  /** Whether the comment rail is currently open (drives the pressed state). */
  commentsOpen?: boolean
  /** Open review comment count (badge on the Review button). */
  openCommentCount?: number
  /** Re-fetch project state after project.create (which emits no op_applied). */
  onProjectChanged?: () => void
  /** Reset clip-local editor context after activating a different sequence. */
  onSequenceChanged?: () => void
  /** Live playhead (ms) — the position the Export-menu "Still frame" extracts. */
  playheadMs?: number
  /** Moves the playhead (the Go to place button of an export check). */
  onSeek?: (atMs: number) => void
  /** Active workspace mode and setter. */
  mode?: WorkspaceMode
  onMode?: (m: WorkspaceMode) => void
  /** Open the Setup & tools hub (Settings>Environment panel) — the always-on
   *  home for installing ffmpeg / perception / background removal + version &
   *  about. Same handler as the status-bar env chip. */
  onOpenSetup?: () => void
  /** Environment doctor report — drives the Setup button's health nudge dot
   *  (amber = a degraded card, red = an essential dep missing). */
  doctor?: DoctorReport | null
  /** Toggle the bundled local manual. External docs require an explicit choice. */
  onOpenManual?: () => void
  manualOpen?: boolean
  embeddedManual?: boolean
}

// Timeline composition FORMAT presets — RES_PRESETS / FPS_PRESETS / resKey
// live in lib/formatPresets. New projects auto-adopt the first video; these are
// expert corrections, not quality choices required during project creation.

export default function TopBar({ project, renderQueueOwner, onOpenMusic, onOpenMixer, onOpenProjects, onOpenLibrary, onOpenClips, onOpenAutopilot, onOpenAssemble, onOpenRecipes, onOpenMask, onOpenTitle, onToggleComments, commentsOpen, openCommentCount = 0, onProjectChanged, onSequenceChanged, playheadMs = 0, onSeek, mode = 'edit', onMode, onOpenSetup, doctor = null, onOpenManual, manualOpen = false, embeddedManual }: TopBarProps) {
  const desktopAvailability = useAvailability('shell.desktop')
  // New project + Import moved OUT of the topbar: create lives in the
  // Projects left-tab (panels/Projects), import lives in the Assets tray + Library.

  // Rename refreshes the project snapshot; the title follows server truth.
  const [renaming, setRenaming] = useState(false)
  const [renameVal, setRenameVal] = useState('')
  const commitRename = async () => {
    const name = renameVal.trim()
    setRenaming(false)
    if (!name || name === project?.name) return
    const r = await callVerb('project.rename', { name, rationale: `rename project to "${name}"` })
    if (r.ok) { onProjectChanged?.(); publishRenameIndexWarning(r.warnings) }
    else toast.show({ tone: 'error', title: 'The project could not be renamed.', text: r.error?.message ?? 'The program did not say why.', key: 'project-rename-failed' })
  }

  // Timeline output FORMAT (project.format): resolution + frame rate. Lowering
  // them can make renders + proxies faster on heavy footage.
  const setResolution = async (label: string) => {
    const r = RES_PRESETS.find((x) => x.label === label)
    if (!r) return
    const res = await callVerb('project.format', { width: r.w, height: r.h, rationale: `timeline resolution → ${label}` })
    if (res.ok) { flash(`Timeline size is now ${r.w}×${r.h}.`); onProjectChanged?.() }
    else toast.show({ tone: 'error', title: 'The project size could not be changed.', text: res.error?.message ?? 'The program did not say why.', key: 'project-size-failed' })
  }
  const setFps = async (fps: number) => {
    const res = await callVerb('project.format', { fps, rationale: `timeline frame rate → ${fps}fps` })
    if (res.ok) { flash(`Timeline frame rate is now ${fps} fps.`); onProjectChanged?.() }
    else toast.show({ tone: 'error', title: 'The frame rate could not be changed.', text: res.error?.message ?? 'The program did not say why.', key: 'project-fps-failed' })
  }

  const { jobList, renderRunning } = useTopbarJobs()
  const toolDownloading = jobList.some((job) => job.kind === 'fetch_tool')
  const jobsChipTitle = jobList.length === 0
    ? 'no running jobs'
    : [
        ...jobList.slice(0, 4).map((j) => `${j.display_name || activeJobLabel(j.kind)} · ${activeJobProgress(j)} (${j.job_id})`),
        ...(jobList.length > 4 ? [`+${jobList.length - 4} more running jobs`] : []),
      ].join('\n')
  const projectKey = project
    ? JSON.stringify([project.project_identity?.origin_path_sha256 ?? null, project.project_identity?.project_name ?? project.name])
    : 'no-project'
  const [exportWarnings, setExportWarnings] = useState<{ projectKey: string; notice: ExportWarningNoticeState } | null>(null)
  const exportAttempt = useRef(0)
  const currentProjectKey = useRef<string | null>(projectKey)
  const [menuOpen, setMenuOpen] = useState(false)
  // Chosen export destination folder. The ENGINE holds it (it survives a
  // restart and is shown by the status bar); this is its mirror, cached in
  // localStorage. null = default <project>/exports.
  const [outputDir, setOutputDir] = useState<string | null>(() => {
    return getStoredOutputDir()
  })
  const outputFolder = useOutputFolderStatus()
  const [renderOptsOpen, setRenderOptsOpen] = useState(false)
  const [preset, setPreset] = useState<Preset>('standard')
  const [profile, setProfile] = useState<Profile>('auto')
  const [aspect, setAspect] = useState<Aspect>('project')
  const [reframePreset, setReframePreset] = useState<ReframePreset>('talking_head')
  // render.final output file format (codec/container) + GPU-encoder toggle.
  // Defaults match the server (h264, hardware auto). Only sent on the render.final
  // branch — render.reframe takes neither arg, so its branch stays untouched.
  const [fileFormat, setFileFormat] = useState<FileFormat>('h264')
  const [exportColor, setExportColor] = useState<ExportColorMode>('sdr')
  const [useGpu, setUseGpu] = useState(true)
  // Loudness normalization target (render.final{normalize_loudness}); 'off' = omit.
  const [loudness, setLoudness] = useState<Loudness>('off')
  const hdrStatus = keepHdrAvailability(project, fileFormat, doctor)
  const effectiveColor: ExportColorMode = hdrStatus.available ? exportColor : 'sdr'
  const [directorOpen, setDirectorOpen] = useState(false)
  // Batch-delivery (render.queue) surface — opened from the Export menu.
  const [queueOpen, setQueueOpen] = useState(false)
  useEffect(() => {
    const closeQueue = () => {
      setQueueOpen(false)
      setDirectorOpen(false)
      setRenderOptsOpen(false)
    }
    document.addEventListener(RECORDING_EXPORT_REFUSED, closeQueue)
    return () => document.removeEventListener(RECORDING_EXPORT_REFUSED, closeQueue)
  }, [])
  const [otioPreview, setOtioPreview] = useState<OtioImportPreview | null>(null)
  const [otioBusy, setOtioBusy] = useState(false)
  const [otioError, setOtioError] = useState<string | null>(null)
  // Storyboard ("see the whole edit at a glance") overlay state. Display-only:
  // render.storyboard creates no op (zero-local-mutation contract) — this is a pure view affordance.
  const [sbOpen, setSbOpen] = useState(false)
  const [sbBusy, setSbBusy] = useState(false)
  const [sbResult, setSbResult] = useState<StoryboardResult | null>(null)
  const [sbError, setSbError] = useState<string | null>(null)
  const [preflight, setPreflight] = useState<{ report: PregateReport; actionLabel: string } | null>(null)
  const pendingPreflight = useRef<(() => Promise<void>) | null>(null)
  const pendingPreflightCancel = useRef<(() => void) | null>(null)
  const [exportAnchor, setExportAnchor] = useState<HTMLButtonElement | null>(null)
  const [renderAnchor, setRenderAnchor] = useState<HTMLButtonElement | null>(null)
  const ffmpegMissing = isFfmpegMissing(doctor)

  // Opening the Export menu shows the destination: re-check the folder first,
  // so it never reads fine after it was deleted on disk.
  useEffect(() => {
    if (menuOpen) void refreshOutputFolder()
  }, [menuOpen])

  // Another panel (a step of the rule `render.none-yet`) opens the Export menu through the shared surface route.
  useEffect(() => {
    const onOpenSurface = (e: Event) => {
      if ((e.type === 'cut:open-export-menu' || (e as CustomEvent<{ id?: string }>).detail?.id === 'export-menu') && project) { setRenderOptsOpen(false); setMenuOpen(true) }
    }
    const closeMenus = () => { setMenuOpen(false); setRenderOptsOpen(false) }
    document.addEventListener('cut:open-ui-surface', onOpenSurface)
    document.addEventListener('cut:open-export-menu', onOpenSurface)
    document.addEventListener('cut:close-topbar-menus', closeMenus)
    return () => { document.removeEventListener('cut:open-ui-surface', onOpenSurface); document.removeEventListener('cut:open-export-menu', onOpenSurface); document.removeEventListener('cut:close-topbar-menus', closeMenus) }
  }, [project])

  useEffect(() => {
    const onExportDir = (e: Event) => setOutputDir((e as CustomEvent<string | null>).detail ?? null)
    window.addEventListener('cut:export-output-dir', onExportDir)
    return () => window.removeEventListener('cut:export-output-dir', onExportDir)
  }, [])

  // A session change can unmount this bar while the native Save As dialog remains open.
  // Invalidate its callbacks at commit, even if a new bar opens the same project.
  useLayoutEffect(() => {
    currentProjectKey.current = projectKey
    setExportWarnings(null)
    return () => {
      exportAttempt.current += 1
      currentProjectKey.current = null
    }
  }, [projectKey])


  /** Short notes of the bar are toasts (bottom right, above the status bar): readable at every width, never over a menu.
   * A result leaves by itself; a failure stays until dismissed. The hook `data-cut-topbar-note` stays on the toast. */
  const flash = useCallback((text: string) => {
    const failed = /failed|could not|did not|refus|unreachable|install ffmpeg|install video tools/i.test(text)
    toast.show({ tone: failed ? 'error' : 'info', text, key: `topbar-note|${text}`, attrs: { toast: { 'data-cut-topbar-note': '' } } })
  }, [])
  const openVideoToolsSetup = openVideoToolsSettings
  const exportNeedsFfmpeg = (id: string) =>
    id === 'video' || id === 'audio' || id === 'gif' || id.startsWith('pub_')
  const blockMissingFfmpeg = (action: string) => {
    flash(`Install FFmpeg before ${action}.`)
    return true
  }
  const openPreflight = (report: PregateReport, actionLabel: string, action: () => Promise<void>, onCancel?: () => void) => {
    pendingPreflight.current = action
    pendingPreflightCancel.current = onCancel ?? null
    setPreflight({ report: { ...report, risks: report.risks ?? [] }, actionLabel })
  }
  // The buttons of the check list: go to a place, install the captions tools, or
  // run one check and read the list again.
  const exportCheckActions = createExportCheckActionHandler({
    seek: (atMs) => (onSeek ? onSeek(atMs) : seekPlayhead(atMs)),
    call: dispatchVerb,
    afterCommand: async () => {
      const fresh = await callVerb('verify.pregate', {})
      const next = fresh.ok ? fresh.result : undefined
      if (next) setPreflight((current) => (current ? { ...current, report: refreshedReport(next, current.report) } : current))
    },
  })
  const clearPreflight = () => {
    pendingPreflight.current = null
    pendingPreflightCancel.current = null
    setPreflight(null)
  }
  const cancelPreflight = () => {
    const onCancel = pendingPreflightCancel.current
    clearPreflight()
    onCancel?.()
  }
  const continuePreflight = async () => {
    const action = pendingPreflight.current
    clearPreflight()
    if (action) await action()
  }
  const runVideoPreflight = async (actionLabel: string, action: () => Promise<void>, onCancel?: () => void, isActive?: () => boolean, renderPlanArgs?: Record<string, unknown>) => {
    return runVideoPreflightAction(actionLabel, action, {
      ffmpegMissing,
      // Item 82: a single render also asks for its plan, whose memory and disk
      // warnings join the quality risks in the same dialog.
      check: renderPlanArgs
        ? async () => {
          const [pregate, plan] = await Promise.all([
            callVerb('verify.pregate', {}),
            callVerb('render.final', { ...renderPlanArgs, dry_run: true }).catch(() => null),
          ])
          // An odd project size refuses the render outright: no quality
          // dialog, no "Export anyway"; the odd-size notice has the fix.
          if (plan && !plan.ok && (plan.error?.code === 'odd_project_size' || 'color' in renderPlanArgs)) {
            const way = plan.error?.suggested_action ? ` ${plan.error.suggested_action}` : ''
            return { ok: false, error: plan.error, blocked: `Not rendered: ${plan.error?.message ?? 'render refused'}.${way}` }
          }
          if (!pregate.ok || !plan?.ok) return pregate
          return { ...pregate, result: withResourceRisks(pregate.result, plan.result) }
        }
        : () => callVerb('verify.pregate', {}),
      showWarning: (report, label, pendingAction) => {
        if (isActive?.() !== false) openPreflight(report, label, pendingAction, onCancel)
      },
      note: flash,
    })
  }

  const onRender = async (e: React.MouseEvent<HTMLButtonElement>) => {
    e.currentTarget.blur() // keep Space as the global play/pause key
    const renderArgs = {
      preset,
      format: fileFormat,
      hardware: useGpu ? 'auto' as const : 'off' as const,
      ...(effectiveColor === 'keep_hdr' ? { color: 'keep_hdr' as const } : {}),
      ...(profile !== 'auto' ? { profile } : {}),
      ...(loudness !== 'off' ? { normalize_loudness: Number(loudness) } : {}),
    }
    const startRender = async () => {
      try {
        // A non-project Format = SUBJECT-AWARE reframe (render.reframe): detect+track
        // the subject and follow it with a moving crop, project untouched. Otherwise
        // a normal full render (render.final). 'auto' profile omits the arg.
        const r =
          aspect !== 'project'
            ? await callVerb('render.reframe', {
                aspect,
                preset: reframePreset,
                rationale: `reframe to ${aspect} (${reframePreset})`,
              })
            : await callVerb('render.final', renderArgs)
        if (r.ok) {
          const jobId = (r.result as { job_id?: string })?.job_id
          flash(
            jobId
              ? `${aspect !== 'project' ? `reframe → ${aspect} · ` : 'render · '}${jobId}`
              : aspect !== 'project' ? 'reframe started' : 'render started',
          )
        } else {
          // Prefer the engine's message (e.g. "timeline is empty") over the bare
          // code — it tells the user what to actually do.
          flash(`The ${aspect !== 'project' ? 'reframe' : 'render'} did not start: ${r.error?.message ?? r.error?.code ?? 'the program did not say why'}.`)
        }
      } catch {
        flash(`The ${aspect !== 'project' ? 'reframe' : 'render'} did not start. The program could not be reached.`)
      }
    }
    await runVideoPreflight(
      aspect !== 'project' ? 'reframing video' : 'rendering video',
      startRender,
      undefined,
      undefined,
      aspect !== 'project' ? undefined : renderArgs,
    )
  }

  // "Choose folder…" — native OS folder picker (desktop only) → set + remember.
  const chooseFolder = async () => {
    setMenuOpen(false)
    if (desktopAvailability.state === 'absent') { flash(availabilitySentence('shell.desktop')); return }
    const dir = await pickFolder()
    if (!dir) return
    const result = await applyExportOutputDirResult(dir)
    if (result.ok) {
      setOutputDir(dir)
      setStoredOutputDir(dir)
      void refreshOutputFolder()
      flash(`Exports → ${displayMediaPath(dir)}`)
    } else {
      flash(result.message)
    }
  }
  // Revert to the default project/exports folder.
  const clearFolder = async () => {
    setMenuOpen(false)
    const result = await applyExportOutputDirResult(null)
    if (!result.ok) {
      flash(result.message)
      return
    }
    setStoredOutputDir(null)
    setOutputDir(null)
    flash('Exports → project folder')
  }

  // Read-only preflight first. The modal binds confirmation to source_hash, so a
  // file changed between inspection and replacement is refused by the server.
  const importOtio = useCallback(async () => {
    setMenuOpen(false)
    if (!isTauri()) { flash('Importing a timeline file needs the desktop app.'); return }
    if (!project) { flash('Open a project before importing a timeline.'); return }
    const origin = project.project_identity?.origin_path_sha256
    const path = await pickOtio()
    if (!path) return
    setOtioError(null)
    try {
      const r = await callVerb('import.otio', { path, mode: 'preview', expected_project_origin_sha256: origin })
      if (!r.ok) { flash(messageWithNextStep(r.error, 'The timeline could not be read. Try another file.')); return }
      setOtioPreview({ ...(r.result as OtioImportPreview), projectOrigin: origin })
    } catch {
      flash('The timeline could not be read. The program could not be reached.')
    }
  }, [flash, project])

  useEffect(() => {
    const onImportOtio = () => void importOtio()
    document.addEventListener('cut:import-otio', onImportOtio)
    return () => document.removeEventListener('cut:import-otio', onImportOtio)
  }, [importOtio])

  const confirmOtio = async () => {
    if (!otioPreview || otioBusy) return
    setOtioBusy(true)
    setOtioError(null)
    try {
      const r = await callVerb('import.otio', {
        path: otioPreview.path,
        mode: 'replace',
        expected_hash: otioPreview.source_hash,
        expected_project_origin_sha256: otioPreview.projectOrigin,
        rationale: 'confirmed OTIO preview in the desktop app',
      })
      if (!r.ok) {
        setOtioError([r.error?.message, r.error?.suggested_action].filter(Boolean).join(' · ') || 'Import failed')
        return
      }
      const res = r.result as { tracks_created?: number; clips_inserted?: number; missing_clips?: number }
      setOtioPreview(null)
      flash(`Imported timeline — ${res?.clips_inserted ?? 0} clips on ${res?.tracks_created ?? 0} tracks${res?.missing_clips ? ` · ${res.missing_clips} offline` : ''}`)
      onProjectChanged?.()
      document.dispatchEvent(new CustomEvent('cut:show-composed'))
    } catch {
      setOtioError('Import failed: server unreachable')
    } finally {
      setOtioBusy(false)
    }
  }

  const onExport = async (opt: (typeof EXPORT_OPTIONS)[number], explicitPath?: string, startingKey = projectKey, startingOrigin = project?.project_identity?.origin_path_sha256) => {
    setMenuOpen(false)
    if (startingKey !== currentProjectKey.current) { flash('The project changed. Choose Export again.'); return }
    const attempt = ++exportAttempt.current
    setExportWarnings(null)
    const assertActive = () => {
      if (startingKey !== currentProjectKey.current) throw new Error('The project changed. Choose Export again.')
    }
    const startExport = async () => {
      try {
        assertActive()
        // The destination helper restores the temporary Save As folder.
        const r = await withAuthorizedOutputPath(explicitPath, async () => {
          assertActive()
          return opt.id === 'frame'
            ? callVerb('export.frame', {
              at_ms: Math.max(0, Math.round(playheadMs ?? 0)),
              ...(explicitPath ? { path: explicitPath } : {}),
              expected_project_origin_sha256: startingOrigin,
            })
            : opt.group === 'publish' || opt.id === 'video'
              ? opt.run(explicitPath, profile === 'auto' ? undefined : profile, startingOrigin)
              : opt.run(explicitPath, undefined, startingOrigin)
        }, { assertActive, origin: startingOrigin })
        if (attempt !== exportAttempt.current || projectKey !== currentProjectKey.current) return
        if (r.ok) {
          // Async renders ('video' + platform publishes) return a job_id, not a
          // path → tell the user where the finished file + its Download button land.
          if (ASYNC_RENDER_IDS.has(opt.id)) {
            const res = r.result as { job_id?: string; publish?: { label?: string } }
            const jobId = res?.job_id
            // Publish entries echo the platform label (export.publish result.publish).
            const what = res?.publish?.label ? `exporting a local file for ${res.publish.label}` : 'rendering video'
            flash(jobId ? `${what} · ${jobId} — Download from the Review tab when done` : `${what} — see Review tab`)
          } else {
            const path = (r.result as { path?: string })?.path
            flash(path ? `exported → ${displayMediaPath(path)}` : 'exported')
            if (opt.group === 'interchange' && r.warnings?.length) {
              setExportWarnings({
                projectKey,
                notice: {
                  filename: path ? path.split(/[\\/]/).filter(Boolean).at(-1) ?? null : null,
                  warnings: r.warnings.map(({ code, message }) => ({ code, message })),
                },
              })
            }
          }
        } else {
          // The engine's message names the fix (e.g. "run captions.generate
          // first") — far more useful than the bare error code.
          const message = exportRefusalMessage(r.error)
          flash(message)
          // callVerb publishes the shared persistent delivery refusal notice.
        }
      } catch (error) {
        if (attempt === exportAttempt.current && projectKey === currentProjectKey.current) {
          flash(`The export did not finish: ${error instanceof Error ? error.message : 'the program could not be reached'}.`)
        }
      }
    }
    if (exportNeedsFfmpeg(opt.id)) {
      await runVideoPreflight(`exporting ${opt.label}`, startExport, undefined, () => startingKey === currentProjectKey.current)
    } else {
      await startExport()
    }
  }
  const onExportSaveAs = async (opt: (typeof EXPORT_OPTIONS)[number]) => {
    if (ffmpegMissing && exportNeedsFfmpeg(opt.id) && blockMissingFfmpeg(`exporting ${opt.label}`)) return
    if (desktopAvailability.state === 'absent') { flash(availabilitySentence('shell.desktop')); return }
    await exportSaveAsWithCurrentFolder(opt, { key: projectKey, origin: project?.project_identity?.origin_path_sha256 },
      () => currentProjectKey.current, (path, key, origin) => onExport(opt, path, key, origin), flash,
      /^Linux/.test(navigator.platform))
  }

  // Storyboard: open the overlay immediately (busy state) and ask the engine for
  // a 12-frame inline contact sheet. inline:true → the JPEG comes back as base64
  // in the envelope, so the overlay renders it directly (no extra /api fetch).
  // Pure view — no op is created (zero-local-mutation contract); a verb error (e.g. empty timeline)
  // is surfaced honestly in the overlay, never thrown away.
  const onStoryboard = async (e: React.MouseEvent<HTMLButtonElement>) => {
    e.currentTarget.blur() // keep Space as the global play/pause key
    if (sbBusy) return
    setSbOpen(true)
    setSbBusy(true)
    setSbResult(null)
    setSbError(null)
    try {
      const r = await callVerb('render.storyboard', { count: 12, inline: true })
      if (r.ok && r.result) {
        setSbResult(r.result)
      } else {
        // The engine's message is the most useful thing we can show ("timeline
        // is empty", …); fall back to the code, then a generic line.
        setSbError(r.error?.message ?? r.error?.code ?? 'timeline contact sheet failed')
      }
    } catch {
      setSbError('server unreachable')
    } finally {
      setSbBusy(false)
    }
  }

  const closeStoryboard = () => {
    setSbOpen(false)
    // Drop the (potentially large) base64 sheet so it isn't retained while closed.
    setSbResult(null)
    setSbError(null)
  }

  const odd = !!oddProjectSize(project?.settings)
  // One answer per greyed control; the first condition that holds decides (written order).
  const renderAnswer = useControl('render-btn', {
    'project.none': !project,
    'topbar.render-running': renderRunning,
    'tools.video-missing': ffmpegMissing,
    'export.odd-size': odd,
  })
  const optionsAnswer = useControl('render-opts', { 'project.none': !project })
  const exportAnswer = useControl('export-btn', { 'project.none': !project })
  // A press on a greyed Render, options arrow or Export with no project says the reason as a message that carries the
  // step (the tooltip cannot draw a button): the press reaches this wrapper even though the control ignores it.
  const offerProjects = () => {
    if (project || renderAnswer.state === 'ready' || renderAnswer.rule !== 'project.none') return
    publishUserActionMessage(renderAnswer.reason, { source: 'app', code: 'not_now', step: { label: 'Open Projects', run: () => onOpenProjects?.() } })
  }
  const hdrConditions = keepHdrConditions(project, fileFormat, doctor)
  const health = envHealthLevel(doctor)

  return (
    <header className="tb" data-panel="topbar" data-cut-panel="topbar">
      <div className="tb-brand">
        <BrandMark />
        {/* Brand line: the fixed "ShellX CUT" wordmark + the (truncating) project name. .tb-title is a flex row so the
            wordmark stays put (flex:none) and ONLY the project name yields/ellipsizes under width pressure. */}
        <span className="tb-title">
          <span className="tb-wordmark">ShellX CUT</span>
          {project ? (
            renaming ? (
              <span className="tb-proj tb-proj--editing">
                <TextField size="sm" variant="mono"
                  data-cut-project-rename
                  aria-label="Project name"
                  autoFocus
                  value={renameVal}
                  onChange={(e) => setRenameVal(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') void commitRename()
                    else if (e.key === 'Escape') setRenaming(false)
                  }}
                  onBlur={() => void commitRename()}
                />.cutproj
              </span>
            ) : (
              <Button
                variant="quiet"
                size="sm"
                className="tb-proj tb-proj--btn"
                data-cut-project
                tooltip={`${project.name}.cutproj — click to rename`}
                onClick={() => { setRenameVal(project.name); setRenaming(true) }}
              >
                · {project.name}<span className="tb-proj-ext">.cutproj</span>
              </Button>
            )
          ) : (
            <span className="tb-proj tb-proj--none" data-cut-project>· no project</span>
          )}
        </span>
      </div>

      {project && (
        <SequenceSwitcher
          project={project}
          onProjectChanged={onProjectChanged}
          onSequenceChanged={onSequenceChanged}
        />
      )}

      <WorkspaceModeTabs mode={mode} onMode={onMode} />

      {/* Primary nav: Projects + Library + Settings + Manual. New and Import live in the Projects tab and the Assets tray. */}
      <Button
        size="sm"
        className="tb-nav"
        icon={<Icon name="projectOpen" size={16} tone="brand" />}
        data-cut-projects-btn
        data-cut-manual-id="cut.top.projects"
        aria-label="Projects"
        tooltip="Projects — browse, reopen, or create a project (opens the left sidebar)"
        onClick={(e) => { e.currentTarget.blur(); onOpenProjects?.() }}
      >
        <span className="tb-nav-label">Projects</span>
      </Button>
      <Button
        size="sm"
        className={`tb-nav${mode === 'library' ? ' tb-nav--active' : ''}`}
        icon={<Icon name="library" size={16} tone="asset" />}
        data-cut-library-btn
        data-cut-manual-id="cut.top.library"
        aria-label="Library"
        pressed={mode === 'library'}
        tooltip={mode === 'library' ? 'Return to Edit' : 'Library — browse reusable media across every project'}
        onClick={(e) => { e.currentTarget.blur(); onOpenLibrary?.() }}
      >
        <span className="tb-nav-label">Library</span>
      </Button>
      {/* Settings hub: a health DOT nudges when a card is degraded (amber) or an essential tool is missing (red). */}
      <Button
        size="sm"
        className="tb-nav"
        icon={<Icon name="settings" size={16} tone="brand" />}
        data-cut-setup-btn
        data-cut-settings-btn
        data-cut-manual-id="cut.top.settings"
        data-cut-setup-health={health}
        aria-label="Settings"
        tooltip="Settings — export folder, recordings, installable tools, captions, app info"
        onClick={() => onOpenSetup?.()}
      >
        <span className="tb-nav-label">Settings</span>
        <span className="tb-nav-status" data-cut-setup-dot={health} aria-hidden="true" />
      </Button>

      {/* Keep the always-present theme control before the changing manual action. */}
      <ThemeToggle variant="icon" />
      <Availability rule="manual.toggle" subject={{ embeddedManual }}>
        <Button
          size="sm"
          className="tb-nav"
          icon={<Icon name="manual" size={16} tone="brand" />}
          data-cut-action="manual-toggle"
          data-cut-manual-link
          data-cut-manual-id="cut.top.manual"
          aria-label="Manual"
          pressed={manualOpen}
          tooltip={manualOpen ? 'Close the bundled ShellX Cut manual' : 'Manual — browse and reveal Cut features'}
          onClick={(e) => { e.currentTarget.blur(); onOpenManual?.() }}
        >
          <span className="tb-nav-label">Manual</span>
        </Button>
      </Availability>

      <span className="tb-spacer" />

      {/* Quiet update nudge: renders ONLY while the desktop shell reports an available signed release. */}
      <UpdateButton />

      {/* While the video tool downloads the jobs chip below is the ONE note about it (its progress), so "needed" steps aside. */}
      {ffmpegMissing && !toolDownloading && (
        <div className="tb-ffmpeg-slot" data-cut-export-ffmpeg-slot>
          <Notice tone="warning" form="compact" truncate className="tb-ffmpeg-setup" data-cut-export-ffmpeg-setup live="polite"
            actions={
              <>
                <span className="tb-ffmpeg-install">
                  <Button size="sm" data-cut-export-install-ffmpeg tooltip="Open Video processing in Settings to install or choose FFmpeg" onClick={openVideoToolsSetup}>Settings</Button>
                </span>
                <span className="tb-ffmpeg-inline">
                  <Button size="sm" data-cut-export-ffmpeg-guide tooltip="Open the FFmpeg setup guide" onClick={openVideoToolsGuide}>Guide</Button>
                  <Button size="sm" data-cut-export-ffmpeg-recheck tooltip="Check video tools again after installing FFmpeg" onClick={recheckVideoTools}>Check again</Button>
                </span>
                {/* The note keeps ONE line. The buttons it has no room for live in this menu; see topbar.css (tb-ffmpeg-slot). */}
                <span className="tb-ffmpeg-overflow">
                  <Menu
                    label="More about video tools"
                    trigger={<IconButton size="sm" icon={<Icon name="moreH" size={14} />} label="More about video tools" data-cut-export-ffmpeg-more />}
                    items={[
                      { label: 'Settings', onSelect: openVideoToolsSetup, 'data-cut-export-install-ffmpeg': '' },
                      { label: 'Guide', onSelect: openVideoToolsGuide, 'data-cut-export-ffmpeg-guide': '' },
                      { label: 'Check again', onSelect: recheckVideoTools, 'data-cut-export-ffmpeg-recheck': '' },
                    ]}
                  />
                </span>
              </>
            }
          >
            FFmpeg needed
          </Notice>
        </div>
      )}

      <span className="tb-jobs">
        <HintBadge
          status={jobList.length ? 'running' : 'neutral'}
          className="ds-focusable"
          tabIndex={jobList.length ? 0 : undefined}
          data-cut-jobs-chip={jobList.length}
          tip={jobsChipTitle}
        >
          {jobList.length === 0
            ? 'idle'
            : jobList.length === 1
              ? `${jobList[0].display_name || activeJobLabel(jobList[0].kind)} · ${activeJobProgress(jobList[0])}`
              : `${jobList.length} jobs ${Math.round((jobList.reduce((s, j) => s + j.progress, 0) / jobList.length) * 100)}%`}
        </HintBadge>
      </span>

      {/* Tool launchers: icon-only, tooltip, grouped. With no project the nine project tools are not drawn (every one
          would be grey for the same reason; the panels below already say how to begin). Recipes works without a project. */}
      <div className="tb-tools" data-cut-toolbar>
        {project && (
          <>
            <IconButton size="sm" data-cut-title-btn data-cut-manual-id="cut.header.title" label="Title" tooltip="Add an animated lower-third or intro card"
              icon={<Icon name="text" size={18} tone="brand" />} onClick={(e) => { e.currentTarget.blur(); onOpenTitle?.() }} />
            <IconButton size="sm" data-cut-shape-btn data-cut-manual-id="cut.header.shape" label="Shape" tooltip="Add a rectangle, ellipse, line, arrow, or callout"
              icon={<Icon name="shape" size={18} tone="brand" />} onClick={(e) => { e.currentTarget.blur(); document.dispatchEvent(new CustomEvent('cut:open-shape')) }} />
            <IconButton size="sm" data-cut-mask-btn data-cut-manual-id="cut.header.region_mask" label="Region mask" tooltip="Region mask — blur, pixelate, or cover an area of a selected clip"
              icon={<Icon name="mask" size={18} tone="brand" />} onClick={(e) => { e.currentTarget.blur(); onOpenMask?.() }} />
            <IconButton size="sm" data-cut-music-btn data-cut-manual-id="cut.header.music" label="Music bed" tooltip="Add music under the edit and lower it beneath speech"
              icon={<Icon name="music" size={18} tone="audio" />} onClick={(e) => { e.currentTarget.blur(); onOpenMusic?.() }} />
            <IconButton size="sm" data-cut-mixer-btn data-cut-manual-id="cut.header.mixer" label="Audio mixer" tooltip="Mix each track's level, pan, mute, and solo"
              icon={<Icon name="mixer" size={18} tone="audio" />} onClick={(e) => { e.currentTarget.blur(); onOpenMixer?.() }} />
            <IconButton size="sm" data-cut-clips-btn data-cut-manual-id="cut.header.repurpose" label="Repurpose into shorts" tooltip="Repurpose into shorts — best moments → render and validate a package per platform"
              icon={<Icon name="split" size={18} tone="brand" />} onClick={(e) => { e.currentTarget.blur(); onOpenClips?.() }} />
            <IconButton size="sm" data-cut-autopilot-btn data-cut-manual-id="cut.header.autopilot" label="Autopilot" tooltip="Render, review quality, and apply safe automatic fixes"
              icon={<Icon name="autopilot" size={18} tone="brand" />} onClick={(e) => { e.currentTarget.blur(); onOpenAutopilot?.() }} />
            <IconButton size="sm" data-cut-assemble-btn data-cut-manual-id="cut.header.assemble" label="Assemble with AI" tooltip="Find the best moments, match a script to footage, or fill a slot with b-roll"
              icon={<Icon name="effect" size={18} tone="brand" />} onClick={(e) => { e.currentTarget.blur(); onOpenAssemble?.() }} />
            <IconButton size="sm" data-cut-storyboard-btn data-cut-manual-id="cut.header.storyboard" label="Timeline contact sheet" tooltip="Create a contact sheet of the whole edit"
              busy={sbBusy} icon={<Icon name="gridDense" size={18} />} onClick={onStoryboard} />
          </>
        )}
        {/* Recipes: recipe.list / describe are project-free reads, so a person can BROWSE the workflows before opening a
            project. Run and Preview inside the drawer need a project. */}
        <IconButton size="sm" data-cut-recipes-btn data-cut-manual-id="cut.header.recipes" label="Recipes" tooltip="Recipes — guided workflows for common edits; preview the steps before running"
          icon={<Icon name="bolt" size={18} tone="brand" />} onClick={(e) => { e.currentTarget.blur(); onOpenRecipes?.() }} />

        <span className="tb-divider" aria-hidden="true" />

        <span className="tb-comments">
          <IconButton
            size="sm"
            data-cut-comments-btn
            data-cut-manual-id="cut.header.comments"
            pressed={!!commentsOpen}
            label="Review comments"
            tooltip="Review comments — leave a timecoded note, the agent drafts the edit"
            shortcut="Ctrl/Cmd+Shift+C"
            icon={<Icon name="comment" size={18} />}
            onClick={(e) => { e.currentTarget.blur(); onToggleComments?.() }}
          />
          {openCommentCount > 0 && <span className="tb-badge" data-cut-comments-badge>{openCommentCount}</span>}
        </span>
      </div>

      {/* Focus both popover triggers on click so WebKit also has an opener to restore on Escape. */}
      <div className="tb-render" onClickCapture={offerProjects}>
        <Button
          size="sm"
          className={`tb-gpu${useGpu ? ' tb-gpu--on' : ''}`}
          icon={<Icon name="bolt" size={14} />}
          data-cut-gpu-toggle aria-label="Faster exports"
          data-cut-manual-id="cut.header.gpu"
          data-cut-gpu-on={useGpu || undefined}
          pressed={useGpu}
          tooltip={useGpu ? 'Faster exports are on. Turn off to get the same result every time.' : 'Faster exports are off. Turn on to use the graphics card when there is one.'}
          onClick={() => setUseGpu((g) => !g)}
        >
          <span className="tb-gpu-label">Faster {useGpu ? 'on' : 'off'}</span>
        </Button>
        <SplitButton
          variant="primary"
          size="sm"
          className="tb-render-go"
          data-cut-action="render-btn"
          data-cut-render-btn
          availability={renderAnswer}
          busy={renderRunning ? 'quiet' : undefined}
          tooltip="Render the current timeline"
          onClick={onRender}
          menuLabel="Render options"
          menuTooltip="Render options — format, quality, content type for quality checks"
          menuAvailability={optionsAnswer}
          menuOpen={renderOptsOpen}
          onMenuOpenChange={(open) => { setMenuOpen(false); setRenderOptsOpen(open) }}
          menuRef={setRenderAnchor}
          menuProps={{
            ...{ 'data-cut-action': 'render-opts', 'data-cut-render-opts': '', 'data-cut-manual-id': 'cut.top.render' },
            onClick: (event) => event.currentTarget.focus(),
          }}
        >
          {renderRunning ? 'Rendering…' : 'Render'}
        </SplitButton>
        <Popover
          open={renderOptsOpen && !!project}
          anchor={renderAnchor}
          align="end"
          size="lg" aria-label="Render options"
          className="tb-render-menu"
          onClose={() => setRenderOptsOpen(false)}
        >
          <RenderOptions
            project={project}
            renderRunning={renderRunning}
            aspect={aspect}
            onAspect={setAspect}
            preset={preset}
            onPreset={setPreset}
            fileFormat={fileFormat}
            onFileFormat={setFileFormat}
            color={exportColor}
            onColor={setExportColor}
            hdr={hdrStatus}
            hdrConditions={hdrConditions}
            useGpu={useGpu}
            onUseGpu={setUseGpu}
            profile={profile}
            onProfile={setProfile}
            loudness={loudness}
            onLoudness={setLoudness}
            reframePreset={reframePreset}
            onReframePreset={setReframePreset}
            onResolution={(label) => void setResolution(label)}
            onFps={(fps) => void setFps(fps)}
            onDirect={() => { setRenderOptsOpen(false); setDirectorOpen(true) }}
          />
        </Popover>
      </div>

      <div className="tb-export" onClickCapture={offerProjects}>
        <Button
          ref={setExportAnchor}
          size="sm"
          className="tb-export-btn"
          data-cut-action="export-btn"
          data-cut-export-btn
          data-cut-manual-id="cut.top.export"
          aria-expanded={menuOpen}
          availability={exportAnswer}
          tooltip="Export a finished file, captions, audio, or timeline interchange"
          iconRight={<Icon name="chevronDown" size={14} className="tb-caret" />}
          onClick={(event) => { event.currentTarget.focus(); setRenderOptsOpen(false); setMenuOpen((o) => !o) }}
        >
          Export
        </Button>
        <Popover
          open={menuOpen && !!project}
          anchor={exportAnchor}
          align="end"
          size="lg" aria-label="Export options"
          className="tb-menu"
          onClose={() => setMenuOpen(false)}
        >
          <ExportMenu
            outputDir={outputDir}
            outputFolder={outputFolder}
            profile={profile}
            onProfile={setProfile}
            videoToolsMissing={ffmpegMissing}
            oddProjectSize={odd}
            onQueue={() => { setMenuOpen(false); setQueueOpen(true) }}
            onChooseFolder={() => void chooseFolder()}
            onClearFolder={() => void clearFolder()}
            onExport={(opt) => void onExport(opt)}
            onSaveAs={(opt) => void onExportSaveAs(opt)}
            onInstallTools={() => { setMenuOpen(false); openVideoToolsSetup() }}
          />
        </Popover>
        {!menuOpen && exportWarnings?.projectKey === projectKey && <ExportWarningNotice {...exportWarnings.notice} onDismiss={() => setExportWarnings(null)} />}
      </div>

      {/* Storyboard contact-sheet dialog: mounted only while open. */}
      {sbOpen && (
        <StoryboardOverlay busy={sbBusy} result={sbResult} error={sbError} onClose={closeStoryboard} />
      )}
      {/* Director-model reframe surface — drives render.direct → pick → reframe → QC. */}
      {directorOpen && aspect !== 'project' && (
        <DirectorModal aspect={aspect} preset={reframePreset} onClose={() => setDirectorOpen(false)} />
      )}
      {/* Batch-delivery queue (render.queue) — opened from the Export menu. */}
      {queueOpen && <RenderQueueModal owner={renderQueueOwner} videoToolsMissing={ffmpegMissing} oddProjectSize={odd} onClose={() => { cancelPreflight(); setQueueOpen(false) }} onPreflight={runVideoPreflight} />}
      {otioPreview && (
        <OtioImportModal
          preview={otioPreview}
          busy={otioBusy}
          error={otioError}
          onCancel={() => { if (!otioBusy) { setOtioPreview(null); setOtioError(null) } }}
          onConfirm={() => void confirmOtio()}
        />
      )}
      {preflight && (
        <PreflightWarning
          report={preflight.report}
          actionLabel={preflight.actionLabel}
          onCancel={cancelPreflight}
          onContinue={() => void continuePreflight()}
          onAction={exportCheckActions}
        />
      )}
    </header>
  )
}
