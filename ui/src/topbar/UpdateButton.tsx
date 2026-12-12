// topbar/UpdateButton.tsx — the ONE quiet update affordance in the topbar.
//
// Renders exactly one pill button ("Update to vX") when — and only when — the
// desktop shell's update snapshot says a newer signed release is available
// (found by the automatic check at (re)launch or the 6-hourly re-check, or by
// a manual check in Settings > About). Everything else renders nothing:
// browser/remote builds, up-to-date, error, unsupported, and idle states all stay invisible here — their honest
// detail lives in Settings > About. Never a modal: clicking asks the SHELL to
// run its install flow (native confirm → signature-verified install →
// restart); a decline resets quietly, a failure shows the shell's honest
// error as the button title + About status. A Linux deb/rpm install
// (`mode: 'link_only'`) shows "vX is available" and its click opens the
// official release page through the shell; it never asks for an install.
//
// Callers: topbar/index.tsx. Deps: lib/tauri (bridge), lib/updateState (pure
// model), topbar.css (.tb-update).

import { useEffect, useRef } from 'react'
import { useUpdateState } from '../app/UpdateStateContext'
import { openAboutLink } from '../lib/tauri'
import {
  isLinkOnly,
  LINK_ONLY_UPDATE_SENTENCE,
  shouldShowUpdateButton,
  updateButtonLabel,
} from '../lib/updateState'
import { Button } from '../ds/controls/index'
import { toast } from '../ds/feedback/index'

export default function UpdateButton() {
  const { snapshot: state, refresh, installUpdateNow, requestingInstall } = useUpdateState()
  const live = useRef(true)

  useEffect(() => {
    live.current = true
    return () => { live.current = false }
  }, [])

  if (!shouldShowUpdateButton(state) || !state) return null

  const linkOnly = isLinkOnly(state)
  const busy = state.installing || (requestingInstall && 'quiet')
  // Link-only: the release page built by the shell from its own fixed address
  // and the offered version (never a link from the feed).
  const openReleasePage = async () => {
    const result = await openAboutLink('release_notes', state.version ?? undefined)
    if (!live.current || result.ok) return
    toast.show({ tone: 'error', title: 'The release page did not open.', text: result.message, key: 'update-release-page-failed' })
  }
  const install = async () => {
    if (busy) return
    // The shell owns confirm + install + restart. On success this promise
    // never resolves (the app restarts); a decline or failure resolves with
    // the honest reply and the broadcast snapshot carries any error text.
    const reply = await installUpdateNow()
    if (!live.current) return
    if (reply && !reply.ok && !reply.cancelled) {
      refresh()
      // The failure used to be only a hover text on the button.
      toast.show({ tone: 'error', title: 'The update did not install.', text: reply.error ?? 'The program did not say why.', action: { label: 'Try again', onClick: () => void install() }, key: 'update-install-failed' })
    }
  }

  return (
    <Button
      size="sm"
      className="tb-update"
      data-cut-update-btn
      data-cut-update-version={state.version ?? ''}
      data-cut-update-mode={linkOnly ? 'link_only' : 'in_app'}
      aria-label={linkOnly ? `Version ${state.version} is available: open the release page` : `Update to version ${state.version}`}
      busy={!linkOnly && busy}
      tooltip={linkOnly
        ? `ShellX Cut ${state.version} is available. Opens the release page. ${LINK_ONLY_UPDATE_SENTENCE}`
        : `ShellX Cut ${state.version} is ready. It installs and restarts after you confirm.`}
      icon={<span className="tb-update-dot" aria-hidden="true" />}
      onClick={(e) => { e.currentTarget.blur(); void (linkOnly ? openReleasePage() : install()) }}
    >
      {updateButtonLabel(state)}
    </Button>
  )
}
