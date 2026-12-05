// panels/AgentChat — the agent chat box (the headline natural-language editor).
// Role: a right-rail tab where the user types an edit request; the cutd
// `agent.chat` launches the selected local CLI wired to cutd's MCP server, so
// its Cut tool calls are editing verbs on the live project. Claude uses Cut's
// contained route; Codex keeps the user's normal Codex settings and permissions.
// Grok runs from a disposable config/home with only Cut's MCP route while its
// existing login file remains in place. Antigravity uses its normal settings,
// native sandbox, and permissions with a workspace-local Cut MCP entry.
// Request/response per turn (no token streaming): a "working…"
// state, then one agent bubble with the reply, the ops it applied (each a normal,
// undoable op — pairs with Ctrl+Z / project.undo), the agent name + an
// API-equivalent cost estimate (NOT billed — the turn runs on the user's own
// logged-in subscription; the figure only proxies how much work it did).
//
// Multi-agent selection: a dropdown lets the
// user pick WHICH agent drives the turn, because the calling mechanics differ per
// agent. It is populated from `system.doctor` → `judge.<agent>.details.chat`
// (refreshed on open — auth-state changes don't fire the doctor change-detector,
// so we re-scan when the menu opens; it's cheap). Each agent shows a containment
  // badge (ready / needs-login / install / disabled). DEFAULT = Claude; the
// choice persists (lib/chatAgentPref) and rides into
// `agent.chat {message, agent}`.
//
// Error transparency (HARD REQUIREMENT): `agent.chat` NEVER fails silently. On
// `ok:false` the verb returns a structured {reason, error, agent_message}; we
// render Cut's reason inline. A turn that completed without edits can also
// include the agent's final message.
//
// Every element carries data-cut-* for the debug API.
// Callers: App.tsx (rightTab === 'chat'). Deps: lib/client (callVerb + types),
// lib/doctor (chat-agent state), lib/chatAgentPref (persisted choice).

import { useCallback, useEffect, useMemo, useRef, useState, type ButtonHTMLAttributes, type SetStateAction } from 'react'
import { callVerb } from '../../lib/client'
import type { Project, VerbResults } from '../../lib/client'
import type { AgentChatPrefill } from '../../lib/evidenceAttachments'
import { evidenceAttachmentIdentity } from '../../lib/evidenceAttachments'
import { rebaseChatTimelineTarget, type ChatTimelineTarget } from '../../lib/chatTimelineTarget'
import type { AgentChatHistoryStatus } from './history'
import {
  fetchDoctor,
  chatAgentsFrom,
  chatAgentBadge,
  chatAgentPosture,
  type ChatAgentName,
  type ChatAgentOption,
} from '../../lib/doctor'
import { getChatAgent, setChatAgent } from '../../lib/chatAgentPref'
import { Icon } from '../../icons'
import { AvailabilityGroup, useControl, explainIfUnavailable } from '../../lib/availability'
import { OPEN_SURFACE_EVENT, Spinner } from '../../ds/base'
import { Button, IconButton } from '../../ds/controls'
import { TextArea, TextField } from '../../ds/inputs'
import { Menu } from '../../ds/overlays'
import { EmptyState } from '../../ds/feedback'
import TurnReview from './TurnReview'
import AttachmentPicker from './AttachmentPicker'
import AssetAttachmentStrip from './AssetAttachmentStrip'
import EvidenceAttachmentStrip from './EvidenceAttachmentStrip'
import { chatAttachmentOptions, toggleChatAttachment } from './attachmentModel'
import { AGENT_PROMPT_CATEGORIES, AGENT_PROMPT_LIBRARY, AGENT_QUICK_PROMPTS } from './promptLibrary'
import { useEvidenceAttachments } from './useEvidenceAttachments'
import {
  boundedAgentChatTurns,
  patchAgentChatTurn,
  type AgentChatSession,
  type AgentChatTurn,
} from './session'
import {
  agentChatSessionKey,
  type AgentModelOverrides,
} from './useAgentChatSessions'
import { ConversationList } from './ConversationList'
import { useEngineConversations } from './useEngineConversations'
import './chat.css'
import { Hint } from '../../components/Hint'

