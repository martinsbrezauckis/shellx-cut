import { mediaBasename } from '../lib/mediaPath'
import { Availability, useAvailability, useControl, type ControlAnswer } from '../lib/availability'
import { Button } from '../ds/controls'
import { Field, fieldDescribedBy } from '../ds/inputs'
import { pickFolder } from '../lib/tauri'

type FolderPickerKind = 'stock' | 'assemble' | 'portable'

interface NativeFolderPickerProps {
  kind: FolderPickerKind
  label: string
  dialogTitle: string
  value: string
  /** The caller's own work is running: greys the button with the common sentence. Until a caller passes `availability`. */
  disabled?: boolean
  /** The caller's own answer for this button (its own rule); it wins over `disabled`. */
  availability?: ControlAnswer
  onChooseStart?: () => void
  onDesktopRequired: () => void
  onSelected: (path: string) => void
}

/** Native-only folder selection with path-light status text. */
export default function NativeFolderPicker({
  kind,
  label,
  dialogTitle,
  value,
  disabled = false,
  availability,
  onChooseStart,
  onDesktopRequired,
  onSelected,
}: NativeFolderPickerProps) {
  const folderAvailability = useAvailability('shell.desktop')
  const workAnswer = useControl('native-folder-choose', { 'operation.running': disabled })
  const answer = availability ?? (workAnswer.state === 'ready' ? undefined : workAnswer)
  const wrapperProps = kind === 'stock'
    ? { 'data-cut-stock-dir-picker': '' }
    : kind === 'assemble'
      ? { 'data-cut-assemble-dir-picker': '' }
      : { 'data-cut-portable-dir-picker': '' }
  const buttonProps = kind === 'stock'
    ? { 'data-cut-stock-dir-choose': '' }
    : kind === 'assemble'
      ? { 'data-cut-assemble-dir-choose': '' }
      : { 'data-cut-portable-dir-choose': '' }
  const statusProps = kind === 'stock'
    ? { 'data-cut-stock-dir-status': '' }
    : kind === 'assemble'
      ? { 'data-cut-assemble-dir-status': '' }
      : { 'data-cut-portable-dir-status': '' }

  const choose = async () => {
    onChooseStart?.()
    if (folderAvailability.state === 'absent') {
      onDesktopRequired()
      return
    }
    const selected = await pickFolder({ title: dialogTitle })
    if (selected) onSelected(selected)
  }

  // The shared Field draws the label (a real <label for> the button) and the quiet status line under it.
  const buttonId = `native-folder-${kind}`
  const status = value ? mediaBasename(value) : (folderAvailability.state === 'absent' ? 'Desktop app required' : 'No folder selected')
  return (
    <Field label={label} htmlFor={buttonId} help={<span {...statusProps}>{status}</span>} {...wrapperProps}>
      <Availability rule="shell.desktop">
        <Button id={buttonId} variant="quiet" data-cut-action="native-folder-choose" {...buttonProps} availability={answer}
          aria-describedby={fieldDescribedBy(buttonId, { help: true })}
          onClick={() => void choose()}>{value ? 'Change folder…' : 'Choose folder…'}</Button>
      </Availability>
    </Field>
  )
}
