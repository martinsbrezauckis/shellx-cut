import { useEffect, useMemo, useState, type ButtonHTMLAttributes } from 'react'
import { Availability, useAvailability, useControl } from '../lib/availability'
import { Button } from '../ds/controls'
import { TextField } from '../ds/inputs'
import { Drawer } from '../ds/overlays'
import { List, Row } from '../ds/containers'
import { MANUAL_FEATURES, resolveManualFeatureId, type ManualFeatureContent } from './content'
import { CUT_MANUAL_PROTOCOL } from './protocol'
import { manualFeatureTarget } from './targets'
import './local-manual.css'

interface LocalManualPanelProps {
  open: boolean
  requestedFeatureId?: string
  requestId: number
  onClose: () => void
}

const GROUP_LABELS: Record<string, string> = {
  setup: 'Setup',
  top: 'Top bar',
  header: 'Header tools',
  left: 'Sidebar',
  preview: 'Preview',
  timeline: 'Timeline',
  context: 'Context menus',
  inspector: 'Inspector',
  review: 'Review',
  record: 'Recording',
  workflow: 'Workflows',
  api: 'API reference',
}

function matches(feature: ManualFeatureContent, query: string): boolean {
  const words = query.toLowerCase().trim().split(/\s+/).filter(Boolean)
  if (!words.length) return true
  const haystack = [feature.label, feature.title, feature.where, feature.description, feature.api]
    .join(' ')
    .toLowerCase()
  return words.every((word) => haystack.includes(word))
}

function revealFeature(featureId: string): void {
  document.dispatchEvent(new CustomEvent('cut:manual-reveal', {
    detail: {
      schema: CUT_MANUAL_PROTOCOL,
      type: 'reveal',
      featureId,
      requestId: `local-${Date.now()}`,
    },
  }))
}

// Availability changes only the reveal action, never the article or its explanation.
export default function LocalManualPanel({ open, requestedFeatureId, requestId, onClose }: LocalManualPanelProps) {
  const [query, setQuery] = useState('')
  const [selectedId, setSelectedId] = useState('cut.left.assets')
  const visible = useMemo(() => MANUAL_FEATURES.filter((feature) => matches(feature, query)), [query])
  const selected = MANUAL_FEATURES.find((feature) => feature.id === selectedId) ?? MANUAL_FEATURES[0]
  const selectedTarget = selected ? manualFeatureTarget(selected.id) : null
  const groups = useMemo(() => {
    const next = new Map<string, ManualFeatureContent[]>()
    for (const feature of visible) {
      const entries = next.get(feature.group) ?? []
      entries.push(feature)
      next.set(feature.group, entries)
    }
    return next
  }, [visible])

  useEffect(() => {
    if (!open || !requestedFeatureId) return
    const featureId = resolveManualFeatureId(requestedFeatureId)
    if (featureId) setSelectedId(featureId)
  }, [open, requestedFeatureId, requestId])

  // A warning that only appears after an export check has nothing to show yet: the button says why, in place.
  // (Only while the button is drawn at all: the two hide rules below decide that, and a hidden control lists nothing.)
  // A warning that only appears after an export check HAS a place in the editor (once a check finds a risk): it is not
  // an article without an editor control, so the kind rule does not hide its button; it is greyed with its sentence.
  const conditionalWarning = Boolean(selected?.id.startsWith('cut.export.preflight'))
  const archiveRule = useAvailability('manual.archive', { article: { featureId: selected?.id } })
  const targetRule = useAvailability('manual.editor-target', { article: { featureId: selected?.id, editorTarget: selectedTarget ? !selectedTarget.unavailable || conditionalWarning : undefined } })
  const buttonDrawn = archiveRule.state !== 'absent' && targetRule.state !== 'absent'
  const showAnswer = useControl('manual-show-in-editor', { 'shell.manual-conditional': buttonDrawn && conditionalWarning })

  if (!open || !selected) return null

  const select = (feature: ManualFeatureContent) => {
    setSelectedId(feature.id)
  }
  const showInEditor = () => {
    onClose()
    // Close the manual before a real modal/drawer opens; otherwise that
    // surface's focus/scrim layer can correctly sit above this panel and make
    // the initiating control unreachable.
    window.requestAnimationFrame(() => revealFeature(selected.id))
  }

  // Docked and not blocking: the editor stays in use while the manual is open (it shows a control, then closes).
  return (
    <Drawer
      modal={false}
      title="Manual"
      description={`${MANUAL_FEATURES.length} indexed features`}
      onClose={onClose}
      closeLabel="Close manual"
      closeProps={{ 'data-cut-local-manual-close': '' }}
      data-cut-local-manual=""
      aria-label="ShellX Cut manual"
      className="local-manual"
    >
      <div className="local-manual__search">
        <TextField
          variant="search"
          label="Find a feature"
          type="search"
          onClear={() => setQuery('')}
          clearProps={{ 'data-cut-local-manual-search-clear': '' } as ButtonHTMLAttributes<HTMLButtonElement>}
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          placeholder="Search features, menus, or actions"
          autoFocus
          data-cut-local-manual-search
        />
      </div>

      <article className="local-manual__detail" aria-live="polite">
        <span className="local-manual__where">{selected.where}</span>
        <h2>{selected.title}</h2>
        <p>{selected.description}</p>
        <dl>
          <div><dt>Requirement</dt><dd>{selected.requirement}</dd></div>
          <div><dt>Debug/API</dt><dd>{selected.api}</dd></div>
        </dl>
        {selectedTarget?.unavailable && !conditionalWarning && (
          <p className="local-manual__availability" role="status">{selectedTarget.unavailable}</p>
        )}
        <Availability rule="manual.archive" subject={{ article: { featureId: selected.id } }}>
        <Availability rule="manual.editor-target" subject={{ article: { featureId: selected.id, editorTarget: selectedTarget ? !selectedTarget.unavailable || conditionalWarning : undefined } }}>
        <Button
          data-cut-action="manual-show-in-editor"
          className="local-manual__reveal"
          availability={showAnswer.state === 'ready' ? undefined : showAnswer}
          reasonPlace="inline"
          onClick={showInEditor}
          data-cut-local-manual-reveal
        >
          Show in Cut
        </Button>
        </Availability>
        </Availability>
      </article>

      <nav className="local-manual__index" aria-label="Manual index">
        {Array.from(groups, ([group, features]) => (
          <section key={group}>
            <h3>{GROUP_LABELS[group] ?? group}</h3>
            <List label={GROUP_LABELS[group] ?? group}>
              {features.map((feature) => (
                <Row
                  key={feature.id}
                  rowKey={feature.id}
                  selected={feature.id === selected.id}
                  primary={feature.label}
                  secondary={feature.where}
                  onActivate={() => select(feature)}
                  data-cut-local-manual-feature={feature.id}
                />
              ))}
            </List>
          </section>
        ))}
        {!visible.length && <p className="local-manual__empty">No manual entries match that search.</p>}
      </nav>
    </Drawer>
  )
}
