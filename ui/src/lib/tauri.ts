// lib/tauri.ts — thin bridge to the native desktop shell.
//
// Role: the UI is otherwise PURE REST (it talks only to the loopback cutd
// engine). These helpers add the few desktop-only affordances a browser cannot
// provide: native file dialogs, OS drag-drop, window fullscreen, and one
// native-shell update preference that must be known before the web UI loads.
//
// All guarded by isTauri(): on a browser/remote build every helper degrades to
// a no-op and the UI explains that native selection requires the desktop app.
// User-facing absolute-path inputs are not a fallback. withGlobalTauri:true
// (tauri.conf) exposes window.__TAURI__ for the small invoke/listen helpers;
// file drag/drop uses Tauri's official current-Webview subscription because
// native events target that Webview rather than the generic app event bus.

/* eslint-disable @typescript-eslint/no-explicit-any */
import { loadTrackedDialogs } from './nativeDialogs'
import { publishUserActionMessage } from './userActionFeedback'
import { validShellUpdateState, type ShellUpdateState } from './updateState'

type TauriGlobal = {
  core: { invoke: <T = unknown>(cmd: string, args?: Record<string, unknown>) => Promise<T> }
  event: { listen: (event: string, cb: (e: { payload: unknown }) => void) => Promise<() => void> }
}

function tauri(): TauriGlobal | null {
  return (typeof window !== 'undefined' && (window as any).__TAURI__) || null
}

/** True when running inside the Tauri desktop shell (vs a browser/remote tab). */
export function isTauri(): boolean {
  return !!tauri()
}

function pictureSize() {
  const root = document.getElementById('root')
  if (!root) throw new Error('The app view is unavailable.')
  const style = getComputedStyle(root)
  const border = (value: string) => Number.parseFloat(value) || 0
  const width = Math.floor(root.clientWidth + border(style.borderLeftWidth) + border(style.borderRightWidth))
  const height = Math.floor(root.clientHeight + border(style.borderTopWidth) + border(style.borderBottomWidth))
  return { width, height, viewportWidth: window.innerWidth, viewportHeight: window.innerHeight }
}

/** Take a picture of the app's own main view. */
export async function desktopSnapshot(): Promise<string> {
  const t = tauri()
  if (!t) throw new Error('The desktop app is not available in this browser.')
  const size = pictureSize()
  const { width, height } = size
  const bytes = await t.core.invoke<ArrayBuffer>('main_view_snapshot', { size })
  if (!(bytes instanceof ArrayBuffer) || bytes.byteLength < 24) throw new Error('The desktop picture was empty or incomplete.')
  const header = new DataView(bytes)
  if (header.getUint32(0) !== 0x89504e47 || header.getUint32(4) !== 0x0d0a1a0a) {
    throw new Error('The desktop picture could not be read.')
  }
  if (header.getUint32(16) !== width || header.getUint32(20) !== height) {
    throw new Error('The desktop picture did not match the app size.')
  }
  return await new Promise((resolve, reject) => {
    const reader = new FileReader()
    reader.onerror = () => reject(new Error('The desktop picture could not be read.'))
    reader.onabort = () => reject(new Error('The desktop picture could not be read.'))
    reader.onload = () => {
      const encoded = typeof reader.result === 'string' ? reader.result.split(',', 2)[1] : undefined
      if (encoded) resolve(encoded)
      else reject(new Error('The desktop picture could not be read.'))
    }
    reader.readAsDataURL(new Blob([bytes], { type: 'image/png' }))
  })
}

type NativeVisibility = { visible: boolean; covered: boolean | null }
let visibilityRefresh: (() => Promise<NativeVisibility | null>) | null = null

/** Observe the native window as well as page visibility. */
export function onDesktopVisibility(listener: (visible: boolean, covered: boolean | null) => void): () => void {
  const t = tauri()
  if (!t) return () => {}
  let active = true
  let inflight: Promise<NativeVisibility | null> | null = null
  let unlisten: (() => void) | undefined
  const refresh = () => {
    if (!active) return Promise.resolve(null)
    if (inflight) return inflight
    inflight = Promise.resolve().then(async () => {
      try {
        const bytes = await t.core.invoke<ArrayBuffer>('main_view_snapshot', { size: pictureSize(), visibilityOnly: true })
        if (active && bytes instanceof ArrayBuffer && (bytes.byteLength === 1 || bytes.byteLength === 2)) {
          const state = new Uint8Array(bytes)
          if (state[0] > 1 || (state.length === 2 && state[1] > 1)) return null
          const visibility = { visible: state[0] === 1, covered: state.length === 2 ? state[1] === 1 : null }
          listener(visibility.visible, visibility.covered)
          return visibility
        }
      } catch { /* The page visibility report remains available if the shell cannot answer. */ }
      return null
    }).finally(() => { inflight = null })
    return inflight
  }
  // A snapshot already running may have measured the covered window before
  // focus. Wait for it, then take (or join) a measurement started afterward.
  const refreshAfterFocus = async () => {
    const earlier = inflight
    if (earlier) await earlier
    return refresh()
  }
  visibilityRefresh = refreshAfterFocus
  if (t.event?.listen) void t.event.listen('tauri://resize', () => { void refresh() }).then(off => { if (active) unlisten = off; else off() }).catch(() => {})
  window.addEventListener('focus', refresh)
  const timer = window.setInterval(refresh, 250)
  void refresh()
  return () => {
    active = false
    if (visibilityRefresh === refreshAfterFocus) visibilityRefresh = null
    clearInterval(timer)
    window.removeEventListener('focus', refresh)
    unlisten?.()
  }
}

