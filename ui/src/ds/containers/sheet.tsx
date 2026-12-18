// The containers family on the sheet page (the test page that draws every shared component): every component in its variants,
// sizes and states, with the awkward cases the owner's condition names: a long label, a narrow parent, a body that gives
// way to its sentence at the same height. The words here are the sheet's own demo words; no component carries them.
// The page draws each example on the page theme and again in the dark media scope.

import { Folder, FolderOpen, Library as LibraryIcon, MoreHorizontal, RotateCcw, Star, Trash2 } from 'lucide-react'
import { useEffect, useState, type CSSProperties, type ReactNode } from 'react'
import { greyAnswer } from '../../lib/availability/greyRules'
import type { GreyAnswer } from '../../lib/availability/types'
import { AvailabilityGroup, useControl } from '../../lib/availability/Greying'
import { ReasonLine, type SheetFamily } from '../base'
import { Badge, Button, Checkbox, IconButton, Switch } from '../controls'
import { EmptyState, Notice, SkeletonRows } from '../feedback'
import { Card } from './Card'
import { DescriptionList, FactList } from './DescriptionList'
import { Disclosure } from './Disclosure'
import { List, Row } from './List'
import { MediaPlayer } from './MediaPlayer'
import { Pagination } from './Pagination'
import { Panel } from './Panel'
import { Divider, Resizer } from './Resizer'
import { ScrollArea } from './ScrollArea'
import { Table, type TableColumn } from './Table'
import { Thumb } from './Thumb'
import { Tree, type TreeItemData } from './Tree'

const grey = (rule: string) => greyAnswer({ [rule]: true }) as GreyAnswer
const noop = () => {}
const LONG = 'A very long clip name that goes on and on and does not fit its row at all, interview-final-cut-v12-with-music.mov'
const PATH = '/Users/someone/Projects/Documentary/Interviews/2026-11-25/camera-a/interview-final-cut-v12-with-music.mov'
// Layout of the examples only (the sheet page owns ds-sheet__row, __col and __narrow; the rest is drawn here, tokens only).
const frame: CSSProperties = { width: 'calc(var(--space-7) * 7)', height: 'calc(var(--space-7) * 7)', display: 'flex', flexDirection: 'column', minWidth: 0 }
const strip: CSSProperties = { display: 'flex', gap: 'var(--space-2)', padding: 'var(--space-2) var(--space-3)' }
const text: CSSProperties = { margin: 0, font: 'var(--type-control)', color: 'var(--ink-2)', overflowWrap: 'anywhere' }
const split: CSSProperties = { display: 'flex', alignItems: 'center', gap: 'var(--space-3)', height: 'var(--space-7)', font: 'var(--type-caption)', color: 'var(--ink-2)' }
const splitTall: CSSProperties = { ...split, alignItems: 'stretch', height: 'calc(var(--space-7) * 2)', paddingInline: 'var(--space-3)' }
const stackV: CSSProperties = { display: 'flex', flexDirection: 'column', gap: 'var(--space-3)', height: 'calc(var(--space-7) * 3)', font: 'var(--type-caption)', color: 'var(--ink-2)', width: 'calc(var(--space-7) * 4)' }
const scroller: CSSProperties = { width: 'calc(var(--space-7) * 4)', height: 'calc(var(--space-7) * 2)', border: '1px solid var(--hairline-2)', padding: 'var(--space-2)' }
// Header, row and footer controls are the controls family's, as a screen passes them.
const small = (icon: ReactNode, label = 'More') => <IconButton size="xs" label={label} icon={icon} />
const count = (n: string) => <Button variant="quiet" size="sm">{n}</Button>

