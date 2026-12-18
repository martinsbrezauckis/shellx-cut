// The feedback family on the sheet page (the test page that draws every shared component):
// every component, tone, form, size and state that a prop can force, each in a wide
// row, a narrow parent and with long words. The buttons are the controls family's Button.

import type { CSSProperties, ReactNode } from 'react'
import { greyAnswer } from '../../lib/availability/greyRules'
import type { GreyAnswer } from '../../lib/availability/types'
import { Icon } from '../../icons'
import { Spinner, type SheetFamily } from '../base'
import { Button } from '../controls'
import { EmptyState } from './EmptyState'
import { Loading, Skeleton, SkeletonRows } from './Loading'
import { Meter } from './Meter'
import { Notice } from './Notice'
import { JobRow, Progress } from './Progress'
import { ToastStackView } from './Toast'
import type { ToastItem, ToastSnapshot } from './toastQueue'

const noop = () => {}
const grey = (rule: string) => greyAnswer({ [rule]: true }) as GreyAnswer
// The steps are the controls family's Button, as a screen passes them.
const Step = ({ children }: { children: ReactNode }) => <Button size="sm">{children}</Button>
const Primary = ({ children }: { children: ReactNode }) => <Button variant="primary">{children}</Button>
const box = (width: number | string, extra: CSSProperties = {}): CSSProperties => ({ width, maxWidth: '100%', ...extra })
const frame: CSSProperties = { border: '1px dashed var(--hairline-2)', borderRadius: 'var(--radius-md)', display: 'flex', background: 'var(--surface)' }
const LONG = 'Interview_with_the_director_on_location_final_final_v7_revised_for_broadcast.mov'

const toastItems: ToastItem[] = [
  { id: 's1', key: 'a', tone: 'info', text: 'Select a clip on the timeline first.', sticky: false, durationMs: 6000, count: 3 },
  { id: 's2', key: 'b', tone: 'warning', title: 'Project list rebuilt', text: 'The list was repaired from the folders on disk. Check your projects.', sticky: true, durationMs: 6000, count: 1 },
  { id: 's3', key: 'c', tone: 'error', text: 'The export folder is full. Free space on that drive, then try again.', action: { label: 'Open setup', onClick: noop }, sticky: true, durationMs: 6000, count: 1 },
]
const snapshot = (visible: ToastItem[], pending = 0): ToastSnapshot => ({ visible, pending })

