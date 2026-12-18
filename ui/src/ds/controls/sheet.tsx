// The controls family on the sheet page (the test page that draws every shared component): every component x
// variant x size x state that a prop can force. Hover and pressed are the real pseudo-states (point at the
// control); the focus ring is forced with the sheet page's own helper class; the tooltips of greyed examples
// are forced open (`tipOpen`). Narrow-parent examples show what happens to a label that does not fit.
// The words on this sheet are demo words only.

import { useId, useState, type ReactNode } from 'react'
import { ArrowDownToLine, Eye, Grid2x2, List, Lock, Magnet, Play, Scissors, SkipBack, SkipForward, Trash2, Undo2, Volume2, VolumeX, X } from 'lucide-react'
import { Icon } from '../../icons'
import { TemporalPoint, TemporalRange } from '../../components/TemporalNavigation'
import { AvailabilityGroup, useControl } from '../../lib/availability/Greying'
import { greyAnswer } from '../../lib/availability/greyRules'
import type { GreyAnswer } from '../../lib/availability/types'
import type { SheetFamily } from '../base'
import { Badge, type BadgeStatus } from './Badge'
import { Button, type ButtonVariant } from './Button'
import { Checkbox } from './Checkbox'
import { Chip } from './Chip'
import { InlineWord } from './InlineWord'
import { IconButton, type IconButtonVariant } from './IconButton'
import { EdgeTab } from './EdgeTab'
import { Kbd } from './Kbd'
import { Radio, RadioGroup } from './Radio'
import { RecordDot } from './RecordDot'
import { RulerGuide, RulerPin } from './RulerPin'
import { Segmented } from './Segmented'
import { SplitButton } from './SplitButton'
import { Switch } from './Switch'
import { TabPanel, Tabs } from './Tabs'
import { Toolbar, ToolbarSeparator } from './Toolbar'

const grey = (rule: string) => greyAnswer({ [rule]: true }) as GreyAnswer
const noop = () => {}
const NO_CLIP = grey('selection.no-clip')
const NOTHING_TO_UNDO = grey('history.nothing-to-undo')
const LOCKED = grey('track.locked')
const NO_PROJECT = grey('project.none')

const VARIANTS: ButtonVariant[] = ['primary', 'secondary', 'quiet', 'cut', 'danger', 'record', 'media', 'link']
const ICON_VARIANTS: IconButtonVariant[] = ['quiet', 'secondary', 'primary', 'danger', 'record']
const STATUSES: BadgeStatus[] = ['neutral', 'info', 'success', 'running', 'review', 'error', 'live', 'paused', 'count']
const row = (...children: ReactNode[]) => <div className="ds-sheet__row">{...children}</div>

function ToggleDemo() {
  const [on, setOn] = useState(true)
  return row(
    <Button pressed={on} icon={<Magnet />} tooltip="Snap to clips, markers and the playhead" shortcut="N" onClick={() => setOn(!on)}>Snap</Button>,
    <Button pressed={!on} icon={<Scissors />} onClick={() => setOn(!on)}>Razor</Button>,
    <IconButton label="Mute Audio 1" glyph="M" size="xs" pressed={on} onClick={() => setOn(!on)} />,
    <IconButton label="Solo Audio 1" glyph="S" size="xs" pressed={!on} onClick={() => setOn(!on)} />,
    <IconButton label="Lock Video 1" icon={<Lock />} size="xs" pressed={on} onClick={() => setOn(!on)} />,
    <IconButton label="Show Video 1" icon={<Eye />} size="xs" pressed={!on} onClick={() => setOn(!on)} />,
  )
}

function SwitchDemo() {
  const [a, setA] = useState(true)
  const [b, setB] = useState(false)
  return (
    <div className="ds-sheet__col">
      <Switch label="Show the camera" checked={a} onChange={(event) => setA(event.target.checked)} />
      <Switch label="Mirror the camera" showState checked={b} onChange={(event) => setB(event.target.checked)} hint="Only changes the preview." />
    </div>
  )
}