/** The shell gives this only to its selected main window. */
export async function desktopRelayIdentity(): Promise<string | null> {
  const t = tauri()
  if (!t) return null
  try {
    const identity = await t.core.invoke<unknown>('desktop_relay_identity')
    return typeof identity === 'string' ? identity : null
  } catch { return null }
}

/** Private editor role from this shell's selected main window. */
export async function nativeEditorSession(): Promise<string | null> {
  const t = tauri()
  if (!t) return null
  let timeout: ReturnType<typeof setTimeout> | undefined
  try {
    const session = await Promise.race([
      t.core.invoke<unknown>('editor_session'),
      new Promise<never>((_, reject) => { timeout = setTimeout(() => reject(new Error('The desktop editor connection timed out. Restart Cut and try again.')), 500) }),
    ])
    if (session === null) return null
    if (typeof session === 'string' && /^[a-f0-9]{64}$/.test(session)) return session
    throw new Error('The desktop editor connection was invalid. Restart Cut and try again.')
  } catch {
    throw new Error('The desktop editor connection is unavailable. Restart Cut and try again.')
  } finally { if (timeout) clearTimeout(timeout) }
}

export type PermissionKind = 'microphone' | 'camera' | 'screen'
export type PermissionSettingsReply =
  | { status: 'opened'; cause: string; suggested_action: string }
  | { status: 'refused'; cause: string; suggested_action: string }

/** Open the system privacy page for a recording permission. */
export async function openPermissionSettings(kind: PermissionKind): Promise<PermissionSettingsReply> {
  const t = tauri()
  if (!t) return { status: 'refused', cause: 'System settings cannot be opened from a browser.', suggested_action: 'Open ShellX Cut as a desktop app and try again.' }
  try {
    const value = await t.core.invoke<unknown>('open_permission_settings', { kind })
    if (value && typeof value === 'object') {
      const reply = value as Partial<PermissionSettingsReply>
      if ((reply.status === 'opened' || reply.status === 'refused') && typeof reply.cause === 'string' && typeof reply.suggested_action === 'string' && (reply.status === 'opened' || (reply.cause.trim() && reply.suggested_action.trim()))) return reply as PermissionSettingsReply
    }
  } catch { /* Return the actionable refusal below. */ }
  return { status: 'refused', cause: 'System settings could not be opened.', suggested_action: 'Open your system privacy settings and check the recording permission there.' }
}

export type AboutLinkDestination = 'site' | 'github' | 'release_notes' | 'premium_licence' | 'ffmpeg_licence' | 'vc_runtime_licence' | 'rvm_licence' | import('./downloadLicences').DownloadLicence

/** Ask the shell to open one fixed About destination in the OS default browser. */
export async function openAboutLink(
  destination: AboutLinkDestination,
  version?: string,
): Promise<{ ok: true } | { ok: false; message: string }> {
  const t = tauri()
  if (!t) return { ok: false, message: 'Open the desktop app to launch this link in your default browser.' }
  try {
    await t.core.invoke('open_about_link', { destination, version: version ?? null })
    return { ok: true }
  } catch (error) {
    return {
      ok: false,
      message: typeof error === 'string' && error.trim()
        ? error
        : error instanceof Error && error.message
          ? error.message
          : 'The desktop shell could not open this link in your default browser.',
    }
  }
}

/** A deliberately small reply from the identity-bound desktop source reveal. */
export interface RegisteredSourceRevealReply {
  status: 'launch_requested' | 'refused'
  /** User-facing result text. It never contains the registered source path. */
  message: string
}

function validRegisteredSourceRevealReply(value: unknown): value is RegisteredSourceRevealReply {
  if (!value || typeof value !== 'object') return false
  const candidate = value as Partial<RegisteredSourceRevealReply>
  return (candidate.status === 'launch_requested' || candidate.status === 'refused')
    && typeof candidate.message === 'string'
}

/**
 * Ask the installed shell to reveal a source file by its registered asset id.
 *
 * This bridge intentionally has no path argument. The desktop process reads
 * the live server-owned project registry again, validates the resulting local
 * file, and gives the platform file manager only that resolved file. Browser
 * builds make no native call and return an explicit refusal instead.
 */
export async function revealRegisteredSource(assetId: string): Promise<RegisteredSourceRevealReply> {
  const id = assetId.trim()
  if (!id) {
    return { status: 'refused', message: 'Choose a registered source before revealing its file' }
  }
  const t = tauri()
  if (!t) {
    return { status: 'refused', message: 'Open the desktop app to reveal the registered source file' }
  }
  try {
    const value = await t.core.invoke<unknown>('reveal_registered_source', { assetId: id })
    if (validRegisteredSourceRevealReply(value)) return value
    return { status: 'refused', message: 'The desktop shell returned an invalid source-reveal result' }
  } catch {
    return { status: 'refused', message: 'The desktop shell could not request the file manager for the registered source. Check the asset in Project Assets or Library instead.' }
  }
}