export const sheet: SheetFamily = {
  family: 'feedback',
  examples: [
    {
      id: 'feedback/notice-tones', title: 'Notice, every tone: neutral, info, success, warning, error, running, live (title, words, step, dismiss)',
      wide: true,
      render: () => (
        <div className="ds-sheet__col">
          <Notice tone="neutral" title="Saved to the Library" actions={<Step>Show</Step>} onDismiss={noop}>The clip is in the Library and not in this project.</Notice>
          <Notice tone="info" title="Proxy files" actions={<Step>Open Settings</Step>} onDismiss={noop}>Cut makes smaller copies while you edit. Your originals are never changed.</Notice>
          <Notice tone="success" title="Export finished" actions={<Step>Show in folder</Step>} onDismiss={noop}>The video is on your desktop.</Notice>
          <Notice tone="warning" title="Two clips are offline" actions={<Step>Relink</Step>} onDismiss={noop}>Export is not blocked, but those clips will be black.</Notice>
          <Notice tone="error" title="The export stopped" actions={<><Step>Try again</Step><Step>Choose another folder</Step></>} onDismiss={noop}>The folder is full. Free space on that drive, then try again.</Notice>
          <Notice tone="running" title="Preparing the proxy" actions={<Step>Cancel</Step>}>This takes about a minute. You can keep working.</Notice>
          <Notice tone="live" title="Recording" actions={<Step>Stop</Step>}>00:12:41</Notice>
        </div>
      ),
    },
    {
      id: 'feedback/notice-forms', title: 'Notice, forms: compact (one row), banner (full width), panel (stacked, in a 240 px rail)',
      wide: true,
      render: () => (
        <div className="ds-sheet__row">
          <div className="ds-sheet__col" style={box(420)}>
            <Notice tone="warning" form="compact" actions={<Step>Fix</Step>}>This project size is odd.</Notice>
            <Notice tone="info" form="banner" title="Update ready" actions={<Step>Restart</Step>} onDismiss={noop}>Version 0.6.200 is installed when you restart.</Notice>
          </div>
          <div style={box(240)}>
            <Notice tone="error" form="panel" title="The track is locked" actions={<><Step>Unlock track</Step></>}>Unlock the track to change this clip.</Notice>
          </div>
        </div>
      ),
    },
    {
      id: 'feedback/notice-drop', title: 'Passive file drop and import progress',
      render: () => (
        <div className="ds-sheet__col" style={{ alignItems: 'center', pointerEvents: 'none' }}>
          <div role="status"><Notice tone="neutral" form="compact" live="off" title="Drop media to start a project" icon={<Icon name="import" size={18} tone="asset" />} /></div>
          <div role="status"><Notice tone="neutral" form="compact" live="off" title="Drop media to import" icon={<Icon name="import" size={18} tone="asset" />} /></div>
          <div role="status"><Notice tone="neutral" form="compact" live="off" title="Importing media · 1 of 2" icon={<Spinner />} /></div>
        </div>
      ),
    },
    {
      id: 'feedback/notice-narrow', title: 'Notice, narrow parent (160 px) with a long unbroken word, and with no title',
      render: () => (
        <div className="ds-sheet__row">
          <div className="ds-sheet__narrow"><Notice tone="error" title="Import failed" actions={<Step>Retry</Step>} onDismiss={noop}>{LONG} could not be read. Choose a readable copy.</Notice></div>
          <div className="ds-sheet__narrow"><Notice tone="info">Only the words.</Notice></div>
        </div>
      ),
    },
    {
      id: 'feedback/notice-neutral-note', title: 'Neutral note for the top bar: one line, shrinks, the whole text in its title (shown at 380, 240 and 120 px)',
      wide: true,
      render: () => (
        <div className="ds-sheet__col">
          {[380, 240, 120].map((width) => (
            <div key={width} style={{ ...frame, ...box(width), padding: 'var(--space-1)' }}>
              <Notice tone="neutral" form="compact" truncate>Project size changed to 1920 by 1080</Notice>
            </div>
          ))}
        </div>
      ),
    },
    {
      id: 'feedback/toast', title: 'Toast stack (newest at the bottom): a counted hint, a warning that stays, an error with a step; and one waiting',
      wide: true,
      render: () => (
        <div className="ds-sheet__col" style={box(440)}>
          <ToastStackView snapshot={snapshot(toastItems, 2)} onDismiss={noop} />
        </div>
      ),
    },
    {
      id: 'feedback/toast-narrow', title: 'Toast in a narrow parent with a long word',
      render: () => (
        <div className="ds-sheet__narrow">
          <ToastStackView snapshot={snapshot([{ id: 'n1', key: 'n', tone: 'success', text: `${LONG} was saved.`, sticky: false, durationMs: 6000, count: 1 }])} onDismiss={noop} />
        </div>
      ),
    },
    {
      id: 'feedback/progress', title: 'Progress: determinate sm, md, lg; running, done, failed, queued, info',
      render: () => (
        <div className="ds-sheet__col" style={box(360)}>
          <Progress size="sm" value={30} label="Small" phase="In a row" />
          <Progress value={42} label="Exporting" phase="Encoding audio" />
          <Progress size="lg" value={68} label="Large" phase="In a dialog" />
          <Progress tone="done" value={100} label="Export" phase="Finished" />
          <Progress tone="failed" value={55} label="Export" phase="Stopped: folder is full" />
          <Progress tone="queued" value={0} label="Proxy" phase="Waiting" />
          <Progress tone="info" value={20} label="Download" phase="Fetching the model" />
        </div>
      ),
    },
    {
      id: 'feedback/progress-unknown', title: 'Progress: unknown length (words always), with Cancel, Cancel grayed with its reason, and bar only',
      render: () => (
        <div className="ds-sheet__col" style={box(360)}>
          <Progress label="Preparing the proxy" />
          <Progress label="Transcribing" phase="Listening to the first minute" onCancel={noop} />
          <Progress value={90} label="Exporting" phase="Finishing" onCancel={noop} cancelAvailability={grey('history.nothing-to-undo')} />
          <Progress bare size="sm" value={50} label="Quiet bar" />
        </div>
      ),
    },
    {
      id: 'feedback/progress-narrow', title: 'Progress in a narrow parent (160 px): the words shorten, nothing leaves the row',
      render: () => (
        <div className="ds-sheet__narrow"><Progress value={42} label="Exporting the final timeline" phase="Encoding audio" onCancel={noop} /><Progress wrapLabel value={20} label="Downloading the installer to /a/very-long-model-path-without-spaces" /></div>
      ),
    },
    {
      id: 'feedback/jobrow', title: 'Job row: running, queued, done, failed, unknown length, and a long name in a narrow parent',
      wide: true,
      render: () => (
        <div className="ds-sheet__row">
          <div className="ds-sheet__col" style={box(380)}>
            <JobRow title="Interview.mov" phase="Encoding audio" value={42} onCancel={noop} />
            <JobRow title="Beach.mov" phase="Waiting for the first job" tone="queued" value={0} />
            <JobRow title="Titles.mov" phase="Finished" tone="done" value={100} />
            <JobRow title="Drone.mov" phase="The folder is full" tone="failed" value={64} />
            <JobRow title="Podcast.wav" phase="Measuring loudness" />
          </div>
          <div className="ds-sheet__narrow"><JobRow title={LONG} phase="Encoding audio" value={42} onCancel={noop} /></div>
        </div>
      ),
    },
    {
      id: 'feedback/meter', title: 'Meter: vertical with scale and readout, slim strip, clipped (word and outline), silent, horizontal',
      wide: true,
      render: () => (
        <div className="ds-sheet__row">
          <Meter label="Master output level" level={-18.4} peak={-7} scale readout />
          <Meter label="Strip A1" size="sm" level={-9} peak={-4} />
          <Meter label="Strip A2, clipped" size="sm" level={-1} peak={0} clipped />
          <Meter label="Master, clipped" level={-0.5} peak={0} scale readout clipped />
          <Meter label="Strip A3, silent" size="sm" level={-Infinity} />
          <div style={box(240)}><Meter orientation="horizontal" label="Microphone" level={-20} peak={-10} scale readout /></div>
          <div style={box(160)}><Meter orientation="horizontal" size="sm" label="System audio" level={-5} peak={-3} clipped /></div>
        </div>
      ),
    },
    {
      id: 'feedback/empty-panel', title: 'Empty state, panel form: no content (with a starting action), no selection, offline, error with Retry',
      wide: true,
      render: () => (
        <div className="ds-sheet__row">
          <div style={{ ...frame, ...box(300, { height: 240 }) }}><EmptyState title="No media yet" text="Import media to begin." action={<Primary>Import media</Primary>} secondaryAction={<Step>Learn more</Step>} /></div>
          <div style={{ ...frame, ...box(300, { height: 240 }) }}><EmptyState variant="no-selection" title="Nothing selected" text="Select a clip on the timeline first." detail="The project facts stay here." /></div>
          <div style={{ ...frame, ...box(300, { height: 240 }) }}><EmptyState variant="offline" title="The media is offline" text="Reconnect the drive, then relink the clips." action={<Step>Relink</Step>} /></div>
          <div style={{ ...frame, ...box(300, { height: 240 }) }}><EmptyState variant="error" title="The Library did not load" text="Check the folder and try again." action={<Step>Retry</Step>} /></div>
        </div>
      ),
    },
    {
      id: 'feedback/empty-rule', title: 'Empty state, the sentence from a rule (group, with its attributes), and a long text in a short box (starts at the top, scrolls)',
      render: () => (
        <div className="ds-sheet__row">
          <div style={{ ...frame, ...box(300, { height: 160 }) }}><EmptyState variant="no-selection" answer={grey('selection.no-clip')} group="inspector-clip-tools" /></div>
          <div style={{ ...frame, ...box(300, { height: 96 }) }}><EmptyState title="Library is empty" text={`Drop files here or choose Add files. ${LONG} is an example of a very long name.`} detail="Supported: video, audio and pictures." action={<Primary>Add files</Primary>} /></div>
        </div>
      ),
    },
    {
      id: 'feedback/empty-rail', title: 'Empty state, rail form (240 px and 160 px): the action stretches; and backed over drawn lines',
      render: () => (
        <div className="ds-sheet__row">
          <div style={{ ...frame, ...box(240, { height: 220 }) }}><EmptyState form="rail" variant="no-content" title="No comments" text="Select a clip, then add a comment." action={<Step>Add comment</Step>} /></div>
          <div style={{ ...frame, ...box(160, { height: 220 }) }}><EmptyState form="rail" variant="no-selection" title="Nothing selected" text="Select a clip on the timeline first." /></div>
        </div>
      ),
    },
    {
      id: 'feedback/empty-lane', title: 'Empty state, lane form: one row (40 px high) with its action, a long sentence, a narrow lane, with no action',
      wide: true,
      render: () => (
        <div className="ds-sheet__col">
          <div style={{ ...frame, ...box(560, { height: 40 }) }}><EmptyState form="lane" text="No media on the timeline. Import media to begin." action={<Primary>Import media</Primary>} /></div>
          <div style={{ ...frame, ...box(300, { height: 40 }) }}><EmptyState form="lane" text="No media on the timeline yet. Import media to begin, or drop files here from your computer." action={<Step>Import</Step>} /></div>
          <div style={{ ...frame, ...box(200, { height: 40 }) }}><EmptyState form="lane" variant="no-selection" text="Select a clip on the timeline first." /></div>
          <div style={{ position: 'relative', ...box(420, { height: 96 }), ...frame, flexDirection: 'column', justifyContent: 'space-between' }}>
            <div style={{ borderBottom: '1px solid var(--hairline-2)', height: 40 }} />
            <div style={{ height: 40 }}><EmptyState form="lane" backed text="Import media to begin." action={<Primary>Import media</Primary>} /></div>
          </div>
        </div>
      ),
    },
    {
      id: 'feedback/loading', title: 'Loading (spinner and words, then the words after 5 seconds) and skeleton rows at their final heights',
      wide: true,
      render: () => (
        <div className="ds-sheet__row">
          <div style={box(260)}><Loading label="Opening the project" slowLabel="Still opening the project" slow={false} /><Loading size="sm" label="Loading" /><Loading size="lg" label="Opening the project" slowLabel="Still opening the project" slow /></div>
          <div style={box(260)}><SkeletonRows count={3} size="md" /></div>
          <div style={box(260)}><SkeletonRows count={3} size="xs" /></div>
          <div style={box(260)} className="ds-sheet__col"><Skeleton width="60%" /><Skeleton /><Skeleton shape="circle" /></div>
        </div>
      ),
    },
    {
      id: 'feedback/skeleton-rows-sizes', title: 'Skeleton rows at the two other heights: sm 28 and lg 40',
      render: () => (
        <div className="ds-sheet__row">
          <div style={box(260)}><SkeletonRows count={3} size="sm" /></div>
          <div style={box(260)}><SkeletonRows count={3} size="lg" /></div>
        </div>
      ),
    },
  ],
}
