import { displayMediaPath } from '../../lib/mediaPath'
import { engineMediaUrl } from '../../lib/mediaUrl'
import { MediaImage } from '../../lib/MediaImage'
import type {
  GenerateInsertResult,
  GenerateParam,
  GeneratePreviewResult,
  GenerateTemplateManifest,
  GenerateTemplateSummary,
} from '../../lib/client'
import { AvailabilityGroup, useControl } from '../../lib/availability'
import { Icon } from '../../icons'
import { Badge, Button } from '../../ds/controls'
import { NumberField, Select } from '../../ds/inputs'
import { EmptyState, Loading, Notice } from '../../ds/feedback'
import {
  fieldLabel,
  isBlank,
  type Failure,
  type KindFilter,
  type ParamValues,
} from './model'
import { ParamControl } from './ParamField'
import { renderNoProject } from './NoProjectState'
import ResultDetails from './ResultDetails'
import TemplateCatalog from './TemplateCatalog'

interface TemplatePanelProps {
  kind: KindFilter
  query: string
  templates: GenerateTemplateSummary[]
  selectedId: string | null
  loadingList: boolean
  listFailed: boolean
  loadingManifest: boolean
  manifest: GenerateTemplateManifest | null
  params: ParamValues
  atMs: number
  projectReady: boolean
  busy: 'preview' | 'insert' | null
  missing: string[]
  error: Failure | null
  preview: GeneratePreviewResult | null
  insertResult: GenerateInsertResult | null
  onKind: (kind: KindFilter) => void
  onQuery: (query: string) => void
  onSelected: (id: string) => void
  onShowAll: () => void
  onReload: () => void
  onParam: (name: string, value: unknown) => void
  onAtMs: (value: number) => void
  onPreview: () => void
  onInsert: () => void
  /** Scroll to and focus the first empty required field (the step of the required-fields line). */
  onShowEmptyField: () => void
}

/** Preview and Insert. Rendered inside the project group, so a missing project never reaches these
 *  hooks: the pair is replaced by one sentence and [Open Projects] before they run. The running
 *  step shows its own busy button; the other greys with the shared sentence. */
function TemplateActions({ busy, onPreview, onInsert }: {
  busy: 'preview' | 'insert' | null
  onPreview: () => void
  onInsert: () => void
}) {
  const preview = useControl('generate-template-preview', { 'operation.running': busy === 'insert' })
  const insert = useControl('generate-template-insert', { 'operation.running': busy === 'preview' })
  return (
    <div className="gt-actions gt-actions--template-primary">
      <Button
        data-cut-action="generate-template-preview"
        data-cut-generate-template-preview
        busy={busy === 'preview'}
        availability={preview}
        icon={<Icon name="eye" size={14} />}
        onClick={() => onPreview()}
      >
        {busy === 'preview' ? 'Previewing...' : 'Preview'}
      </Button>
      <Button
        variant="primary"
        data-cut-action="generate-template-insert"
        data-cut-generate-template-insert
        busy={busy === 'insert'}
        availability={insert}
        icon={<Icon name="effect" size={14} />}
        onClick={() => onInsert()}
      >
        {busy === 'insert' ? 'Inserting...' : 'Insert'}
      </Button>
    </div>
  )
}

