// The Transcript's Tools menu: the passes over the project's words (cleanup, chapters,
// captions), speakers and dubbing, the highlight-reel mode and Transcribe. A fixed menu: every
// command keeps its place and greys with its reason as a second line (GREYING.md P3); the step
// that fixes a reason is a real item (Install captions, Open Services & integrations), because
// a menu item's reason line carries words, not buttons.
//
// The entries are the shared Menu's `items`. A pass running greys the other passes with
// operation.running; Transcribe and the speech actions have their own busy state. The
// useControl calls live while the header is drawn, so the agent's list of greyed controls
// (ui.state.controls) can name a greyed item while the menu is closed.

import { useControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { Menu } from '../../ds/overlays'
import { Select } from '../../ds/inputs'
import { Icon } from '../../icons'
import type { Aggressiveness } from './model'
import type { useSpeechServiceActions } from './useSpeechServiceActions'
import {
  pauseConditions,
  speechGroupConditions,
  speechConditions,
  transcribeConditions,
  type SpeechServiceState,
} from './transcriptAvailability'

/** Attributes that only describe an entry: spread, so the entry's own id stays its one stable id. */
const diarizeAttribute = { 'data-cut-transcript-diarize': '' }

/** Everything the speakers-and-dubbing part needs: the actions hook's result and the facts the greying reads. */
export interface SpeechAction {
  actions: ReturnType<typeof useSpeechServiceActions>
  /** The transcribed file the actions use (chosen, else the only one), or null. */
  asset: string | null
  hasSource: boolean
  changed: boolean
  diarize: SpeechServiceState
  dub: SpeechServiceState
}

export type PassBusy = '' | 'silence' | 'fillers' | 'captions' | 'retakes' | 'chapters'

export interface TranscriptToolsMenuProps {
  open: boolean
  onOpenChange: (open: boolean) => void
  reelMode: boolean
  onToggleReel: () => void
  passBusy: PassBusy
  transcribe: {
    hasTarget: boolean
    changed?: boolean
    hasTranscript: boolean
    running: boolean
    captionsReady: boolean | null
    onRun: () => void
    onInstallCaptions: () => void
  }
  aggr: '' | Aggressiveness
  onAggr: (value: string) => void
  onSilence: () => void
  onFillers: () => void
  onRetakes: () => void
  onChapters: () => void
  onCaptions: () => void
  onKinetic: () => void
  speech: SpeechAction
}

const passWord = (busy: PassBusy, mine: Exclude<PassBusy, ''>, working: string, idle: string) => (busy === mine ? working : idle)

const AMOUNTS = [
  { value: '', label: 'Choose amount…' },
  { value: 'calm', label: 'Light', description: 'Pauses of 1.2 s or more; keeps 0.2 s at each end' },
  { value: 'natural', label: 'Standard', description: 'Pauses of 0.7 s or more; keeps 0.12 s at each end' },
  { value: 'jumpy', label: 'Strong', description: 'Pauses of 0.35 s or more; keeps 0.06 s at each end' },
]
const LANGUAGES = [
  { value: 'lv', label: 'Latvian' },
  { value: 'en', label: 'English' },
  { value: 'de', label: 'German' },
  { value: 'es', label: 'Spanish' },
  { value: 'fr', label: 'French' },
]

export default function TranscriptToolsMenu(props: TranscriptToolsMenuProps) {
  const { reelMode, passBusy, transcribe, aggr, speech } = props
  const passRunning = passBusy !== ''
  const speechRunning = speech.actions.state.phase === 'running'
  const transcribeAnswer = useControl('transcribe-again', transcribeConditions(transcribe))
  // One condition blocks every pass: ONE line at the top of their section (the items are greyed in place).
  const passesAnswer = useControl('transcript-tools-passes', { 'operation.running': passRunning })
  const running = { 'operation.running': passRunning }
  const reelAnswer = useControl('reel-mode', running)
  const fillerAnswer = useControl('filler-pass', running)
  const retakeAnswer = useControl('retakes-pass', running)
  const chaptersAnswer = useControl('generate-chapters', running)
  const captionsAnswer = useControl('generate-captions', running)
  const kineticAnswer = useControl('open-kinetic', running)
  // Remove pauses also waits for its amount: its own answer while the passes are free.
  const silenceAnswer = useControl('silence-pass', passRunning ? {} : pauseConditions(aggr))
  const speechSection = useControl('transcript-tools-speech', speechGroupConditions(speech.diarize, speech.dub))
  const diarizeAnswer = useControl('diarize', speechConditions({ hasSource: speech.hasSource, service: speech.diarize, changed: speech.changed }))
  const dubAnswer = useControl('dub', speechConditions({ hasSource: speech.hasSource, service: speech.dub, changed: speech.changed }))
  const dubLanguage = useControl('dub-language', { 'operation.running': speechRunning })
  const setupWanted = speech.diarize === 'missing' || speech.dub === 'missing'
  const captionsMissing = transcribe.captionsReady === false
  const pauseRow = {
    type: 'row' as const,
    label: 'Remove pauses',
    className: 'tx__tools-row',
    render: () => (
      <>
        <Button
          size="sm"
          data-cut-action="silence-pass"
          availability={passRunning ? passesAnswer : silenceAnswer}
          reasonPlace={passRunning ? 'tooltip' : 'inline'}
          busy={passBusy === 'silence'}
          tooltip="Remove pauses using the selected amount"
          onClick={props.onSilence}
        >
          {passWord(passBusy, 'silence', 'Cutting', 'Remove pauses')}
        </Button>
        <Select
          size="sm"
          fit="widest"
          data-cut-aggressiveness=""
          aria-label="Pause removal amount"
          options={AMOUNTS}
          value={aggr}
          onChange={(value) => props.onAggr(value)}
        />
      </>
    ),
  }
  const dubRow = {
    type: 'row' as const,
    label: 'Dub audio',
    className: 'tx__tools-row',
    render: () => (
      <>
        <Button
          size="sm"
          data-cut-action="dub"
          data-cut-transcript-dub=""
          availability={dubAnswer}
          reasonPlace="inline"
          busy={speechRunning}
          onClick={speech.actions.startDub}
        >
          {speechRunning ? 'Working' : 'Dub audio'}
        </Button>
        <Select
          size="sm"
          fit="widest"
          data-cut-transcript-dub-language=""
          aria-label="Dub target language"
          options={LANGUAGES}
          value={speech.actions.targetLang}
          availability={dubLanguage}
          onChange={(value) => speech.actions.setTargetLang(value)}
        />
      </>
    ),
  }
  return (
    <Menu
      open={props.open}
      onOpenChange={props.onOpenChange}
      label="Transcript tools"
      size="sm"
      align="end"
      data-cut-tools-menu=""
      trigger={
        <Button
          size="sm"
          data-cut-action="tools-menu"
          pressed={reelMode ? true : undefined}
          iconRight={<Icon name="chevronDown" size={14} />}
          tooltip="Transcript tools — speakers and dubbing, cleanup, captions, highlight reel mode"
        >
          {reelMode ? 'Tools · Highlight reel on' : 'Tools'}
        </Button>
      }
      items={[
        {
          label: transcribe.running ? 'Transcribing…' : transcribe.hasTranscript ? 'Transcribe again' : 'Transcribe clip',
          'data-cut-action': 'transcribe-again',
          availability: transcribeAnswer,
          title: 'Transcribe the selected clip',
          onSelect: () => { if (!transcribe.running) transcribe.onRun() },
        },
        captionsMissing && { label: 'Install captions', 'data-cut-action': 'setup-perception', onSelect: transcribe.onInstallCaptions },
        { type: 'separator' },
        {
          type: 'section',
          id: 'transcript-tools-passes',
          availability: passesAnswer,
          items: [
            {
              label: 'Highlight reel mode',
              checked: reelMode,
              keepOpen: true,
              'data-cut-action': 'reel-mode',
              availability: reelAnswer,
              title: 'Collect moments, then assemble a highlight',
              onSelect: props.onToggleReel,
            },
            pauseRow,
            { label: passWord(passBusy, 'fillers', 'Cutting…', 'Remove filler words'), 'data-cut-action': 'filler-pass', availability: fillerAnswer, title: 'Remove filler words such as um and uh', onSelect: props.onFillers },
            { label: passWord(passBusy, 'retakes', 'Cutting…', 'Remove retakes'), 'data-cut-action': 'retakes-pass', availability: retakeAnswer, title: 'Remove repeated line attempts while keeping the best take', onSelect: props.onRetakes },
            { label: passWord(passBusy, 'chapters', 'Segmenting…', 'Generate chapters'), 'data-cut-action': 'generate-chapters', availability: chaptersAnswer, title: 'Find topic changes, then navigate exact current video occurrences', onSelect: props.onChapters },
            { label: passWord(passBusy, 'captions', 'Generating…', 'Generate captions'), 'data-cut-action': 'generate-captions', availability: captionsAnswer, title: 'Build a caption track from the transcript', onSelect: props.onCaptions },
            { label: 'Animate captions', 'data-cut-action': 'open-kinetic', availability: kineticAnswer, title: 'Animate the captions so each line pops in and fades out with speech', onSelect: props.onKinetic },
          ],
        },
        { type: 'separator' },
        {
          type: 'row',
          label: 'Speakers and dubbing',
          className: 'tx__tools-section',
          render: () => <span className="tx__speech-tools-title" data-cut-transcript-speech-actions="">Speakers and dubbing</span>,
        },
        {
          type: 'section',
          id: 'transcript-tools-speech',
          availability: speechSection,
          items: [
            {
              label: speechRunning ? 'Working…' : 'Label speakers',
              'data-cut-action': 'diarize',
              ...diarizeAttribute,
              availability: diarizeAnswer,
              onSelect: () => { if (!speechRunning) speech.actions.startDiarize() },
            },
            dubRow,
          ],
        },
        speech.actions.state.message ? {
          type: 'row',
          label: 'Speech status',
          render: () => (
            <p
              className="tx__speech-status"
              data-cut-transcript-speech-status={speech.actions.state.phase}
              data-cut-transcript-speech-asset={speech.asset ?? ''}
            >
              {speech.actions.state.message}
            </p>
          ),
        } : null,
        setupWanted && { label: 'Open Services & integrations', 'data-cut-transcript-speech-setup': '', onSelect: speech.actions.openServiceSetup },
      ]}
    />
  )
}
