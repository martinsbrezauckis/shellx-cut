import InspectorSection from '../../components/inspector/InspectorSection'
import { AvailabilityGroup, useControl, useOwnControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { textTraits } from '../../ds/base'
import { Select } from '../../ds/inputs'
import type { Project } from '../../lib/client'
import {
  ADJ_LOOKS,
  COLOR_SPACES,
  GRADE_STACK_LAYERS,
  WINDOW_LOOKS,
  WINDOW_REGIONS,
  colorSpaceFromInput,
  gradeSummary,
  type InspectorMediaSelection,
} from './model'
import { videoColorSummary } from './inspectorTaskModel'
import type { useInspectorAutoVideoControls } from './useInspectorAutoVideoControls'
import type { useInspectorColorControls } from './useInspectorColorControls'

interface VideoColorSectionProps {
  project: Project | null
  selection: InspectorMediaSelection
  auto: ReturnType<typeof useInspectorAutoVideoControls>
  color: ReturnType<typeof useInspectorColorControls>
  onOpenDrawer: (name: string) => void
}

export default function VideoColorSection(props: VideoColorSectionProps) {
  const summary = videoColorSummary(props.selection.clip)
  return (
    <InspectorSection
      title="Color"
      sectionKey="video-color"
      defaultCollapsed
      summary={summary.label}
      summaryTone={summary.tone}
    >
      <VideoColorBody {...props} />
    </InspectorSection>
  )
}

/** The rows of the Color section (exported so the markup test can draw them without the fold). */
export function VideoColorBody({
  project,
  selection,
  auto,
  color,
  onOpenDrawer,
}: VideoColorSectionProps) {
  const clip = selection.clip
  const zoomRunning = auto.autoBusy === 'zoom'
  // Edits of this clip take the track-locked group's answer (useControl inside the
  // group). Save look and the adjustment layer do not change THIS clip's track, so
  // they keep their own conditions and stay active on a locked track.
  const balanceAnswer = useControl('auto-balance', { 'operation.running': zoomRunning })
  const matchAnswer = useControl('color-match', { 'operation.running': zoomRunning, 'inspector.pick-reference': !auto.matchRef })
  const adjustmentAnswer = useOwnControl('adjustment', { 'operation.running': zoomRunning })
  const saveAnswer = useOwnControl('grade-save', { 'inspector.no-grade-to-save': !clip.grade })
  // The pickers next to a locked edit grey with the group; the project colour spaces and the
  // adjustment look do not edit this clip's track and stay active.
  const matchRefAnswer = useControl('colormatch-ref')
  const clipInputAnswer = useControl('color-input')
  const savedLookAnswer = useControl('grade-preset')
  const layerPresetAnswer = useControl('grade-stack-layer')
  const windowPickAnswer = useControl('grade-window-pick')
  const applyAnswer = useControl('grade-apply')
  const stackAddAnswer = useControl('grade-stack-add')
  const stackRemoveAnswer = useControl('grade-stack-remove')
  const windowAddAnswer = useControl('grade-window-add')
  const windowRemoveAnswer = useControl('grade-window-remove')
  const windowClearAnswer = useControl('grade-window-clear')

  return (
    <div className="insp__group" data-cut-inspector-group="video-color">
        <div className="insp__tools">
          <Button
            data-cut-inspector-tool="grade"
            onClick={() => onOpenDrawer('grade')}
          >
            Open full color controls
          </Button>
        </div>

        <div className="insp__group-title insp__group-title--sub">Automatic color</div>
        <div className="insp__row" data-cut-inspector-autocolor>
          <Button
            data-cut-action="auto-balance"
            busy={auto.autoBusy === 'balance'}
            availability={balanceAnswer}
            onClick={() => void auto.autoBalance()}
          >
            {auto.autoBusy === 'balance' ? 'Balancing…' : 'Auto balance'}
          </Button>
        </div>
        <AvailabilityGroup id="video-color-match" conditions={{ 'inspector.no-reference-clip': auto.refCandidates.length === 0 }} blocked="replace" reasonClassName="insp__hint">
          <div className="insp__row" data-cut-inspector-colormatch>
            <Select
              data-cut-colormatch-ref
              aria-label="Match color to"
              placeholder="Match color to…"
              value={auto.matchRef || null}
              availability={matchRefAnswer}
              options={auto.refCandidates.map(({ id, label }) => ({ value: id, label }))}
              onChange={(value) => auto.setMatchRef(value)}
            />
            <Button
              data-cut-action="color-match"
              busy={auto.autoBusy === 'match'}
              availability={matchAnswer}
              onClick={() => void auto.colorMatch()}
            >
              {auto.autoBusy === 'match' ? 'Matching…' : 'Match'}
            </Button>
          </div>
        </AvailabilityGroup>

        <div className="insp__group-title insp__group-title--sub">Adjustment layer</div>
        <div className="insp__row" data-cut-inspector-adjustment>
          <Select
            data-cut-adjustment-look
            aria-label="Adjustment look"
            value={auto.adjLook}
            options={ADJ_LOOKS.map(({ key, label }) => ({ value: key, label }))}
            onChange={(value) => auto.setAdjLook(value)}
          />
          <Button
            data-cut-action="adjustment"
            busy={auto.autoBusy === 'adjust'}
            availability={adjustmentAnswer}
            onClick={() => void auto.addAdjustment()}
          >
            {auto.autoBusy === 'adjust' ? 'Adding…' : 'Add over clip'}
          </Button>
        </div>

        <div className="insp__group-title insp__group-title--sub">Project color space (all clips)</div>
        <div className="insp__row" data-cut-inspector-colormgmt>
          <Select
            data-cut-color-working
            label="Working"
            inline
            value={project?.settings.color?.working ?? 'rec709'}
            options={COLOR_SPACES.map(({ value, label }) => ({ value, label }))}
            onChange={(value) => {
              const space = colorSpaceFromInput(value)
              if (space) void color.setProjectSpace('working', space)
            }}
          />
        </div>
        <div className="insp__row">
          <Select
            data-cut-color-output
            label="Output"
            inline
            value={project?.settings.color?.output ?? 'rec709'}
            options={COLOR_SPACES.map(({ value, label }) => ({ value, label }))}
            onChange={(value) => {
              const space = colorSpaceFromInput(value)
              if (space) void color.setProjectSpace('output', space)
            }}
          />
        </div>
        <div className="insp__group-title insp__group-title--sub">This clip</div>
        <div className="insp__row">
          <Select
            data-cut-color-input
            label="Clip input"
            inline
            value={clip.input_color_space ?? ''}
            availability={clipInputAnswer}
            options={[{ value: '', label: 'Untagged (= working)' }, ...COLOR_SPACES.map(({ value, label }) => ({ value, label }))]}
            onChange={(value) => void color.setClipInputSpace(value)}
          />
        </div>

        <div className="insp__group-title insp__group-title--sub">Saved looks</div>
        <div className="insp__row" data-cut-inspector-gallery>
          <input
            className="insp__text insp__text--grow"
            data-cut-grade-save-name
            type="text"
            {...textTraits()}
            placeholder="Look name"
            value={color.saveName}
            onChange={(event) => color.setSaveName(event.currentTarget.value)}
          />
          <Button
            data-cut-action="grade-save"
            tooltip="Save this clip's grade as a reusable look."
            busy={color.colorWork === 'save'}
            availability={saveAnswer}
            onClick={() => void color.saveLook()}
          >
            Save look
          </Button>
        </div>
        <AvailabilityGroup id="video-color-looks" conditions={{ 'inspector.no-saved-looks': color.presets.length === 0 }} blocked="replace" reasonClassName="insp__hint">
        <div className="insp__row">
          <Select
            data-cut-grade-preset
            aria-label="Saved look"
            value={color.selPreset || null}
            availability={savedLookAnswer}
            options={color.presets.map((preset) => ({ value: preset.name, label: preset.name }))}
            onChange={(value) => color.setSelPreset(value)}
          />
          <Button
            data-cut-action="grade-apply"
            busy={color.colorWork === 'apply'}
            availability={applyAnswer}
            onClick={() => void color.applyLook()}
          >
            Apply
          </Button>
        </div>
        </AvailabilityGroup>

        <div className="insp__group-title insp__group-title--sub">Layered grades</div>
        <div className="insp__row" data-cut-inspector-grade-stack>
          <Select
            data-cut-grade-stack-layer
            aria-label="Grade layer preset"
            value={color.stackLayer}
            availability={layerPresetAnswer}
            options={GRADE_STACK_LAYERS.map(({ key, label }) => ({ value: key, label }))}
            onChange={(value) => color.setStackLayer(value)}
          />
          <Button
            data-cut-action="grade-stack-add"
            busy={color.colorWork === 'layer'}
            availability={stackAddAnswer}
            onClick={() => void color.addStackLayer()}
          >
            Add layer
          </Button>
        </div>
        {(clip.grade_stack ?? []).length > 0 ? (
          <ul className="insp__list" data-cut-grade-stack-list>
            {(clip.grade_stack ?? []).map((grade, index) => (
              <li key={index} className="insp__list-row" data-cut-grade-stack-row>
                <span className="insp__list-label">Layer {index + 1}: {gradeSummary(grade)}</span>
                <Button
                  size="sm"
                  variant="quiet"
                  data-cut-action="grade-stack-remove"
                  data-cut-grade-stack-index={index}
                  availability={stackRemoveAnswer}
                  onClick={() => void color.removeStackLayer(index)}
                >
                  Remove
                </Button>
              </li>
            ))}
          </ul>
        ) : <p className="insp__hint" data-cut-grade-stack-empty>No grade layers yet.</p>}

        <div className="insp__group-title insp__group-title--sub">Power windows</div>
        <div className="insp__row" data-cut-inspector-grade-window>
          <Select
            data-cut-grade-window-region
            aria-label="Window region"
            value={color.winRegion}
            availability={windowPickAnswer}
            options={WINDOW_REGIONS.map(({ key, label }) => ({ value: key, label }))}
            onChange={(value) => color.setWinRegion(value)}
          />
          <Select
            data-cut-grade-window-look
            aria-label="Window look"
            value={color.winLook}
            availability={windowPickAnswer}
            options={WINDOW_LOOKS.map(({ key, label }) => ({ value: key, label }))}
            onChange={(value) => color.setWinLook(value)}
          />
          <Button
            data-cut-action="grade-window-add"
            busy={color.colorWork === 'window'}
            availability={windowAddAnswer}
            onClick={() => void color.addWindow()}
          >
            Add window
          </Button>
        </div>
        {color.clipWindows.length > 0 ? (
          <>
            <ul className="insp__list" data-cut-grade-window-list>
              {color.clipWindows.map((window, index) => (
                <li key={index} className="insp__list-row" data-cut-grade-window-row>
                  <span className="insp__list-label">{window.window.shape} · {gradeSummary(window.grade)}</span>
                  <Button
                    size="sm"
                    variant="quiet"
                    data-cut-action="grade-window-remove"
                    data-cut-grade-window-index={index}
                    availability={windowRemoveAnswer}
                    onClick={() => void color.removeWindow(index)}
                  >
                    Remove
                  </Button>
                </li>
              ))}
            </ul>
            <div className="insp__row">
              <Button
                data-cut-action="grade-window-clear"
                availability={windowClearAnswer}
                onClick={() => void color.clearWindows()}
              >
                Clear all windows
              </Button>
            </div>
          </>
        ) : <p className="insp__hint" data-cut-grade-window-empty>No power windows yet.</p>}
        {color.colorNote && (
          <p className="insp__hint" role="status" data-cut-inspector-color-note>{color.colorNote}</p>
        )}
      </div>
  )
}