/** The shell resolves the current default or a named render; the UI sends no path. */
export async function revealExportFolder(renderId?: string): Promise<{ status: 'launch_requested' | 'refused'; message: string }> {
  const t = tauri()
  if (!t) return { status: 'refused', message: 'Open the desktop app to show the export folder in the file manager.' }
  try {
    const reply = await t.core.invoke<unknown>('reveal_export_folder', { renderId: renderId ?? null })
    if (reply && typeof reply === 'object') {
      const value = reply as { status?: unknown; message?: unknown }
      if ((value.status === 'launch_requested' || value.status === 'refused') && typeof value.message === 'string') {
        return { status: value.status, message: value.message }
      }
    }
    return { status: 'refused', message: 'Cut could not read the export folder. Try again.' }
  } catch {
    return { status: 'refused', message: 'Cut could not open the export folder. Copy its path from Settings instead.' }
  }
}

export interface RecordHotkeyCapability {
  schema: 'shellx-cut/record-hotkey-capability@1'
  state: 'disabled' | 'configured' | 'observed' | 'registered' | 'unavailable'
  scope: 'focused_only' | 'global'
  backend: 'none' | 'gnome_custom_keybinding' | 'native_global_shortcut'
  enabled: boolean
  can_enable: boolean
  reason: string | null
}

function validRecordHotkeyCapability(value: unknown): value is RecordHotkeyCapability {
  if (!value || typeof value !== 'object') return false
  const candidate = value as Partial<RecordHotkeyCapability>
  return candidate.schema === 'shellx-cut/record-hotkey-capability@1'
    && ['disabled', 'configured', 'observed', 'registered', 'unavailable'].includes(String(candidate.state))
    && ['focused_only', 'global'].includes(String(candidate.scope))
    && ['none', 'gnome_custom_keybinding', 'native_global_shortcut'].includes(String(candidate.backend))
    && typeof candidate.enabled === 'boolean'
    && typeof candidate.can_enable === 'boolean'
    && (candidate.reason === null || typeof candidate.reason === 'string')
}

export async function getRecordHotkeyCapability(): Promise<RecordHotkeyCapability | null> {
  const t = tauri()
  if (!t) return null
  try {
    const value = await t.core.invoke<unknown>('get_record_hotkey_capability')
    return validRecordHotkeyCapability(value) ? value : null
  } catch {
    return null
  }
}

async function setGnomeRecordHotkey(command: 'enable_gnome_record_hotkey' | 'disable_gnome_record_hotkey'): Promise<RecordHotkeyCapability | null> {
  const t = tauri()
  if (!t) return null
  try {
    const value = await t.core.invoke<unknown>(command)
    return validRecordHotkeyCapability(value) ? value : null
  } catch {
    return null
  }
}

export function enableGnomeRecordHotkey(): Promise<RecordHotkeyCapability | null> {
  return setGnomeRecordHotkey('enable_gnome_record_hotkey')
}

export function disableGnomeRecordHotkey(): Promise<RecordHotkeyCapability | null> {
  return setGnomeRecordHotkey('disable_gnome_record_hotkey')
}

export function onRecordHotkeyCapability(cb: (capability: RecordHotkeyCapability) => void): () => void {
  const t = tauri()
  if (!t) return () => {}
  let off: (() => void) | null = null
  let cancelled = false
  t.event.listen('cut:record-hotkey-capability', ({ payload }) => {
    if (validRecordHotkeyCapability(payload)) cb(payload)
  }).then((unlisten) => {
    if (cancelled) unlisten()
    else off = unlisten
  }).catch(() => {})
  return () => {
    cancelled = true
    off?.()
  }
}

export interface LaunchUpdatePreference {
  schema: 'shellx-cut/update-preferences/1'
  check_on_launch: boolean
}

function validLaunchUpdatePreference(value: unknown): value is LaunchUpdatePreference {
  if (!value || typeof value !== 'object') return false
  const candidate = value as Partial<LaunchUpdatePreference>
  return candidate.schema === 'shellx-cut/update-preferences/1'
    && typeof candidate.check_on_launch === 'boolean'
}

/** Read the installed shell's persisted launch-update preference. */
export async function getLaunchUpdatePreference(): Promise<LaunchUpdatePreference | null> {
  const t = tauri()
  if (!t) return null
  try {
    const value = await t.core.invoke<unknown>('get_update_preferences')
    return validLaunchUpdatePreference(value) ? value : null
  } catch {
    return null
  }
}

/** Replace the installed shell's launch-update preference and re-read it. */
export async function setLaunchUpdatePreference(
  checkOnLaunch: boolean,
): Promise<LaunchUpdatePreference | null> {
  const t = tauri()
  if (!t) return null
  try {
    const value = await t.core.invoke<unknown>('set_update_preferences', {
      checkOnLaunch,
    })
    return validLaunchUpdatePreference(value) ? value : null
  } catch {
    return null
  }
}

/**
 * Read the shell's live update snapshot (update_state.rs). Null in a browser
 * build or when the bridge/validation fails — callers render nothing then.
 */
export async function getShellUpdateState(): Promise<ShellUpdateState | null> {
  const t = tauri()
  if (!t) return null
  try {
    const value = await t.core.invoke<unknown>('get_update_state')
    return validShellUpdateState(value) ? value : null
  } catch {
    return null
  }
}

