import { useEffect, type Dispatch, type MutableRefObject, type SetStateAction } from 'react'
import type { Project } from '../lib/client'
import { events, type CutEvent, type UiCommandResult } from '../lib/events'
import type { HighlightSpec } from '../HighlightOverlay'
import { HIGHLIGHT_RING_SELECTOR, insideWindow, ringBox, RING_MARGIN } from '../ds/overlays/Highlight'
import type { UiObservableState } from './uiControlState'
import { UI_COMMAND_CONFIRM_TIMEOUT_MS, waitForCommittedState } from './uiCommandCommit'
import { handleUiOpenCommand } from './uiOpenCommand'
import { handleUpdateCommand } from './updateCommand'
import { handleKeymapCommand } from './keymapCommand'
import { handleThemeCommand } from './themeCommand'
import { handlePreviewModeCommand } from './previewModeCommand'
import { handleDismissNoteCommand, handleViewCommand } from './viewCommand'
import { dismissStatusNote } from '../topbar/useTopbarJobs'
import { handleFocusWindowCommand } from './focusWindowCommand'
import { handleVoiceoverPlaybackCommand } from './voiceoverPlaybackCommand'
import { alreadyApplied, pageRefusal, pageRefusals, uiCommandGateRefusal, type PageRefusal } from './uiCommandGate'

export {
  UI_COMMAND_CONFIRM_TIMEOUT_MS,
  UI_COMMIT_WALL_CLOCK_FALLBACK_MS,
  waitForCommittedState,
  waitForUiCommitTick,
} from './uiCommandCommit'
export type { UiCommitScheduler } from './uiCommandCommit'

interface UiCommandControllerArgs {
  stateRef: MutableRefObject<UiObservableState>
  project: Project | null
  setPlayheadMs: (atMs: number) => void
  setSelectedClipIds: Dispatch<SetStateAction<string[]>>
  setHighlight: Dispatch<SetStateAction<HighlightSpec | null>>
  highlightNonce: MutableRefObject<number>
  openSurface: (id: string) => boolean
}

type UiCommand = Extract<CutEvent, { type: 'ui_command' }> & { request_id: number }

const equalStrings = (left: string[], right: string[]) =>
  left.length === right.length && left.every((value, index) => value === right[index])

function highlightSelector(args: Record<string, unknown>): string | null {
  if (typeof args.selector === 'string' && args.selector.trim()) return args.selector
  if (typeof args.clip === 'string' && args.clip.trim()) return `[data-cut-clip="${CSS.escape(args.clip)}"]`
  if (typeof args.panel === 'string' && args.panel.trim()) return `[data-cut-panel="${CSS.escape(args.panel)}"]`
  return null
}

function queryTarget(selector: string): HTMLElement | null {
  try {
    return document.querySelector<HTMLElement>(selector)
  } catch {
    return null
  }
}

const HIGHLIGHT_TOLERANCE = 1.5

const closeEnough = (left: number, right: number) => Math.abs(left - right) <= HIGHLIGHT_TOLERANCE

/** A highlight may be in React state before smooth scrolling has brought its
 * target into view. Success must mean the person can see a complete, aligned
 * ring, not merely that an overlay root mounted somewhere off-screen. */
function highlightIsVisible(selector: string, targetId: string): boolean {
  const root = document.querySelector<HTMLElement>('[data-cut-highlight]')
  const target = queryTarget(selector)
  const ring = root?.querySelector<HTMLElement>(HIGHLIGHT_RING_SELECTOR)
  if (!root || root.dataset.cutHighlight !== targetId || !target || !ring) return false

  const targetBox = target.getBoundingClientRect()
  const actual = ring.getBoundingClientRect()
  if (
    !insideWindow(targetBox, window.innerWidth, window.innerHeight)
    || actual.left < RING_MARGIN - HIGHLIGHT_TOLERANCE
    || actual.top < RING_MARGIN - HIGHLIGHT_TOLERANCE
    || actual.right > window.innerWidth - RING_MARGIN + HIGHLIGHT_TOLERANCE
    || actual.bottom > window.innerHeight - RING_MARGIN + HIGHLIGHT_TOLERANCE
  ) return false

  const expected = ringBox(targetBox, window.innerWidth, window.innerHeight)
  return closeEnough(actual.left, expected.left)
    && closeEnough(actual.top, expected.top)
    && closeEnough(actual.width, expected.width)
    && closeEnough(actual.height, expected.height)
}

/** Applies relayed view commands and answers only after a later state revision
 * proves the requested outcome. Unknown, unavailable, and no-op requests are
 * explicit applied:false results. */
