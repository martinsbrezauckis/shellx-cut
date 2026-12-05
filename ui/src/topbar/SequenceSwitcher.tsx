import { useEffect, useMemo, useState } from 'react'
import { Icon } from '../icons'
import { Button, IconButton, Segmented } from '../ds/controls/index'
import { Popover } from '../ds/overlays/index'
import { TextField } from '../ds/inputs/index'
import { callVerb, type Project, type SequenceSummary } from '../lib/client'
import { messageWithNextStep } from '../lib/jobFailureText'
import { explainIfUnavailable, useControl } from '../lib/availability'
import { confirmAction } from '../lib/tauri'

interface SequenceSwitcherProps {
  project: Project
  onProjectChanged?: () => void
  onSequenceChanged?: () => void
}

/** The sequences of a list reply. A reply without the list gives an empty list (a malformed answer must not take the page down). */
export function listedSequences(result: { sequences?: SequenceSummary[] } | null | undefined): SequenceSummary[] {
  return result?.sequences ?? []
}

export default function SequenceSwitcher({ project, onProjectChanged, onSequenceChanged }: SequenceSwitcherProps) {
  const [open, setOpen] = useState(false)
  const [sequences, setSequences] = useState<SequenceSummary[]>([])
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [creating, setCreating] = useState(false)
  const [createName, setCreateName] = useState('')
  const [createFrom, setCreateFrom] = useState<'empty' | 'active'>('empty')
  const [renaming, setRenaming] = useState<string | null>(null)
  const [renameName, setRenameName] = useState('')
  const [anchor, setAnchor] = useState<HTMLButtonElement | null>(null)
  // In Recording Studio this sits inside the bar's exit group: while a capture owns the page it takes the group's answer.
  const availability = useControl('sequence-trigger', {})
  const blocked = availability.state !== 'ready'
  // A press while a change still runs (it lasts under a second) is explained, not greyed: no blinking.
  useControl('sequence-busy', { 'topbar.sequence-busy': busy })

  useEffect(() => {
    if (blocked) setOpen(false)
  }, [blocked])

  const menuOpen = open && !blocked
  const refuseWhileBusy = () => busy && explainIfUnavailable('sequence-busy')
  const activeId = project.active_sequence ?? 'seq1'
  const activeName = useMemo(() => {
    const persisted = project.sequences?.find((sequence) => sequence.id === activeId)?.name
    const listed = sequences.find((sequence) => sequence.id === activeId)?.name
    return listed ?? persisted ?? 'Main'
  }, [activeId, project.sequences, sequences])

  const refresh = async () => {
    const response = await callVerb('project.sequence_list', {}).catch(() => ({ ok: false as const, error: { message: 'Could not complete the request.' } }))
    if (response.ok && response.result) {
      setSequences(listedSequences(response.result))
      setError(null)
    } else {
      setError(messageWithNextStep(response.error, 'Could not load sequences.'))
    }
  }

  useEffect(() => {
    if (menuOpen) void refresh()
  }, [menuOpen, activeId])

  const run = async (action: () => ReturnType<typeof callVerb>, activeChanged = false) => {
    setBusy(true)
    setError(null)
    try {
      const response = await action()
      if (!response.ok) {
        setError(messageWithNextStep(response.error, 'Sequence action failed.'))
        return false
      }
      if (activeChanged) onSequenceChanged?.()
      else onProjectChanged?.()
      await refresh()
      return true
    } catch {
      setError('Server unreachable')
      return false
    } finally {
      setBusy(false)
    }
  }

  const switchTo = async (id: string) => {
    if (id === activeId || refuseWhileBusy()) return
    if (await run(() => callVerb('project.sequence_switch', { id, rationale: 'user: switch sequence' }), true)) {
      setOpen(false)
    }
  }

  const create = async () => {
    const name = createName.trim()
    if (!name || refuseWhileBusy()) return
    if (await run(() => callVerb('project.sequence_create', {
      name,
      from: createFrom,
      rationale: `user: create ${createFrom} sequence`,
    }), true)) {
      setCreateName('')
      setCreating(false)
      setOpen(false)
    }
  }

  const commitRename = async (id: string) => {
    const name = renameName.trim()
    if (!name || refuseWhileBusy()) return
    if (await run(() => callVerb('project.sequence_rename', {
      id,
      name,
      rationale: 'user: rename sequence',
    }))) {
      setRenaming(null)
    }
  }

  const remove = async (sequence: SequenceSummary) => {
    if (sequence.active || refuseWhileBusy()) return
    if (!await confirmAction(
      `Delete sequence "${sequence.name}"? Shared media will be kept.`,
      { title: 'Delete sequence?', okLabel: 'Delete', cancelLabel: 'Keep' },
    )) return
    await run(() => callVerb('project.sequence_delete', {
      id: sequence.id,
      expected_project_origin_sha256: project.project_identity?.origin_path_sha256,
      rationale: 'user: delete sequence',
    }))
  }

  return (
    <div className="tb-sequences" data-cut-sequences>
      <Button
        ref={setAnchor}
        size="sm"
        className={`tb-sequence-trigger${menuOpen ? ' tb-sequence-trigger--open' : ''}`}
        data-cut-action="sequence-trigger"
        data-cut-sequence-trigger
        aria-haspopup="menu"
        aria-expanded={menuOpen}
        availability={availability}
        tooltip={`Sequence: ${activeName}`}
        icon={<Icon name="layers" size={16} tone="brand" />}
        iconRight={<Icon name="chevronDown" size={14} />}
        onClick={() => setOpen((value) => !value)}
      >
        <span data-cut-sequence-active={activeId}>{activeName}</span>
      </Button>

      <Popover
        open={menuOpen}
        anchor={anchor}
        title="Sequences"
        size="sm"
        className="tb-sequence-menu"
        data-cut-sequence-menu
        onClose={() => setOpen(false)}
        actions={undefined}
      >
        <div className="tb-sequence-head">
          <IconButton
            size="sm"
            icon={<Icon name="plus" size={16} />}
            label="New sequence"
            data-cut-sequence-new
            onClick={() => { setCreating(true); setRenaming(null); setError(null) }}
          />
        </div>

        <div className="tb-sequence-list" data-cut-sequence-list>
          {sequences.map((sequence) => (
            <SequenceRow
              key={sequence.id}
              sequence={sequence}
              busy={busy}
              renaming={renaming === sequence.id}
              renameName={renameName}
              onRenameName={setRenameName}
              onCancelRename={() => setRenaming(null)}
              onSwitch={() => void switchTo(sequence.id)}
              onStartRename={() => { setRenaming(sequence.id); setRenameName(sequence.name); setCreating(false) }}
              onCommitRename={() => void commitRename(sequence.id)}
              onDelete={() => void remove(sequence)}
              refuseWhileBusy={refuseWhileBusy}
            />
          ))}
        </div>

        {creating && (
          <form
            className="tb-sequence-create"
            data-cut-sequence-create
            onSubmit={(event) => { event.preventDefault(); void create() }}
          >
            <TextField prose
              data-autofocus
              size="sm"
              aria-label="Sequence name"
              value={createName}
              maxLength={80}
              placeholder="Sequence name"
              data-cut-sequence-name
              onChange={(event) => setCreateName(event.target.value)}
              onKeyDown={(event) => { if (event.key === 'Escape') setCreating(false) }}
            />
            <Segmented
              label="Starting point"
              size="sm"
              value={createFrom}
              onChange={(value) => setCreateFrom(value === 'active' ? 'active' : 'empty')}
              options={[
                { value: 'empty', label: 'Empty', props: { 'data-cut-sequence-from': 'empty' } },
                { value: 'active', label: 'Duplicate', props: { 'data-cut-sequence-from': 'active' } },
              ]}
            />
            <div className="tb-sequence-create-actions">
              <Button size="sm" data-cut-sequence-create-cancel onClick={() => setCreating(false)}>Cancel</Button>
              <CreateButton nameEmpty={!createName.trim()} />
            </div>
          </form>
        )}

        {sequences.length === 0 && !error && <div className="tb-sequence-status">Loading…</div>}
        {error && <div className="tb-sequence-error" role="alert" data-cut-sequence-error>{error}</div>}
      </Popover>
    </div>
  )
}

