// Settings shortcut manager. The compact summary stays useful while collapsed;
// the expanded surface adds bounded search/filtering, safe capture, conflicts,
// and reset controls without mixing fixed native commands with editable state.
import { useEffect, useRef, useState, type MouseEvent } from 'react'
import { Button, Segmented } from '../../ds/controls'
import { Disclosure } from '../../ds/containers'
import { EmptyState, Notice } from '../../ds/feedback'
import { Select, TextField } from '../../ds/inputs'
import { greyAnswer, useControl } from '../../lib/availability'
import {
  KEY_ACTIONS,
  bindingFromEvent,
  conflictsFor,
  displayBinding,
  getBinding,
  isRemapped,
  resetKeymap,
  setBinding,
} from '../../lib/keymap'
import {
  SHORTCUT_GROUPS,
  buildShortcutSettingsRows,
  filterShortcutSettingsRows,
  shortcutGroupLabel,
  shortcutSettingsCounts,
  type ShortcutFilter,
  type ShortcutGroup,
} from './keymapSettingsModel'
import KeymapProfileTransfer from './KeymapProfileTransfer'
import { KEYMAP_NO_CONFLICTS, KEYMAP_NO_MATCH, keymapEmptyPlace } from './keymapEmptyPlace'
import './keymap-editor.css'

interface KeymapNotice {
  tone: 'info' | 'warning'
  text: string
}

const FILTERS: ReadonlyArray<{ value: ShortcutFilter; label: string }> = [
  { value: 'all', label: 'All' },
  { value: 'changed', label: 'Changed' },
  { value: 'conflicts', label: 'Conflicts' },
]

// Settings category bodies intentionally unmount while another destination is
// active. Preserve view state in memory so returning during the same app
// session resumes the user's place without turning filters into durable prefs.
const shortcutViewMemory: {
  expanded: boolean
  query: string
  group: ShortcutGroup
  filter: ShortcutFilter
} = {
  expanded: false,
  query: '',
  group: 'all',
  filter: 'all',
}

