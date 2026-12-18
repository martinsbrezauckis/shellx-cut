// topbar/RenderOptions — the content of the Render options popover: how this render is made (shape, quality, file
// format, color, hardware, content type, loudness) and, folded away, the timeline format. Moved out of index.tsx.
// State stays in the top bar; this file only draws and reports. The native lists stay until the shared list control
// is safe in the top bar (its typing guard is part of the connecting pass).

import { Icon } from '../icons'
import { Button, Checkbox, Segmented } from '../ds/controls/index'
import { Select } from '../ds/inputs/index'
import { Disclosure, ScrollArea } from '../ds/containers/index'
import type { Project } from '../lib/client'
import { Availability, ReasonLine, useControl } from '../lib/availability'
import { FPS_PRESETS, RES_PRESETS, resKey } from '../lib/formatPresets'
import {
  ASPECTS, FORMATS, FORMAT_LABELS, LOUDNESS, LOUDNESS_LABELS, PRESETS, PROFILES, REFRAME_PRESETS, selectedOption,
  type Aspect, type FileFormat, type Loudness, type Preset, type Profile, type ReframePreset,
} from './model'
import type { KeepHdrConditions } from './keepHdrConditions'
import type { ExportColorMode, KeepHdrStatus } from './hdrExport'
import { useHint } from '../components/Hint'

const ASPECT_WORDS: Record<Aspect, string> = {
  project: 'Project size', '9:16': '9:16 vertical', '4:5': '4:5 portrait', '1:1': '1:1 square', '16:9': '16:9 wide',
}
const PROFILE_WORDS: Record<Profile, string> = { silent_screen_demo: 'Screen demo', talking_head: 'Talking head', auto: 'Auto-detect' }

export interface RenderOptionsProps {
  project: Project | null
  renderRunning: boolean
  aspect: Aspect
  onAspect: (value: Aspect) => void
  preset: Preset
  onPreset: (value: Preset) => void
  fileFormat: FileFormat
  onFileFormat: (value: FileFormat) => void
  color: ExportColorMode
  onColor: (value: ExportColorMode) => void
  hdr: KeepHdrStatus
  hdrConditions: KeepHdrConditions
  useGpu: boolean
  onUseGpu: (value: boolean) => void
  profile: Profile
  onProfile: (value: Profile) => void
  loudness: Loudness
  onLoudness: (value: Loudness) => void
  reframePreset: ReframePreset
  onReframePreset: (value: ReframePreset) => void
  onResolution: (label: string) => void
  onFps: (fps: number) => void
  onDirect: () => void
}

const choices = <V extends string>(values: readonly V[], words: (value: V) => string) => values.map((value) => ({ value, label: words(value) }))

/** The color row. Keep HDR greys with its reason in the two cases a person can change; with no HDR clip the row is not drawn. */
function ColorRow({ color, onColor, hdr, conditions }: { color: ExportColorMode; onColor: (value: ExportColorMode) => void; hdr: KeepHdrStatus; conditions: KeepHdrConditions }) {
  const keep = useControl('render-color', {
    'topbar.keep-hdr-format': conditions.formatCannot,
    'topbar.keep-hdr-tools': conditions.toolsCannot,
  })
  const effective: ExportColorMode = keep.state === 'ready' ? color : 'sdr'
  return (
    <>
      <div className="tb-render-field">
        <span>Color</span>
        <Segmented
          label="Export color"
          size="sm"
          value={effective}
          onChange={(value) => onColor(value === 'keep_hdr' ? 'keep_hdr' : 'sdr')}
          options={[
            { value: 'sdr', label: 'SDR', props: { 'data-cut-render-color': 'sdr' } },
            {
              value: 'keep_hdr',
              label: 'Keep HDR',
              availability: keep,
              tooltip: `Export 10-bit BT.2020 ${hdr.summary.targetLabel ?? 'HDR'} video`,
              props: { 'data-cut-action': 'render-color', 'data-cut-render-color': 'keep_hdr' },
            },
          ]}
        />
      </div>
      {keep.state !== 'ready' && <ReasonLine answer={keep} id="cut-render-hdr-reason" />}
      {hdr.previewNote && <p className="tb-render-note" data-cut-render-hdr-preview-note>{hdr.previewNote}</p>}
      {effective === 'keep_hdr' && hdr.fallbackNotice && <p className="tb-render-note tb-render-note--warn" data-cut-render-hdr-fallback-note>{hdr.fallbackNotice}</p>}
    </>
  )
}