/**
 * Manual "Check for updates" (Settings > About). Deliberately independent of
 * the automatic-check preference — the shell command performs one check on
 * this explicit request and returns the post-check snapshot. Null = bridge
 * unavailable (browser build) or an invalid reply.
 */
export async function checkForUpdatesNow(): Promise<ShellUpdateState | null> {
  const t = tauri()
  if (!t) return null
  try {
    const value = await t.core.invoke<unknown>('update_check_now')
    return validShellUpdateState(value) ? value : null
  } catch {
    return null
  }
}

/** Agent checks use the shell's shared cooldown. */
export async function checkForAgentUpdates(): Promise<ShellUpdateState | null> {
  const t = tauri()
  if (!t) return null
  try {
    const value = await t.core.invoke<unknown>('update_check_now', { agent: true })
    if (!validShellUpdateState(value) || typeof value.agent_check_performed !== 'boolean' || !(value.next_check_after == null || typeof value.next_check_after === 'number')) return null
    return value
  } catch { return null }
}

/** Reply shape of `update_install_now` (the flow either restarts the app or
 *  reports exactly why it did not). */
export interface UpdateInstallReply {
  ok: boolean
  /** True when the user chose "Later" in the native confirm. */
  cancelled?: boolean
  /** Honest failure text when the install could not complete. */
  error?: string
}

/**
 * Ask the shell to install the offered update. The SHELL still runs the
 * native confirm dialog and the signature-verified download+install — the
 * webview can only request. On success the app restarts, so this promise may
 * never resolve; on decline/failure it resolves with the honest reply. Null =
 * bridge unavailable (browser build).
 */
export async function installUpdateNow(): Promise<UpdateInstallReply | null> {
  const t = tauri()
  if (!t) return null
  try {
    const value = await t.core.invoke<unknown>('update_install_now')
    if (value && typeof value === 'object' && typeof (value as UpdateInstallReply).ok === 'boolean') {
      return value as UpdateInstallReply
    }
    return { ok: false, error: 'the desktop shell returned an unexpected reply' }
  } catch (error) {
    return { ok: false, error: error instanceof Error ? error.message : String(error) }
  }
}

/**
 * Subscribe to shell update-state broadcasts (`cut:update-state`, emitted by
 * update_state.rs on every transition). Same `window.__TAURI__.event.listen`
 * path as onRecordHotkey (the engine-served remote origin holds
 * core:event:allow-listen). Invalid payloads are dropped, not surfaced.
 * Returns an unsubscribe fn; a no-op outside Tauri.
 */
export function onShellUpdateState(cb: (state: ShellUpdateState) => void, ready: () => void): () => void {
  const t = tauri()
  if (!t) return () => {}
  let off: (() => void) | null = null
  let cancelled = false
  t.event
    .listen('cut:update-state', (event) => {
      if (!cancelled && validShellUpdateState(event.payload)) cb(event.payload)
    })
    .then((unlisten) => {
      // Unsubscribed before the listener registered ⇒ drop it immediately
      // (mirrors onRecordHotkey — avoids a leaked listener across re-subscribes).
      if (cancelled) unlisten()
      else off = unlisten
    }, () => { /* An initial read still works if listening fails. */ })
    .then(() => { if (!cancelled) ready() })
  return () => {
    cancelled = true
    off?.()
  }
}

/**
 * Ask for destructive-action confirmation without using the dialog plugin's
 * injected `window.confirm` shim. In dialog 2.7.x that legacy shim invokes the
 * removed `plugin:dialog|confirm` command, while the supported module API
 * routes through `plugin:dialog|message`.
 *
 * Fail closed: an unavailable native dialog never authorizes the action.
 */
export async function confirmAction(
  text: string,
  opts?: { title?: string; okLabel?: string; cancelLabel?: string },
): Promise<boolean> {
  if (!isTauri()) {
    return typeof window !== 'undefined' ? window.confirm(text) : false
  }
  try {
    const { confirm } = await loadTrackedDialogs('confirmAction')
    return await confirm(text, {
      title: opts?.title ?? 'ShellX Cut',
      kind: 'warning',
      okLabel: opts?.okLabel,
      cancelLabel: opts?.cancelLabel,
    })
  } catch {
    return false
  }
}

/** Show an actionable error through the supported dialog message command. */
export async function showMessage(
  text: string,
  opts?: { title?: string; kind?: 'info' | 'warning' | 'error' },
): Promise<void> {
  if (!isTauri()) {
    if (typeof window !== 'undefined') window.alert(text)
    return
  }
  try {
    const { message } = await loadTrackedDialogs('showMessage')
    await message(text, {
      title: opts?.title ?? 'ShellX Cut',
      kind: opts?.kind ?? 'info',
    })
  } catch {
    // The caller already owns its inline error state; a native-message failure
    // must not turn into an unhandled page error.
  }
}

/**
 * Toggle the native app window's fullscreen state.
 *
 * WebKit/WKWebView does not consistently expose the browser Fullscreen API.
 * The preview therefore uses this narrowly-scoped Tauri window command as its
 * installed-app fallback. The selected loopback origin receives only the
 * matching set/is permissions in the desktop capability.
 */
export async function setAppWindowFullscreen(fullscreen: boolean): Promise<boolean> {
  const t = tauri()
  if (!t) return false
  try {
    await t.core.invoke('plugin:window|set_fullscreen', {
      label: 'main',
      value: fullscreen,
    })
    return true
  } catch {
    return false
  }
}

