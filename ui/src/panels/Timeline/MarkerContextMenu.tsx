// MarkerContextMenu.tsx — right-click menu for a ruler marker.
// Role: the discoverable human surface for the marker verbs — seek
// (edit.seek_marker's UI analog), rename + color + note (edit.update_marker,
// core editing), delete (edit.remove_marker). The parent owns all verb
// dispatch; this component owns the visible menu, the rename and note fields,
// the color swatch row, and stable `data-cut-*` selectors.
// Callers: panels/Timeline/index.tsx. Deps: shared menu, inputs and controls + clientModel swatch map.

import { useState } from 'react'
import { IconButton } from '../../ds/controls'
import { TextArea, TextField } from '../../ds/inputs'
import { ContextMenu } from '../../ds/overlays'
import { Icon } from '../../icons'
import { formatTemporalTime } from '../../components/TemporalNavigation'
import { MARKER_COLOR_SWATCH, type MarkerColor } from '../../lib/clientModel'
import { Hint } from '../../components/Hint'

export interface MarkerMenuState {
  x: number
  y: number
  id: string
  atMs: number
  label: string
  note?: string
  color?: MarkerColor
}

interface MarkerContextMenuProps {
  menu: MarkerMenuState
  onSeek: (atMs: number) => void
  onRename: (id: string, label: string) => void
  onNote: (id: string, note: string) => void
  onColor: (id: string, color: MarkerColor | 'none') => void
  onDelete: (id: string, label: string) => void
  onClose: () => void
}

/** The words of the field error for a name left empty (invalid typed input is the field's error, not a grey). */
export const MARKER_NAME_EMPTY = 'Type a name for the marker.'

/** Right-click ruler marker menu. The parent owns marker mutations; this
 * component owns the visible menu and stable debug selectors. */
export default function MarkerContextMenu({
  menu,
  onSeek,
  onRename,
  onNote,
  onColor,
  onDelete,
  onClose,
}: MarkerContextMenuProps) {
  const [draft, setDraft] = useState(menu.label)
  const [noteDraft, setNoteDraft] = useState(menu.note ?? '')
  const [nameError, setNameError] = useState(false)
  const commitRename = () => {
    const label = draft.trim()
    if (!label) { setNameError(true); return }
    if (label !== menu.label) onRename(menu.id, label)
    onClose()
  }
  const commitNote = () => {
    const note = noteDraft.trim()
    if (note !== (menu.note ?? '')) onNote(menu.id, note)
    onClose()
  }
  const colors = [...(Object.keys(MARKER_COLOR_SWATCH) as MarkerColor[]), 'none' as const]
  return <ContextMenu
    at={{ x: menu.x, y: menu.y }}
    label={`Marker ${menu.label} menu`}
    items={[
    {
      type: 'row', label: 'Rename marker', render: () => (
        <div className="tl-ctx__rename" data-cut-marker-ctx="rename">
          <TextField prose
            size="sm"
            aria-label="Marker name"
            data-cut-marker-rename-input=""
            value={draft}
            autoFocus
            invalid={nameError}
            errorText={nameError ? MARKER_NAME_EMPTY : undefined}
            onChange={(event) => { setDraft(event.target.value); setNameError(false) }}
            onKeyDown={(event) => { if (event.key === 'Enter') { event.preventDefault(); commitRename() } }}
          />
          <IconButton label="Rename marker" shortcut="Enter" data-cut-marker-ctx="rename-commit" onClick={commitRename} icon={<Icon name="return" size={14} />} />
        </div>
      ),
    },
    {
      type: 'row', label: 'Marker note', render: () => (
        <div className="tl-ctx__note" data-cut-marker-ctx="note">
          <TextArea prose
            aria-label="Marker note"
            data-cut-marker-note-input=""
            value={noteDraft}
            rows={3}
            placeholder="Add a marker note"
            onChange={(event) => setNoteDraft(event.target.value)}
            onSubmitKey={commitNote}
          />
          <IconButton label="Save marker note" data-cut-marker-ctx="note-commit" onClick={commitNote} icon={<Icon name="return" size={14} />} />
        </div>
      ),
    },
    {
      type: 'row', label: 'Marker color', render: () => (
        <div className="tl-ctx__swatches" data-cut-marker-ctx="colors">
          {colors.map((c) => {
            const active = c === 'none' ? !menu.color : menu.color === c
            return (
              <Hint as="button"
                key={c}
                type="button"
                className={`tl-ctx__swatch${c === 'none' ? ' tl-ctx__swatch--none' : ''}${active ? ' tl-ctx__swatch--active' : ''} ds-focusable`}
                style={c === 'none' ? undefined : { background: MARKER_COLOR_SWATCH[c] }}
                aria-label={c === 'none' ? 'Default color' : c}
                aria-pressed={active}
                tip={c === 'none' ? 'Default (no color)' : c}
                data-cut-marker-color-swatch={c}
                onClick={() => { onColor(menu.id, c); onClose() }}
              />
            )
          })}
        </div>
      ),
    },
    {
      label: `Seek to marker · ${formatTemporalTime(menu.atMs)}`, icon: <Icon name="marker" size={14} />,
      'data-cut-marker-ctx': 'seek', 'data-cut-temporal-point': String(Math.round(menu.atMs)),
      onSelect: () => onSeek(menu.atMs),
    },
    { label: 'Delete marker', icon: <Icon name="trash" size={14} />, danger: true, 'data-cut-marker-ctx': 'delete', onSelect: () => onDelete(menu.id, menu.label) },
  ]}
    onClose={() => onClose()}
    data-cut-marker-menu=""
  />
}