export default function KeymapEditor() {
  const rootRef = useRef<HTMLElement>(null)
  const [capturing, setCapturing] = useState<string | null>(null)
  const [notice, setNotice] = useState<KeymapNotice | null>(null)
  const [expanded, setExpanded] = useState(shortcutViewMemory.expanded)
  const [query, setQuery] = useState(shortcutViewMemory.query)
  const [group, setGroup] = useState<ShortcutGroup>(shortcutViewMemory.group)
  const [filter, setFilter] = useState<ShortcutFilter>(shortcutViewMemory.filter)
  const [, setRevision] = useState(0)

  useEffect(() => {
    const refresh = () => setRevision((revision) => revision + 1)
    document.addEventListener('cut:keymap-changed', refresh)
    return () => document.removeEventListener('cut:keymap-changed', refresh)
  }, [])

  useEffect(() => {
    Object.assign(shortcutViewMemory, { expanded, query, group, filter })
  }, [expanded, filter, group, query])

  useEffect(() => {
    if (!capturing) return
    const onPointerDown = (event: PointerEvent) => {
      if (event.button !== 0) return
      const button = event.target instanceof Element ? event.target.closest('button') : null
      const row = button?.closest('[data-cut-keymap-row]')
      if (row && rootRef.current?.contains(row) && row.getAttribute('data-cut-keymap-row') === capturing) return
      setCapturing(null)
      setNotice(null)
    }
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Tab') {
        setCapturing(null)
        setNotice(null)
        return
      }
      event.preventDefault()
      event.stopPropagation()
      if (event.key === 'Escape') {
        setCapturing(null)
        setNotice({ tone: 'info', text: 'Shortcut change canceled.' })
        return
      }
      const binding = bindingFromEvent(event)
      if (!binding) {
        if (event.key === 'Enter') setNotice({ tone: 'warning', text: 'Enter is reserved. Choose another key.' })
        return
      }
      const conflicts = conflictsFor(binding, capturing)
      if (conflicts.length > 0) {
        setNotice({
          tone: 'warning',
          text: `${displayBinding(binding)} is already used by ${conflicts[0].label}. Choose another key or reset that command first.`,
        })
        return
      }
      const action = KEY_ACTIONS.find((candidate) => candidate.id === capturing)
      if (!setBinding(capturing, binding)) {
        setNotice({ tone: 'warning', text: 'That shortcut could not be saved. Choose another key.' })
        return
      }
      setNotice({
        tone: 'info',
        text: `${action?.label ?? 'Shortcut'} changed to ${displayBinding(binding)}.`,
      })
      setCapturing(null)
      if (filter === 'conflicts') setFilter('all')
    }
    document.addEventListener('pointerdown', onPointerDown, true)
    window.addEventListener('keydown', onKey, true)
    return () => {
      document.removeEventListener('pointerdown', onPointerDown, true)
      window.removeEventListener('keydown', onKey, true)
    }
  }, [capturing, filter])
  const rows = buildShortcutSettingsRows(getBinding, isRemapped)
  const counts = shortcutSettingsCounts(rows)
  const visibleRows = filterShortcutSettingsRows(rows, query, group, filter)
  const resetAllControl = useControl('keymap-reset-all', { 'settings.keymap-unchanged': counts.changed === 0 })
  const showAll = () => {
    cancelCapture()
    setQuery('')
    setGroup('all')
    setFilter('all')
  }
  const cancelCapture = () => {
    if (!capturing) return
    setCapturing(null)
    setNotice(null)
  }
  const resetOne = (event: MouseEvent<HTMLButtonElement>, id: string) => {
    const bindingButton = event.currentTarget.parentElement?.querySelector<HTMLElement>('[data-cut-keymap-bind]')
    if (!setBinding(id, null)) {
      setNotice({ tone: 'warning', text: 'That shortcut could not be saved. Check storage and try again.' })
      return
    }
    setNotice({ tone: 'info', text: 'Shortcut restored to its default.' })
    if (filter === 'changed' && counts.changed === 1) setFilter('all')
    requestAnimationFrame(() => {
      if (bindingButton instanceof HTMLElement && bindingButton.isConnected) bindingButton.focus()
    })
  }
  const resetAll = () => {
    if (!resetKeymap()) {
      setNotice({ tone: 'warning', text: 'Shortcuts could not be saved. Check storage and try again.' })
      return
    }
    setCapturing(null)
    setFilter('all')
    setNotice({ tone: 'info', text: 'All custom shortcuts restored to their defaults.' })
    requestAnimationFrame(() => {
      rootRef.current?.querySelector<HTMLInputElement>('[data-cut-keymap-search]')?.focus()
    })
  }

  const emptyPlace = keymapEmptyPlace(query, group, filter)
  // The same words as Reset all's reason: one condition, one sentence.
  const unchanged = greyAnswer({ 'settings.keymap-unchanged': true })
  const showAllAction = <Button data-cut-keymap-show-all onClick={showAll}>Show all shortcuts</Button>

  return (
    <section className="env-keymap" data-cut-keymap-editor ref={rootRef}>
      <Disclosure
        variant="details"
        wrapTitle
        title="Keyboard shortcuts"
        summary={(
          <>
            <small>
              <span data-cut-keymap-command-count>{counts.commands} commands</span>
              {' · '}
              <span data-cut-keymap-changed-count>{counts.changed} changed</span>
              {' · '}
              <span data-cut-keymap-conflict-count>{counts.conflicts} conflicts</span>
            </small>
            <span className="env-keymap-summary-action">{expanded ? 'Hide shortcuts' : 'Review & customize'}</span>
          </>
        )}
        open={expanded}
        onOpenChange={setExpanded}
        data-cut-keymap-toggle
        containerProps={{ 'data-cut-keymap-details': true }}
      >
        <div className="env-keymap-content">
          <div className="env-keymap-head">
            <p className="env-keymap-intro" id="cut-keymap-help">
              Select an editable key, then press its replacement. Fixed app and recording controls stay locked.
            </p>
            <Button variant="quiet" data-cut-action="keymap-reset-all" availability={resetAllControl} onClick={resetAll}>
              Reset all
            </Button>
          </div>

          <KeymapProfileTransfer
            onInfo={(text) => setNotice({ tone: 'info', text })}
            onWarning={(text) => setNotice({ tone: 'warning', text })}
            onBegin={cancelCapture}
          />

          <div className="env-keymap-toolbar">
            <TextField
              variant="search"
              label="Find a command"
              value={query}
              placeholder="Name or shortcut"
              data-cut-keymap-search
              onFocus={cancelCapture}
              onChange={(event) => setQuery(event.currentTarget.value)}
              onClear={() => setQuery('')}
            />
            <Select
              label="Area"
              value={group}
              options={SHORTCUT_GROUPS.map((option) => ({ value: option.value, label: option.label }))}
              data-cut-keymap-group
              onFocus={cancelCapture}
              onChange={(value) => setGroup(value)}
            />
          </div>

          <Segmented
            mode="toggle"
            size="sm"
            label="Shortcut status filters"
            className="env-keymap-filters"
            value={filter}
            onChange={(value) => {
              cancelCapture()
              setFilter(value as ShortcutFilter)
            }}
            options={FILTERS.map((option) => {
              const count = option.value === 'changed' ? counts.changed : option.value === 'conflicts' ? counts.conflicts : counts.commands
              return { value: option.value, label: `${option.label} ${count}`, props: { 'data-cut-keymap-filter': option.value } }
            })}
          />

          {notice && (
            <Notice
              tone={notice.tone === 'warning' ? 'warning' : 'info'}
              live={notice.tone === 'warning' ? 'assertive' : 'polite'}
              className={`env-keymap-note env-keymap-note--${notice.tone}`}
              data-cut-keymap-note
            >
              {notice.text}
            </Notice>
          )}

          <p className="env-keymap-results" aria-live="polite" data-cut-keymap-results>
            Showing {visibleRows.length} of {counts.commands}
          </p>
          <div className="env-keymap-rows">
            {visibleRows.map((row) => (
              <div
                className={`env-keymap-row${row.conflict ? ' env-keymap-row--conflict' : ''}`}
                key={row.id}
                data-cut-keymap-row={row.editable ? row.id : undefined}
                data-cut-keymap-fixed-row={row.editable ? undefined : row.id}
              >
                <span className="env-keymap-group">{shortcutGroupLabel(row.group)}</span>
                <span className="env-keymap-label">
                  {row.label}
                  <span className="env-keymap-badges">
                    {!row.editable && <span>Fixed</span>}
                    {row.changed && <span>Changed</span>}
                    {row.conflict && <span className="env-keymap-badge--warning">Conflict</span>}
                  </span>
                </span>
                {row.editable ? (
                  <>
                    <Button
                      size="sm"
                      className={`env-keymap-key${row.changed ? ' env-keymap-key--remapped' : ''}`}
                      pressed={capturing === row.id}
                      data-cut-keymap-bind={row.id}
                      aria-describedby="cut-keymap-help"
                      aria-label={`${row.label}: ${capturing === row.id ? 'press a replacement shortcut' : row.displayBinding}`}
                      onClick={() => {
                        setNotice(null)
                        setCapturing(capturing === row.id ? null : row.id)
                      }}
                    >
                      {capturing === row.id ? 'Press a key…' : row.displayBinding}
                    </Button>
                    {/* Clear and Reset are drawn only when they can act; their columns stay reserved. */}
                    {row.binding && capturing !== row.id ? (
                      <Button size="sm" variant="quiet" className="env-keymap-clear" data-cut-keymap-unbind={row.id}
                        tooltip="Remove this shortcut." aria-label={`Clear ${row.label}`} onClick={() => {
                          setCapturing(null)
                          if (setBinding(row.id, '')) setNotice({ tone: 'info', text: `${row.label} shortcut cleared.` })
                          else setNotice({ tone: 'warning', text: 'That shortcut could not be saved.' })
                        }}>Clear</Button>
                    ) : <span className="env-keymap-slot" aria-hidden="true" />}
                    {row.changed && capturing !== row.id ? (
                      <Button
                        size="sm"
                        variant="quiet"
                        className="env-keymap-clear"
                        data-cut-keymap-clear={row.id}
                        tooltip="Go back to the default key."
                        aria-label={`Reset ${row.label} to ${KEY_ACTIONS.find((action) => action.id === row.id)?.def}`}
                        onClick={(event) => resetOne(event, row.id)}
                      >
                        Reset
                      </Button>
                    ) : <span className="env-keymap-slot" aria-hidden="true" />}
                  </>
                ) : (
                  <kbd className="env-keymap-key env-keymap-key--fixed" aria-label={`${row.displayBinding}, fixed`}>
                    {row.displayBinding}
                  </kbd>
                )}
              </div>
            ))}
          </div>
          {visibleRows.length === 0 && (
            <div className="env-keymap-empty" data-cut-keymap-empty>
              {emptyPlace === 'changed' && unchanged.state !== 'ready' && (
                <EmptyState form="rail" variant="no-content" answer={unchanged} group="keymap-filter-empty" action={showAllAction} />
              )}
              {emptyPlace === 'conflicts' && (
                <EmptyState form="rail" variant="no-content" text={KEYMAP_NO_CONFLICTS} action={showAllAction} />
              )}
              {emptyPlace === 'search' && (
                <EmptyState form="rail" variant="no-content" text={KEYMAP_NO_MATCH} action={showAllAction} />
              )}
            </div>
          )}
        </div>
      </Disclosure>
    </section>
  )
}