/** Read the native window state so an OS-level Esc exit cannot leave the UI lying. */
export async function isAppWindowFullscreen(): Promise<boolean | null> {
  const t = tauri()
  if (!t) return null
  try {
    return await t.core.invoke<boolean>('plugin:window|is_fullscreen', { label: 'main' })
  } catch {
    return null
  }
}

function mediaPickerFilters() {
  return [
    {
      name: 'Media (video, audio, image)',
      extensions: [
        'mp4', 'mov', 'mkv', 'webm', 'avi', 'm4v', 'm2ts', 'mts',
        'mp3', 'wav', 'm4a', 'aac', 'flac', 'ogg', 'opus',
        'png', 'jpg', 'jpeg', 'webp', 'gif', 'bmp', 'tiff',
      ],
    },
  ]
}

/**
 * A native file dialog that FAILS to open (as opposed to one the person
 * cancels, which resolves with no selection) must not look like a cancel.
 * The failure goes to the app's shared notice, so the person reads it and
 * `ui.state.notices` lists it (`source: "app"`, `code: "picker_failed"`).
 */
function reportPickerFailure(picker: string, error: unknown): void {
  const reason = typeof error === 'string' && error.trim()
    ? error.trim()
    : error instanceof Error && error.message
      ? error.message
      : ''
  publishUserActionMessage(
    `The file chooser could not open (${picker})${reason ? `: ${reason}` : ''}. Nothing was changed. Try again; if it keeps failing, restart ShellX Cut.`,
    { source: 'app', code: 'picker_failed' },
  )
}

/**
 * Open the native OS file picker (multi-select, media filter) and return the
 * chosen absolute paths — empty if cancelled or not in Tauri.
 *
 * Uses the dialog plugin's JS `open()` (command `plugin:dialog|open`) rather
 * than a custom app command: the Cut UI is served from the engine's loopback
 * http origin, where Tauri denies app-command IPC; the dialog plugin permission
 * `dialog:allow-open` CAN be granted to that remote origin (capabilities/
 * engine-remote.json), so this is the path that actually works from the
 * engine-served webview.
 */
export async function pickMedia(): Promise<string[]> {
  if (!isTauri()) return []
  try {
    const { open } = await loadTrackedDialogs('pickMedia')
    const sel = await open({
      multiple: true,
      title: 'Import media — ShellX Cut',
      filters: mediaPickerFilters(),
    })
    if (!sel) return []
    const arr = Array.isArray(sel) ? sel : [sel]
    // Normalize: open() yields path strings (older builds yield {path}).
    return arr.map((s) => (typeof s === 'string' ? s : (s as { path?: string })?.path ?? '')).filter(Boolean)
  } catch (error) {
    reportPickerFailure('pickMedia', error)
    return []
  }
}

/** Pick one replacement path for a missing linked Library item. */
export async function pickLibraryRelinkMedia(): Promise<string | null> {
  if (!isTauri()) return null
  try {
    const { open } = await loadTrackedDialogs('pickLibraryRelinkMedia')
    const sel = await open({
      multiple: false,
      title: 'Relink missing Library media — ShellX Cut',
      filters: mediaPickerFilters(),
    })
    if (!sel) return null
    return typeof sel === 'string' ? sel : (sel as { path?: string })?.path ?? null
  } catch (error) {
    reportPickerFailure('pickLibraryRelinkMedia', error)
    return null
  }
}

/**
 * Open the native OS folder picker and return the chosen absolute directory —
 * null if cancelled or not in Tauri. Used by the export menu's "Choose folder…"
 * (the destination for renders/exports). Same dialog-plugin path as pickMedia
 * (`dialog:allow-open` works from the engine-served remote origin); `directory:
 * true` makes it a folder picker.
 */
export async function pickFolder(options: { title?: string } = {}): Promise<string | null> {
  if (!isTauri()) return null
  try {
    const { open } = await loadTrackedDialogs('pickFolder')
    const sel = await open({ directory: true, multiple: false, title: options.title ?? 'Choose export folder — ShellX Cut' })
    if (!sel) return null
    return typeof sel === 'string' ? sel : (sel as { path?: string })?.path ?? null
  } catch (error) {
    reportPickerFailure('pickFolder', error)
    return null
  }
}

/** Choose one portable Cut project package received from another editor. */
export async function pickProjectPackage(): Promise<string | null> {
  if (!isTauri()) return null
  try {
    const { open } = await loadTrackedDialogs('pickProjectPackage')
    const selected = await open({
      multiple: false,
      title: 'Open project package — ShellX Cut',
      filters: [{ name: 'ShellX Cut project package', extensions: ['cutpackage'] }],
    })
    if (!selected) return null
    return typeof selected === 'string' ? selected : (selected as { path?: string }).path ?? null
  } catch (error) {
    publishUserActionMessage('The project package chooser could not open. Try again; if it keeps failing, restart ShellX Cut.', { source: 'app', code: 'picker_failed' })
    return null
  }
}

/** Pick the root of an existing local ShellX Motion package for clip relinking. */
export async function pickMotionPackage(): Promise<string | null> {
  if (!isTauri()) return null
  try {
    const { open } = await loadTrackedDialogs('pickMotionPackage')
    const sel = await open({ directory: true, multiple: false, title: 'Relink ShellX Motion package' })
    if (!sel) return null
    return typeof sel === 'string' ? sel : (sel as { path?: string })?.path ?? null
  } catch (error) {
    reportPickerFailure('pickMotionPackage', error)
    return null
  }
}