export default function TemplatePanel({
  kind,
  query,
  templates,
  selectedId,
  loadingList,
  listFailed,
  loadingManifest,
  manifest,
  params,
  atMs,
  projectReady,
  busy,
  missing,
  error,
  preview,
  insertResult,
  onKind,
  onQuery,
  onSelected,
  onShowAll,
  onReload,
  onParam,
  onAtMs,
  onPreview,
  onInsert,
  onShowEmptyField,
}: TemplatePanelProps) {
  const renderField = (name: string, param: GenerateParam) => {
    const value = params[name]
    if (Array.isArray(param.enum) && param.enum.length > 0) {
      return (
        <Select
          data-cut-generate-param-control={name}
          data-cut-generate-param={name}
          aria-label={fieldLabel(name)}
          invalid={(param.required && isBlank(value)) || undefined}
          value={String(value ?? '')}
          options={param.enum.map((opt) => ({ value: String(opt), label: String(opt) }))}
          onChange={(next) => onParam(name, next)}
        />
      )
    }
    return <ParamControl name={name} param={param} value={value} onParam={onParam} />
  }

  return (
    <div className="gt-grid">
      <TemplateCatalog
        kind={kind}
        query={query}
        templates={templates}
        selectedId={selectedId}
        loadingList={loadingList}
        listFailed={listFailed}
        onKind={onKind}
        onQuery={onQuery}
        onSelected={onSelected}
        onShowAll={onShowAll}
        onReload={onReload}
      />

      <section className="gt-inspector" aria-label="Generate template parameters">
        {loadingManifest && <Loading label="Loading template" />}
        {!loadingManifest && !manifest && (
          <EmptyState form="rail" variant="no-selection" text="Choose a template from the list." />
        )}
        {manifest && (
          <>
            <div className="gt-template-head">
              <div>
                <h3>{manifest.title}</h3>
                <p>{manifest.summary}</p>
              </div>
            </div>
            <div className="gt-dock" data-cut-generate-template-dock>
              <AvailabilityGroup
                id="generate-template-project"
                conditions={{ 'project.none': !projectReady }}
                blocked="replace"
                renderEmpty={renderNoProject('lane')}
              >
                <AvailabilityGroup
                  id="generate-template-fields"
                  conditions={{ 'field.required-missing': missing.length > 0 }}
                  blocked="grey"
                  onNext={onShowEmptyField}
                >
                  <TemplateActions busy={busy} onPreview={onPreview} onInsert={onInsert} />
                </AvailabilityGroup>
              </AvailabilityGroup>
            </div>

            {error && (
              <Notice
                tone="error"
                live="assertive"
                title={error.detail ? error.message : undefined}
                data-cut-generate-template-error
                data-cut-error-code={error.code}
              >
                {error.detail ?? error.message}
              </Notice>
            )}
            {preview && (
              <div className="gt-note" data-cut-generate-template-preview-inline>
                Preview ready.
              </div>
            )}
            {insertResult && (
              <div className="gt-note" data-cut-generate-template-insert-inline>
                Inserted {insertResult.clips.length} clip{insertResult.clips.length === 1 ? '' : 's'}.
              </div>
            )}
            <div className="gt-tags">
              {manifest.tags.map((tag) => <span key={tag}>{tag}</span>)}
            </div>

            <div className="gt-fields">
              {Object.entries(manifest.params).map(([name, param]) => {
                const content = <>
                  <span className="gt-field__label">
                    {fieldLabel(name)}
                    {param.required && <Badge status="review" size="sm">required</Badge>}
                  </span>
                  {renderField(name, param)}
                  {param.description && <span className="gt-field__hint">{param.description}</span>}
                </>
                // A switch, a list or a color field draws its own label and buttons: a wrapping <label> would nest them.
                return param.type === 'color' || param.type === 'boolean' || (Array.isArray(param.enum) && param.enum.length > 0)
                  ? <div className="gt-field" key={name}>{content}</div>
                  : <label className="gt-field" key={name}>{content}</label>
              })}
              <div className="gt-field">
                <span className="gt-field__label">Timeline start</span>
                <NumberField
                  data-cut-generate-at-ms
                  aria-label="Timeline start in milliseconds"
                  value={atMs}
                  min={0}
                  unit="ms"
                  integer
                  errorText="Enter a whole number of milliseconds."
                  onPreview={onAtMs}
                  onCommit={onAtMs}
                />
                <span className="gt-field__hint">Starts at the playhead until you change it.</span>
              </div>
            </div>
          </>
        )}
      </section>

      <aside className="gt-evidence" aria-label="Generate evidence">
        <div className="gt-preview" data-cut-generate-template-preview-pane>
          {preview?.url ? (
            <MediaImage
              data-cut-generate-template-preview-img
              src={engineMediaUrl(preview.url)}
              alt={`${preview.id} preview`}
            />
          ) : preview ? (
            <div className="gt-note" data-cut-generate-template-preview-path>
              Preview unavailable. The preview file is {displayMediaPath(preview.path)}; try again.
            </div>
          ) : (
            <EmptyState form="rail" variant="no-content" icon={false} text="Your preview will appear here." />
          )}
        </div>

        {preview && (
          <ResultDetails
            listProps={{ 'data-cut-generate-template-preview-result': true }}
            items={[
              { label: 'Preview', value: preview.preview_id },
              { label: 'Size', value: `${preview.width}x${preview.height}` },
              { label: 'Built with', value: preview.lowering.verb },
            ]}
          />
        )}

        {insertResult && (
          <ResultDetails
            listProps={{ 'data-cut-generate-template-result': true }}
            items={[
              { label: 'Undo point', value: String(insertResult.checkpoint.id ?? '') },
              { label: 'Steps', value: insertResult.op_ids.join(', ') },
              { label: 'Clips', value: insertResult.clips.join(', ') || 'none' },
              { label: 'Assets', value: insertResult.assets.join(', ') || 'none' },
              { label: 'Built with', value: insertResult.lowering.verb },
              { label: 'How to undo', value: insertResult.restore_hint },
            ]}
          />
        )}
      </aside>
    </div>
  )
}
