import { useEffect, useMemo, useRef, useState, type ButtonHTMLAttributes } from 'react'
import { Availability, useAvailability, useControl } from '../lib/availability'
import { Button } from '../ds/controls'
import { TextField } from '../ds/inputs'
import { Drawer } from '../ds/overlays'
import { List, Row } from '../ds/containers'
import { Notice } from '../ds/feedback'
import { writeClipboardText } from '../lib/clipboard'
import { manualArticleText } from './articleCopy'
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
  const [copyState, setCopyState] = useState<{ id: string; state: 'copied' | 'error' } | null>(null)
  const [copyingId, setCopyingId] = useState<string | null>(null)
  const selectedRef = useRef(selectedId)
  selectedRef.current = selectedId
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
    if (!open) {
      setCopyState(null)
      setCopyingId(null)
    }
  }, [open])

  useEffect(() => {
    if (!open || !requestedFeatureId) return
    const featureId = resolveManualFeatureId(requestedFeatureId)
    if (featureId) {
      selectedRef.current = featureId
      setSelectedId(featureId)
      setCopyState(null)
      setCopyingId(null)
    }
  }, [open, requestedFeatureId, requestId])

  // A warning that only appears after an export check has nothing to show yet: the button says why, in place.
  const conditionalWarning = Boolean(selected?.id.startsWith('cut.export.preflight'))
  const subject = { article: { editorTarget: selectedTarget ? !selectedTarget.unavailable || conditionalWarning : undefined } }
  const buttonDrawn = useAvailability('manual.editor-target', subject).state !== 'absent'
  const showAnswer = useControl('manual-show-in-editor', { 'shell.manual-conditional': buttonDrawn && conditionalWarning })

  if (!open || !selected) return null

  const select = (feature: ManualFeatureContent) => {
    selectedRef.current = feature.id
    setSelectedId(feature.id)
    setCopyState(null)
    setCopyingId(null)
  }
  const copyArticle = async () => {
    if (copyingId === selected.id) return
    const article = selected
    const unavailable = selectedTarget?.unavailable && !conditionalWarning ? selectedTarget.unavailable : undefined
    setCopyState(null)
    setCopyingId(article.id)
    try {
      await writeClipboardText(manualArticleText(article, unavailable))
      if (selectedRef.current === article.id) setCopyState({ id: article.id, state: 'copied' })
    } catch {
      if (selectedRef.current === article.id) setCopyState({ id: article.id, state: 'error' })
    } finally {
      setCopyingId((id) => id === article.id ? null : id)
    }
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
        <div className="local-manual__heading">
          <div><span className="local-manual__where">{selected.where}</span><h2>{selected.title}</h2></div>
          <Button variant="secondary" size="sm" busy={copyingId === selected.id} onClick={copyArticle} data-cut-action="manual-copy-page" data-cut-local-manual-copy>
            Copy page
          </Button>
        </div>
        <p>{selected.description}</p>
        <dl>
          <div><dt>Requirement</dt><dd>{selected.requirement}</dd></div>
          <div><dt>Debug/API</dt><dd>{selected.api}</dd></div>
        </dl>
        {selectedTarget?.unavailable && !conditionalWarning && (
          <p className="local-manual__availability" role="status">{selectedTarget.unavailable}</p>
        )}
        {copyState?.id === selected.id && (
          <Notice tone={copyState.state === 'copied' ? 'success' : 'error'} form="compact"
            title={copyState.state === 'copied' ? 'Page copied' : 'Could not copy page'}
            data-cut-local-manual-copy-status>
            {copyState.state === 'copied' ? 'This article is ready to paste.' : 'Check clipboard access and try again.'}
          </Notice>
        )}
        <Availability rule="manual.editor-target" subject={subject}>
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