/**
 * Open the native OS save dialog for any export/render action and return the
 * chosen absolute output file path. The caller supplies a friendly default name
 * and file filters; browser/remote builds get null and can fall back to the
 * configured default export folder.
 */
export async function pickExportOutput(opts?: {
  title?: string
  defaultPath?: string
  filters?: ReadonlyArray<{ name: string; extensions: readonly string[] }>
}): Promise<string | null> {
  if (!isTauri()) return null
  try {
    const { save } = await loadTrackedDialogs('pickExportOutput')
    const sel = await save({
      title: opts?.title ?? 'Choose output file — ShellX Cut',
      defaultPath: opts?.defaultPath ?? 'ShellX Cut export.mp4',
      filters: opts?.filters?.map((f) => ({ name: f.name, extensions: [...f.extensions] })) ?? [
        { name: 'Video render', extensions: ['mp4', 'mov', 'mkv', 'webm'] },
        { name: 'Audio render', extensions: ['wav', 'mp3', 'm4a'] },
        { name: 'Captions and sidecars', extensions: ['srt', 'vtt', 'ass', 'txt', 'md', 'xml', 'fcpxml', 'otio', 'edl'] },
      ],
    })
    if (!sel) return null
    return typeof sel === 'string' ? sel : (sel as { path?: string })?.path ?? null
  } catch (error) {
    reportPickerFailure('pickExportOutput', error)
    return null
  }
}

/**
 * Open the native OS save dialog for a single render-queue delivery and return
 * the chosen absolute output file path. The manual text field remains the
 * fallback for browser/remote use and for engines on an unmatched ephemeral
 * loopback port.
 */
export async function pickRenderOutput(): Promise<string | null> {
  return pickExportOutput({
    title: 'Choose output file — ShellX Cut',
    defaultPath: 'ShellX Cut render.mp4',
    filters: [
      { name: 'Video render', extensions: ['mp4', 'mov', 'mkv', 'webm'] },
      { name: 'Audio render', extensions: ['wav', 'mp3', 'm4a'] },
    ],
  })
}

/**
 * Open the native OS file picker filtered to OpenTimelineIO (.otio) files and
 * return the chosen absolute path — null if cancelled or not in Tauri. Used by
 * the topbar's "Import timeline (OTIO)…" entry, the human counterpart to
 * export.otio. Same dialog-plugin path as pickMedia (`dialog:allow-open` works
 * from the engine-served remote origin); single-select, .otio filter. The
 * engine's import.otio reads the path server-side, exactly like media.import.
 */
export async function pickOtio(): Promise<string | null> {
  if (!isTauri()) return null
  try {
    const { open } = await loadTrackedDialogs('pickOtio')
    const sel = await open({
      multiple: false,
      title: 'Import timeline (OpenTimelineIO) — ShellX Cut',
      filters: [{ name: 'OpenTimelineIO (.otio)', extensions: ['otio'] }],
    })
    if (!sel) return null
    return typeof sel === 'string' ? sel : (sel as { path?: string })?.path ?? null
  } catch (error) {
    reportPickerFailure('pickOtio', error)
    return null
  }
}

/**
 * Pick an existing SUBTITLE file (SRT / WebVTT / ASS/SSA) to import as caption
 * clips — the human counterpart to captions.import (the inverse of export.srt/
 * export.vtt/export.ass, so subtitles round-trip). Mirrors pickOtio: same
 * dialog-plugin path (works from the engine-served remote origin), single-select.
 * The engine's captions.import reads the path server-side, exactly like
 * media.import. Returns the chosen absolute path, or null (cancelled / not Tauri).
 */
export async function pickSubtitle(): Promise<string | null> {
  if (!isTauri()) return null
  try {
    const { open } = await loadTrackedDialogs('pickSubtitle')
    const sel = await open({
      multiple: false,
      title: 'Import captions (SRT / VTT / ASS) — ShellX Cut',
      filters: [{ name: 'Subtitles (.srt .vtt .ass .ssa)', extensions: ['srt', 'vtt', 'ass', 'ssa'] }],
    })
    if (!sel) return null
    return typeof sel === 'string' ? sel : (sel as { path?: string })?.path ?? null
  } catch (error) {
    reportPickerFailure('pickSubtitle', error)
    return null
  }
}

/** Pick feedback JSON downloaded from a ShellX Cut offline review package. */
export async function pickReviewFeedback(): Promise<string | null> {
  if (!isTauri()) return null
  try {
    const { open } = await loadTrackedDialogs('pickReviewFeedback')
    const sel = await open({
      multiple: false,
      title: 'Import review feedback — ShellX Cut',
      filters: [{ name: 'ShellX Cut review feedback (.json)', extensions: ['json'] }],
    })
    if (!sel) return null
    return typeof sel === 'string' ? sel : (sel as { path?: string })?.path ?? null
  } catch (error) {
    reportPickerFailure('pickReviewFeedback', error)
    return null
  }
}