function CheckDemo() {
  const [a, setA] = useState(true)
  const [b, setB] = useState(false)
  return (
    <div className="ds-sheet__col">
      <Checkbox label="Only unused" checked={a} onChange={(event) => setA(event.target.checked)} />
      <Checkbox label="Select all" indeterminate checked={false} onChange={noop} />
      <Checkbox label="Remember my choice" hint="You can change this in Settings." checked={b} onChange={(event) => setB(event.target.checked)} />
      <Checkbox label="Accept the license" invalid errorText="Accept it to continue." checked={false} onChange={noop} />
    </div>
  )
}

function RadioDemo() {
  const [mode, setMode] = useState('preview')
  return (
    <RadioGroup label="Mode" value={mode} onChange={setMode}
      options={[
        { value: 'preview', label: 'Preview', hint: 'Plan only, approve first' },
        { value: 'auto', label: 'Auto-fix', hint: 'Apply low-risk fixes' },
        { value: 'locked', label: 'Fix everything', hint: 'Needs an unlocked track', availability: LOCKED },
      ]} />
  )
}

/** Standalone radios with names of their own: the page draws every example twice (page theme and media scope), and radios that
 * share a name are ONE group in a document, so the second drawing would uncheck the first. */
function SoloRadios() {
  const id = useId()
  return (
    <>
      <Radio value="x" name={`${id}-1`} label="A radio on its own" checked onChange={noop} />
      <Radio value="y" name={`${id}-2`} label="Chosen and grayed" checked onChange={noop} availability={NO_PROJECT} />
      <Radio value="z" name={`${id}-3`} label="Busy" checked onChange={noop} busy />
    </>
  )
}

function SegDemo({ size, variant, mode }: { size?: 'sm' | 'md'; variant?: 'text' | 'icons' | 'wrap'; mode?: 'choice' | 'toggle' }) {
  const [value, setValue] = useState(variant === 'icons' ? 'grid' : 'mp4')
  const options = variant === 'icons'
    ? [{ value: 'grid', label: 'Grid view', icon: <Grid2x2 /> }, { value: 'list', label: 'List view', icon: <List /> }]
    : [{ value: 'mp4', label: 'MP4' }, { value: 'gif', label: 'GIF' }, { value: 'webm', label: 'WebM' }, { value: 'mov', label: 'Locked format', availability: LOCKED }]
  return <Segmented label="Format" value={value} onChange={setValue} size={size} variant={variant} mode={mode} options={options} />
}

function TabsDemo({ variant, size }: { variant: 'pill' | 'underline' | 'vertical'; size?: 'md' | 'lg' }) {
  const [value, setValue] = useState('assets')
  return (
    <div className="ds-sheet__col">
      <Tabs label="Panels" variant={variant} size={size} idBase={`sheet-${variant}-${size ?? 'md'}`} value={value} onChange={setValue} tabs={[
        { value: 'assets', label: 'Assets', count: 12 },
        { value: 'library', label: 'Library' },
        { value: 'generate', label: 'Generate', availability: NO_PROJECT },
        { value: 'comments', label: 'Comments', count: 3 },
      ]} />
      <TabPanel idBase={`sheet-${variant}-${size ?? 'md'}`} value={value}>Panel of {value}</TabPanel>
    </div>
  )
}

function ChipDemo() {
  const [a, setA] = useState(true)
  const [b, setB] = useState(false)
  const [c, setC] = useState(true)
  return row(
    <Chip pressed={a} count={12} onClick={() => setA(!a)}>video</Chip>,
    <Chip pressed={b} onClick={() => setB(!b)}>unused</Chip>,
    <Chip size="sm" pressed={a} onClick={() => setA(!a)}>4K+</Chip>,
    c ? <Chip variant="removable" pressed onClick={noop} onRemove={() => setC(false)}>drone shots</Chip> : <Button size="sm" onClick={() => setC(true)}>Bring the chip back</Button>,
    <Chip variant="info" icon={<Play />}>00:12</Chip>,
    <Chip onClick={noop}>Add a title</Chip>,
  )
}

