// The Assemble drawer's mode tabs, source list and b-roll form. They are children of the "assemble-work" group in
// index.tsx, so while one job runs a single line says why they wait and each greys in place.
import { Icon } from '../../icons'
import { Button, Segmented } from '../../ds/controls'
import { NumberField, Select, TextField } from '../../ds/inputs'
import { useControl } from '../../lib/availability'
import FolderChoice from '../drawers/FolderChoice'
import type { AssembleMode } from './assemblePlanModel'

export const MODES = [
  { id: 'shorts', label: 'Short ranges', icon: 'effect' },
  { id: 'repurpose', label: 'Best moments', icon: 'split' },
  { id: 'from_script', label: 'From script', icon: 'text' },
  { id: 'broll', label: 'B-roll', icon: 'videoClip' },
] as const

export function ModeTabs({ mode, onMode }: { mode: AssembleMode; onMode: (mode: AssembleMode) => void }) {
  const answer = useControl('assemble-mode', {})
  // Four exclusive modes: the options wrap onto a second row when the drawer is narrow, so none is ever cut.
  return (
    <div data-cut-assemble-modes>
      <Segmented
        label="Assemble mode"
        variant="wrap"
        value={mode}
        onChange={(value) => onMode(value as AssembleMode)}
        options={MODES.map((m) => ({ value: m.id, label: m.label, icon: <Icon name={m.icon} size={14} tone="brand" />, availability: answer, props: { 'data-cut-assemble-mode-opt': m.id } }))}
      />
    </div>
  )
}

export interface SourceOption { id: string; name: string; transcribed: boolean }

export function SourceSelect({ options, value, onChange }: { options: SourceOption[]; value: string; onChange: (id: string) => void }) {
  const answer = useControl('assemble-source', {})
  return (
    <Select
      label="Source clip" data-cut-assemble-asset value={value} availability={answer}
      options={options.map((o) => ({ value: o.id, label: `${o.name}${o.transcribed ? '' : ' — not transcribed yet'}` }))}
      onChange={(id) => onChange(id)}
    />
  )
}

export function BrollForm({ query, dir, atS, durS, busy, onQuery, onFolderStart, onFolder, onAt, onDur, onRun }: {
  query: string
  dir: string
  atS: number
  durS: number
  busy: boolean
  onQuery: (value: string) => void
  onFolderStart: () => void
  onFolder: (path: string) => void
  onAt: (value: number) => void
  onDur: (value: number) => void
  onRun: () => void
}) {
  const queryAnswer = useControl('assemble-broll-query', {})
  const atAnswer = useControl('assemble-broll-at', {})
  const durAnswer = useControl('assemble-broll-length', {})
  const run = useControl('assemble-run', { 'drawers.broll-describe': !query.trim(), 'drawers.folder-missing': !dir.trim() })
  return (
    <>
      <TextField label="What b-roll to find" data-cut-assemble-query placeholder="e.g. city traffic at night" value={query} availability={queryAnswer} onChange={(e) => onQuery(e.target.value)} />
      <FolderChoice area="assemble" label="Media folder" dialogTitle="Choose b-roll folder — ShellX Cut" value={dir} onChooseStart={onFolderStart} onSelected={onFolder} />
      <div className="dr-row">
        <NumberField label="Place at (s)" data-cut-assemble-at value={atS} min={0} step={1} precision={2} availability={atAnswer} onPreview={onAt} onCommit={onAt} />
        <NumberField label="Length (s)" data-cut-assemble-dur value={durS} min={1} max={120} step={1} precision={2} availability={durAnswer} onPreview={onDur} onCommit={onDur} />
      </div>
      <Button variant="primary" data-cut-assemble-run data-cut-action="assemble-run" availability={run} reasonPlace="inline" busy={busy} icon={busy ? undefined : <Icon name="videoClip" size={14} tone="media" />} onClick={onRun}>
        {busy ? 'Fetching…' : 'Fill with b-roll'}
      </Button>
      <p className="dr-note">Searches that folder and inserts the matching clip at the chosen spot — a normal, undoable edit.</p>
    </>
  )
}