function Rows({ navigation = false }: { navigation?: boolean }) {
  return (
    <List label="Sheet rows" selection="none">
      <Row primary="Interview A" secondary="Opened 2 hours ago" meta="12 clips" onActivate={noop} actions={small(<Trash2 className="ds-icon ds-icon--sm" aria-hidden />, 'Delete Interview A')} />
      {navigation
        ? <li><Row as="div" role="button" primary="Export menu" secondary="Top bar" selected aria-current="page" onActivate={noop} /></li>
        : <Row primary="Interview B (chosen)" secondary="Opened yesterday" meta="4 clips" selected onActivate={noop} />}
      <Row primary="Interview C (failed to load)" secondary="Opened last week" invalid errorText="The project file is damaged." onActivate={noop} />
      <Row primary="Interview E (only its own action grayed: the row is enabled, its button works)" secondary="Opened last year" primaryAvailability={grey('project.none')} reasonPlace="inline" onActivate={noop} actions={small(<Trash2 className="ds-icon ds-icon--sm" aria-hidden />, 'Delete Interview E')} />
      <Row primary="Interview D (grayed, reason inline)" secondary="Opened last month" availability={grey('project.none')} reasonPlace="inline" onActivate={noop} />
      <Row primary="Interview E (busy)" secondary="Opening" busy onActivate={noop} />
      <Row primary={LONG} secondary={PATH} meta="1:42:07" onActivate={noop} />
    </List>
  )
}

function Choosable() {
  const [chosen, setChosen] = useState<ReadonlySet<string>>(new Set(['b']))
  const ids = ['a', 'b', 'c', 'd']
  return (
    <List label="Sheet choices" selection="multiple" density="dense">
      {ids.map((id) => (
        <Row key={id} rowKey={id} selected={chosen.has(id)} primary={`Asset ${id.toUpperCase()}`} secondary="video, 0:12" meta="1920x1080"
          leading={<Thumb size="sm" kind="video" duration="0:12" />}
          onChoose={() => setChosen((prev) => { const next = new Set(prev); if (next.has(id)) next.delete(id); else next.add(id); return next })} />
      ))}
    </List>
  )
}

/** Controls that join their group's answer (what a screen's controls do inside an AvailabilityGroup). */
function GroupControls() {
  const burn = useControl('sheet-burn', {})
  const render = useControl('sheet-render', {})
  return <><Checkbox label="Burn captions" availability={burn} reasonPlace="tooltip" /><Button availability={render}>Render</Button></>
}

/** A list whose rows carry their own controls (a checkbox, a button): rows are a group, not options. */
function CheckableRows() {
  const [checked, setChecked] = useState<ReadonlySet<string>>(new Set(['b']))
  const toggle = (id: string) => setChecked((prev) => { const next = new Set(prev); if (next.has(id)) next.delete(id); else next.add(id); return next })
  return (
    <List label="Sheet checkable rows" selection="none">
      {['a', 'b', 'c'].map((id) => (
        <Row key={id} rowKey={id} role="group" selected={checked.has(id)} primary={`Clip ${id.toUpperCase()}`} secondary="video, 0:12" meta="1920x1080"
          leading={<Checkbox aria-label={`Choose Clip ${id.toUpperCase()}`} checked={checked.has(id)} onChange={() => toggle(id)} />}
          actions={small(<Trash2 className="ds-icon ds-icon--sm" aria-hidden />, `Delete Clip ${id.toUpperCase()}`)} />
      ))}
    </List>
  )
}

const columns: TableColumn<{ id: string; name: string; size: number; where: string }>[] = [
  { key: 'name', header: 'Name', sortable: true },
  { key: 'size', header: 'Size (MB)', numeric: true, sortable: true },
  { key: 'where', header: 'Where', mono: true },
]
const rowsData = [
  { id: '1', name: 'Interview A', size: 412.5, where: '/media/a.mov' },
  { id: '2', name: LONG, size: 9.04, where: PATH },
  { id: '3', name: 'Interview C', size: 1203, where: '/media/c.mov' },
]

const treeItems: TreeItemData[] = [
  { id: 'all', label: 'All media', icon: <LibraryIcon className="ds-icon ds-icon--sm" aria-hidden />, count: 128 },
  {
    id: 'folders', label: 'Folders', icon: <FolderOpen className="ds-icon ds-icon--sm" aria-hidden />, children: [
      { id: 'f1', label: 'Interviews', icon: <Folder className="ds-icon ds-icon--sm" aria-hidden />, count: 12 },
      { id: 'f2', label: 'B-roll, a folder with a name that is much too long for its place', icon: <Folder className="ds-icon ds-icon--sm" aria-hidden />, count: 87, busy: true },
      { id: 'f3', label: 'Music (grayed)', icon: <Folder className="ds-icon ds-icon--sm" aria-hidden />, count: 3, availability: grey('project.none') },
    ],
  },
  { id: 'fav', label: 'Favorites', icon: <Star className="ds-icon ds-icon--sm" aria-hidden />, count: 9 },
]

