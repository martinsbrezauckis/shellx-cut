import { useState } from 'react'
import { Button } from '../../ds/controls'
import { Select, TextArea } from '../../ds/inputs'
import { useControl } from '../../lib/availability'
import { writeClipboardText } from '../../lib/clipboard'
import {
  KEYMAP_PRESETS,
  applyKeymapPreset,
  importKeymapProfile,
  serializeKeymapProfile,
  type KeymapPresetId,
} from '../../lib/keymapProfile'

interface KeymapProfileTransferProps {
  onInfo: (text: string) => void
  onWarning: (text: string) => void
  onBegin: () => void
}

export default function KeymapProfileTransfer({
  onInfo,
  onWarning,
  onBegin,
}: KeymapProfileTransferProps) {
  const [open, setOpen] = useState(false)
  const [text, setText] = useState('')
  const [presetId, setPresetId] = useState<KeymapPresetId | ''>('')
  const preset = KEYMAP_PRESETS.find((candidate) => candidate.id === presetId)
  const applyPresetControl = useControl('keymap-profile-preset-apply', { 'settings.keymap-no-style': !preset })
  const applyProfileControl = useControl('keymap-profile-apply', { 'settings.keymap-no-profile': !text.trim() })

  const applyPreset = () => {
    onBegin()
    if (!preset) return
    const result = applyKeymapPreset(preset.id)
    if (!result.ok) {
      onWarning(result.reason)
      return
    }
    onInfo(`${preset.label} applied: ${result.changed} custom binding${result.changed === 1 ? '' : 's'}.`)
    setPresetId('')
  }

  const copy = async () => {
    onBegin()
    try {
      await writeClipboardText(serializeKeymapProfile())
      onInfo('Shortcut profile copied as portable JSON.')
    } catch {
      onWarning('The profile could not be copied. Allow clipboard access and try again.')
    }
  }

  const apply = () => {
    onBegin()
    const result = importKeymapProfile(text)
    if (!result.ok) {
      onWarning(result.reason)
      return
    }
    const ignored = result.ignored > 0 ? ` ${result.ignored} unknown command${result.ignored === 1 ? '' : 's'} ignored.` : ''
    onInfo(`Shortcut profile applied: ${result.changed} custom binding${result.changed === 1 ? '' : 's'}.${ignored}`)
    setText('')
    setOpen(false)
  }

  return (
    <div className="env-keymap-profile" data-cut-keymap-profile>
      <div className="env-keymap-profile__preset">
        <Select
          label="Shortcut style"
          placeholder="Choose a style…"
          value={presetId || null}
          options={KEYMAP_PRESETS.map((option) => ({ value: option.id, label: option.label }))}
          data-cut-action="keymap-profile-preset"
          onChange={(value) => setPresetId(value as KeymapPresetId)}
        />
        <Button
          data-cut-action="keymap-profile-preset-apply"
          availability={applyPresetControl}
          onClick={applyPreset}
        >
          Apply preset
        </Button>
      </div>
      <p className="env-keymap-profile__description" data-cut-keymap-profile-description>
        {preset
          ? `${preset.description} Only commands available in Cut are mapped.`
          : 'Start from a familiar shortcut style, then customize individual commands or copy the profile.'}
      </p>
      <div className="env-keymap-profile__actions">
        <Button data-cut-action="keymap-profile-copy" onClick={() => void copy()}>
          Copy profile
        </Button>
        <Button
          data-cut-action="keymap-profile-import-toggle"
          aria-expanded={open}
          onClick={() => {
            onBegin()
            setOpen((value) => !value)
          }}
        >
          {open ? 'Close import' : 'Import profile…'}
        </Button>
      </div>
      {open ? (
        <div className="env-keymap-profile__import">
          <TextArea
            id="cut-keymap-profile-json"
            label="Paste shortcut profile JSON"
            data-cut-action="keymap-profile-json"
            data-cut-keymap-profile-json
            value={text}
            spellCheck={false}
            placeholder={`{ "schema": "shellx-cut/keymap@1", "bindings": { … } }`}
            onChange={(event) => setText(event.currentTarget.value)}
          />
          <div>
            <span>Only shortcut IDs and keys are included—never project or media data.</span>
            <Button
              data-cut-action="keymap-profile-apply"
              availability={applyProfileControl}
              onClick={apply}
            >Apply profile</Button>
          </div>
        </div>
      ) : null}
    </div>
  )
}