/**
 * Pick a 3D LUT file (.cube) for the color grade — the human counterpart to the
 * edit.grade `lut` param (the engine fences it: must end .cube + exist). Mirrors
 * pickOtio/pickSubtitle: same dialog-plugin path (works from the engine-served
 * remote origin), single-select, .cube filter. The engine reads the path
 * server-side, exactly like media.import. Returns the chosen absolute path, or
 * null (cancelled / not in Tauri — the manual path input stays the fallback).
 */
export async function pickCube(): Promise<string | null> {
  if (!isTauri()) return null
  try {
    const { open } = await loadTrackedDialogs('pickCube')
    const sel = await open({
      multiple: false,
      title: 'Choose a LUT (.cube) — ShellX Cut',
      filters: [{ name: '3D LUT (.cube)', extensions: ['cube'] }],
    })
    if (!sel) return null
    return typeof sel === 'string' ? sel : (sel as { path?: string })?.path ?? null
  } catch (error) {
    reportPickerFailure('pickCube', error)
    return null
  }
}

/**
 * Pick the ffmpeg EXECUTABLE for the manual override (Settings>Environment
 * "Change ffmpeg"). NO extension filter — on macOS/Linux the binary is just
 * "ffmpeg" with no extension (a filter would hide it); the engine
 * (system.set_ffmpeg) validates the pick actually runs `ffmpeg -version`.
 * Returns the chosen absolute path, or null (cancelled / not in Tauri).
 */
export async function pickFfmpeg(): Promise<string | null> {
  if (!isTauri()) return null
  try {
    const { open } = await loadTrackedDialogs('pickFfmpeg')
    const sel = await open({ multiple: false, title: 'Choose the ffmpeg executable — ShellX Cut' })
    if (!sel) return null
    return typeof sel === 'string' ? sel : (sel as { path?: string })?.path ?? null
  } catch (error) {
    reportPickerFailure('pickFfmpeg', error)
    return null
  }
}

/**
 * Subscribe to OS file drops on the window (Tauri's built-in drag-drop events).
 * `onPaths` receives the dropped absolute paths; `onOver`/`onLeave` drive the
 * drop hint. Returns an unsubscribe fn (no-op outside Tauri).
 *
 * Tauri 2's official `getCurrentWebview().onDragDropEvent` adapter targets the
 * current Webview and normalizes native enter/over/drop/leave payloads.
 */
export function onFileDrop(handlers: {
  onPaths: (paths: string[]) => void
  onOver?: () => void
  onLeave?: () => void
}): () => void {
  if (!isTauri()) return () => {}
  let off: (() => void) | null = null
  let cancelled = false
  void import('@tauri-apps/api/webview')
    .then(({ getCurrentWebview }) => getCurrentWebview().onDragDropEvent((event) => {
      if (event.payload.type === 'enter' || event.payload.type === 'over') {
        handlers.onOver?.()
      } else if (event.payload.type === 'leave') {
        handlers.onLeave?.()
      } else {
        handlers.onLeave?.()
        if (event.payload.paths.length) handlers.onPaths(event.payload.paths)
      }
    }))
    .then((unlisten) => {
      if (cancelled) {
        unlisten()
      } else {
        off = unlisten
      }
    })
    .catch(() => {
      // A browser origin or denied native event capability keeps the ordinary
      // import button available; never leave an unhandled initialization error.
    })
  return () => {
    cancelled = true
    if (off) {
      off()
      off = null
    }
  }
}

/**
 * Subscribe to the GLOBAL record hotkey (OS-level F9). The desktop shell
 * (lib.rs) registers F9 as a global OS shortcut — it fires even while ANOTHER
 * app is focused, which is essential for a screen recorder (the Cut window is
 * backgrounded the whole time it records other apps, so a focused-window
 * keydown can never reliably STOP a capture). The Rust handler emits the
 * `cut:record-hotkey` Tauri event; the app-level recording session subscribes
 * here and toggles start⇄stop in either Edit or Record.
 *
 * Same `window.__TAURI__.event.listen` path as onFileDrop (withGlobalTauri ⇒ no
 * @tauri-apps/api bundle needed; the engine-served remote origin is granted
 * core:event:allow-listen). Returns an unsubscribe fn; a NO-OP outside Tauri
 * (the plain web/dev build has no shell, so there is no global hotkey there —
 * the app-level session keeps its focused-window F9 fallback for that case).
 */
export function onRecordHotkey(cb: () => void): () => void {
  const t = tauri()
  if (!t) return () => {}
  let off: (() => void) | null = null
  let cancelled = false
  t.event
    .listen('cut:record-hotkey', () => cb())
    .then((unlisten) => {
      // Unsubscribed before the listener registered ⇒ drop it immediately
      // (mirrors onFileDrop — avoids a leaked listener across re-subscribes).
      if (cancelled) unlisten()
      else off = unlisten
    })
    .catch(() => {})
  return () => {
    cancelled = true
    off?.()
  }
}

/**
 * The desktop shell holds a window close or quit while a recording runs and
 * asks this window to save it (`cut:close-requested`). Returns an unsubscribe
 * fn; a no-op outside the desktop app.
 */
export function onCloseRequested(cb: () => void): () => void {
  const t = tauri()
  if (!t) return () => {}
  let off: (() => void) | null = null
  let cancelled = false
  t.event
    .listen('cut:close-requested', () => cb())
    .then((unlisten) => {
      if (cancelled) unlisten()
      else off = unlisten
    })
    .catch(() => {})
  return () => {
    cancelled = true
    off?.()
  }
}

