import { useEffect, useMemo, useRef, useState } from 'react'
import {
  callVerb,
  type GenerateFromPromptResult,
  type GenerateInsertResult,
  type GeneratePreviewResult,
  type GenerateStoryboardResult,
  type GenerateTemplateManifest,
  type GenerateTemplateSummary,
  type Project,
} from '../../lib/client'
import GenerateAssetSurface from '../Generate'
import PromptPanel from './PromptPanel'
import StoryboardPanel from './StoryboardPanel'
import TemplatePanel from './TemplatePanel'
import WorkspaceTabs from './WorkspaceTabs'
import {
  failure,
  failureFromError,
  missingRequired,
  promptTemplateHint,
  seedParams,
  serializeParams,
  templateListResultFrom,
  templateManifestFrom,
  type Failure,
  type GenerateWorkspaceTab,
  type KindFilter,
  type ParamValues,
  type PromptAgent,
  type PromptPolicy,
  type StoryboardMode,
} from './model'
import { GenerateRequestScopeGuard } from './generateRequestScope'
import './generateTemplates.css'

export type { GenerateWorkspaceTab } from './model'

interface GenerateTemplatesWorkspaceProps {
  project: Project | null
  /** Monotonic App identity; makes a prior project's pending adapter result inert. */
  projectScope: number
  playheadMs: number
  selectedClipId?: string | null
  onInserted?: () => void
  activeTab?: GenerateWorkspaceTab
  onTab?: (tab: GenerateWorkspaceTab) => void
}

