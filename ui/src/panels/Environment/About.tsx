// About.tsx — About + version + the FULL update surface for Settings > About.
//
// The version comes from the engine doctor's `app_version` (system.doctor): the
// Cut UI is SERVED BY cutd (a remote loopback origin) where Tauri 2 blocks
// plugin/command IPC, so the engine — not a Tauri call — is the version source
// of truth. The auto-updater itself runs in the desktop SHELL
// (app/desktop/src-tauri/src/update_state.rs): quiet checks at launch and
// every 6 hours (both governed by the Storage & privacy toggle), results
// surfaced as the topbar button + this panel — never a startup dialog.
//
// This panel shows the whole honest picture over the narrow bridge
// (lib/tauri.ts): current status ("available vX" / "you're on the latest" /
// a bounded failure sentence / the Linux deb-rpm explanation), a "checked N ago"
// timestamp, a manual "Check for updates" button (works even when automatic
// checks are off — an explicit click is its own consent), an "Install &
// restart" action while an update is offered (the shell still runs the native
// confirm + signature-verified install), and a release-notes link. In a
// browser/remote build none of the controls render (isTauri() false) — only
// the disclosure prose and links remain. A Linux AppImage gets the same
// controls as Windows; a Linux deb/rpm install (`mode: 'link_only'`) gets
// the release link beside "Check for updates", labelled "Open release page", in
// place of "Install & restart", and never installs.
//
// Callers: SettingsCategoryContent (Settings > About). Deps: lib/doctor,
// lib/tauri (bridge), lib/updateState (pure model).

import { useCallback, useEffect, useRef, useState, type MouseEvent } from 'react'
import { Button } from '../../ds/controls'
import { useControl } from '../../lib/availability'
import type { DoctorReport } from '../../lib/doctor'
import {
  checkForUpdatesNow,
  getShellUpdateState,
  getLaunchUpdatePreference,
  installUpdateNow,
  isTauri,
  onShellUpdateState,
  type AboutLinkDestination,
} from '../../lib/tauri'
import { handleAboutLinkClick } from './aboutLinkClick'
import ThirdPartyNotices from './ThirdPartyNotices'
import {
  describeUpdateStatus,
  formatCheckedAgo,
  isLinkOnly,
  releaseNotesUrl,
  safeUpdateError,
  shouldShowUpdateButton,
  type ShellUpdateState,
} from '../../lib/updateState'
import { updateChecksView } from '../../lib/updateChecks'
import './about-update.css'

