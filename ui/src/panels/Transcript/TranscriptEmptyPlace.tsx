// What the Transcript pane shows while no file has words: ONE sentence and the starting
// action (GREYING.md section 4), never the header or a wall of grey controls.
//   no project   Open or create a project first.        [Open Projects]
//   no media     Import media to begin.                 [Import media]  (browser: needs the desktop app)
//   checking     Checking what is installed.
//   captions     Captions are not installed.            [Install captions]
//   transcribing Transcribing. Words appear here as they are found.
//   no words     No words yet.                          [Transcribe]

import { Availability, AvailabilityGroup, useControl } from '../../lib/availability'
import { OPEN_SURFACE_EVENT } from '../../ds/base'
import { Button } from '../../ds/controls'
import { EmptyState, Loading } from '../../ds/feedback'
import TranscriptSetupCard from './TranscriptSetupCard'
import { transcribeConditions, type TranscriptPlace } from './transcriptAvailability'

type CardProps = Parameters<typeof TranscriptSetupCard>[0]

export interface TranscriptEmptyPlaceProps {
  place: Exclude<TranscriptPlace, 'words'>
  card: CardProps
  onImport: () => void
  transcribe: { hasTarget: boolean; captionsReady: boolean | null; changed?: boolean; running: boolean; onRun: () => void }
}

const openProjects = () => document.dispatchEvent(new CustomEvent(OPEN_SURFACE_EVENT, { detail: { id: 'projects' } }))

export default function TranscriptEmptyPlace({ place, card, onImport, transcribe }: TranscriptEmptyPlaceProps) {
  // Only the "no words yet" place draws this button; the hook still runs for every place, but its
  // entry is held only while greyed, and a greyed Transcribe is exactly what the agent should see there.
  const transcribeAnswer = useControl('transcript-transcribe-empty', place === 'no-words' ? transcribeConditions(transcribe) : {})
  if (place === 'no-project') {
    return (
      <AvailabilityGroup
        id="transcript-no-project"
        blocked="replace"
        conditions={{ 'project.none': true }}
        renderEmpty={(answer, line) => (
          <EmptyState
            form="rail"
            answer={answer}
            group={line.group}
            id={line.id}
            action={<Button variant="secondary" data-cut-action="transcript-open-projects" onClick={openProjects}>Open Projects</Button>}
          />
        )}
      />
    )
  }
  if (place === 'no-media') {
    return (
      <Availability
        rule="shell.desktop"
        replacement={<EmptyState form="rail" text="Importing files needs the desktop app." data-cut-import-desktop-note />}
      >
        <AvailabilityGroup
          id="transcript-no-media"
          blocked="replace"
          conditions={{ 'project.no-media': true }}
          renderEmpty={(answer, line) => (
            <EmptyState
              form="rail"
              answer={answer}
              group={line.group}
              id={line.id}
              action={<Button variant="secondary" data-cut-action="import-cta" data-cut-import-cta onClick={onImport}>Import media</Button>}
            />
          )}
        />
      </Availability>
    )
  }
  if (place === 'checking') {
    return <Loading label="Checking what is installed." data-cut-transcript-checking />
  }
  if (place === 'install') return <TranscriptSetupCard {...card} />
  if (place === 'transcribing') {
    return <Loading label="Transcribing. Words appear here as they are found." data-cut-transcribe-pending />
  }
  return (
    <EmptyState
      form="rail"
      text="No words yet."
      data-cut-transcript-none
      action={
        <Button
          variant="cut"
          data-cut-action="transcript-transcribe-empty"
          availability={transcribeAnswer}
          reasonPlace="inline"
          busy={transcribe.running}
          onClick={transcribe.onRun}
        >
          Transcribe
        </Button>
      }
    />
  )
}