export default function GenerateTemplatesWorkspace({ project, projectScope, playheadMs, selectedClipId, onInserted, activeTab, onTab }: GenerateTemplatesWorkspaceProps) {
  const [localTab, setLocalTab] = useState<GenerateWorkspaceTab>('templates')
  const tab = activeTab ?? localTab
  const templateRequestGuard = useRef(new GenerateRequestScopeGuard(projectScope))
  const promptRequestGuard = useRef(new GenerateRequestScopeGuard(projectScope))
  const storyboardRequestGuard = useRef(new GenerateRequestScopeGuard(projectScope))
  templateRequestGuard.current.setProjectScope(projectScope)
  promptRequestGuard.current.setProjectScope(projectScope)
  storyboardRequestGuard.current.setProjectScope(projectScope)
  const selectTab = (next: GenerateWorkspaceTab) => {
    if (onTab) onTab(next)
    else setLocalTab(next)
  }
  const [kind, setKind] = useState<KindFilter>('all')
  const [query, setQuery] = useState('')
  const [templates, setTemplates] = useState<GenerateTemplateSummary[]>([])
  const [selectedId, setSelectedId] = useState<string | null>(null)
  // The Templates tab selects a default card for preview controls. Only a
  // person's explicit catalog choice should constrain the prompt planner.
  const [explicitTemplateId, setExplicitTemplateId] = useState<string | null>(null)
  const [manifest, setManifest] = useState<GenerateTemplateManifest | null>(null)
  const [params, setParams] = useState<ParamValues>({})
  const [atMs, setAtMs] = useState(Math.max(0, Math.round(playheadMs)))
  const [atTouched, setAtTouched] = useState(false)
  const [loadingList, setLoadingList] = useState(false)
  const [loadingManifest, setLoadingManifest] = useState(false)
  const [busy, setBusy] = useState<'preview' | 'insert' | null>(null)
  const [error, setError] = useState<Failure | null>(null)
  const [listFailed, setListFailed] = useState(false)
  const [listReload, setListReload] = useState(0)
  const [preview, setPreview] = useState<GeneratePreviewResult | null>(null)
  const [insertResult, setInsertResult] = useState<GenerateInsertResult | null>(null)
  const [promptText, setPromptText] = useState('')
  const [promptPolicy, setPromptPolicy] = useState<PromptPolicy>('preview')
  const [promptAgent, setPromptAgent] = useState<PromptAgent>('auto')
  const [promptBusy, setPromptBusy] = useState(false)
  const [promptResult, setPromptResult] = useState<GenerateFromPromptResult | null>(null)
  const [storyboardInput, setStoryboardInput] = useState('')
  const [storyboardMode, setStoryboardMode] = useState<StoryboardMode>('quick_prompt')
  const [storyboardAgent, setStoryboardAgent] = useState<PromptAgent>('auto')
  const [storyboardAnswers, setStoryboardAnswers] = useState<Record<string, string>>({})
  const [storyboardBusy, setStoryboardBusy] = useState<PromptPolicy | null>(null)
  const [storyboardResult, setStoryboardResult] = useState<GenerateStoryboardResult | null>(null)
  const [storyboardError, setStoryboardError] = useState<Failure | null>(null)

  useEffect(() => {
    setBusy(null)
    setPreview(null)
    setInsertResult(null)
    setPromptBusy(false)
    setPromptResult(null)
    setError(null)
    setStoryboardBusy(null)
    setStoryboardResult(null)
    setStoryboardAnswers({})
    setStoryboardError(null)
  }, [projectScope])

  // The rail stacks the parameters above the evidence pane: after a run finishes, bring the result into view.
  useEffect(() => {
    if (!preview && !insertResult) return
    document.querySelector('[data-cut-generate-template-preview-pane]')?.scrollIntoView({ block: 'nearest', behavior: 'smooth' })
  }, [preview, insertResult])

  useEffect(() => {
    if (!atTouched) setAtMs(Math.max(0, Math.round(playheadMs)))
  }, [playheadMs, atTouched])

  useEffect(() => {
    let alive = true
    const timer = window.setTimeout(() => {
      setLoadingList(true)
      setListFailed(false)
      setError(null)
      void callVerb('generate.list', {
        kind,
        source: 'all',
        query: query.trim() || undefined,
      }).then((r) => {
        if (!alive) return
        const listResult = r.ok ? templateListResultFrom(r.result) : null
        if (listResult) {
          const next = listResult.templates
          setTemplates(next)
          setSelectedId((current) => {
            if (current && next.some((t) => t.id === current)) return current
            return next.find((t) => t.id === 'builtin.lower-third.clean')?.id ?? next[0]?.id ?? null
          })
        } else if (r.ok) {
          setTemplates([])
          setSelectedId(null)
          setListFailed(true)
        } else {
          setTemplates([])
          setSelectedId(null)
          setListFailed(true)
        }
      }).catch(() => {
        if (!alive) return
        setTemplates([])
        setSelectedId(null)
        setListFailed(true)
      }).finally(() => {
        if (alive) setLoadingList(false)
      })
    }, 120)
    return () => {
      alive = false
      window.clearTimeout(timer)
    }
  }, [kind, query, listReload])

  useEffect(() => {
    if (!selectedId) {
      setManifest(null)
      setParams({})
      return
    }
    let alive = true
    setLoadingManifest(true)
    setError(null)
    setPreview(null)
    setInsertResult(null)
    void callVerb('generate.describe', { id: selectedId }).then((r) => {
      if (!alive) return
      const manifestResult = r.ok ? templateManifestFrom(r.result) : null
      if (manifestResult) {
          setManifest(manifestResult)
          setParams(seedParams(manifestResult))
      } else if (r.ok) {
        setManifest(null)
        setParams({})
        setError(failure('This template did not load. Try again.'))
      } else {
        setManifest(null)
        setParams({})
        setError(failure(r.error?.message ?? 'This template did not load. Try again.', r.error?.code ?? 'failed'))
      }
    }).catch(() => {
      if (!alive) return
      setManifest(null)
      setParams({})
      setError(failure('This template did not load. Try again.'))
    }).finally(() => {
      if (alive) setLoadingManifest(false)
    })
    return () => { alive = false }
  }, [selectedId])

  const missing = useMemo(() => missingRequired(manifest, params), [manifest, params])
  const selectedTemplate = templates.find((t) => t.id === selectedId) ?? null
  const promptTemplateId = promptTemplateHint(selectedId, explicitTemplateId)

  const setParam = (name: string, value: unknown) => {
    setParams((p) => ({ ...p, [name]: value }))
    setPreview(null)
    setInsertResult(null)
    setError(null)
  }

  const showEmptyField = () => {
    const first = missingRequired(manifest, params)[0]
    window.requestAnimationFrame(() => {
      const field = Array.from(document.querySelectorAll<HTMLElement>('[data-cut-generate-param]'))
        .find((element) => element.dataset.cutGenerateParam === first)
      field?.scrollIntoView({ block: 'center', behavior: 'smooth' })
      field?.focus({ preventScroll: true })
    })
  }

  // The buttons grey themselves for a missing project or empty required fields, so these
  // checks only guard a route that skips the button. A template that is still loading is
  // not greyed (it lasts well under a second: greying would blink): the click refuses.
  const validateForAction = () => {
    if (loadingManifest) {
      setError(failure('Wait for the template to load.'))
      return null
    }
    if (!manifest) {
      setError(failure('Choose a template from the list.'))
      return null
    }
    if (!project) {
      setError(failure('Open or create a project first.'))
      return null
    }
    if (missingRequired(manifest, params).length > 0) {
      setError(failure('Fill in the required fields first.'))
      showEmptyField()
      return null
    }
    return serializeParams(manifest, params)
  }

  const runPreview = async () => {
    const serialized = validateForAction()
    if (!manifest || !serialized) return
    const request = templateRequestGuard.current.begin()
    setBusy('preview')
    setError(null)
    setPreview(null)
    try {
      const r = await callVerb('generate.preview', {
        id: manifest.id,
        params: serialized,
        width: 640,
        height: 360,
        frame_ms: atMs,
      })
      if (!templateRequestGuard.current.isCurrent(request)) return
      if (r.ok && r.result) setPreview(r.result)
      else if (r.ok) setError(failure('The preview did not come back. Try again.'))
      else setError(failure(r.error?.message ?? 'The preview did not finish. Try again.', r.error?.code ?? 'failed'))
    } catch {
      if (templateRequestGuard.current.isCurrent(request)) setError(failure('The preview did not come back. Try again.'))
    } finally {
      if (templateRequestGuard.current.isCurrent(request)) setBusy(null)
    }
  }

  const runPrompt = async () => {
    const prompt = promptText.trim()
    if (!prompt || promptBusy) return
    if (!project) {
      setError(failure('Open or create a project first.'))
      return
    }
    const request = promptRequestGuard.current.begin()
    setPromptBusy(true)
    setError(null)
    setPromptResult(null)
    try {
      const r = await callVerb('generate.from_prompt', {
        prompt,
        policy: promptPolicy,
        expected_project_origin_sha256: promptPolicy === 'insert' ? project.project_identity?.origin_path_sha256 : undefined,
        agent: promptAgent,
        template_id: promptTemplateId ?? undefined,
        at_ms: atMs,
        width: 640,
        height: 360,
        rationale: 'human: generate prompt',
      })
      if (!promptRequestGuard.current.isCurrent(request)) return
      if (r.ok && r.result) {
        setPromptResult(r.result)
        if (r.result.insert) onInserted?.()
      } else if (r.ok) {
        setError(failure('The design did not come back. Try again.'))
      } else {
        setError(failure(r.error?.message ?? 'The design did not finish. Try again.', r.error?.code ?? 'failed'))
      }
    } catch {
      if (promptRequestGuard.current.isCurrent(request)) setError(failure('The design did not come back. Try again.'))
    } finally {
      if (promptRequestGuard.current.isCurrent(request)) setPromptBusy(false)
    }
  }

  const runStoryboard = async (policy: PromptPolicy) => {
    const input = storyboardInput.trim()
    if (!input || storyboardBusy) return
    if (!project) {
      setStoryboardError(failure('Open or create a project first.'))
      return
    }
    const request = storyboardRequestGuard.current.begin()
    const answers = Object.fromEntries(Object.entries(storyboardAnswers).filter(([, value]) => value.trim().length > 0))
    setStoryboardBusy(policy)
    setStoryboardError(null)
    try {
      const r = await callVerb('generate.storyboard', {
        input,
        mode: storyboardMode,
        policy,
        expected_project_origin_sha256: policy === 'insert' ? project.project_identity?.origin_path_sha256 : undefined,
        agent: storyboardAgent,
        answers: Object.keys(answers).length > 0 ? answers : undefined,
        context: {
          project_name: project.name,
          playhead_ms: atMs,
          selected_template_id: selectedId ?? undefined,
        },
        rationale: `human: generate storyboard ${policy}`,
      })
      if (!storyboardRequestGuard.current.isCurrent(request)) return
      if (r.ok && r.result) {
        setStoryboardResult(r.result)
        if (r.result.insert) onInserted?.()
      } else if (r.ok) {
        setStoryboardError(failure('Cut did not get a reply. Check the connection and try again.'))
      } else {
        setStoryboardError(failureFromError(r.error, 'The storyboard did not finish. Try again.'))
      }
    } catch {
      if (storyboardRequestGuard.current.isCurrent(request)) {
        setStoryboardError(failure('Cut did not get a reply. Check the connection and try again.'))
      }
    } finally {
      if (storyboardRequestGuard.current.isCurrent(request)) setStoryboardBusy(null)
    }
  }

  const runInsert = async () => {
    const serialized = validateForAction()
    if (!manifest || !serialized) return
    const request = templateRequestGuard.current.begin()
    setBusy('insert')
    setError(null)
    try {
      const r = await callVerb('generate.insert', {
        id: manifest.id,
        expected_project_origin_sha256: project?.project_identity?.origin_path_sha256,
        params: serialized,
        at_ms: atMs,
        rationale: 'human: generate template insert',
      })
      if (!templateRequestGuard.current.isCurrent(request)) return
      if (r.ok && r.result) {
        setInsertResult(r.result)
        onInserted?.()
      } else if (r.ok) {
        setError(failure('The insert did not finish. Try again.'))
      } else {
        setError(failure(r.error?.message ?? 'The insert did not finish. Try again.', r.error?.code ?? 'failed'))
      }
    } catch {
      if (templateRequestGuard.current.isCurrent(request)) setError(failure('The insert did not finish. Try again.'))
    } finally {
      if (templateRequestGuard.current.isCurrent(request)) setBusy(null)
    }
  }

  return (
    <section className="gt" data-cut-panel="generate-templates" aria-label="Generate templates">
      <header className="gt-head">
        <div>
          <h2>Generate</h2>
          <p data-cut-generate-template-status>
            {loadingList ? 'Loading templates' : `${templates.length} template${templates.length === 1 ? '' : 's'}`}
            {selectedTemplate ? ` · ${selectedTemplate.title}` : ''}
            {project ? ` · ${project.name}.cutproj` : ' · no project open'}
          </p>
        </div>
      </header>

      <WorkspaceTabs tab={tab} onTab={selectTab} />

      {tab === 'templates' ? (
        <TemplatePanel
          kind={kind}
          query={query}
          templates={templates}
          selectedId={selectedId}
          loadingList={loadingList}
          listFailed={listFailed}
          loadingManifest={loadingManifest}
          manifest={manifest}
          params={params}
          atMs={atMs}
          projectReady={!!project}
          busy={busy}
          missing={missing}
          error={error}
          preview={preview}
          insertResult={insertResult}
          onKind={setKind}
          onQuery={setQuery}
          onShowAll={() => { setKind('all'); setQuery('') }}
          onReload={() => setListReload((n) => n + 1)}
          onShowEmptyField={showEmptyField}
          onSelected={(id) => {
            setSelectedId(id)
            setExplicitTemplateId(id)
          }}
          onParam={setParam}
          onAtMs={(value) => {
            setAtTouched(true)
            setAtMs(value)
          }}
          onPreview={() => void runPreview()}
          onInsert={() => void runInsert()}
        />
      ) : tab === 'prompt' ? (
        <PromptPanel
          projectReady={!!project}
          selectedId={promptTemplateId}
          promptText={promptText}
          promptPolicy={promptPolicy}
          promptAgent={promptAgent}
          atMs={atMs}
          promptBusy={promptBusy}
          promptResult={promptResult}
          error={error}
          onPromptText={(value) => {
            setPromptText(value)
            setPromptResult(null)
            setError(null)
          }}
          onPromptPolicy={setPromptPolicy}
          onPromptAgent={setPromptAgent}
          onAtMs={(value) => {
            setAtTouched(true)
            setAtMs(value)
          }}
          onRun={() => void runPrompt()}
        />
      ) : tab === 'storyboard' ? (
        <StoryboardPanel
          projectReady={!!project}
          storyboardInput={storyboardInput}
          storyboardMode={storyboardMode}
          storyboardAgent={storyboardAgent}
          storyboardAnswers={storyboardAnswers}
          atMs={atMs}
          storyboardBusy={storyboardBusy}
          storyboardResult={storyboardResult}
          storyboardError={storyboardError}
          onStoryboardInput={(value) => {
            setStoryboardInput(value)
            setStoryboardResult(null)
            setStoryboardAnswers({})
            setStoryboardError(null)
          }}
          onStoryboardMode={(value) => {
            setStoryboardMode(value)
            setStoryboardResult(null)
            setStoryboardAnswers({})
            setStoryboardError(null)
          }}
          onStoryboardAgent={setStoryboardAgent}
          onAnswer={(questionId, value) => setStoryboardAnswers((answers) => ({ ...answers, [questionId]: value }))}
          onAtMs={(value) => {
            setAtTouched(true)
            setAtMs(value)
          }}
          onRun={(policy) => void runStoryboard(policy)}
        />
      ) : (
        <div className="gt-media" data-cut-generate-media-panel>
          <div className="gt-media__intro" data-cut-generate-media-intro>
            <strong>AI media</strong>
            <span>Creates image or video assets through the selected generation provider, then inserts them into the Cut project.</span>
          </div>
          <GenerateAssetSurface
            project={project}
            projectScope={projectScope}
            playheadMs={playheadMs}
            selectedClipId={selectedClipId}
            onGenerated={onInserted}
          />
        </div>
      )}
    </section>
  )
}