export default function About({ report }: { report: DoctorReport | null }) {
  const version = report?.app_version ?? '—'
  const [automaticChecks, setAutomaticChecks] = useState<boolean | null>(null)
  const [snapshot, setSnapshot] = useState<ShellUpdateState | null>(null)
  // Local honest feedback when the BRIDGE itself fails (distinct from the
  // shell reporting a failed check inside a valid snapshot).
  const [bridgeError, setBridgeError] = useState<string | null>(null)
  const [linkError, setLinkError] = useState<string | null>(null)
  const [requestingCheck, setRequestingCheck] = useState(false)
  const [requestingInstall, setRequestingInstall] = useState(false)
  // Re-render tick so "Checked N ago" stays truthful while the panel is open.
  const [nowMs, setNowMs] = useState(() => Date.now())
  const live = useRef(true)

  const refresh = useCallback(() => {
    // Re-checks isTauri() each call — a test fixture that installs a bridge
    // then dispatches 'cut:refresh-update-state' (the 'cut:refresh-doctor'
    // idiom) gets a read; a removed bridge clears the surface entirely (no
    // bridge ⇒ no controls, matching the browser build).
    if (!isTauri()) {
      setSnapshot(null)
      setBridgeError(null)
      return
    }
    void getLaunchUpdatePreference().then((preference) => { if (live.current) setAutomaticChecks(preference?.check_on_launch ?? null) })
    void getShellUpdateState().then((state) => {
      if (live.current && state) setSnapshot(state)
    })
  }, [])

  useEffect(() => {
    live.current = true
    refresh()
    const off = onShellUpdateState((state) => {
      if (live.current) setSnapshot(state)
    })
    const onRefresh = () => refresh()
    document.addEventListener('cut:refresh-update-state', onRefresh)
    document.addEventListener('cut:refresh-update-preference', onRefresh)
    const tick = setInterval(() => setNowMs(Date.now()), 30_000)
    return () => {
      live.current = false
      off()
      document.removeEventListener('cut:refresh-update-state', onRefresh)
      document.removeEventListener('cut:refresh-update-preference', onRefresh)
      clearInterval(tick)
    }
  }, [refresh])

  const checkNow = async () => {
    if (requestingCheck) return
    setRequestingCheck(true)
    setBridgeError(null)
    // Manual check: the shell command ignores the automatic-check preference,
    // so this button keeps working when Storage & privacy turns auto off.
    const state = await checkForUpdatesNow()
    if (!live.current) return
    setRequestingCheck(false)
    if (state) setSnapshot(state)
    else setBridgeError('The desktop shell did not answer the update check request.')
  }

  const installNow = async () => {
    if (requestingInstall) return
    setRequestingInstall(true)
    setBridgeError(null)
    // Shell-owned flow: native confirm → verified install → restart. On
    // success this never resolves; decline/failure resolves honestly and the
    // snapshot broadcast carries the error text for the status line.
    const reply = await installUpdateNow()
    if (!live.current) return
    setRequestingInstall(false)
    if (reply && !reply.ok && !reply.cancelled) refresh()
  }

  // Desktop shell present = the update surface is real. Browser/remote builds
  // render prose only (no dead controls — nothing here can act there).
  const desktop = snapshot !== null
  const status = describeUpdateStatus(snapshot)
  // Linux (deb/rpm) makes no update request: no "automatic checks are on" line and its own paragraph below.
  const checksView = updateChecksView(snapshot, automaticChecks)
  const checkedAgo = snapshot ? formatCheckedAgo(snapshot.checked_at, nowMs) : null
  const installable = shouldShowUpdateButton(snapshot) && !isLinkOnly(snapshot)
  const releasePageOffer = shouldShowUpdateButton(snapshot) && isLinkOnly(snapshot)
  const checking = requestingCheck || !!snapshot?.checking
  const installing = requestingInstall || !!snapshot?.installing
  // Own work is shown busy by the button itself; the other button waits (one update job at a time).
  const checkControl = useControl('about-check-updates', { 'operation.running': installing })
  const installControl = useControl('about-install-update', { 'operation.running': checking })

  const openLink = (destination: AboutLinkDestination, version?: string) => (event: MouseEvent<HTMLAnchorElement>) => {
    void handleAboutLinkClick(destination, version, event, (message) => {
      if (live.current) setLinkError(message)
    })
  }

  // One link to the release page of the offered (else latest) version. A deb/rpm
  // offer shows it beside "Check for updates" as the way to get the new version;
  // otherwise it sits with the other links.
  const releasePageLink = (label: string) => (
    <a
      href={releaseNotesUrl(snapshot)}
      target="_blank"
      rel="noopener noreferrer"
      data-cut-about-release-notes
      data-cut-about-link="release_notes"
      onClick={openLink('release_notes', snapshot?.status === 'available' ? snapshot.version ?? undefined : undefined)}
    >
      {label}
    </a>
  )

  return (
    <section className="env-about" data-cut-about data-cut-app-version={version}>
      <div className="env-about-row">
        <span className="env-about-name">ShellX Cut</span>
        <span className="env-about-version" data-cut-about-version>
          v{version}
        </span>
      </div>
      <p className="env-about-tag">
        Agent-native video editor that you and an AI assistant can use together.
      </p>

      {desktop && (
        <div className="env-about-updates" data-cut-about-update-panel>
          <p
            className={`env-about-status env-about-status--${status.tone}`}
            data-cut-about-update-status={snapshot?.status ?? 'unknown'}
            role="status"
            aria-live="polite"
          >
            {status.text}
            {/* The available state can carry a fresh failure too (e.g. a later
                check or install attempt failed) — show both honestly. */}
            {snapshot?.status === 'available' && snapshot.error && !snapshot.checking && !snapshot.installing && (
              <span className="env-about-status-error"> Last attempt failed: {safeUpdateError(snapshot.error)}</span>
            )}
            {bridgeError && <span className="env-about-status-error"> {bridgeError}</span>}
          </p>
          {checksView.aboutAutomaticLine && <p data-cut-about-automatic-checks>{checksView.aboutAutomaticLine}</p>}
          {checkedAgo && (
            <p className="env-about-checked" data-cut-about-update-checked={snapshot?.checked_at ?? ''}>
              {checkedAgo}
            </p>
          )}
          {snapshot?.supported && (
            <div className="env-about-update-actions">
              <Button
                size="sm"
                data-cut-about-check-updates
                data-cut-action="about-check-updates"
                availability={checkControl}
                busy={checking}
                tooltip="Contact GitHub once now to read the signed release feed. Works even when automatic checks are off."
                onClick={() => void checkNow()}
              >
                {checking ? 'Checking…' : 'Check for updates'}
              </Button>
              {installable && (
                <Button
                  variant="primary"
                  size="sm"
                  data-cut-about-install-update
                  data-cut-action="about-install-update"
                  availability={installControl}
                  busy={installing}
                  tooltip="Asks for confirmation, then restarts the app."
                  onClick={() => void installNow()}
                >
                  {installing ? 'Installing…' : 'Install & restart'}
                </Button>
              )}
              {releasePageOffer && releasePageLink('Open release page')}
            </div>
          )}
        </div>
      )}

      {checksView.aboutNote ? (
        <p className="env-about-update" data-cut-about-update>{checksView.aboutNote}</p>
      ) : (
        <p className="env-about-update" data-cut-about-update>
          The installed app checks GitHub for signed releases at launch and every 6 hours while it stays open. You can turn automatic checks off under Storage &amp; privacy; the manual check here still works, and installing always asks before restart. A Linux AppImage updates itself the same way; a Linux deb or rpm install shows the new version with its release page, and your package manager installs it.
        </p>
      )}
      <div className="env-about-links">
        <a href="https://theshellx.com" target="_blank" rel="noopener noreferrer"
          data-cut-about-link="site" onClick={openLink('site')}>
          theshellx.com
        </a>
        <span className="env-about-dot">·</span>
        <a
          href="https://github.com/martinsbrezauckis/shellx-cut"
          target="_blank"
          rel="noopener noreferrer"
          data-cut-about-link="github"
          onClick={openLink('github')}
        >
          GitHub
        </a>
        <span className="env-about-dot">·</span>
        {!releasePageOffer && (
          <>
            {releasePageLink('Release notes')}
            <span className="env-about-dot">·</span>
          </>
        )}
        <span className="env-about-license">MIT</span>
      </div>
      <ThirdPartyNotices />
      {linkError && <p className="env-about-status env-about-status--error" data-cut-about-link-error role="alert">{linkError}</p>}
    </section>
  )
}
