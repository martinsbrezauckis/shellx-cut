// topbar/ExportMenu — the content of the Export popover: the render queue, where exports go, the content type of
// the quality checks, and every export by group. Moved out of index.tsx. Each export row is one component so its
// controls can ask the rules (one id per kind; the row's identity stays in its own data-cut-* attribute).

import { ScrollArea } from '../ds/containers/index'
import { Icon } from '../icons'
import { Button, IconButton } from '../ds/controls/index'
import { Availability, ReasonLine, useControl } from '../lib/availability'
import type { OutputFolderStatus } from '../lib/outputFolderStatus'
import { outputFolderLabel, outputFolderTitle } from '../lib/outputFolderStatus'
import { folderTail } from '../lib/exportDestination'
import { EXPORT_GROUPS, EXPORT_OPTIONS, PROFILES, selectedOption, type Profile } from './model'
import { Hint } from '../components/Hint'
import { Select } from '../ds/inputs/index'
import { useHint } from '../components/Hint'

type ExportOption = (typeof EXPORT_OPTIONS)[number]

const PROFILE_WORDS: Record<Profile, string> = { silent_screen_demo: 'Screen demo', talking_head: 'Talking head', auto: 'Auto-detect' }

/** The exports that need the video tools (the same list the preflight uses). */
const needsVideoTools = (id: string) => id === 'video' || id === 'audio' || id === 'gif' || id.startsWith('pub_')
/** The two that render at the project size, which the engine refuses when the size is odd. */
const rendersAtProjectSize = (id: string) => id === 'video' || id === 'gif'

export interface ExportMenuProps {
  outputDir: string | null
  outputFolder: OutputFolderStatus | null
  profile: Profile
  onProfile: (value: Profile) => void
  videoToolsMissing: boolean
  oddProjectSize: boolean
  onQueue: () => void
  onChooseFolder: () => void
  onClearFolder: () => void
  onExport: (option: ExportOption) => void
  onSaveAs: (option: ExportOption) => void
  onInstallTools: () => void
}

function ExportRow({ option, videoToolsMissing, oddProjectSize, onExport, onSaveAs }: {
  option: ExportOption
  videoToolsMissing: boolean
  oddProjectSize: boolean
  onExport: () => void
  onSaveAs: () => void
}) {
  const answer = useControl('export-option', {
    'tools.video-missing': videoToolsMissing && needsVideoTools(option.id),
    'export.odd-size': oddProjectSize && rendersAtProjectSize(option.id),
  })
  return (
    <div className="tb-export-option-row" data-cut-export-option-row={option.id}>
      <Button variant="quiet" className="tb-export-option" data-cut-action="export-option" data-cut-export-option={option.id} availability={answer} tooltip={option.id === 'ass_karaoke' ? 'Highlights words in turn. Timing is estimated from each caption’s duration and word lengths.' : undefined} onClick={onExport}>
        {option.label}
      </Button>
      <Availability rule="shell.desktop">
        <IconButton
          size="sm"
          className="tb-export-saveas"
          icon={<Icon name="save" size={14} />}
          label={`Choose a file for ${option.label}`}
          data-cut-action="export-save-as"
          data-cut-export-saveas-option={option.id}
          availability={answer}
          onClick={onSaveAs}
        />
      </Availability>
    </div>
  )
}

export function ExportMenu(p: ExportMenuProps) {
  const hint1 = useHint('Content type for quality checks. Shared with the Render options. Screen demo skips caption and loudness checks that do not apply to silent footage.')
  // The items that cannot run say why ONCE, on one line at the top (the rows carry the same answer as their tooltip);
  // the video-tools step is offered on that line.
  const tools = useControl('export-reason-tools', { 'tools.video-missing': p.videoToolsMissing })
  const odd = useControl('export-reason-odd', { 'export.odd-size': p.oddProjectSize && !p.videoToolsMissing })
  const line = tools.state !== 'ready' ? tools : odd.state !== 'ready' ? odd : null
  return (
    <ScrollArea label="Export options" className="tb-export-body" data-cut-export-menu>
      {line && <ReasonLine answer={line} id="cut-export-reason" onNext={line.rule === 'tools.video-missing' ? p.onInstallTools : undefined} />}
      <div className="tb-menu-dest" data-cut-render-queue-section>
        <Button variant="quiet" icon={<Icon name="render" size={14} />} data-cut-render-queue-open onClick={p.onQueue}>Render queue…</Button>
      </div>
      <div className="tb-menu-dest" data-cut-export-dest>
        <span className="tb-menu-dest-label" data-cut-output-dir={p.outputDir ?? ''}>
          Default export folder: <Hint as="b" tip={outputFolderTitle(p.outputFolder)} data-cut-output-usable={p.outputFolder ? String(p.outputFolder.usable) : ''}>{p.outputDir ? outputFolderLabel(p.outputFolder ?? { dir: p.outputDir, resolved_dir: p.outputDir, destination: 'chosen', usable: true, problem: null, suggested_action: null }, folderTail) : 'project exports'}</Hint>
        </span>
        <Availability rule="shell.desktop">
          <Button variant="quiet" size="sm" data-cut-action="export-choose-folder" data-cut-export-choose-folder onClick={p.onChooseFolder}>Choose default export folder…</Button>
        </Availability>
        {p.outputDir && <Button variant="quiet" size="sm" data-cut-export-clear-folder onClick={p.onClearFolder}>Use project exports folder</Button>}
      </div>
      {/* The same `profile` choice as the Render options: one setting, visible in both. 'auto' = omit the argument. */}
      <div className="tb-menu-dest" data-cut-export-profile-section>
        <Select label="Content type for quality checks" size="sm" data-cut-export-profile value={p.profile}
          {...hint1.props}
          options={PROFILES.map((q) => ({ value: q, label: PROFILE_WORDS[q] }))}
          onChange={(value) => p.onProfile(selectedOption(PROFILES, value, p.profile))} />{hint1.node}
      </div>
      {EXPORT_GROUPS.map((group) => (
        <div className="tb-export-group" data-cut-export-group={group.id} key={group.id} role="group" aria-labelledby={`cut-export-group-${group.id}`}>
          <span className="tb-export-group-label" id={`cut-export-group-${group.id}`}>{group.label}</span>
          {EXPORT_OPTIONS.filter((option) => option.group === group.id).map((option) => (
            <ExportRow
              key={option.id}
              option={option}
              videoToolsMissing={p.videoToolsMissing}
              oddProjectSize={p.oddProjectSize}
              onExport={() => p.onExport(option)}
              onSaveAs={() => p.onSaveAs(option)}
            />
          ))}
        </div>
      ))}
    </ScrollArea>
  )
}