export function useUiCommandController({
  stateRef,
  project,
  setPlayheadMs,
  setSelectedClipIds,
  setHighlight,
  highlightNonce,
  openSurface,
}: UiCommandControllerArgs) {
  useEffect(() => {
    const answer = (
      command: UiCommand,
      applied: boolean,
      requested: Record<string, unknown>,
      state: UiObservableState,
      extra: Omit<UiCommandResult, 'request_id' | 'verb' | 'applied' | 'requested' | 'state'> = {},
    ) => {
      events.answerUiCommand({
        request_id: command.request_id,
        verb: command.verb,
        applied,
        requested,
        state,
        ...extra,
      })
    }
    const reject = (
      command: UiCommand,
      requested: Record<string, unknown>,
      error: PageRefusal,
      extra: Omit<UiCommandResult, 'request_id' | 'verb' | 'applied' | 'requested' | 'state' | 'error'> = {},
    ) => answer(command, false, requested, stateRef.current, { ...extra, error })

    const handle = async (command: UiCommand) => {
      const before = stateRef.current
      // The person's control for the same move is greyed: say its own reason
      // (the greying contract (GREYING.md) section 11).
      const gated = uiCommandGateRefusal(command.verb, command.args, before)
      if (gated) {
        reject(command, { ...command.args }, gated.error, { selector: gated.selector })
        return
      }
      switch (command.verb) {
        case 'preview.voiceover.playback': {
          await handleVoiceoverPlaybackCommand({
            command,
            project,
            beforeRevision: before.state_revision,
            stateRef,
            setPlayheadMs,
            answer: (requested, state, identity) => answer(command, true, requested, state, { voiceover_playback: identity }),
            reject: (requested, error) => reject(command, requested, error),
          })
          return
        }
        case 'ui.playhead': {
          const raw = command.args.at_ms
          if (!Number.isSafeInteger(raw) || Number(raw) < 0) {
            reject(command, {}, pageRefusals.playheadInvalid())
            return
          }
          const atMs = Number(raw)
          const requested = { at_ms: atMs }
          if (before.playhead_ms === atMs) {
            reject(command, requested, alreadyApplied(`playhead is already at ${atMs} ms`))
            return
          }
          setPlayheadMs(atMs)
          const state = await waitForCommittedState(
            stateRef,
            before.state_revision,
            (current) => current.playhead_ms === atMs,
          )
          if (state) answer(command, true, requested, state)
          else reject(command, requested, pageRefusals.playheadNotCommitted())
          return
        }
        case 'ui.select': {
          const raw = command.args.clip_ids
          if (!Array.isArray(raw) || raw.some((id) => typeof id !== 'string')) {
            reject(command, {}, pageRefusals.selectInvalid())
            return
          }
          const ids = [...raw] as string[]
          const requested = { clip_ids: ids }
          const available = new Set(
            project?.tracks.flatMap((track) =>
              track.clips.flatMap((clip) => ('id' in clip ? [clip.id] : [])),
            ) ?? [],
          )
          const missing = ids.find((id) => !available.has(id))
          if (missing) {
            reject(command, requested, pageRefusals.selectMissing(missing))
            return
          }
          if (equalStrings(before.selected_clip_ids, ids)) {
            reject(command, requested, alreadyApplied('the requested clips are already selected'))
            return
          }
          setSelectedClipIds(ids)
          const state = await waitForCommittedState(
            stateRef,
            before.state_revision,
            (current) => equalStrings(current.selected_clip_ids, ids),
          )
          if (state) answer(command, true, requested, state)
          else reject(command, requested, pageRefusals.selectNotCommitted())
          return
        }
        case 'ui.update': {
          const result = await handleUpdateCommand(command.args)
          if (!result.ok) {
            answer(command, false, { ...command.args }, stateRef.current, { error: pageRefusal('invalid_args', result.message, result.suggested_action ?? 'read ui.state, then retry ui.update with a valid operation', 'cause' in result && typeof result.cause === 'string' ? result.cause : result.message) })
          } else {
            answer(command, true, { ...command.args }, stateRef.current, { changed: result.changed, update: result.data })
          }
          return
        }
        case 'ui.keymap': {
          const result = handleKeymapCommand(command.args)
          if (!result.ok) {
            answer(command, false, { ...command.args }, stateRef.current, { error: pageRefusal(result.code ?? 'invalid_args', result.message ?? 'Shortcut operation failed.', result.suggested_action ?? 'Check shortcuts in Settings, then retry.'), ...(result.data === undefined ? {} : { keymap: result.data }) })
            return
          }
          const state = result.changed ? await waitForCommittedState(stateRef, before.state_revision, () => true) : stateRef.current
          if (!state) {
            reject(command, { ...command.args }, pageRefusals.keymapNotCommitted())
            return
          }
          answer(command, true, { ...command.args }, state, { changed: result.changed, ...(result.data === undefined ? {} : { keymap: result.data }) })
          return
        }
        case 'ui.theme': {
          const theme = command.args.theme
          if (theme !== 'dark' && theme !== 'light') {
            reject(command, {}, pageRefusals.themeInvalid())
            return
          }
          const result = handleThemeCommand(theme)
          const state = !result.changed && before.theme === theme ? before : await waitForCommittedState(
            stateRef, before.state_revision, (current) => current.theme === theme,
          )
          if (state) answer(command, true, { theme }, state, { changed: result.changed })
          else reject(command, { theme }, pageRefusals.themeNotCommitted())
          return
        }
        case 'ui.preview': {
          await handlePreviewModeCommand({ command, before, stateRef, answer: (requested, state) => answer(command, true, requested, state), reject: (requested, error) => reject(command, requested, error) })
          return
        }
        case 'ui.view': {
          await handleViewCommand({ args: command.args, before, stateRef, answer: (requested, state) => answer(command, true, requested, state), reject: (requested, error) => reject(command, requested, error) })
          return
        }
        case 'ui.dismiss_note': {
          await handleDismissNoteCommand({ args: command.args, before, stateRef, dismiss: dismissStatusNote, answer: (requested, state) => answer(command, true, requested, state), reject: (requested, error) => reject(command, requested, error) })
          return
        }
        case 'ui.focus_window': {
          await handleFocusWindowCommand({ args: command.args, stateRef, answer: (requested, state, extra) => answer(command, true, requested, state, extra), reject: (requested, error, extra) => reject(command, requested, error, extra) })
          return
        }
        case 'ui.open': {
          await handleUiOpenCommand({
            args: command.args,
            before,
            stateRef,
            openSurface,
            answer: (requested, state, extra) => answer(command, true, requested, state, extra),
            reject: (requested, error, extra) => reject(command, requested, error, extra),
          })
          return
        }
        case 'ui.highlight': {
          const clear = command.args.clear === true
          const selector = highlightSelector(command.args)
          const targetId = typeof command.args.selector === 'string'
            ? command.args.selector
            : typeof command.args.clip === 'string'
              ? command.args.clip
              : typeof command.args.panel === 'string'
                ? command.args.panel
                : ''
          const requested = Object.fromEntries(
            Object.entries(command.args).filter(([, value]) => value !== undefined),
          )
          if (clear || !selector) {
            if (!before.overlays.highlight) {
              reject(command, requested, pageRefusals.highlightNothingToClear())
              return
            }
            setHighlight(null)
            const state = await waitForCommittedState(
              stateRef,
              before.state_revision,
              (current) => current.overlays.highlight === null,
            )
            if (state) answer(command, true, requested, state)
            else reject(command, requested, pageRefusals.highlightClearNotCommitted())
            return
          }
          if (!queryTarget(selector)) {
            reject(command, requested, pageRefusals.highlightTargetMissing(selector), { selector })
            return
          }
          highlightNonce.current += 1
          const nonce = highlightNonce.current
          setHighlight({
            selector: typeof command.args.selector === 'string' ? command.args.selector : undefined,
            clip: typeof command.args.clip === 'string' ? command.args.clip : undefined,
            panel: typeof command.args.panel === 'string' ? command.args.panel : undefined,
            label: typeof command.args.label === 'string' ? command.args.label : undefined,
            description: typeof command.args.description === 'string' ? command.args.description : undefined,
            duration_ms: typeof command.args.duration_ms === 'number' ? command.args.duration_ms : undefined,
            scroll: typeof command.args.scroll === 'boolean' ? command.args.scroll : undefined,
            n: nonce,
          })
          const state = await waitForCommittedState(
            stateRef,
            before.state_revision,
            (current) => current.overlays.highlight !== null && highlightIsVisible(selector, targetId),
            UI_COMMAND_CONFIRM_TIMEOUT_MS,
          )
          if (state) {
            answer(command, true, requested, state, { selector })
            return
          }

          // A target can exist yet never be able to fit in the viewport (for
          // example a non-scrollable element wider than the window). Do not
          // leave that invisible spec live to surface later. Use the monotonic
          // nonce in the functional update so an older waiter's timeout cannot
          // clear a highlight that a newer command has since replaced.
          if (highlightNonce.current === nonce && stateRef.current.overlays.highlight !== null) {
            const failureRevision = stateRef.current.state_revision
            setHighlight((current) => current?.n === nonce ? null : current)
            await waitForCommittedState(
              stateRef,
              failureRevision,
              (current) => highlightNonce.current !== nonce || current.overlays.highlight === null,
            )
          }
          reject(command, requested, pageRefusals.highlightNotAligned(), { selector })
        }
      }
    }

    return events.subscribe((event) => {
      if (event.type !== 'ui_command' || typeof event.request_id !== 'number') return
      void handle(event as UiCommand)
    })
  }, [
    highlightNonce,
    openSurface,
    project,
    setHighlight,
    setPlayheadMs,
    setSelectedClipIds,
    stateRef,
  ])
}