function TreeDemo() {
  const [selected, setSelected] = useState<string | null>('f1')
  return <Tree label="Sheet tree" items={treeItems} selected={selected} onSelect={(id) => setSelected(id)} defaultExpanded={['folders']} />
}

function DisclosureDemo() {
  const [open, setOpen] = useState(true)
  return (
    <div className="ds-sheet__col">
      <Disclosure title="Transform" summary="Applied" summaryTone="active" open={open} onOpenChange={setOpen}
        actions={<>
          <Switch aria-label="Bypass Transform" checked onChange={noop} />
          <IconButton size="xs" label="Reset Transform" icon={<RotateCcw className="ds-icon ds-icon--sm" aria-hidden />} />
        </>}>
        <p style={text}>Scale, position and rotation of the clip.</p>
        <p style={text}>A second line of the body.</p>
      </Disclosure>
      <Disclosure title="Speed" summary="Bypassed" bypassed defaultOpen><p style={text}>Dimmed by color, still readable.</p></Disclosure>
      <Disclosure title="Cropping" summary="Not used"><p style={text}>Closed: this body is not drawn.</p></Disclosure>
      <Disclosure title="Color (grayed, reason inline)" availability={grey('selection.no-clip')} reasonPlace="inline"><p style={text}>Not shown.</p></Disclosure>
      <Disclosure variant="details" title="Advanced details" defaultOpen><DescriptionList items={[{ label: 'Codec', value: 'H.264' }, { label: 'Path', value: PATH, mono: true, onCopy: noop }]} /></Disclosure>
    </div>
  )
}

/** Draws the right-hand panel with its controls first and swaps it to the sentence right after mounting, so the picture shows
 * the kept height (a box that never drew its controls has nothing to keep). */
function SwapDemo() {
  const [replaced, setReplaced] = useState(false)
  useEffect(() => { setReplaced(true) }, [])
  return (
    <div className="ds-sheet__row">
      <div style={frame}>
        <Panel title="Clip tools" variant="framed" style={{ flex: '1 1 auto' }} toolbar={<div style={strip}><Button size="sm">Split</Button><Button size="sm">Trim</Button></div>}>
          <Disclosure title="Transform" defaultOpen><p style={text}>Scale 100%</p><p style={text}>Position 0, 0</p><p style={text}>Rotation 0</p></Disclosure>
        </Panel>
      </div>
      <div style={frame}>
        <Panel title="Clip tools" variant="framed" style={{ flex: '1 1 auto' }}
          toolbar={<div style={strip}><Button size="sm">Split</Button><Button size="sm">Trim</Button></div>}
          toolbarReplacement={replaced ? <ReasonLine answer={grey('selection.no-clip')} /> : undefined}
          replacement={replaced ? <ReasonLine answer={grey('selection.no-clip')} /> : undefined}>
          <Disclosure title="Transform" defaultOpen><p style={text}>never drawn</p></Disclosure>
        </Panel>
      </div>
    </div>
  )
}