/** Tell the shell this window is saving the recording before it closes. */
export async function acknowledgeCloseRequest(): Promise<boolean> {
  const t = tauri()
  if (!t) return false
  try { return await t.core.invoke<boolean>('acknowledge_close_request') } catch { return false }
}

/** Tell the shell the recording is saved (or the attempt ended); it closes now. */
export async function finishCloseRequest(): Promise<boolean> {
  const t = tauri()
  if (!t) return false
  try { return await t.core.invoke<boolean>('finish_close_request') } catch { return false }
}

/** What the shell asks when the app closes while an export (or other work
 * someone asked for) runs: the engine's sentence and the named jobs. */
/** One running job of the quit question, as the engine's records list it. */
export interface QuitJob {
  job_id: string
  kind: string
  progress?: number
  message?: string | null
}

export interface QuitJobsQuestion {
  message: string
  cause: string
  suggested_action: string
  question: string
  /** One record per running job. A job's message is free text (it can hold
   * ';' or ','), so the list is never made by splitting `cause`. */
  running?: QuitJob[]
}

/** Subscribe to the shell's export question at close (`cut:quit-jobs-running`)
 * and to its end when the work finished meanwhile (`cut:quit-jobs-settled`). */
export function onQuitJobsQuestion(
  asked: (question: QuitJobsQuestion) => void,
  settled: () => void,
): () => void {
  const t = tauri()
  if (!t) return () => {}
  const offs: Array<() => void> = []
  let cancelled = false
  const keep = (unlisten: () => void) => {
    if (cancelled) unlisten()
    else offs.push(unlisten)
  }
  t.event.listen('cut:quit-jobs-running', (event) => asked(event.payload as QuitJobsQuestion)).then(keep).catch(() => {})
  t.event.listen('cut:quit-jobs-settled', () => settled()).then(keep).catch(() => {})
  return () => {
    cancelled = true
    for (const off of offs) off()
  }
}

/** Tell the shell this window shows the export question. */
export async function acknowledgeQuitQuestion(): Promise<boolean> {
  const t = tauri()
  if (!t) return false
  try { return await t.core.invoke<boolean>('acknowledge_quit_question') } catch { return false }
}

/** The person's answer: `stop` quits and stops the work; false keeps working. */
export async function answerQuitQuestion(stop: boolean): Promise<boolean> {
  const t = tauri()
  if (!t) return false
  try { return await t.core.invoke<boolean>('answer_quit_question', { stop }) } catch { return false }
}

/** A second launch named a project (`cut:open-project`): the shell brought this
 * window forward and asks it to open that project. */
export function onShellOpenProject(cb: (path: string) => void): () => void {
  const t = tauri()
  if (!t) return () => {}
  let off: (() => void) | null = null
  let cancelled = false
  t.event
    .listen('cut:open-project', (event) => {
      const path = (event.payload as { path?: unknown } | null)?.path
      if (typeof path === 'string' && path) cb(path)
    })
    .then((unlisten) => {
      if (cancelled) unlisten()
      else off = unlisten
    })
    .catch(() => {})
  return () => {
    cancelled = true
    off?.()
  }
}

/** The project path the app was launched with, once; null when none. */
export async function takeLaunchProject(): Promise<string | null> {
  const t = tauri()
  if (!t) return null
  try { return (await t.core.invoke<string | null>('take_launch_project')) ?? null } catch { return null }
}

export interface FocusWindowReply {
  in_front: boolean
  attention_requested: boolean
  focused: boolean | null
  visible: boolean | null
  minimized: boolean | null
  reason: string
}

function validFocusWindowReply(value: unknown): value is FocusWindowReply {
  if (!value || typeof value !== 'object') return false
  const candidate = value as Partial<FocusWindowReply>
  return typeof candidate.in_front === 'boolean'
    && typeof candidate.attention_requested === 'boolean'
    && (candidate.focused === null || typeof candidate.focused === 'boolean')
    && (candidate.visible === null || typeof candidate.visible === 'boolean')
    && (candidate.minimized === null || typeof candidate.minimized === 'boolean')
    && typeof candidate.reason === 'string'
}

/** Ask the desktop shell to bring the main window to the front and read back
 * whether it became visible and focused. Returns null outside the desktop app. */
export async function focusMainWindow(): Promise<
  | { status: 'ok'; reply: FocusWindowReply }
  | { status: 'no_desktop' }
  | { status: 'error'; message: string }
> {
  const t = tauri()
  if (!t) return { status: 'no_desktop' }
  try {
    const value = await t.core.invoke<unknown>('focus_main_window')
    if (!validFocusWindowReply(value)) {
      return { status: 'error', message: 'The desktop shell returned an invalid window focus reply.' }
    }
    if (value.in_front) {
      const visibility = visibilityRefresh ? await visibilityRefresh() : null
      if (!visibility) return { status: 'error', message: 'The app window visibility could not be refreshed after focus.' }
      if (!visibility.visible || visibility.covered === true) {
        return { status: 'error', message: 'The app window is still hidden or covered after focus.' }
      }
    }
    return { status: 'ok', reply: value }
  } catch (error) {
    const message = typeof error === 'string' && error.trim()
      ? error
      : error instanceof Error && error.message
        ? error.message
        : 'The desktop shell could not bring the main window to the front.'
    return { status: 'error', message }
  }
}
