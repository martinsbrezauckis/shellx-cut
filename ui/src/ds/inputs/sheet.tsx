// The inputs family on the sheet page (the test page that draws every shared component):
// every component x variant x size x state, each in the page theme and again in the dark
// media scope. A demonstration, not a screen: no ids are added here, and nothing imports
// this file from product code. The demo words are sheet-only.

import { Clapperboard, Film, Music } from 'lucide-react'
import { useState } from 'react'
import { greyAnswer } from '../../lib/availability/greyRules'
import type { ControlAnswer, GreyAnswer } from '../../lib/availability/types'
import type { SheetFamily } from '../base'
import { Checkbox, Switch } from '../controls'
import { ColorField, ColorSwatch, ColorSwatches, DropZone, Field, fieldDescribedBy, KeybindingField, MaskGrip, NumberField, PathField, PositionPad, Select, Slider, TextArea, TextField, TimecodeField, type NumberFieldBaseProps, type SelectEntry } from './index'
import { TransformGrips, type TransformMode } from './TransformGrips'

const grey = (rule: string) => greyAnswer({ [rule]: true }) as GreyAnswer
const noClip: ControlAnswer = grey('selection.no-clip')
const noop = () => {}

const looks: SelectEntry[] = [
  { value: 'neutral', label: 'Neutral' }, { value: 'warm', label: 'Warm film' }, { value: 'cool', label: 'Cool night' }, { value: 'mono', label: 'Black and white' },
]
const rich: SelectEntry[] = [
  { group: 'Sources', options: [
    { value: 'cam', label: 'Camera', icon: <Clapperboard className="ds-icon ds-icon--sm" aria-hidden />, description: 'The built-in camera' },
    { value: 'file', label: 'Video file', icon: <Film className="ds-icon ds-icon--sm" aria-hidden /> },
  ] },
  { divider: true },
  { value: 'music', label: 'Music bed', icon: <Music className="ds-icon ds-icon--sm" aria-hidden />, availability: grey('track.locked') },
]
const longOptions: SelectEntry[] = [
  { value: 'a', label: 'A very long option name that does not fit in the narrow button and must be cut with an ellipsis but stay readable in full inside the list' },
  { value: 'b', label: 'Short' },
]
const many: SelectEntry[] = Array.from({ length: 200 }, (_, i) => ({ value: `f${i}`, label: `Font family ${String(i + 1).padStart(3, '0')}` }))

function DemoSelect(props: Partial<React.ComponentProps<typeof Select>> & { start?: string }) {
  const [value, setValue] = useState<string | null>(props.start ?? 'warm')
  return <Select aria-label="Demo list" options={looks} {...props} value={value} onChange={(next) => setValue(String(next))} />
}
function DemoNumber(props: Partial<NumberFieldBaseProps> & { start?: number }) {
  const [value, setValue] = useState<number | null>(props.start ?? 50)
  return <NumberField aria-label="Demo number" {...(props as object)} value={value} onCommit={setValue} />
}
function DemoRefuse() {
  const [chord, setChord] = useState('S')
  const [say, setSay] = useState('Click the key, then press a chord. Ctrl+J is taken.')
  return (
    <div className="ds-sheet__col">
      <KeybindingField aria-label="Split" value={chord} onChange={(next) => { setChord(next); setSay(`Saved ${next}.`) }} conflictMode="refuse"
        findConflicts={(next) => (next === 'Ctrl+J' ? [{ id: 'join', label: 'Join clips' }] : [])}
        onConflict={(next, owners) => setSay(`${next} is already used by ${owners[0].label}. Choose another key.`)}
        onReject={(key) => setSay(key === 'Enter' ? 'Enter is reserved. Choose another key.' : `${key} cannot be a shortcut.`)}
        onCancel={() => setSay('Shortcut change canceled.')} />
      <span role="status">{say}</span>
    </div>
  )
}
function DemoSlider() {
  const [value, setValue] = useState(40)
  return <Slider aria-label="Demo slider" value={value} onChange={setValue} defaultValue={50} formatValue={(n) => `${n} %`} />
}
function DemoRange() {
  const [value, setValue] = useState<readonly [number, number]>([20, 70])
  return <Slider value={value} onChange={setValue} thumbLabels={['Start', 'End']} />
}
function DemoPad() {
  const [pos, setPos] = useState({ x: 0.5, y: 0.8 })
  return <PositionPad x={pos.x} y={pos.y} onChange={(x, y) => setPos({ x, y })} dotContent="Title" />
}
function DemoColor() {
  const [value, setValue] = useState('#3B82F6')
  return <ColorField value={value} onChange={setValue} swatchLabel="Caption color" presets={[{ name: 'White', value: '#FFFFFF' }, { name: 'Black', value: '#000000' }, { name: 'Blue', value: '#3B82F6' }]} />
}
function DemoSwatches() {
  const [picked, setPicked] = useState<string | null>(null)
  const colors = ['#FFFFFF', '#3B82F6', '#DC4355', '#FFC400', '#50B582']
  return <div className="ds-sheet__col ds-sheet__narrow">
    <ColorSwatches label="Marker color">
      <ColorSwatch label="Default color" color={null} pressed={picked === null} onClick={() => setPicked(null)} />
      {colors.map(color => <ColorSwatch key={color} label={color} color={color} pressed={picked === color}
        onClick={() => setPicked(color)} />)}
      <ColorSwatch label="Clip color" color="#A366CC" pressed={false} onClick={noop} availability={noClip} />
    </ColorSwatches>
    <ColorSwatches label="Brand palette preview" preview={colors} />
  </div>
}
function DemoTimecode() {
  const [ms, setMs] = useState(3_723_400)
  return <TimecodeField aria-label="Start time" value={ms} fps={30} onCommit={setMs} />
}