/** Attributes that only describe an entry (tests and agents read them): spread, so the entry's own id stays the one stable id. */
const promptVerbsAttribute = (verbs: readonly string[]) => ({ 'data-cut-chat-prompt-verbs': verbs.join(',') })
type ChatResult = VerbResults['agent.chat']
const errorText = (err: unknown): string => (err instanceof Error ? err.message : String(err))
const newTurnId = () => `chat-${crypto.randomUUID()}`

export interface AgentChatProps {
  /** The open project supplies only registered asset IDs to the attachment picker. */
  project: Project | null
  /** Prompt handed off while the chat tab was opening; nonce makes repeats apply. */
  prefill?: AgentChatPrefill | null
  /** Bounded, project-keyed right-rail state. It remains in memory only. */
  session: AgentChatSession
  /** The parent binds this updater to the project session that mounted this tab. */
  onSessionChange: (update: (current: AgentChatSession) => AgentChatSession) => void
  /** Bounded Chat history is local to this device and project identity. */
  historyStatus: AgentChatHistoryStatus
  modelOverrides: AgentModelOverrides
  onModelOverridesChange: (update: SetStateAction<AgentModelOverrides>) => void
}

export default function AgentChat({ project, prefill, session, onSessionChange, historyStatus, modelOverrides, onModelOverridesChange }: AgentChatProps) {
  const { log, input, attachments, target, busy } = session
  const setLog = useCallback((update: SetStateAction<AgentChatTurn[]>) => {
    onSessionChange((current) => {
      const next = typeof update === 'function' ? update(current.log) : update
      return { ...current, log: boundedAgentChatTurns(next) }
    })
  }, [onSessionChange])
  const setInput = useCallback((update: SetStateAction<string>) => {
    onSessionChange((current) => ({
      ...current,
      input: typeof update === 'function' ? update(current.input) : update,
    }))
  }, [onSessionChange])
  const setAttachments = useCallback((update: SetStateAction<string[]>) => {
    onSessionChange((current) => ({
      ...current,
      attachments: typeof update === 'function' ? update(current.attachments) : update,
    }))
  }, [onSessionChange])
  const setTarget = useCallback((update: SetStateAction<ChatTimelineTarget | null>) => {
    onSessionChange((current) => ({
      ...current,
      target: typeof update === 'function' ? update(current.target) : update,
    }))
  }, [onSessionChange])
  const setBusy = useCallback((update: SetStateAction<boolean>) => {
    onSessionChange((current) => ({
      ...current,
      busy: typeof update === 'function' ? update(current.busy) : update,
    }))
  }, [onSessionChange])
  const evidenceAttachments = useEvidenceAttachments(prefill)
  const [promptLibraryOpen, setPromptLibraryOpen] = useState(false)
  const [targetError, setTargetError] = useState<string | null>(null)
  const logRef = useRef<HTMLDivElement>(null)
  const inputRef = useRef<HTMLTextAreaElement>(null)
  const hasProject = project !== null
  const attachmentOptions = useMemo(() => chatAttachmentOptions(project), [project])
  const projectKey = useMemo(() => agentChatSessionKey(project, 0), [project])
  const engine = useEngineConversations({
    project,
    projectKey,
    projectSession: 0,
    updateSession: onSessionChange,
  })

  useEffect(() => {
    const registered = new Set(attachmentOptions.map((option) => option.id))
    if (attachments.every((id) => registered.has(id))) return
    setAttachments((selected) => selected.filter((id) => registered.has(id)))
  }, [attachmentOptions, attachments, setAttachments])

  // --- Agent selection ------------------------------------------------------
  // The chosen backend (persisted; default claude). `options` is the per-agent
  // chat state from the doctor (null state until first load). `agentsLoaded`
  // gates the trigger badge until the first scan settles.
  const [agent, setAgent] = useState<ChatAgentName>(() => getChatAgent())
  // The parent keeps these project-keyed in memory across right-tab unmounts.
  // An empty value leaves the selected CLI's own default in control.
  const [options, setOptions] = useState<ChatAgentOption[]>(() => chatAgentsFrom(null))
  const [agentsLoaded, setAgentsLoaded] = useState(false)
  const [menuOpen, setMenuOpen] = useState(false)
  const [agentsBusy, setAgentsBusy] = useState(false)

  /** Load the per-agent chat state from the doctor. `refresh` forces a re-scan
   *  (used on dropdown open — auth state changes don't fire the doctor's
   *  change-detector, so a fresh scan is the only way to catch a new login). */
  const loadAgents = useCallback(async (refresh: boolean) => {
    setAgentsBusy(true)
    try {
      const report = await fetchDoctor(refresh)
      setOptions(chatAgentsFrom(report))
      setAgentsLoaded(true)
    } catch {
      // Doctor unreachable: previously cached Ready labels are no longer a
      // current verification. Sending still surfaces any real failure.
      setOptions(chatAgentsFrom(null))
      setAgentsLoaded(true)
    } finally {
      setAgentsBusy(false)
    }
  }, [])

  // Seed the selector from a live doctor scan on mount so the trigger badge does
  // not keep showing a stale cached "ready" after login/install state changes.
  useEffect(() => {
    void loadAgents(true)
  }, [loadAgents])

  // Re-scan with refresh:true each time the dropdown opens (catch a fresh login).
  useEffect(() => {
    if (menuOpen) void loadAgents(true)
  }, [menuOpen, loadAgents])

  const chooseAgent = useCallback((name: ChatAgentName, state: ChatAgentOption['state']) => {
    if (state && !state.wired) return
    setAgent(name)
    setChatAgent(name)
    setMenuOpen(false)
  }, [])

  // Keep the newest turn in view.
  useEffect(() => {
    const body = logRef.current
    const messages = body?.querySelector<HTMLElement>('[data-cut-chat-log]')
    if ((log.length > 0 || busy) && body && messages) {
      body.scrollTo({ top: body.scrollTop + messages.getBoundingClientRect().bottom - body.getBoundingClientRect().bottom })
    }
  }, [log, busy])

  // App-level handoff survives lazy mounting, including a Comment request that
  // intentionally submits through the regular Agent Chat turn after it mounts.
  useEffect(() => {
    if (!prefill || (!prefill.prompt.trim() && !prefill.target)) return
    setInput(prefill.prompt)
    setTarget(prefill.target ?? null)
    setTargetError(null)
    // Timeline prefill opens the normal composer without submitting. Its
    // app-level handoff must be consumed after this mounted session copied the
    // draft and target; otherwise reopening Chat can overwrite text the user
    // typed after leaving the tab. Comment requests retain their later
    // auto-submit claim so their existing one-shot send and evidence flow stay
    // intact.
    if (!prefill.submit) {
      const detail: { nonce: number; claimed?: boolean } = { nonce: prefill.nonce }
      document.dispatchEvent(new CustomEvent('cut:claim-agent-chat-prefill', { detail }))
    }
    window.setTimeout(() => inputRef.current?.focus(), 0)
  }, [prefill?.nonce, prefill?.prompt, prefill?.submit, prefill?.target, setInput, setTarget])

  const send = useCallback(async () => {
    const message = input.trim()
    if (!message || busy) return
    const turnTarget = target ? rebaseChatTimelineTarget(project, target) : null
    if (target && !turnTarget) {
      setTargetError('This target changed before sending. Choose the current timeline range or comment again.')
      return
    }
    const turnAttachments = attachments.map((id) => ({
      id,
      label: attachmentOptions.find((option) => option.id === id)?.label ?? id,
    }))
    const turnProjectName = project?.name
    const turnProjectIdentity = project?.project_identity
    const turnEvidence = evidenceAttachments.selected
    const evidenceIdentity = evidenceAttachmentIdentity(turnEvidence)
    setInput('')
    setAttachments([])
    setTarget(null)
    setTargetError(null)
    evidenceAttachments.clear()
    setLog((l) => [...l, {
      id: newTurnId(),
      role: 'user',
      text: message,
      attachments: turnAttachments,
      evidence: turnEvidence,
      target: turnTarget ?? undefined,
      requestTarget: turnTarget ?? undefined,
      projectName: turnProjectName,
      projectIdentity: turnProjectIdentity,
    }])
    setBusy(true)
    const conversationId = engine.beginOwnSend()
    try {
      // Pass the selected provider. The backend rejects a provider without an
      // enabled Agent Chat route with a structured response.
      const r = await callVerb('agent.chat', {
        message,
        agent,
        model: modelOverrides[agent]?.trim() || undefined,
        attachments: turnAttachments.length > 0 ? turnAttachments.map((attachment) => attachment.id) : undefined,
        expected_project_origin_sha256: turnProjectIdentity?.origin_path_sha256,
        target: turnTarget ?? undefined,
        ...(conversationId ? { conversation_id: conversationId } : {}),
        ...evidenceIdentity,
      })
      const res: ChatResult | null | undefined = r.ok ? r.result : null
      if (res && res.ok) {
        // SUCCESS path — unchanged: reply + applied ops + agent/cost meta.
        setLog((l) => [
          ...l,
          {
            id: newTurnId(),
            role: 'agent',
            text: res.reply,
            ok: true,
            agent: res.agent,
            actions: res.actions,
            cost: res.cost_usd,
            request: message,
            requestAttachments: turnAttachments,
            requestEvidence: turnEvidence,
            projectName: turnProjectName,
            projectIdentity: turnProjectIdentity,
            target: res.plan?.target ?? res.target ?? turnTarget ?? undefined,
            requestTarget: turnTarget ?? undefined,
            plan: res.plan,
            review: res.review,
          },
        ])
        engine.finishOwnSend(res.conversation_id)
      } else if (res) {
        // Show the reason and category. Clean turns that made no edits can
        // also carry the agent's final message.
        const reason = res.reason ?? res.reply ?? 'the agent could not complete the request'
        setLog((l) => [
          ...l,
          {
            id: newTurnId(),
            role: 'agent',
            text: reason,
            ok: false,
            agent: res.agent,
            errorKind: res.error ?? null,
            agentMessage: res.agent_message ?? null,
            actions: res.actions,
            request: message,
            requestAttachments: turnAttachments,
            requestEvidence: turnEvidence,
            projectName: turnProjectName,
            projectIdentity: turnProjectIdentity,
            target: res.plan?.target ?? res.target ?? turnTarget ?? undefined,
            requestTarget: turnTarget ?? undefined,
            plan: res.plan,
            review: res.review,
          },
        ])
        engine.finishOwnSend(res.conversation_id)
      } else {
        // Transport / dispatch error (not the agent's honest ok:false).
        const msg = !r.ok && r.error ? r.error.message : 'the chat request failed'
        setLog((l) => [...l, { id: newTurnId(), role: 'agent', text: msg, ok: false }])
        engine.finishOwnSend(undefined)
      }
    } catch (e) {
      setLog((l) => [...l, { id: newTurnId(), role: 'agent', text: errorText(e), ok: false }])
      engine.finishOwnSend(undefined)
    } finally {
      setBusy(false)
    }
  }, [input, busy, agent, modelOverrides, attachments, attachmentOptions, evidenceAttachments, project, setAttachments, setBusy, setInput, setLog, setTarget, target, engine])

  // A Comment already contains an explicit request, so its Make changes action
  // may send through the normal Chat turn after the target reaches this mounted
  // composer. Timeline uses the same target path without submit and waits for
  // the user's normal typed request.
  useEffect(() => {
    if (!prefill?.submit || !prefill.prompt.trim() || busy) return
    if (input !== prefill.prompt || target !== (prefill.target ?? null)) return
    const detail: { nonce: number; claimed?: boolean } = { nonce: prefill.nonce }
    document.dispatchEvent(new CustomEvent('cut:claim-agent-chat-prefill', { detail }))
    if (!detail.claimed) return
    void send()
  }, [busy, input, prefill, send, target])

  const patchTurn = useCallback((turnId: string, patch: Partial<AgentChatTurn>) => {
    setLog((current) => patchAgentChatTurn(current, turnId, patch))
  }, [setLog])

  const revertTurn = useCallback(async (turnId: string, turn: AgentChatTurn): Promise<boolean> => {
    const review = turn.review
    const currentIdentity = project?.project_identity
    const sameProject = turn.projectIdentity && currentIdentity
      && turn.projectIdentity.origin_path_sha256 === currentIdentity.origin_path_sha256
      && turn.projectIdentity.project_name === currentIdentity.project_name
    if (!review || !review.revert_safe || !review.tip || !sameProject) return false
    patchTurn(turnId, { reviewBusy: true, reviewError: null })
    try {
      const result = await callVerb('project.revert', {
        to: review.baseline,
        if_tip: review.tip,
        rationale: `revert Agent Chat turn ${review.turn_id}`,
      })
      if (!result.ok) {
        patchTurn(turnId, {
          reviewBusy: false,
          reviewError: result.error?.message ?? 'could not revert this turn',
        })
        return false
      }
      patchTurn(turnId, { reviewBusy: false, reviewState: 'reverted', reviewError: null })
      void engine.markTurnReverted(turnId)
      return true
    } catch (error) {
      patchTurn(turnId, { reviewBusy: false, reviewError: errorText(error) })
      return false
    }
  }, [patchTurn, project?.project_identity, engine])

  const replaceTurn = useCallback((turnId: string, turn: AgentChatTurn) => {
    if (!turn.request) return
    const currentIdentity = project?.project_identity
    const sameProject = turn.projectIdentity && currentIdentity
      && turn.projectIdentity.origin_path_sha256 === currentIdentity.origin_path_sha256
      && turn.projectIdentity.project_name === currentIdentity.project_name
    if (!sameProject) {
      const message = 'Open the project that owns this change.'
      patchTurn(turnId, {
        reviewError: message,
      })
      setTargetError(message)
      return
    }
    const rebased = turn.requestTarget
      ? rebaseChatTimelineTarget(project, turn.requestTarget)
      : null
    if (turn.requestTarget && !rebased) {
      const message = 'This target is no longer in the project. Choose a new target.'
      patchTurn(turnId, {
        reviewError: message,
      })
      setTargetError(message)
      return
    }
    const registered = new Set(attachmentOptions.map((option) => option.id))
    setInput(turn.request)
    setTarget(rebased)
    setTargetError(null)
    setAttachments((turn.requestAttachments ?? []).map((attachment) => attachment.id).filter((id) => registered.has(id)))
    evidenceAttachments.restore(turn.requestEvidence ?? [])
    patchTurn(turnId, { reviewState: 'replacement', reviewError: null })
    window.setTimeout(() => inputRef.current?.focus(), 0)
  }, [attachmentOptions, evidenceAttachments, patchTurn, project, setAttachments, setInput, setTarget])

  const inspectDiff = useCallback((turn: AgentChatTurn) => {
    const review = turn.review
    if (!review?.baseline || !review.tip) return
    document.dispatchEvent(new CustomEvent('cut:open-review-tab', {
      detail: { tab: 'diff', from: review.baseline, to: review.tip },
    }))
  }, [])

  const previewTurn = useCallback(() => {
    document.dispatchEvent(new CustomEvent('cut:show-composed'))
    document.dispatchEvent(new CustomEvent('cut:focus-preview'))
  }, [])

  const onKeyDown = (e: React.KeyboardEvent) => {
    // Enter sends; Shift+Enter inserts a newline (the chat convention).
    if (e.key === 'Enter' && !e.shiftKey) {
      e.preventDefault()
      // A greyed Send says its reason (a request running, an empty message) instead of doing nothing.
      if (explainIfUnavailable('chat-send')) return
      void send()
    }
  }

  // Chip click: PRE-FILL the compose box with the chip's request + focus it, so the
  // user can refine it before sending (never auto-spends a CLI turn). Discoverability
  // over automation — the agent runs the actual verb when the user sends.
  const choosePrompt = useCallback((prompt: string) => {
    if (!hasProject) return
    setInput(prompt)
    setPromptLibraryOpen(false)
    inputRef.current?.focus()
  }, [hasProject, setInput])

  // The current agent's row (for the trigger's badge). `agentsLoaded` gates the
  // badge so it stays neutral until the first scan resolves.
  const current = options.find((o) => o.name === agent) ?? { name: agent, state: null }
  const currentBadge = chatAgentBadge(current.name, current.state, agentsBusy)
  const unreadable = Boolean(engine.unreadableDetail)
  // Greying (WP20): the draft stays editable while a request runs; only Send waits. These
  // are drawn only with a project open, so a greyed answer never names a control that is not on screen.
  const agentSelect = useControl('chat-agent-select', { 'transcript.chat-busy': busy })
  const modelField = useControl('chat-model', { 'transcript.chat-busy': busy })
  // An assistant that cannot run Cut's contained route stays in the list, greyed (one answer, shown on each such option).
  const agentOption = useControl('chat-agent-option', { 'assistant.needs-setup': options.some((o) => o.state?.wired === false) })
  const sendAnswer = useControl('chat-send', hasProject ? {
    'transcript.chat-busy': busy,
    'transcript.chat-unreadable': unreadable,
    'transcript.chat-empty-message': !input.trim(),
  } : {})
  const sameProject = (turn: AgentChatTurn): boolean => {
    const id = project?.project_identity
    return !!(turn.projectIdentity && id
      && turn.projectIdentity.origin_path_sha256 === id.origin_path_sha256
      && turn.projectIdentity.project_name === id.project_name)
  }
  return (
    <div className="chat" data-cut-chat data-cut-chat-agent={agent}>
      {/* Agent selector: pick which coding-agent CLI drives the turn. Always visible above
          the log; opening it re-scans the doctor. */}
      <div className="chat__agentbar" data-cut-chat-agentbar>
        <span className="chat__agentbar-lead">Agent</span>
        <Menu
          label="Chat agent"
          side="bottom"
          align="start"
          open={menuOpen}
          onOpenChange={setMenuOpen}
          data-cut-chat-agent-menu=""
          trigger={
            <Button
              size="sm"
              data-cut-action="chat-agent-select"
              data-cut-chat-agent-select={agent}
              icon={<Icon name="agent" size={14} />}
              iconRight={<Icon name="chevronUp" size={14} />}
              tooltip="Choose which coding-agent CLI runs your edit"
              availability={agentSelect}
            >
              <span className="chat__agentsel-name">{agent}</span>
              {agentsLoaded && (
                <Hint className={`chat__badge chat__badge--${currentBadge.kind}`} tip={currentBadge.hint || undefined}>
                  {currentBadge.label}
                </Hint>
              )}
            </Button>
          }
          items={[
            ...options.map((o) => {
              const badge = chatAgentBadge(o.name, o.state, agentsBusy)
              const showLoginHint = badge.kind === 'login'
              const posture = chatAgentPosture(o.state)
              return {
                label: (
                  <span className="chat__agentopt-top">
                    <span className="chat__agentopt-name">{o.name}</span>
                    <span className={`chat__badge chat__badge--${badge.kind}`}>{badge.label}</span>
                    {showLoginHint && <span>{badge.hint}</span>}
                    {posture && (
                      <Hint className={`chat__posture ${posture.warn ? 'chat__posture--warn' : ''}`} tip="Headless containment status enforced by Cut">
                        {posture.text}
                      </Hint>
                    )}
                  </span>
                ),
                textValue: o.name,
                radio: true,
                checked: o.name === agent,
                'aria-description': showLoginHint ? undefined : badge.hint || undefined,
                'data-cut-action': 'chat-agent-option',
                'data-cut-chat-agent-option': o.name,
                // An assistant that cannot run Cut's contained route stays in the list, greyed, with its step.
                availability: o.state?.wired === false ? agentOption : undefined,
                onSelect: () => chooseAgent(o.name, o.state),
              }
            }),
            agentsBusy && { type: 'label' as const, label: 'Checking agents…' },
          ]}
        />
      </div>
      <div className="chat__model">
        <TextField
          size="sm"
          inline
          label="Model"
          data-cut-action="chat-model"
          data-cut-chat-model
          aria-label={`${agent} model override`}
          maxLength={128}
          autoComplete="off"
          spellCheck={false}
          placeholder="CLI default"
          value={modelOverrides[agent] ?? ''}
          availability={modelField}
          onClear={busy ? undefined : () => onModelOverridesChange((currentOverrides) => ({ ...currentOverrides, [agent]: '' }))}
          clearLabel="Use the CLI default model"
          clearProps={{ 'data-cut-action': 'chat-model-clear' } as ButtonHTMLAttributes<HTMLButtonElement>}
          onChange={(event) => onModelOverridesChange((currentOverrides) => ({ ...currentOverrides, [agent]: event.target.value }))}
        />
      </div>
      <div className="chat__body" ref={logRef}>
      {engine.engineBacked && (
        <ConversationList
          conversations={engine.conversations}
          note={engine.listNote}
          activeConversationId={engine.activeConversationId}
          busy={busy}
          onSelect={engine.selectConversation}
          onNewChat={engine.startNewConversation}
        />
      )}
      {engine.activeConversation?.origin === 'agent' && !engine.unreadableDetail && (
        <div className="chat__origin-pill" data-cut-chat-active-origin="agent">
          Started by an agent. You can continue it here.
        </div>
      )}
      <div className="chat__log" data-cut-chat-log>
        {engine.unreadableDetail ? (
          <div className="chat__unreadable-card" data-cut-chat-unreadable-detail>
            <strong>{engine.unreadableDetail.title}</strong>
            <p>{engine.unreadableDetail.reason}</p>
            <div>
              <Button size="sm" variant="cut" data-cut-chat-new onClick={engine.startNewConversation}>
                Start new conversation
              </Button>
            </div>
          </div>
        ) : log.length === 0 && (hasProject ? (
          <div className="chat__empty" data-cut-chat-empty>
            <Icon name="agent" size={18} />
            <p>Ask the agent to edit your timeline in plain language.</p>
            <p className="chat__hint">
              e.g. <em>“add a marker at 2 seconds”</em>, <em>“split the clip at the playhead and delete the first half”</em>,
              <em> “mute the music track”</em>. The agent runs on your own logged-in CLI; every change is a normal,
              undoable edit.
            </p>
          </div>
        ) : (
          <div className="chat__empty" data-cut-chat-empty>
            <AvailabilityGroup
              id="chat-no-project"
              blocked="replace"
              conditions={{ 'project.none': true }}
              renderEmpty={(answer, line) => (
                <EmptyState
                  form="rail"
                  answer={answer}
                  group={line.group}
                  id={line.id}
                  action={<Button variant="secondary" data-cut-action="chat-open-projects" onClick={() => document.dispatchEvent(new CustomEvent(OPEN_SURFACE_EVENT, { detail: { id: 'projects' } }))}>Open Projects</Button>}
                />
              )}
            />
          </div>
        ))}
        {!engine.unreadableDetail && log.map((t) => (
          <div
            key={t.id}
            className={`chat__turn chat__turn--${t.role} ${t.ok === false ? 'chat__turn--failed' : ''}`}
            data-cut-chat-turn={t.role}
            data-cut-chat-error={t.role === 'agent' && t.ok === false ? (t.errorKind ?? 'error') : undefined}
          >
            {t.role === 'agent' && t.status === 'running' ? (
              <div className="chat__bubble chat__bubble--busy" data-cut-chat-running-turn>
                <Spinner size="sm" /> {t.text || 'working on it…'}
              </div>
            ) : (
              <div className="chat__bubble">{t.text}</div>
            )}
            {t.target && <div className="chat__target" data-cut-chat-target>{t.target.label}</div>}
            {t.role === 'user' && <AssetAttachmentStrip attachments={t.attachments ?? []} turn />}
            {t.role === 'user' && <EvidenceAttachmentStrip attachments={t.evidence ?? []} turn />}
            {/* Clean turns that made no edits can include the agent's explanation. */}
            {t.role === 'agent' && t.ok === false && t.agentMessage && t.agentMessage !== t.text && (
              <div className="chat__agent-said" data-cut-chat-agent-said>
                <span className="chat__agent-said-lead">The agent said</span>
                <span className="chat__agent-said-text">{t.agentMessage}</span>
              </div>
            )}
            {t.role === 'agent' && t.actions && t.actions.length > 0 && (
              <div className="chat__actions" data-cut-chat-actions>
                {t.actions.map((a) => (
                  <Hint key={a.op_id} className="chat__action" data-cut-chat-action-op={a.op_id} tip={a.op_id}>
                    {a.verb}
                  </Hint>
                ))}
              </div>
            )}
            {t.role === 'agent' && t.actions && t.actions.length > 0 && t.review && (
              <TurnReview
                turn={t}
                sameProject={sameProject(t)}
                onPreview={previewTurn}
                onDiff={() => inspectDiff(t)}
                onStepBack={() => void revertTurn(t.id, t)}
                onReplace={() => replaceTurn(t.id, t)}
              />
            )}
            {t.role === 'agent' && (t.agent || (t.ok === false && t.errorKind) || (t.cost != null && t.cost > 0)) && (
              <div className="chat__meta">
                {t.agent && <span>{t.agent}</span>}
                {t.ok === false && t.errorKind && (
                  <Hint className="chat__errkind" tip="Why the turn did not execute (machine category)">
                    {t.errorKind}
                  </Hint>
                )}
                {t.cost != null && t.cost > 0 && (
                  <Hint
                    className="chat__cost"
                    tip="Estimated API-equivalent cost the CLI reports for this turn. You run on your own logged-in subscription, so this is NOT billed — it only reflects how much work the turn did."
                  >
                    ≈${t.cost.toFixed(2)} API-equiv
                  </Hint>
                )}
              </div>
            )}
          </div>
        ))}
        {busy && !log.some((t) => t.status === 'running') && (
          <div className="chat__turn chat__turn--agent" data-cut-chat-busy>
            <div className="chat__bubble chat__bubble--busy">
              <Spinner size="sm" /> working on it…
            </div>
          </div>
        )}
      </div>
      {hasProject && (
        <>
          <div className="chat__chips" data-cut-chat-chips>
            <span className="chat__chips-lead">Ask for…</span>
            {AGENT_QUICK_PROMPTS.map((preset) => (
              <Button
                key={preset.id}
                size="sm"
                className="chat__chip"
                data-cut-chat-chip={preset.label}
                tooltip={preset.prompt}
                onClick={() => choosePrompt(preset.prompt)}
              >
                {preset.label}
              </Button>
            ))}
            <Menu
              label="Prompt library"
              side="top"
              align="end"
              open={promptLibraryOpen}
              onOpenChange={setPromptLibraryOpen}
              data-cut-chat-prompt-menu=""
              trigger={
                <Button
                  size="sm"
                  data-cut-chat-prompt-library
                  icon={<Icon name="library" size={14} />}
                  iconRight={<Icon name="chevronUp" size={14} />}
                  tooltip="Open prompt library"
                >
                  Prompt library
                </Button>
              }
              items={AGENT_PROMPT_CATEGORIES.flatMap((category) => [
                  { type: 'label' as const, label: category },
                  ...AGENT_PROMPT_LIBRARY.filter((preset) => preset.category === category).map((preset) => ({
                    label: (
                      <span className="chat__promptlib-item">
                        <span>{preset.label}</span>
                        <small>{preset.prompt}</small>
                      </span>
                    ),
                    textValue: preset.label,
                    'data-cut-chat-prompt': preset.id,
                    ...promptVerbsAttribute(preset.verbs),
                    onSelect: () => choosePrompt(preset.prompt),
                  })),
                ])}
            />
          </div>
          <AssetAttachmentStrip
            attachments={attachments.map((id) => ({ id, label: attachmentOptions.find((option) => option.id === id)?.label ?? id }))}
            onRemove={(id) => setAttachments((selected) => selected.filter((candidate) => candidate !== id))}
          />
          <EvidenceAttachmentStrip attachments={evidenceAttachments.selected} onRemove={evidenceAttachments.remove} />
          {target && (
            <div className="chat__target chat__target--composer" data-cut-chat-target>
              <span>{target.label}</span>
              <IconButton
                size="xs"
                data-cut-action="chat-clear-timeline-target"
                label="Clear Agent Chat timeline target"
                tooltip="Clear timeline target"
                icon={<Icon name="close" size={14} />}
                onClick={() => { setTarget(null); setTargetError(null) }}
              />
            </div>
          )}
          {targetError && <div className="chat__target-error" data-cut-chat-target-error>{targetError}</div>}
          {(engine.engineBacked || historyStatus !== 'memory') && (
            <div className={`chat__history chat__history--${engine.engineBacked ? 'saved' : historyStatus}`} data-cut-chat-history-status={historyStatus}>
              {engine.engineBacked
                ? 'Conversations are saved in this project.'
                : historyStatus === 'saved'
                  ? 'Chat history is saved on this device for this project.'
                  : historyStatus === 'invalid'
                    ? 'Chat history could not be saved safely on this device; this session will be lost after reload.'
                    : 'Local storage is unavailable; this Chat session will be lost after reload.'}
            </div>
          )}
        </>
      )}
      </div>
      {hasProject && (
          <div className="chat__compose">
            <AttachmentPicker
              options={attachmentOptions}
              selected={attachments}
              unreadable={unreadable}
              onToggle={(id) => setAttachments((selected) => toggleChatAttachment(selected, id))}
            />
            <TextArea prose
              size="chat"
              className="chat__input"
              data-cut-chat-input
              ref={inputRef}
              aria-label="Message"
              placeholder={unreadable ? 'Start a new conversation to continue…' : 'Ask for an edit…'}
              value={input}
              readOnly={unreadable}
              onChange={(e) => setInput(e.target.value)}
              onKeyDown={onKeyDown}
              rows={2}
            />
            <IconButton
              variant="primary"
              data-cut-action="chat-send"
              data-cut-chat-send
              label="Send"
              tooltip="Send"
              shortcut="Enter"
              icon={<Icon name="return" size={16} />}
              availability={sendAnswer}
              busy={busy}
              onClick={() => void send()}
            />
          </div>
      )}
    </div>
  )
}