export function RenderOptions(p: RenderOptionsProps) {
  // Hover and focus hints of the lists (the shared tooltip; a list that is greyed shows its reason instead).
  const hint1 = useHint('Subject-aware reframe of THIS render to a new format — follows the subject with a moving crop; project geometry untouched.')
  const hint2 = useHint('Output file format (codec and container): H.264 (.mp4), HEVC (.mp4), VP9 (.webm), ProRes (.mov), AV1 (.mp4).')
  const hint3 = useHint('Content type for quality checks (Auto-detect uses the default checks and proposes a content type)')
  const hint4 = useHint('Make the audio reach a target loudness (LUFS). −14 social, −16 podcast, −23 broadcast. Off = unchanged.')
  const reframed = p.aspect !== 'project'
  // The two timeline-format lists are the one thing a running render would conflict with.
  const formatLock = useControl('render-format-settings', { 'topbar.render-running': p.renderRunning })
  const locked = formatLock.state !== 'ready'
  const hint5 = useHint(locked ? undefined : 'Editing canvas size. The first video sets this automatically; change it only to reframe the whole timeline or meet a required standard.')
  const hint6 = useHint(locked ? undefined : 'How many timeline frames make one second. This is timing, not a quality slider; normally keep the rate adopted from the first video.')
  const hint7 = useHint('Which subject to follow + the crop motion limits')
  return (
    <ScrollArea label="Render options" className="tb-render-menu-body" data-cut-render-menu>
      <p className="tb-render-note">
        This render uses the timeline size and frame rate. Aspect / reframe can create another output shape without changing the edit.
      </p>
      <Select
        label="Aspect / reframe"
        size="sm"
        data-cut-render-aspect
        value={p.aspect}
        options={choices(ASPECTS, (a) => ASPECT_WORDS[a])}
        {...hint1.props}
        onChange={(value) => p.onAspect(selectedOption(ASPECTS, value, p.aspect))}
      />{hint1.node}

      <Availability rule="export.project-settings" subject={{ outputShape: p.aspect }}>
        <Select label="Quality" size="sm" data-cut-render-preset data-cut-action="render-quality" value={p.preset}
          options={choices(PRESETS, (q) => (q === 'draft' ? 'Draft' : q === 'high' ? 'High' : 'Standard'))}
          onChange={(value) => p.onPreset(selectedOption(PRESETS, value, p.preset))} />
        <Select label="File format" size="sm" data-cut-render-format data-cut-action="render-format" value={p.fileFormat}
          {...hint2.props}
          options={choices(FORMATS, (f) => FORMAT_LABELS[f])}
          onChange={(value) => p.onFileFormat(selectedOption(FORMATS, value, p.fileFormat))} />{hint2.node}
        {p.hdrConditions.hasHdr && <ColorRow color={p.color} onColor={p.onColor} hdr={p.hdr} conditions={p.hdrConditions} />}
        <Checkbox
          label="Faster exports"
          hint="Uses the graphics card when there is one."
          checked={p.useGpu}
          data-cut-render-gpu
          data-cut-action="render-hardware"
          onChange={(e) => p.onUseGpu(e.target.checked)}
        />
        <Select label="Content type for quality checks" size="sm" data-cut-render-profile data-cut-action="render-content" value={p.profile}
          {...hint3.props}
          options={choices(PROFILES, (q) => PROFILE_WORDS[q])}
          onChange={(value) => p.onProfile(selectedOption(PROFILES, value, p.profile))} />{hint3.node}
        <Select label="Loudness" size="sm" data-cut-render-loudness data-cut-action="render-loudness" value={p.loudness}
          {...hint4.props}
          options={choices(LOUDNESS, (l) => LOUDNESS_LABELS[l])}
          onChange={(value) => p.onLoudness(selectedOption(LOUDNESS, value, p.loudness))} />{hint4.node}
      </Availability>
      {reframed && <p className="tb-render-note" data-cut-render-project-size-note>These settings apply to exports at the project size.</p>}

      {/* Timeline format is an expert correction for mixed media or a required standard. New projects adopt the first
          video, so this project-wide change stays out of the normal delivery path. */}
      <Disclosure
        variant="details"
        wrapTitle
        title="Advanced · timeline format"
        summary={`${p.project?.settings?.width}×${p.project?.settings?.height} · ${Math.round(p.project?.settings?.fps ?? 30)} fps`}
        data-cut-project-format-toggle
        containerProps={{ 'data-cut-project-format-settings': '' }}
      >
        <div className="tb-render-timeline__body">
          <p className="tb-render-note">
            Affects the whole editing canvas and frame timing. The first video sets this automatically; change it only for a deliberate conform.
          </p>
          {locked && <ReasonLine answer={formatLock} id="cut-render-format-reason" />}
          <Select label="Timeline size" size="sm" data-cut-project-resolution value={resKey(p.project?.settings)} availability={locked ? formatLock : undefined} reasonPlace="tooltip"
            {...hint5.props}
            valueLabel={`${p.project?.settings?.width}×${p.project?.settings?.height} (custom)`}
            options={RES_PRESETS.map((r) => ({ value: r.label, label: r.label }))}
            onChange={(value) => p.onResolution(value)} />{hint5.node}
          <Select label="Timeline frame rate" size="sm" data-cut-project-fps value={String(Math.round(p.project?.settings?.fps ?? 30))} availability={locked ? formatLock : undefined} reasonPlace="tooltip"
            {...hint6.props}
            options={FPS_PRESETS.map((f) => ({ value: String(f), label: `${f} fps` }))}
            onChange={(value) => p.onFps(Number(value))} />{hint6.node}
        </div>
      </Disclosure>

      {reframed && (
        <>
          <Select label="Subject" size="sm" data-cut-reframe-preset value={p.reframePreset} {...hint7.props}
            options={choices(REFRAME_PRESETS, (q) => (q === 'talking_head' ? 'Talking head' : q === 'general' ? 'General' : q[0].toUpperCase() + q.slice(1)))}
            onChange={(value) => p.onReframePreset(selectedOption(REFRAME_PRESETS, value, p.reframePreset))} />{hint7.node}
          <p className="tb-render-note">Follows the subject with a moving crop. Part of the picture is cut away; the checks after the render say how often the subject stayed in frame.</p>
          <Button
            icon={<Icon name="film" size={14} />}
            data-cut-director-open
            tooltip="Review each scene's subjects, pick who the shot follows, render, then run quality checks"
            onClick={p.onDirect}
          >
            Choose the subject per scene…
          </Button>
        </>
      )}
    </ScrollArea>
  )
}