export const sheet: SheetFamily = {
  family: 'inputs',
  examples: [
    { id: 'inputs/textfield-sizes', title: 'Text field: sizes sm, md, lg and mono', render: () => (
      <div className="ds-sheet__col"><TextField size="sm" aria-label="Small" defaultValue="Small" /><TextField aria-label="Medium" defaultValue="Medium" /><TextField size="lg" aria-label="Large" defaultValue="Large" /><TextField variant="mono" aria-label="Mono" defaultValue="/home/user/project.cut" /></div>
    ) },
    { id: 'inputs/textfield-clear', title: 'Text field: the clear button in the default and mono variants (a value and onClear), none while grayed or read-only', render: () => (
      <div className="ds-sheet__col"><TextField aria-label="Model" size="sm" value="gpt-6-sol" onChange={noop} onClear={noop} clearLabel="Use the default model" /><TextField variant="mono" aria-label="Id" value="clip-0042" onChange={noop} onClear={noop} /><TextField aria-label="Locked" value="locked" onChange={noop} onClear={noop} availability={noClip} /><TextField aria-label="Fixed" value="fixed" readOnly onChange={noop} onClear={noop} /></div>
    ) },
    { id: 'inputs/textfield-states', title: 'Text field: placeholder, error, read-only, grayed with its reason', render: () => (
      <div className="ds-sheet__col">
        <TextField prose label="Title" placeholder="Type a title" help="Shown on the first frame." />
        <TextField label="Frame rate" invalid errorText="Enter a rate from 1 to 120." defaultValue="500" />
        <TextField label="Project id" readOnly defaultValue="p-2026-11" />
        <TextField prose label="Caption" availability={noClip} defaultValue="Hello" />
      </div>
    ), wide: true },
    { id: 'inputs/search-inline', title: 'Search field with a clear button; label on the left (inline)', render: () => (
      <div className="ds-sheet__col"><TextField variant="search" aria-label="Search" value="beach" onChange={noop} onClear={noop} placeholder="Search" /><TextField prose inline label="Name" defaultValue="Intro" /></div>
    ) },
    { id: 'inputs/textfield-narrow', title: 'Text field in a narrow parent (160 px)', render: () => <div className="ds-sheet__narrow"><TextField label="A long label that must wrap and never overflow" defaultValue="A long value that must stay inside the box" /></div> },
    { id: 'inputs/textarea', title: 'Textarea: md, chat (grows), error, grayed', render: () => (
      <div className="ds-sheet__col">
        <TextArea prose label="Notes" maxLength={200} value={'Two lines\nof text'} onChange={noop} />
        <TextArea prose size="chat" aria-label="Message" placeholder="Ask the agent" />
        <TextArea prose label="Prompt" invalid errorText="A prompt is needed." />
        <TextArea prose label="Caption" availability={noClip} defaultValue="Hello" />
      </div>
    ), wide: true },
    { id: 'inputs/number', title: 'Number field: sizes, unit, stepper, scrub label, error, read-only, grayed', render: () => (
      <div className="ds-sheet__col">
        <DemoNumber unit="%" step={5} stepper />
        <DemoNumber size="md" unit="ms" start={250} />
        <NumberField label="Opacity" scrub inline value={80} step={1} min={0} max={100} unit="%" onCommit={noop} />
        <NumberField aria-label="Speed" value={9} invalid errorText="Enter a speed from 0.25 to 4." label="Speed" outOfRange="reject" min={0.25} max={4} onCommit={noop} />
        <NumberField label="How many (whole numbers only)" integer errorText="Enter a whole number." value={2} min={1} max={50} onCommit={noop} />
        <NumberField aria-label="Locked" value={12} readOnly onCommit={noop} />
        <NumberField label="Size" availability={noClip} value={42} onCommit={noop} />
      </div>
    ), wide: true },
    { id: 'inputs/select-closed', title: 'Select: closed in three sizes, chosen value, placeholder, loading, error', render: () => (
      <div className="ds-sheet__col">
        <DemoSelect size="sm" /><DemoSelect /><DemoSelect size="lg" />
        <Select aria-label="Pick" options={looks} value={null} onChange={noop} placeholder="Choose a look" />
        <Select aria-label="Devices" options={[]} value={null} onChange={noop} placeholder="Looking for devices" loading />
        <Select label="Output" options={looks} value="warm" onChange={noop} invalid errorText="Choose another output." />
      </div>
    ), wide: true },
    { id: 'inputs/xs-rail', title: 'Size xs (20 px) for a dense rail: Pan select without a caret, Level number field, grayed, on a 216 px rail', render: () => (
      <div className="ds-sheet__row" style={{ width: 216 }}>
        <Select aria-label="Pan" size="xs" fit="widest" options={[{ value: 'l', label: 'L' }, { value: 'l50', label: 'L50' }, { value: 'c', label: 'C' }, { value: 'r', label: 'R' }]} value="c" onChange={noop} />
        <NumberField aria-label="Level" size="xs" value={-12.5} step={0.5} precision={1} onCommit={noop} />
        <Select aria-label="Pan locked" size="xs" fit="widest" options={[{ value: 'c', label: 'C' }]} value="c" onChange={noop} availability={noClip} />
        <NumberField aria-label="Level locked" size="xs" value={0} availability={noClip} onCommit={noop} />
      </div>
    ) },
    { id: 'inputs/select-open', title: 'Select: open list, the chosen option marked and in view', render: () => (
      <div className="ds-sheet__col" style={{ minHeight: 190 }}><DemoSelect defaultOpen /></div>
    ) },
    { id: 'inputs/select-rich', title: 'Select: open list with icons, a description, a group, a divider and a grayed option with its reason', render: () => (
      <div className="ds-sheet__col" style={{ minHeight: 280 }}><DemoSelect options={rich} start="cam" defaultOpen /></div>
    ) },
    { id: 'inputs/select-200', title: 'Select: 200 options (the list scrolls inside)', render: () => (
      <div className="ds-sheet__col" style={{ minHeight: 330 }}><DemoSelect options={many} start="f120" defaultOpen /></div>
    ) },
    { id: 'inputs/select-narrow', title: 'Select: long text in a narrow button (cut, full text in the list), grayed, label inline', render: () => (
      <div className="ds-sheet__narrow">
        <DemoSelect options={longOptions} start="a" />
        <Select label="Camera" inline options={looks} value="warm" onChange={noop} availability={grey('selection.no-clip')} />
        <Select aria-label="Grayed" options={looks} value="warm" onChange={noop} availability={noClip} />
      </div>
    ), wide: true },
    { id: 'inputs/slider', title: 'Slider: single with a readout, range, grayed', render: () => (
      <div className="ds-sheet__col"><DemoSlider /><DemoRange /><Slider aria-label="Grayed" value={30} availability={noClip} /></div>
    ), wide: true },
    { id: 'inputs/pathfield', title: 'Path field: filled, empty with a placeholder, grayed picker', render: () => (
      <div className="ds-sheet__col">
        <PathField label="Output folder" value="/home/user/Videos/exports" onChoose={noop} />
        <PathField aria-label="Folder" value="" placeholder="No folder selected" onChoose={noop} size="sm" />
        <PathField label="Library" value="/home/user/Library" onChoose={noop} availability={grey('project.none')} />
      </div>
    ), wide: true },
    { id: 'inputs/timecode', title: 'Timecode field: default, error, read-only, grayed', render: () => (
      <div className="ds-sheet__row"><DemoTimecode /><TimecodeField aria-label="Bad" value={0} invalid onCommit={noop} /><TimecodeField aria-label="Fixed" value={5000} readOnly onCommit={noop} /><TimecodeField aria-label="Locked" value={5000} availability={noClip} onCommit={noop} /></div>
    ), wide: true },
    { id: 'inputs/keybind', title: 'Keybinding field: idle, capture, conflict, empty, grayed', render: () => (
      <div className="ds-sheet__col">
        <KeybindingField aria-label="Split" value="S" onChange={noop} />
        <KeybindingField aria-label="Save" value="Ctrl+Shift+S" onChange={noop} />
        <KeybindingField aria-label="Unset" value="" onChange={noop} />
        <KeybindingField aria-label="Locked" value="Ctrl+Z" onChange={noop} availability={noClip} />
      </div>
    ) },
    { id: 'inputs/keybind-refuse', title: 'Keybinding field refuses a taken key: the caller says why, the capture stays armed (conflictMode refuse, onConflict, onReject, onCancel)', render: () => <DemoRefuse />, wide: true },
    { id: 'inputs/dropzone', title: 'Drop zone: idle, over, error, grayed', render: () => (
      <div className="ds-sheet__col">
        <DropZone onBrowse={noop}>Drop media here to import</DropZone>
        <DropZone over onBrowse={noop}>Drop media here to import</DropZone>
        <DropZone error="clip.mov is not a video this version can import." onBrowse={noop}>Drop media here to import</DropZone>
        <DropZone availability={grey('project.none')} onBrowse={noop}>Drop media here to import</DropZone>
      </div>
    ), wide: true },
    { id: 'inputs/colorfield', title: 'Color field: swatch and hex, size md, error, grayed', render: () => (
      <div className="ds-sheet__col"><DemoColor /><ColorField size="md" value="#FFFFFF" onChange={noop} /><ColorField value="#FF0000" onChange={noop} availability={noClip} /></div>
    ) },
    { id: 'inputs/swatches', title: 'Color choices, selected default, unavailable choice and preview in a narrow parent', render: () => <DemoSwatches /> },
    { id: 'inputs/mask-grips', title: 'Mask corners and vertices. Ready, hover, focus, selected, dragging and locked.', render: () => (
      <div className="ds-sheet__col">
        {[false, true].map(narrow => (
          <div key={String(narrow)} className={narrow ? 'ds-sheet__narrow' : undefined}
            style={{ position: 'relative', height: 80, background: 'linear-gradient(115deg, var(--media-well), var(--media-focus))' }}>
            {['Ready', 'Hover', 'Focus', 'Selected', 'Dragging', 'Locked'].map((state, index) => (
              [false, true].map(vertex => (
                <MaskGrip key={state + vertex} data-cut-mask-handle={`${vertex ? 'v' : 'c'}${index}`}
                  label={`${state} mask ${vertex ? 'vertex' : 'corner'}`} x={(index + 0.5) / 6} y={vertex ? 0.75 : 0.25}
                  cursor={vertex ? undefined : 'nwse-resize'} onNudge={noop} onStart={noop}
                  data-ds-hover={state === 'Hover' || undefined} data-ds-focus={state === 'Focus' || undefined}
                  selected={state === 'Selected' || state === 'Focus'} dragging={state === 'Dragging'}
                  availability={state === 'Locked' ? grey('track.locked') : undefined} />
              ))
            ))}
          </div>
        ))}
      </div>
    ) },
    { id: 'inputs/transform-grips', title: 'Selected overlay with keyboard focus, move, corner resize and locked track', render: () => <TransformGripSpecimen />, wide: true },
    { id: 'inputs/pad', title: 'Position pad: dot and nine anchors, read-only, grayed', render: () => (
      <div className="ds-sheet__col"><DemoPad /><PositionPad x={0.2} y={0.3} readOnly onChange={noop} /><PositionPad x={0.6} y={0.4} availability={noClip} onChange={noop} /></div>
    ), wide: true },
    { id: 'inputs/field-switch', title: 'Field around a Switch and a Checkbox: the Field label names the control and a click on it toggles; the help describes it', render: () => (
      <div className="ds-sheet__col">
        <Field label="Check for updates" htmlFor="sheet-sw" help="Cut looks once a day." className="ds-sheet__narrow"><Switch id="sheet-sw" showState defaultChecked aria-describedby={fieldDescribedBy('sheet-sw', { help: true })} /></Field>
        <Field inline label="Keep proxies" htmlFor="sheet-cb" help="Smaller copies of your media."><Checkbox id="sheet-cb" aria-describedby={fieldDescribedBy('sheet-cb', { help: true })} /></Field>
        <Field label="Burn captions" htmlFor="sheet-cb2"><Checkbox id="sheet-cb2" availability={noClip} /></Field>
      </div>
    ), wide: true },
    { id: 'inputs/field-shell', title: 'Field shell around a custom control: stacked and inline, with help and error', render: () => (
      <div className="ds-sheet__col"><Field label="Volume" help="From 0 to 200 %."><DemoSlider /></Field><Field inline label="Zoom" invalid errorText="Too large."><DemoNumber unit="%" /></Field></div>
    ), wide: true },
    {
      id: 'inputs/sizes-md', title: 'Medium sizes of the keybinding and timecode fields, and the small slider',
      render: () => (
        <div className="ds-sheet__col">
          <KeybindingField aria-label="Split medium" size="md" value="S" onChange={noop} />
          <TimecodeField aria-label="Start medium" size="md" value={5000} fps={30} onCommit={noop} />
          <Slider aria-label="Small slider" size="sm" value={30} onChange={noop} />
        </div>
      ),
    },
    {
      id: 'inputs/select-open-more', title: 'Select: open list of the large size, and an open list with no options and its sentence',
      render: () => (
        <div className="ds-sheet__row" style={{ minHeight: 190 }}>
          <DemoSelect size="lg" defaultOpen />
          <Select aria-label="Devices" options={[]} value={null} onChange={noop} placeholder="No devices" emptyText="No device found." defaultOpen />
        </div>
      ),
      wide: true,
    },
  ],
}

function TransformExample({ dragging, locked, focus }: { dragging?: TransformMode; locked?: boolean; focus?: TransformMode }) {
  const transform = { x: 0.25, y: 0.25, scale: 0.5 }
  return (
    <div className={locked || dragging ? 'ds-sheet__narrow' : undefined}
      style={{ position: 'relative', aspectRatio: '16 / 9', maxWidth: 240,
        background: 'linear-gradient(145deg, var(--media-well) 50%, var(--media-ink) 50%)' }}>
      <TransformGrips transform={transform} clipId={dragging ?? (locked ? 'locked' : 'selected')}
        style={{ left: '25%', top: '25%', width: '50%', height: '50%' }}
        dragging={dragging} focusExample={focus} availability={greyAnswer({ 'track.locked': !!locked })}
        onStart={() => {}} onStep={() => {}} onEndStep={() => {}} />
    </div>
  )
}

function TransformGripSpecimen() {
  return <div className="ds-sheet__col">
    <TransformExample focus="tl" />
    <div className="ds-sheet__row">
      <TransformExample dragging="move" />
      <TransformExample dragging="br" />
      <TransformExample locked />
    </div>
  </div>
}