export const sheet: SheetFamily = {
  family: 'containers',
  examples: [
    {
      id: 'containers/panel', title: 'Panel: framed with header actions, toolbar and footer; flush rail',
      render: () => (
        <div className="ds-sheet__row">
          <div style={frame}>
            <Panel title="Projects" actions={<>{count('3')}{small(<MoreHorizontal className="ds-icon ds-icon--sm" aria-hidden />)}</>}
              toolbar={<div style={strip}><Button size="sm">Search</Button></div>}
              footer={<Button variant="primary" block>Create project</Button>}>
              <Rows />
            </Panel>
          </div>
          <div style={frame}>
            <Panel variant="flush" title="Review, a title that is much longer than the panel is wide" actions={small(<MoreHorizontal className="ds-icon ds-icon--sm" aria-hidden />)}>
              <p style={text}>The body owns the scroll.</p>
            </Panel>
          </div>
        </div>
      ),
      wide: true,
    },
    {
      id: 'containers/panel-swap', title: 'Panel: the body and the toolbar give way to their sentence at the same height (left: controls, right: sentence)',
      render: () => <SwapDemo />,
      wide: true,
    },
    {
      id: 'containers/group-line-end', title: 'A group grayed by one reason, its line at the END (linePlace="end"): the form keeps its rows, the line appears below them',
      render: () => (
        <div className="ds-sheet__row">
          {(['start', 'end'] as const).map((place) => (
            <div key={place} style={frame}>
              <AvailabilityGroup id={`sheet-form-${place}`} conditions={{ 'project.none': true }} blocked="grey" linePlace={place}>
                <Panel title={`Line at the ${place}`}><GroupControls /></Panel>
              </AvailabilityGroup>
            </div>
          ))}
        </div>
      ),
      wide: true,
    },
    {
      id: 'containers/panel-replacement', title: 'Panel replacement: the body gives way to an Empty state with its starting action, to Skeleton rows, or to an error Notice with Retry',
      render: () => (
        <div className="ds-sheet__row">
          <div style={frame}>
            <Panel title="Library" replacement={<EmptyState form="rail" variant="no-content" title="No media yet" text="Import media to begin." action={<Button variant="primary" block>Import media</Button>} />}>
              <Rows />
            </Panel>
          </div>
          <div style={frame}>
            <Panel title="Library" busy replacement={<SkeletonRows count={5} />}><Rows /></Panel>
          </div>
          <div style={frame}>
            <Panel title="Library" replacement={<Notice tone="error" form="panel" title="The Library did not load" actions={<Button size="sm">Retry</Button>}>Check the folder, then try again.</Notice>}>
              <Rows />
            </Panel>
          </div>
        </div>
      ),
      wide: true,
    },
    {
      id: 'containers/card-standard', title: 'Card: standard, status (color and word), technical with details',
      render: () => (
        <div className="ds-sheet__col">
          <Card title="Install captions" badge="Optional" footer={<><Button size="sm">Details</Button><Button size="sm" variant="primary">Install</Button></>}>Adds transcripts and captions to your clips.</Card>
          <Card variant="status" status="ok" statusLabel="Ready" title="Video tools">Version 7.1 found.</Card>
          <Card variant="status" status="running" statusLabel="Working" title="Proxy files">Building 3 of 12.</Card>
          <Card variant="status" status="review" statusLabel="Changed" title="Source file changed on disk">Relink or use the new file before preview or export.</Card>
          <Card variant="status" status="error" statusLabel="Failed" title="Export">The disk is full.</Card>
          <Card variant="technical" title="Hardware acceleration" details={<DescriptionList items={[{ label: 'Encoder', value: 'h264_nvenc', mono: true }]} />}>Faster exports.</Card>
        </div>
      ),
    },
    {
      id: 'containers/record-readiness', title: 'Recording readiness and technical checks',
      render: () => (
        <div className="ds-sheet__col">
          {([
            ['pending', 'review', 'Screen capture not checked yet', 'neutral', 'Not checked'],
            ['permission', 'error', 'Screen recording permission needed', 'error', 'Unavailable'],
            ['blocked', 'error', 'Capture setup needs attention', 'review', 'Needs attention'],
            ['ready', 'ok', 'Capture checks passed', 'success', 'OK'],
          ] as const).map(([state, status, label, badge, word]) => (
            <Card key={state} data-sheet={state} variant="status" status={status}>
              <div className="ds-sheet__row">
                <strong role="status">{label}</strong>
                {state === 'permission' && <Button size="sm">Open privacy settings</Button>}
                {(state === 'pending' || state === 'permission') && <Button size="sm">{state === 'pending' ? 'Check now' : 'Check again'}</Button>}
                <Disclosure variant="details" title="2 technical checks" defaultOpen={state === 'blocked'}>
                  <Card>
                    <FactList items={[
                      { label: 'Screen capture', value: <Badge status={badge}>{word}</Badge> },
                      { label: 'Media tools', value: <Badge status="success">OK</Badge> },
                    ]} />
                  </Card>
                </Disclosure>
              </div>
            </Card>
          ))}
        </div>
      ),
    },
    {
      id: 'containers/record-result', title: 'Recording outcome and saved files',
      render: () => (
        <div className="ds-sheet__col">
          {([
            ['processing', 'running', 'Finishing your recording', 'Saving the recording.'],
            ['saved', 'success', 'Editable clip added to current project', 'The original MP4 is saved.'],
            ['partial', 'warning', 'Recording needs attention', 'The clip could not be added.'],
            ['recovery', 'warning', 'Stop needs attention', 'Check capture status before trying again.'],
          ] as const).map(([outcome, tone, title, detail]) => (
            <div className="ds-sheet__col" key={outcome} data-sheet={outcome} role="status" aria-busy={outcome === 'processing'}>
              <Notice tone={tone} live="off"><strong role="heading" aria-level={2}>{title}</strong><br />{detail}</Notice>
              <Card title="Recorded video · about 0:16" badge={<Badge>Video · 1920 × 1080</Badge>}>
                <FactList aria-label="Recording result" items={[
                  { label: 'Raw MP4', value: outcome === 'saved' || outcome === 'partial' ? 'saved in the default export folder' : 'not confirmed saved' },
                  { label: 'Current project', value: outcome === 'saved' ? 'polished editable clip added' : 'clip not confirmed' },
                ]} />
              </Card>
              {outcome === 'recovery' && <Button>Check capture status</Button>}
            </div>
          ))}
        </div>
      ),
    },
    {
      id: 'containers/card-selectable', title: 'Card: selectable (pressed and not), action, grayed with its reason, busy; long text in a narrow parent',
      render: () => (
        <div className="ds-sheet__col">
          <Card variant="selectable" selected title="Interview">Pressed: aria-pressed, a thicker line.</Card>
          <Card variant="selectable" title="Documentary">Not pressed.</Card>
          <Card variant="action" title="Open the manual" onPress={noop}>One button.</Card>
          <Card variant="action" title="Generate" availability={grey('project.none')} reasonPlace="inline" onPress={noop}>Grayed.</Card>
          <Card variant="action" title="Rendering" busy onPress={noop}>Busy.</Card>
          <div className="ds-sheet__narrow"><Card title={LONG} badge="New">{PATH}</Card></div>
        </div>
      ),
    },
    {
      id: 'containers/list-row', title: 'List and row: plain, chosen, error, grayed with reason, busy, long text (default size)',
      render: () => <Rows />,
    },
    {
      id: 'containers/row-actions', title: 'Row actions: always drawn (the default, first row) and actionsShown="hover" for a dense list whose actions are also in a menu (hidden until hover or focus inside)',
      render: () => (
        <List label="Row actions" selection="none">
          <Row primary="Actions always visible (default)" secondary="A first-time user, a touch screen and a keyboard see them" onActivate={noop} actions={<>{small(<Trash2 className="ds-icon ds-icon--sm" aria-hidden />, 'Delete A')}{small(<MoreHorizontal className="ds-icon ds-icon--sm" aria-hidden />, 'More for A')}</>} />
          <Row primary="Actions on hover" secondary="Shown on hover, on focus inside and on the chosen row" actionsShown="hover" onActivate={noop} actions={<>{small(<Trash2 className="ds-icon ds-icon--sm" aria-hidden />, 'Delete B')}{small(<MoreHorizontal className="ds-icon ds-icon--sm" aria-hidden />, 'More for B')}</>} />
        </List>
      ),
    },
    {
      id: 'containers/list-choosable', title: 'List: a choosable list (listbox, multiple), dense, with thumbnails',
      render: () => <Choosable />,
    },
    {
      id: 'containers/list-checkable', title: 'List: rows with their own controls (a Checkbox in leading, a button in actions) are a group, not options',
      render: () => <CheckableRows />,
    },
    {
      id: 'containers/list-narrow', title: 'List in a narrow parent: current Manual page, long name and path',
      render: () => <div className="ds-sheet__narrow"><Rows navigation /></div>,
    },
    {
      id: 'containers/table', title: 'Table: sortable columns, numeric column, chosen row, long cell, empty',
      render: () => (
        <div className="ds-sheet__col">
          <Table label="Sheet table" columns={columns} rows={rowsData} rowKey={(r) => r.id} sort={{ key: 'name', direction: 'ascending' }} onSort={noop} selectedKeys={new Set(['3'])} onRowActivate={noop} rowAvailability={(r) => (r.id === '3' ? grey('project.none') : undefined)} />
          <Table label="Empty sheet table" columns={columns} rows={[]} rowKey={(r) => r.id} empty={<EmptyState form="rail" variant="no-content" text="No files match. Clear the filter to see all of them." action={<Button size="sm">Clear filter</Button>} />} />
        </div>
      ),
    },
    {
      id: 'containers/dl', title: 'Key / value list: plain, mono value with copy, long path, narrow parent',
      render: () => (
        <div className="ds-sheet__row">
          <DescriptionList items={[{ label: 'Codec', value: 'H.264 High' }, { label: 'Frame rate', value: '29.97' }, { label: 'Source', value: PATH, mono: true, onCopy: noop }, { label: 'Copy (grayed)', value: 'abc', mono: true, onCopy: noop, availability: grey('project.none') }]} />
          <div className="ds-sheet__narrow"><DescriptionList items={[{ label: 'Source', value: PATH, mono: true, onCopy: noop }]} /></div>
          <FactList data-sheet="fact-list" items={[{ label: 'Engine', value: 'cutd 0.6.200' }, { label: 'Folder', value: PATH, mono: true }]} />
        </div>
      ),
    },
    {
      id: 'containers/disclosure', title: 'Disclosure: open with summary and actions, bypassed, closed, grayed, details variant',
      render: () => <DisclosureDemo />,
    },
    {
      id: 'containers/disclosure-wrap', title: 'Disclosure with a wrapping title (wrapTitle) in a narrow parent: the header grows, the chevron and the actions stay on the first line',
      render: () => <div className="ds-sheet__narrow"><Disclosure wrapTitle title={LONG} summary="Applied" defaultOpen actions={<IconButton size="xs" label="Reset" icon={<RotateCcw className="ds-icon ds-icon--sm" aria-hidden />} />}><p style={text}>{PATH}</p></Disclosure></div>,
    },
    {
      id: 'containers/disclosure-narrow', title: 'Disclosure in a narrow parent: a long title and a summary both stay inside',
      render: () => <div className="ds-sheet__narrow"><Disclosure title={LONG} summary="Applied" summaryTone="warning" defaultOpen><p style={text}>{PATH}</p></Disclosure></div>,
    },
    {
      id: 'containers/resizer', title: 'Divider and resizer: hairline dividers; a resizer at rest, focused by keyboard (ring and 2 px line) and dragging',
      render: () => (
        <div className="ds-sheet__col">
          <div style={split}>
            <span>Before</span><Divider orientation="vertical" /><span>After</span>
          </div>
          <div style={splitTall}>
            <span>Left</span><Resizer axis="x" id="sheet-rest" label="Resize the left side" value={200} min={100} max={400} onResize={noop} /><span>Right</span>
          </div>
          <div style={splitTall}>
            <span>Left</span><Resizer axis="x" id="sheet-drag" label="Resize while dragging" data-ds-dragging="" /><span>Right</span>
          </div>
          <div style={stackV}>
            <span>Top</span><Resizer axis="y" id="sheet-row" label="Resize the top" value={120} min={60} max={240} onResize={noop} /><span>Bottom</span>
          </div>
        </div>
      ),
    },
    {
      id: 'containers/scroll', title: 'Scroll area: overflowing and named (keyboard stop), and one that fits (no stop)',
      render: () => (
        <div className="ds-sheet__row">
          <ScrollArea label="Overflowing text" style={scroller}>{Array.from({ length: 12 }, (_, i) => <p key={i} style={text}>Line {i + 1} of text that scrolls.</p>)}</ScrollArea>
          <ScrollArea label="Short text" style={scroller}><p style={text}>Fits: no tab stop.</p></ScrollArea>
        </div>
      ),
    },
    {
      id: 'containers/media-player', title: 'Embedded playback with host controls, loading and a failed preview',
      render: () => (
        <div className="ds-sheet__col">
          <MediaPlayer label="Generated video take" state="ready" failure="Try another take."><video muted playsInline /></MediaPlayer>
          <MediaPlayer label="Audio source" state="ready" failure="Check the file and reopen it."><audio /></MediaPlayer>
          <MediaPlayer label="Exact preview" state="loading" failure="Render the section again."><video /></MediaPlayer>
          <MediaPlayer label="Practice recording" state="error" failure="This recording could not play. Try a new practice recording."><video /></MediaPlayer>
        </div>
      ),
    },
    {
      id: 'containers/thumb', title: 'Thumbnail: sizes, kinds, duration, chosen, loading, missing, offline with overlay or adjacent status',
      render: () => (
        <div className="ds-sheet__row">
          <Thumb size="sm" kind="video" duration="0:42" />
          <Thumb size="md" kind="audio" duration="3:05" />
          <Thumb size="md" kind="image" />
          <Thumb size="md" kind="video" duration="0:42" selected />
          <Thumb size="md" kind="video" state="loading" />
          <Thumb size="md" kind="video" state="missing" />
          <Thumb size="md" kind="video" state="offline" duration="1:02:10" />
          <Thumb size="lg" kind="video" state="offline" stateLabel="Offline" />
          <div className="ds-sheet__col">
            <Thumb size="sm" state="offline" offlineLabelPlacement="adjacent" />
            <Badge status="error">Source missing</Badge>
          </div>
          <div className="ds-sheet__narrow"><Thumb kind="video" state="offline" duration="0:42" /></div>
        </div>
      ),
      wide: true,
    },
    {
      id: 'containers/tree', title: 'Tree: open folder, chosen item, busy folder, grayed item, counts, a long name',
      render: () => <TreeDemo />,
    },
    {
      id: 'containers/tree-narrow', title: 'Tree in a narrow parent',
      render: () => <div className="ds-sheet__narrow"><TreeDemo /></div>,
    },
    {
      id: 'containers/pagination', title: 'Pagination: middle page, first page, last page, loading, narrow parent',
      render: () => (
        <div className="ds-sheet__col">
          <Pagination page={4} pages={9} onPage={noop} detail="151-200 of 432" />
          <Pagination page={1} pages={9} onPage={noop} />
          <Pagination page={9} pages={9} onPage={noop} />
          <Pagination page={4} pages={9} onPage={noop} loading detail="151-200 of 432" />
          <Pagination page={4} pages={9} onPage={noop} availability={grey('project.none')} />
          <div className="ds-sheet__narrow"><Pagination page={4} pages={9} onPage={noop} detail="151-200 of 432" /></div>
        </div>
      ),
    },
    {
      id: 'containers/more-parts', title: 'Fixed panel body, horizontal divider, card actions, tree item actions, dense row with a wrapping summary, lazy list, dense wrapping table, horizontal scroll, poster',
      render: () => (
        <div className="ds-sheet__col">
          <div style={frame}><Panel title="Fixed body" scroll={false} style={{ flex: '1 1 auto' }}><p style={text}>The body does not scroll.</p></Panel></div>
          <div style={stackV}><span>Top</span><Divider orientation="horizontal" /><span>Bottom</span></div>
          <Card title="With actions" actions={small(<MoreHorizontal className="ds-icon ds-icon--sm" aria-hidden />, 'More for the card')}>Header action beside the title.</Card>
          <Tree label="Tree with actions" items={[{ id: 'a', label: 'Interviews', actions: small(<Trash2 className="ds-icon ds-icon--sm" aria-hidden />, 'Delete Interviews') }]} selected={null} onSelect={noop} />
          <div className="ds-sheet__narrow">
            <List label="Lazy rows" density="dense" lazy>
              <Row primary="Trim clip" onActivate={noop}>
                <span style={text}>Interview 1.2s @ 00:01.0 · Music 2s @ 00:04.0</span>
              </Row>
            </List>
          </div>
          <Table label="Dense table" density="dense" columns={[{ key: 'name', header: 'Name', wrap: true }, { key: 'where', header: 'Where', mono: true }]} rows={[{ id: '1', name: LONG, where: '/media/a.mov' }]} rowKey={(r) => r.id} />
          <ScrollArea label="Sideways text" axis="x" style={scroller}><p style={{ ...text, whiteSpace: 'nowrap' }}>{PATH} {PATH}</p></ScrollArea>
          <Thumb size="md" kind="image" alt="Sample" src="data:image/svg+xml;utf8,%3Csvg xmlns='http://www.w3.org/2000/svg' width='16' height='9'%3E%3Crect width='16' height='9' fill='gray'/%3E%3C/svg%3E" />
        </div>
      ),
      wide: true,
    },
  ],
}