/** The Create button of the open form: greyed with its line while the name is empty. */
function CreateButton({ nameEmpty }: { nameEmpty: boolean }) {
  const answer = useControl('sequence-create-submit', { 'topbar.sequence-name-empty': nameEmpty })
  return (
    <Button
      size="sm"
      variant="primary"
      type="submit"
      data-cut-action="sequence-create-submit"
      data-cut-sequence-create-submit
      availability={answer}
      reasonPlace="inline"
    >Create</Button>
  )
}

interface SequenceRowProps {
  sequence: SequenceSummary
  busy: boolean
  renaming: boolean
  renameName: string
  onRenameName: (name: string) => void
  onCancelRename: () => void
  onSwitch: () => void
  onStartRename: () => void
  onCommitRename: () => void
  onDelete: () => void
  refuseWhileBusy: () => boolean
}

/** One row. Its controls call useControl with ONE id per kind (the row's identity stays in its own data-cut-* attribute). */
function SequenceRow({ sequence, busy, renaming, renameName, onRenameName, onCancelRename, onSwitch, onStartRename, onCommitRename, onDelete, refuseWhileBusy }: SequenceRowProps) {
  const deleteAnswer = useControl('sequence-delete', { 'topbar.sequence-delete-active': sequence.active })
  // Registered only while the rename form is open: ui.state lists what is on screen.
  const saveAnswer = useControl('sequence-rename-save', renaming ? { 'topbar.sequence-name-empty': !renameName.trim() } : {})
  return (
    <div
      className={`tb-sequence-row${sequence.active ? ' tb-sequence-row--active' : ''}`}
      data-cut-sequence-row={sequence.id}
    >
      {renaming ? (
        <form
          className="tb-sequence-rename"
          onSubmit={(event) => { event.preventDefault(); onCommitRename() }}
        >
          <TextField prose
            data-autofocus
            size="sm"
            aria-label={`Name of ${sequence.name}`}
            value={renameName}
            maxLength={80}
            data-cut-sequence-rename-input={sequence.id}
            onChange={(event) => onRenameName(event.target.value)}
            onKeyDown={(event) => { if (event.key === 'Escape') onCancelRename() }}
          />
          <IconButton
            size="sm"
            type="submit"
            icon={<Icon name="check" size={14} />}
            label="Save sequence name"
            data-cut-action="sequence-rename-save"
            data-cut-sequence-rename-save={sequence.id}
            availability={saveAnswer}
          />
        </form>
      ) : (
        <>
          <Button
            variant="quiet"
            className="tb-sequence-main"
            role="menuitemradio"
            aria-checked={sequence.active}
            busy={busy ? 'quiet' : undefined}
            data-cut-action="sequence-switch"
            data-cut-sequence-switch={sequence.id}
            onClick={onSwitch}
          >
            <span className="tb-sequence-name">{sequence.name}</span>
            <span className="tb-sequence-meta">
              {sequence.clip_count} clip{sequence.clip_count === 1 ? '' : 's'}
            </span>
            {sequence.active && <Icon name="check" size={14} tone="brand" />}
          </Button>
          <IconButton
            size="sm"
            icon={<Icon name="edit" size={14} />}
            label={`Rename ${sequence.name}`}
            data-cut-action="sequence-rename"
            data-cut-sequence-rename={sequence.id}
            onClick={() => { if (!refuseWhileBusy()) onStartRename() }}
          />
          <IconButton
            size="sm"
            icon={<Icon name="trash" size={14} />}
            label={`Delete ${sequence.name}`}
            data-cut-action="sequence-delete"
            data-cut-sequence-delete={sequence.id}
            availability={deleteAnswer}
            onClick={onDelete}
          />
        </>
      )}
    </div>
  )
}
