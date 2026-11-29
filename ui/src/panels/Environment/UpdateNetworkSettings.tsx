// UpdateNetworkSettings.tsx — the Storage & privacy control for AUTOMATIC
// update checks (Settings > Storage & privacy > Network activity).
//
// One switch governs ALL automatic release-feed checks the desktop shell
// performs: the launch check and the 6-hourly re-check while the app stays
// open (update_state.rs re-reads this preference before every automatic
// check, so turning it off stops them immediately — no restart needed). The
// manual "Check for updates" button in Settings > About is deliberately NOT
// governed by this switch: an explicit click is its own consent.
//
// Callers: SettingsCategoryContent (storage-privacy). Deps: lib/tauri
// (get/set of the persisted native-shell preference).

import { useSettingsCardArrival } from './useSettingsCardArrival'
import { Availability, availabilitySentence, useAvailability, useControl } from '../../lib/availability'
import { Switch } from '../../ds/controls'
import { Card } from '../../ds/containers'
import { useEffect, useState } from 'react'
import {
  getLaunchUpdatePreference,
  getShellUpdateState,
  onShellUpdateState,
  setLaunchUpdatePreference,
} from '../../lib/tauri'
import { updateChecksView } from '../../lib/updateChecks'
import type { ShellUpdateState } from '../../lib/updateState'

export default function UpdateNetworkSettings() {
  const cardRef = useSettingsCardArrival<HTMLElement>('update-checks', 'Automatic update checks', 'Update settings', '[data-cut-network-activity]')
  const availability = useAvailability('shell.desktop')
  const desktop = availability.state !== 'absent'
  const [enabled, setEnabled] = useState<boolean | null>(null)
  const [saving, setSaving] = useState(false)
  const [message, setMessage] = useState('')
  // The shell's update snapshot says whether this system checks at all (Linux deb/rpm does not).
  const [snapshot, setSnapshot] = useState<ShellUpdateState | null>(null)
  const view = updateChecksView(snapshot, enabled)
  const packageRule = useControl('update-check-on-launch', { 'settings.updates-by-package-manager': view.switchGreyRule !== null })

  useEffect(() => {
    let current = true
    void getShellUpdateState().then((state) => { if (current && state) setSnapshot(state) })
    const off = onShellUpdateState((state) => { if (current) setSnapshot(state) })
    return () => { current = false; off() }
  }, [])

  useEffect(() => {
    let current = true
    const refresh = () => { void getLaunchUpdatePreference().then((preference) => {
      if (!current) return
      setEnabled(preference?.check_on_launch ?? true)
      if (desktop && !preference) {
        setMessage('The installed app could not read this preference. Update checks remain on by default.')
      }
    }) }
    refresh()
    const onPreferenceChange = () => { setMessage(''); refresh() }
    document.addEventListener('cut:refresh-update-preference', onPreferenceChange)
    return () => { current = false; document.removeEventListener('cut:refresh-update-preference', onPreferenceChange) }
  }, [desktop])

  const changePreference = async (next: boolean) => {
    if (availability.state === 'absent') { setMessage(availabilitySentence('shell.desktop')); return }
    if (saving || view.switchGreyRule) return
    setSaving(true)
    setMessage('')
    const saved = await setLaunchUpdatePreference(next)
    setSaving(false)
    if (!saved) {
      setMessage('Could not save this preference. The previous setting is unchanged.')
      return
    }
    setEnabled(saved.check_on_launch)
    setMessage(saved.check_on_launch
      ? 'Automatic update checks are on: at launch and every 6 hours while the app stays open.'
      : 'Automatic update checks are off. The manual Check for updates button in About still works.')
  }

  const checked = view.switchChecked
  return (
    <Card as="article" ref={cardRef} tabIndex={-1} className="settings-network" data-cut-network-activity title="Quiet checks for new releases">
      <div className="settings-network-head">
        <p className="settings-eyebrow">Network activity</p>
        {view.networkNote ? (
          <p data-cut-update-check-package-note>{view.networkNote}</p>
        ) : (
          <p>
            By default, the installed app contacts GitHub when it opens, and then every 6 hours while
            it stays open, to read release metadata. GitHub receives normal request metadata such as
            your IP address; Cut sends no project, media, edit history, or analytics payload. Finding
            an update never interrupts you — it only shows a topbar button and the status in About.
          </p>
        )}
      </div>
      <Availability rule="shell.desktop" replacement={<p data-cut-update-check-desktop-only>Automatic update checks need the desktop app.</p>}>
        <Switch
          checked={checked}
          busy={saving}
          availability={packageRule}
          data-cut-action="update-check-on-launch"
          data-cut-update-check-on-launch
          label="Check for app updates automatically"
          hint={view.switchGreyRule ? undefined : 'Covers the launch check and the 6-hour re-check; changes apply immediately. Checking from About stays available.'}
          onChange={(event) => { void changePreference(event.currentTarget.checked) }}
        />
      </Availability>
      <p
        className={message.startsWith('Could not') ? 'settings-network-message settings-network-message--error' : 'settings-network-message'}
        data-cut-update-check-status
        aria-live="polite"
      >
        {message}
      </p>
    </Card>
  )
}