export const sheet: SheetFamily = {
  family: 'controls',
  examples: [
    {
      id: 'controls/button-variants', title: 'Button, every variant (md); cut and media are the same blue on purpose (cut = the app\'s own chrome, media = over the dark monitor)',
      render: () => row(...VARIANTS.map((variant) => (
        <Button key={variant} variant={variant} icon={variant === 'link' || variant === 'record' ? undefined : <Scissors />}>{variant === 'record' ? 'Start recording' : `Button ${variant}`}</Button>
      ))),
      wide: true,
    },
    {
      id: 'controls/button-sizes', title: 'Button, sizes sm 28, md 32, lg 40; with an icon after; block',
      render: () => (
        <div className="ds-sheet__col">
          {row(<Button size="sm" variant="primary">Small</Button>, <Button variant="primary">Medium</Button>, <Button size="lg" variant="primary">Large</Button>,
            <Button size="sm" icon={<ArrowDownToLine />}>Import</Button>, <Button iconRight={<ArrowDownToLine />}>Import</Button>, <Button size="lg" variant="record">Start recording</Button>)}
          <Button block variant="cut">Block button</Button>
        </div>
      ),
    },
    {
      id: 'controls/button-toggles-focus', title: 'Button: toggles (aria-pressed) and the forced focus ring',
      render: () => (
        <div className="ds-sheet__col">
          <ToggleDemo />
          {row(<Button className="ds-sheet-force-focus">Focused</Button>, <Button variant="primary" className="ds-sheet-force-focus">Focused</Button>, <IconButton label="Focused" icon={<Play />} className="ds-sheet-force-focus" />)}
        </div>
      ),
    },
    {
      id: 'controls/button-greyed-busy', title: 'Button, grayed: reason in the tooltip (forced open), inline with its step, the busy forms',
      render: () => (
        <div className="ds-sheet__row ds-sheet__row--tips">
          <Button icon={<Undo2 />} tooltip="Step back one edit" shortcut="Ctrl+Z" availability={NOTHING_TO_UNDO} tipOpen>Undo</Button>
          <Button variant="primary" availability={NO_CLIP} reasonPlace="inline">Split at playhead</Button>
          <Button variant="cut" availability={LOCKED} reasonPlace="inline" onNext={noop}>Trim</Button>
          <Button busy icon={<Play />}>Rendering</Button>
          <Button busy variant="primary">Saving</Button>
          <Button busy="quiet" pressed icon={<Magnet />}>Snap</Button>
        </div>
      ),
      wide: true,
    },
    {
      id: 'controls/button-greyed-variants', title: 'Button, grayed in every variant (the grayed paint always wins)',
      render: () => row(...VARIANTS.map((variant) => <Button key={variant} variant={variant} availability={NO_CLIP}>{variant}</Button>), <Button pressed availability={NO_CLIP}>pressed</Button>),
      wide: true,
    },
    {
      id: 'controls/temporal-navigation', title: 'Seek a point or range, keyboard focus, unavailable seek and read-only source range',
      render: () => row(
        <TemporalPoint atMs={3456} onActivate={noop} />,
        <TemporalRange rangeMs={[8430, 11500]} onActivate={noop} />,
        <TemporalPoint atMs={15300} onActivate={noop} className="ds-sheet-force-focus" />,
        <TemporalRange rangeMs={[17770, 19300]} onActivate={noop} availability={NO_PROJECT} />,
        <TemporalRange rangeMs={[22000, 24600]} separator="–" />,
      ),
      wide: true,
    },
    {
      id: 'controls/button-narrow', title: 'Button in a narrow parent: a long label is cut with an ellipsis and its full text is the tooltip',
      render: () => (
        <div className="ds-sheet__narrow">
          <div className="ds-sheet__col">
            <Button block>Add this media and insert it at the current playhead</Button>
            <Button block variant="primary" icon={<Scissors />}>Split every unlocked video track at the playhead</Button>
          </div>
        </div>
      ),
    },
    {
      id: 'controls/iconbutton-variants', title: 'Icon button, every variant at track 20 × 18, xs 24, sm 28, md 32, lg 40, and round',
      render: () => (
        <div className="ds-sheet__col">
          {ICON_VARIANTS.map((variant) => (
            <div key={variant} className="ds-sheet__row">
              {(['track', 'xs', 'sm', 'md', 'lg'] as const).map((size) => <IconButton key={size} label={`${variant} ${size}`} icon={<Play />} variant={variant} size={size} />)}
              <IconButton label={`${variant} round`} icon={<Play />} variant={variant} round />
            </div>
          ))}
        </div>
      ),
      wide: true,
    },
    {
      id: 'controls/iconbutton-states', title: 'Icon button: grayed (tooltip forced open), busy, pressed and grayed pressed',
      render: () => (
        <div className="ds-sheet__row ds-sheet__row--tips">
          <IconButton label="Delete" icon={<Trash2 />} shortcut="Del" availability={NO_CLIP} tipOpen />
          <IconButton label="Mute Audio 1" glyph="M" size="xs" pressed availability={LOCKED} />
          <IconButton label="Rendering" icon={<Play />} busy />
          <IconButton label="Close" icon={<X />} variant="danger" />
          <IconButton label="Play" icon={<Play />} variant="primary" size="lg" round />
          <IconButton label="Mute" icon={<VolumeX />} variant="secondary" pressed />
          <IconButton label="Volume" icon={<Volume2 />} variant="secondary" availability={NO_PROJECT} />
        </div>
      ),
      wide: true,
    },
    {
      id: 'controls/iconbutton-track', title: 'Track controls in a narrow rail',
      render: () => (
        <div className="ds-sheet__narrow">
          {row(
            <IconButton size="track" label="Listen" icon={<Play />} />,
            <IconButton size="track" label="Mute" icon={<VolumeX />} pressed />,
            <IconButton size="track" label="Solo" glyph="S" className="ds-sheet-force-focus" />,
            <IconButton size="track" label="Record voiceover" variant="record" availability={LOCKED} />,
            <IconButton size="track" label="Preparing audio" icon={<Play />} busy />,
          )}
        </div>
      ),
    },
    {
      id: 'controls/toolbar', title: 'Toolbar: one tab stop, arrows move, a grayed button stays an item (focus it with Tab, then the arrow keys)',
      render: () => (
        <Toolbar label="Transport">
          <IconButton label="To start" icon={<SkipBack />} shortcut="Home" />
          <IconButton label="Play" icon={<Play />} shortcut="Space" variant="primary" />
          <IconButton label="To end" icon={<SkipForward />} shortcut="End" />
          <ToolbarSeparator />
          <IconButton label="Razor" icon={<Scissors />} pressed />
          <IconButton label="Delete" icon={<Trash2 />} availability={NO_CLIP} />
        </Toolbar>
      ),
    },
    {
      id: 'controls/split-states', title: 'Split button: secondary, primary, menu open, action grayed, menu part grayed',
      render: () => (
        <div className="ds-sheet__col">
          {row(<SplitButton menuLabel="Export options">Export</SplitButton>, <SplitButton variant="primary" menuLabel="Export options" menuOpen>Export</SplitButton>, <SplitButton size="sm" menuLabel="Render options">Render</SplitButton>)}
          {row(<SplitButton availability={NO_PROJECT} menuLabel="Export options">Export</SplitButton>, <SplitButton menuAvailability={NO_PROJECT} menuLabel="Export options">Export</SplitButton>, <SplitButton variant="primary" availability={NO_PROJECT} menuAvailability={NO_PROJECT} menuLabel="Export options">Export</SplitButton>)}
        </div>
      ),
    },
    {
      id: 'controls/split-menu', title: 'Split button with its menu: the caret opens the Menu of the overlays family (held open here), a grayed item keeps its reason',
      render: () => (
        <div className="ds-sheet__col" style={{ minHeight: 230 }}>
          <SplitButton variant="primary" menuLabel="Export options" menuOpen menuListLabel="Export" menuItems={[
            { label: 'Export video', shortcut: 'Ctrl+E', onSelect: noop },
            { label: 'Export audio only', onSelect: noop },
            { label: 'Current frame', shortcut: 'Ctrl+Shift+E', onSelect: noop },
            { type: 'separator' },
            { label: 'Export range', availability: NO_PROJECT, onSelect: noop },
          ]}>Export</SplitButton>
        </div>
      ),
    },
    { id: 'controls/switch-states', title: 'Switch: off, on with the state words, hint', render: () => <SwitchDemo /> },
    {
      id: 'controls/switch-greyed', title: 'Switch: grayed (off and on, reason beside it), busy, long label in a narrow parent',
      render: () => (
        <div className="ds-sheet__row">
          <div className="ds-sheet__col">
            <Switch label="Show the camera" checked={false} onChange={noop} availability={NO_PROJECT} />
            <Switch label="Mirror the camera" checked onChange={noop} availability={LOCKED} onNext={noop} />
            <Switch label="Saving the setting" checked busy onChange={noop} />
          </div>
          <div className="ds-sheet__narrow"><Switch label="Keep a copy of every recording in the Library folder" checked onChange={noop} /></div>
        </div>
      ),
    },
    { id: 'controls/checkbox-states', title: 'Checkbox: unchecked, mixed, hint, error', render: () => <CheckDemo /> },
    {
      id: 'controls/checkbox-greyed', title: 'Checkbox: grayed (unchecked and checked), busy, no visible label, long label in a narrow parent',
      render: () => (
        <div className="ds-sheet__row">
          <div className="ds-sheet__col">
            <Checkbox label="Only unused" checked={false} onChange={noop} availability={NO_PROJECT} />
            <Checkbox label="Select all" checked onChange={noop} availability={LOCKED} reasonPlace="tooltip" tipOpen />
            <Checkbox label="Applying" checked busy onChange={noop} />
            <Checkbox aria-label="Select clip 3" checked={false} onChange={noop} />
          </div>
          <div className="ds-sheet__narrow"><Checkbox label="I reviewed the source files listed above and want to continue" checked onChange={noop} /></div>
        </div>
      ),
      wide: true,
    },
    { id: 'controls/radio-group', title: 'Radio group: chosen, help lines, a grayed option', render: () => <RadioDemo /> },
    {
      id: 'controls/radio-more', title: 'Radio: horizontal group, standalone radio, grayed chosen, busy',
      render: () => (
        <div className="ds-sheet__col">
          <RadioGroup label="Size" value="b" onChange={noop} orientation="horizontal" options={[{ value: 'a', label: 'Small' }, { value: 'b', label: 'Medium' }, { value: 'c', label: 'Large' }]} />
          <SoloRadios />
        </div>
      ),
    },
    {
      id: 'controls/segmented', title: 'Segmented control: sm 28 and md 32, icons only, a grayed option, a view toggle',
      render: () => (
        <div className="ds-sheet__col">
          <SegDemo size="md" />
          <SegDemo size="sm" />
          <SegDemo variant="icons" />
          <SegDemo mode="toggle" />
        </div>
      ),
    },
    {
      id: 'controls/segmented-narrow', title: 'Segmented control in a narrow parent: it wraps (variant wrap) or cuts its labels',
      render: () => (
        <div className="ds-sheet__row">
          <div className="ds-sheet__narrow"><Segmented label="Kind" value="screen" onChange={noop} variant="wrap" options={[{ value: 'screen', label: 'Screen' }, { value: 'window', label: 'Window' }, { value: 'region', label: 'Region' }, { value: 'camera', label: 'Camera' }]} /></div>
          <div className="ds-sheet__narrow"><Segmented label="Kind" value="a" onChange={noop} block options={[{ value: 'a', label: 'A long first option' }, { value: 'b', label: 'A long second option' }]} /></div>
        </div>
      ),
    },
    { id: 'controls/tabs-pill', title: 'Tabs, pill (top bar workspaces)', render: () => <TabsDemo variant="pill" /> },
    { id: 'controls/tabs-underline', title: 'Tabs, underline md and lg (panel strips, the Review strip)', render: () => <div className="ds-sheet__col"><TabsDemo variant="underline" /><TabsDemo variant="underline" size="lg" /></div> },
    { id: 'controls/tabs-vertical', title: 'Tabs, vertical (Settings categories)', render: () => <div className="ds-sheet__narrow"><TabsDemo variant="vertical" /></div> },
    {
      id: 'controls/tabs-narrow', title: 'Tabs in a narrow parent: only whole tabs are drawn, the chosen one among them; a More tabs button lists the others, so none is reachable only by scrolling',
      render: () => (
        <div className="ds-sheet__narrow">
          <Tabs label="Many" variant="underline" value="seven" onChange={noop} idBase="sheet-many" tabs={['One', 'Two', 'Three', 'Four', 'Five', 'Six', 'Seven', 'Eight'].map((label) => ({ value: label.toLowerCase(), label }))} />
        </div>
      ),
    },
    {
      id: 'controls/inline-word', title: 'Transcript words with playhead, focus, dragged selection and source edits',
      render: () => {
        const events = { onMouseDown: noop, onMouseEnter: noop, onActivate: noop }
        return (
          <div>
            <InlineWord {...events} label="Open source at Regular">Regular</InlineWord>
            <InlineWord {...events} label="Open source at Active" active>Active</InlineWord>
            <InlineWord {...events} label="Open source at Focused" className="ds-sheet-force-focus">Focused</InlineWord>
            <InlineWord {...events} label="Select Dragged" selected>Dragged</InlineWord>
            <InlineWord {...events} label="Select range" selected>range</InlineWord>
            <InlineWord {...events} label="Open source at Pending" pending>Pending</InlineWord>
            <InlineWord {...events} label="Open source at Filler" filler>Filler</InlineWord>
            <InlineWord {...events} label="Open source at Muted" muted>Muted</InlineWord>
            <InlineWord {...events} label="Open source at Ignored" ignored>Ignored</InlineWord>
            <InlineWord {...events} label="Removed" removed>Removed</InlineWord>
          </div>
        )
      },
      wide: true,
    },
    { id: 'controls/chip-states', title: 'Chip: filter off and on, count, sm, removable, info, a plain action chip', render: () => <ChipDemo />, wide: true },
    {
      id: 'controls/chip-greyed', title: 'Chip: grayed (off and on), busy, long label in a narrow parent',
      render: () => (
        <div className="ds-sheet__row ds-sheet__row--tips">
          <Chip availability={NO_PROJECT} tipOpen>missing</Chip>
          <Chip pressed availability={NO_PROJECT}>unused</Chip>
          <Chip variant="removable" pressed availability={LOCKED} onRemove={noop}>drone shots</Chip>
          <Chip busy onClick={noop}>Searching</Chip>
          <div className="ds-sheet__narrow"><Chip pressed onClick={noop}>An unusually long tag name that cannot fit</Chip></div>
        </div>
      ),
      wide: true,
    },
    {
      id: 'controls/status-actions', title: 'Setup, live jobs, recovery and render checks at full and narrow widths',
      wide: true,
      render: () => (
        <div className="ds-sheet__col">
          <div className="ds-sheet__row">
            <Chip icon={<Icon name="success" tone="success" />} onClick={noop}>Setup ready</Chip>
            <Badge status="running">Updating recording video · 40% complete</Badge>
            <IconButton size="xs" icon={<X />} label="Cancel updating recording video" onClick={noop} />
            <Badge status="error">Failed recording export</Badge>
            <Button size="sm" variant="quiet" onClick={noop}>Review</Button>
          </div>
          <div className="ds-sheet__row">
            <Badge>No renders yet</Badge>
            <Chip icon={<Icon name="success" tone="success" />} onClick={noop}>6.0s · all checks pass</Chip>
            <Chip data-result="unmeasured" icon={<Icon name="warning" tone="warn" />} onClick={noop}>6.0s · 2 unmeasured</Chip>
            <Chip data-result="waived" icon={<Icon name="warning" tone="warn" />} onClick={noop}>6.0s · 1 waived</Chip>
            <Chip icon={<Icon name="error" tone="danger" />} onClick={noop}>6.0s · 1 failed</Chip>
          </div>
          <div className="ds-sheet__row">
            <Chip icon={<Icon name="spinner" />} onClick={noop}>Checking setup…</Chip>
            <Badge status="error">Recording preparation finished with problems</Badge>
            <Button size="sm" variant="quiet" onClick={noop}>Details</Button>
            <IconButton size="xs" icon={<X />} label="Dismiss recording preparation failure" onClick={noop} />
            <Button size="sm" variant="quiet" onClick={noop}>+4 more failed</Button>
          </div>
          <div className="ds-sheet__narrow">
            <Chip icon={<Icon name="warning" tone="warn" />} onClick={noop}>6.0s · 2 unmeasured (captions and transcription were not installed at render time)</Chip>
          </div>
        </div>
      ),
    },
    {
      id: 'controls/badge', title: 'Badge, every status at sm 20 and md 24 (the word is mandatory; recording is a neutral badge with the dot)',
      render: () => (
        <div className="ds-sheet__col">
          {(['sm', 'md'] as const).map((size) => (
            <div key={size} className="ds-sheet__row">
              {STATUSES.map((status) => (
                <Badge key={status} status={status} size={size}>
                  {status === 'live' ? <><span className="ds-badge__time">00:41</span> Recording</> : status === 'paused' ? <><span className="ds-badge__time">00:41</span> Paused</> : status === 'count' ? '12' : status}
                </Badge>
              ))}
            </div>
          ))}
          {row(<Badge status="neutral" icon={<Play />}>With an icon</Badge>, <Badge status="success" dot={false}>No dot</Badge>)}
          <div className="ds-sheet__narrow"><Badge status="review">A status word that is far too long to fit</Badge></div>
        </div>
      ),
      wide: true,
    },
    {
      id: 'controls/ruler-pins', title: 'Ruler pins in a narrow timeline. Comments above, editable and fixed markers below.',
      render: () => (
        <div className="ds-sheet__narrow" style={{ position: 'relative', height: 28 }}>
          <RulerPin kind="comment" aria-label="Review comment" className="ds-sheet-force-focus" style={{ left: 16 }} />
          <RulerPin kind="comment" aria-label="Addressed comment" addressed style={{ left: 64 }} />
          <RulerPin kind="comment" aria-label="Original clip missing" stale style={{ left: 112 }} />
          <RulerPin kind="marker" aria-label="Marker menu" aria-expanded={false} className="ds-sheet-force-focus" style={{ left: 16 }} />
          <RulerPin kind="marker" aria-label="Active marker menu" aria-expanded style={{ left: 40 }} />
          <RulerPin kind="marker" aria-label="Moving marker" dragging style={{ left: 64 }} />
          <RulerGuide kind="ghost" style={{ left: 88 }} />
          <RulerGuide kind="beat" tooltip="Beat" style={{ left: 112 }} />
          <RulerGuide kind="capture" tooltip="Capture started" style={{ left: 136 }} />
        </div>
      ),
    },
    {
      id: 'controls/recdot-kbd', title: 'Record dot (idle, live, paused) and key caps',
      render: () => row(<RecordDot />, <RecordDot state="live" />, <RecordDot state="paused" />, <RecordDot size="lg" />, <Kbd keys="Ctrl+K" />, <Kbd keys="Ctrl+Shift+Z" />, <Kbd keys="⌘C" />, <Kbd keys="Cmd+Shift+Z" platform="mac" />, <Kbd keys="ArrowLeft" />),
    },
    {
      id: 'controls/greyed-group', title: 'A grayed group: one reason line, every control grayed in place',
      render: () => (
        <AvailabilityGroup id="sheet-controls-locked" conditions={{ 'track.locked': true }} blocked="grey" onNext={noop}>
          {row(<ControlInGroup name="Cut" />, <ControlInGroup name="Fade" />, <SwitchInGroup />)}
        </AvailabilityGroup>
      ),
      wide: true,
    },
    {
      id: 'controls/toolbar-vertical', title: 'Toolbar, vertical: arrows up and down move, the same one tab stop',
      render: () => (
        <Toolbar label="Tools" orientation="vertical">
          <IconButton label="Razor" icon={<Scissors />} pressed />
          <IconButton label="Delete" icon={<Trash2 />} availability={NO_CLIP} />
          <IconButton label="Play" icon={<Play />} />
        </Toolbar>
      ),
    },
    {
      id: 'controls/edge-tabs', title: 'Reopen a collapsed panel, with and without a selection',
      render: () => (
        <div className="ds-sheet__row ds-sheet__narrow">
          <EdgeTab side="left" word="Sidebar" tooltip="Show sidebar" />
          <EdgeTab side="right" word="Tools" tooltip="Open tools" />
          <EdgeTab side="right" word="Tools" badge="1" aria-label="Open tools for selected clip" tooltip="Open tools" className="ds-sheet-force-focus" />
          <EdgeTab side="right" word="Tools" tooltip="Open tools" availability={NO_PROJECT} />
          <EdgeTab side="left" word="Sidebar" tooltip="Show sidebar" busy />
        </div>
      ),
    },
  ],
}

// Controls inside a greyed group take the group's answer through useControl (the group draws the one line).
function ControlInGroup({ name }: { name: string }) {
  const answer = useControl(`sheet-controls-${name.toLowerCase()}`, {})
  return <Button availability={answer}>{name}</Button>
}

function SwitchInGroup() {
  const answer = useControl('sheet-controls-switch', {})
  return <Switch label="Ripple" checked onChange={noop} availability={answer} />
}
