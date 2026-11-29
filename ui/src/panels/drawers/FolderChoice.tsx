// The folder row of Find media and Assemble's b-roll: the shared PathField in the desktop app; in a browser
// (where no system folder dialog exists: stable fact of the system) it says so in one plain line instead.
import { PathField } from '../../ds/inputs'
import { useAvailability } from '../../lib/availability'
import { mediaBasename } from '../../lib/mediaPath'
import { pickFolder } from '../../lib/tauri'

export default function FolderChoice({ area, label, dialogTitle, value, onChooseStart, onSelected }: {
  area: 'stock' | 'assemble'
  label: string
  dialogTitle: string
  value: string
  onChooseStart?: () => void
  onSelected: (path: string) => void
}) {
  const desktop = useAvailability('shell.desktop')
  const attr = (suffix: string) => ({ [`data-cut-${area}-dir-${suffix}`]: '' }) as Record<string, string>
  if (desktop.state === 'absent') {
    return (
      <div className="dr-folder" {...attr('picker')}>
        <span className="dr-folder__label">{label}</span>
        <span className="dr-folder__note" {...attr('status')}>Choosing a folder needs the desktop app.</span>
      </div>
    )
  }
  const shared = {
    label,
    value,
    displayValue: value ? mediaBasename(value) : undefined,
    placeholder: 'No folder selected',
    chooseLabel: value ? 'Change folder…' : 'Choose folder…',
    chooseProps: { 'data-cut-action': 'native-folder-choose', ...attr('choose') } as never,
    onChoose: async () => {
      onChooseStart?.()
      return pickFolder({ title: dialogTitle })
    },
    onChange: onSelected,
  }
  return (
    <div className="dr-folder" {...attr('picker')}>
      {area === 'stock' ? <PathField data-cut-stock-dir-field {...shared} /> : <PathField data-cut-assemble-dir-field {...shared} />}
    </div>
  )
}
