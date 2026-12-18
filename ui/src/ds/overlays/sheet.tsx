// The overlays family on the component sheet (the test page that draws every shared component): every component drawn IN
// FLOW (the panels of menus, popovers, dialogs, drawers and the palette without their floating, portal or blocking
// behavior: those are proven in the browser tests), in every variant, size and state, plus narrow parents with long
// labels. Ids and sentences here are demonstrations only (never import this file from product code).
import { Copy, Scissors, ClipboardPaste, Trash2, Image as ImageIcon, Film, Speaker } from 'lucide-react'
import { useRef, type ReactNode } from 'react'
import { greyAnswer } from '../../lib/availability/greyRules'
import type { ControlAnswer, GreyAnswer } from '../../lib/availability/types'
import type { SheetFamily } from '../base'
import { Thumb } from '../containers/Thumb'
import { Button, Checkbox, Tabs } from '../controls'
import { ColorField, Select, NumberField } from '../inputs'
import { CloseButton } from './CloseButton'
import { PaletteFrame, PaletteRowView, type PaletteRow } from './CommandPalette'
import { DialogFrame } from './Dialog'
import { DrawerFrame, DrawerSplit } from './Drawer'
import { HighlightView } from './Highlight'
import { MenuGroup, MenuItem, MenuLabel, MenuRow, MenuSection, MenuSeparator, MenuSubmenu } from './MenuParts'
import { MenuPanel } from './MenuPanel'
import { PopoverFrame } from './Popover'

const grey = (rule: string) => greyAnswer({ [rule]: true }) as GreyAnswer
const noop = () => {}
const icon = (Glyph: typeof Copy) => <Glyph className="ds-icon ds-icon--sm" aria-hidden="true" />
// Footer and row buttons are the controls family's Button, as a screen will use them: one primary per surface,
// the safe action of a destructive question has the initial focus (data-autofocus), the destructive one is `danger`.
const button = (label: string, variant: 'secondary' | 'primary' | 'danger' | 'quiet' = 'secondary', extra: Record<string, string> = {}) => (
  <Button variant={variant} {...extra}>{label}</Button>
)

function Menus({ size }: { size: 'sm' | 'md' }) {
  return (
    <MenuPanel size={size} label="Clip menu" reserveIcon>
      <MenuLabel>Clipboard</MenuLabel>
      <MenuItem icon={icon(Copy)} shortcut="Ctrl+C">Copy</MenuItem>
      <MenuItem icon={icon(Scissors)} shortcut="Ctrl+X">Cut</MenuItem>
      <MenuItem icon={icon(ClipboardPaste)} shortcut="Ctrl+Alt+V" availability={grey('selection.no-clip')}>Paste attributes…</MenuItem>
      <MenuSeparator />
      <MenuItem icon={icon(Trash2)} danger>Delete clip</MenuItem>
    </MenuPanel>
  )
}

function Sections() {
  const none = grey('project.none')
  return (
    <MenuPanel label="Export" reserveIcon>
      <MenuItem icon={icon(Film)} shortcut="Ctrl+E">Export video</MenuItem>
      <MenuSection label="Needs the video tools" availability={none} onNext={noop}>
        <MenuItem icon={icon(Film)}>Export as MP4</MenuItem>
        <MenuItem icon={icon(Film)}>Export as WebM</MenuItem>
        <MenuItem icon={icon(Film)}>Export as GIF</MenuItem>
      </MenuSection>
      <MenuSeparator />
      <MenuItem icon={icon(ImageIcon)}>Current frame</MenuItem>
    </MenuPanel>
  )
}

function Checks() {
  return (
    <MenuPanel label="View" reserveMark>
      <MenuLabel>Show</MenuLabel>
      <MenuItem checked>Waveforms</MenuItem>
      <MenuItem checked={false}>Thumbnails</MenuItem>
      <MenuSeparator />
      <MenuLabel>Zoom</MenuLabel>
      <MenuItem radio checked>Fit to window</MenuItem>
      <MenuItem radio checked={false}>One frame per pixel</MenuItem>
    </MenuPanel>
  )
}

function Nested() {
  return (
    <MenuPanel label="Source" reserveIcon>
      <MenuItem icon={icon(Film)}>Reveal in Project</MenuItem>
      <MenuGroup label="Replace with…" icon={icon(ImageIcon)} defaultOpen>
        <MenuItem icon={icon(Film)}>interview-a.mov</MenuItem>
        <MenuItem icon={icon(Film)}>interview-b.mov</MenuItem>
      </MenuGroup>
      <MenuGroup label="Fit to fill gap…" icon={icon(ImageIcon)} availability={grey('track.locked')}>
        <MenuItem>never drawn while grayed</MenuItem>
      </MenuGroup>
      <MenuSubmenu label="Audio" icon={icon(Speaker)}>
        <MenuItem>Detach audio</MenuItem>
      </MenuSubmenu>
      <MenuRow label="Speed">
        <span className="ds-sheet__row"><NumberField aria-label="Speed" size="sm" value={1} min={0.25} max={4} step={0.25} onCommit={noop} style={{ width: 88 }} />{button('Apply', 'secondary', { 'data-sheet-id': 'speed-apply' })}</span>
      </MenuRow>
    </MenuPanel>
  )
}

function Long() {
  return (
    <div className="ds-sheet__narrow" style={{ width: 'calc(var(--space-7) * 5)' }}>
      <MenuPanel label="Long" reserveIcon>
        <MenuItem icon={icon(Film)} shortcut="Ctrl+Shift+Z">A very long label that cannot fit in a narrow parent and is cut with an ellipsis</MenuItem>
        <MenuItem icon={icon(Film)} availability={grey('project.none')}>Export the current frame</MenuItem>
      </MenuPanel>
    </div>
  )
}

function SplitDrawer({ narrow }: { narrow: boolean }) {
  const id = narrow ? 'sheet-compact' : 'sheet-split'
  const pages = [{ value: 'editing', label: 'Editing' }, { value: 'recording', label: 'Recording' }]
  return (
    <div style={{ container: 'drawer / inline-size', width: narrow ? 520 : '100%', height: 300 }}>
      <DrawerFrame modal size="split" title="Settings" titleId={id} close={close()}>
        <DrawerSplit
          rail={<Tabs variant="vertical" label="Categories" idBase={id} tabs={pages} value="editing" onChange={noop} />}
          compact={<Select inline label="Category" options={pages} value="editing" onChange={noop} />}
          id={`${id}-panel-editing`} aria-label="Editing"
        >
          <div className="ds-sheet__col">
            {['Snap to clips', 'Show waveforms', 'Show markers', 'Show thumbnails', 'Show timecode', 'Loop preview', 'Follow playhead', 'Show captions'].map(label =>
              <Checkbox key={label} label={label} defaultChecked />)}
          </div>
        </DrawerSplit>
      </DrawerFrame>
    </div>
  )
}

const rows: PaletteRow[] = [
  { id: 'a', label: 'Split at playhead', description: 'Cuts every unlocked clip at the playhead', hint: 'S', group: 'Edit', icon: icon(Scissors) },
  { id: 'b', label: 'Paste attributes', group: 'Edit', icon: icon(ClipboardPaste), availability: grey('selection.no-clip') },
  { id: 'c', label: 'Add marker', hint: 'M', group: 'Timeline', icon: icon(Film) },
]

function Palette({ empty }: { empty?: boolean }) {
  const list = useRef<HTMLDivElement>(null)
  return (
    <PaletteFrame
      label="Command palette" listLabel="Commands" listId={empty ? 'sheet-cmdk-empty' : 'sheet-cmdk'} listRef={list}
      input={<input className="ds-cmdk__input ds-focusable ds-focusable--inset" role="combobox" aria-expanded="true" aria-controls={empty ? 'sheet-cmdk-empty' : 'sheet-cmdk'} defaultValue={empty ? 'zzz' : ''} placeholder="Search commands…" />}
      closeKey="esc"
      empty={empty ? 'No commands match “zzz”. Try a shorter word.' : null}
      footer={<><span>↑ ↓ move</span><span>↵ run</span></>}
    >
      {empty ? null : rows.map((row, index) => <PaletteRowView key={row.id} id={`sheet-row-${row.id}`} row={row} active={index === 0} onActivate={noop} onRun={noop} />)}
    </PaletteFrame>
  )
}

const frame = (children: ReactNode) => <div className="ds-sheet__col">{children}</div>
const close = (label = 'Close', availability?: ControlAnswer) => <CloseButton label={label} availability={availability} />

export const sheet: SheetFamily = {
  family: 'overlays',
  examples: [
    { id: 'overlays/menu-md', title: 'Menu, medium: sections, icons, shortcuts, a grayed item with its reason, a danger item last', render: () => <Menus size="md" /> },
    { id: 'overlays/menu-sm', title: 'Menu, small (dense menus)', render: () => <Menus size="sm" /> },
    { id: 'overlays/menu-section', title: 'Menu: a section whose items are grayed for ONE reason: the reason once at its top with the rule\'s step, the items grayed in place', render: () => <Sections /> },
    { id: 'overlays/menu-checks', title: 'Menu: check items and radio items, labels line up', render: () => <Checks /> },
    { id: 'overlays/menu-nested', title: 'Menu: an inline group open, a grayed group, a submenu row, a row with its own controls', render: () => <Nested /> },
    { id: 'overlays/menu-narrow', title: 'Menu in a narrow parent: a long label is cut, a reason wraps, the shortcut stays', render: () => <Long />, wide: true },
    {
      id: 'overlays/popover-list', title: 'Popover with a list and a color picker inside: a list, menu or picker opened from the popover is part of it (a press in it never closes the popover; Escape closes the innermost layer first)',
      render: () => (
        <PopoverFrame floating={false} modal={false} size="md" title="Render options" titleId="sheet-pop-list" description="Choose how the file is made" descriptionId="sheet-pop-list-d" close={close()}
          actions={<>{button('Cancel')}{button('Render', 'primary')}</>}>
          <div className="ds-sheet__col">
            <Select label="Quality" value="standard" onChange={noop} options={[{ value: 'draft', label: 'Draft' }, { value: 'standard', label: 'Standard' }, { value: 'high', label: 'High' }]} />
            <ColorField label="Background" value="#112233" onChange={noop} />
          </div>
        </PopoverFrame>
      ),
    },
    {
      id: 'overlays/popover-sizes', title: 'Popover: title, description, body, actions (sm, md, lg)',
      render: () => (
        <div className="ds-sheet__row">
          {(['sm', 'md', 'lg'] as const).map((size) => (
            <PopoverFrame key={size} floating={false} modal={false} size={size} title="Trim" titleId={`sheet-pop-${size}`} description="Frame steps at 30 fps" descriptionId={`sheet-pop-d-${size}`} close={close()}
              actions={<>{button('Cancel')}{button('Done', 'primary')}</>}>
              <span>Slip, slide and roll move by whole frames.</span>
            </PopoverFrame>
          ))}
        </div>
      ),
      wide: true,
    },
    {
      id: 'overlays/dialog', title: 'Dialog: sm confirm (destructive question), md form, with a busy line and no close button',
      render: () => (
        <div className="ds-sheet__col">
          <DialogFrame size="sm" role="alertdialog" title="Remove this render?" titleId="sheet-d1" descriptionId="sheet-d1d" busy={false} explained={false} close={close()}
            footer={<>{button('Keep it', 'secondary', { 'data-autofocus': '' })}{button('Remove', 'danger')}</>}>
            <span>The file final.mp4 is deleted from the disk.</span>
          </DialogFrame>
          <DialogFrame size="md" title="Paste attributes" titleId="sheet-d2" description="Choose what to copy onto 2 clips." descriptionId="sheet-d2d" busy={false} explained={false} close={close()}
            meta="2 clips selected" footer={<>{button('Cancel')}{button('Apply', 'primary')}</>}>
            <Checkbox label="Color grade" defaultChecked />
          </DialogFrame>
          <DialogFrame size="md" title="Render queue" titleId="sheet-d3" descriptionId="sheet-d3d" busy busyLabel="Rendering 2 of 5" explained={false} close={null}
            footer={button('Cancel render')}>
            <span>Work runs: Escape and the scrim answer by stressing the line below.</span>
          </DialogFrame>
          <DialogFrame size="md" title="Close while it runs" titleId="sheet-d4" descriptionId="sheet-d4d" busy busyLabel="Saving" explained close={close('Close', grey('project.none'))}
            footer={button('Cancel')}>
            <span>A grayed close button with its rule&apos;s sentence; the busy line is stressed.</span>
          </DialogFrame>
        </div>
      ),
      wide: true,
    },
    {
      id: 'overlays/dialog-select', title: 'Dialog with a Select and a Color field: the open list sits above the dialog (layer order), Escape would close only the list',
      render: () => (
        <div className="ds-sheet__col" style={{ minHeight: 330 }}>
          <DialogFrame size="md" title="Caption style" titleId="sheet-d5" description="Choose how captions look." descriptionId="sheet-d5d" busy={false} explained={false} close={close()}
            footer={<>{button('Cancel')}{button('Apply', 'primary')}</>}>
            <div className="ds-sheet__col">
              <Select label="Position" options={[{ value: 'bottom', label: 'Bottom' }, { value: 'middle', label: 'Middle' }, { value: 'top', label: 'Top' }]} value="bottom" onChange={noop} defaultOpen />
              <ColorField label="Color" value="#FFD60A" onChange={noop} />
            </div>
          </DialogFrame>
        </div>
      ),
      wide: true,
    },
    {
      id: 'overlays/drawer', title: 'Drawer: md and lg, with a header action and a sticky footer (docked = the same panel without the scrim)',
      render: () => (
        <div className="ds-sheet__row" style={{ alignItems: 'stretch', height: 360 }}>
          <DrawerFrame modal size="md" title="Add title" titleId="sheet-dr1" description="Add an animated lower-third over a timed span." close={close()}
            footer={<>{button('Cancel')}{button('Add title', 'primary')}</>}>
            <span>Fields go here.</span>
          </DrawerFrame>
          <DrawerFrame modal={false} size="lg" title="Settings" titleId="sheet-dr2" headerActions={button('Reset', 'quiet')} close={close()}>
            <span>A docked drawer is not modal (aria-modal false).</span>
          </DrawerFrame>
        </div>
      ),
      wide: true,
    },
    { id: 'overlays/palette', title: 'Command palette: rows (active, grayed with its reason, hints and groups)', render: () => frame(<Palette />), wide: true },
    { id: 'overlays/palette-empty', title: 'Command palette: nothing matches', render: () => frame(<Palette empty />), wide: true },
    { id: 'overlays/drawer-split', title: 'Split drawer with a category rail and a scrolling page', render: () => <SplitDrawer narrow={false} />, wide: true },
    { id: 'overlays/drawer-compact', title: 'Split drawer with compact navigation in a narrow window', render: () => <SplitDrawer narrow />, wide: true },
    {
      id: 'overlays/highlight', title: 'Highlight: the ring and the chip, and the chip of a target that was not found',
      render: () => (
        <div className="ds-sheet__col">
          <HighlightView inline missing={false} ring={{ top: 16, left: 16, width: 120, height: 32 }} chipAt={{ top: 56, left: 16 }} label="Split" description="Cuts the clip at the playhead." showChip closeLabel="Close highlight" onClose={noop} announce="" />
          <HighlightView inline missing ring={null} chipAt={null} label="Split" notFound="target not found: [data-cut-split]" showChip closeLabel="Close highlight" onClose={noop} announce="" />
        </div>
      ),
      wide: true,
    },
    {
      id: 'overlays/dialog-contained', title: 'Compare frames in a narrow monitor',
      render: () => (
        <div style={{ width: 360, maxWidth: '100%', height: 200 }}>
          <DialogFrame size="contained" title="Compare frame" titleId="sheet-contained" description="Exact composed frames paused at 00:01" descriptionId="sheet-contained-d" busy={false} explained={false} close={close()}>
            <div className="ds-sheet__row">
              <span className="ds-sheet__col">Before<Thumb size="lg" kind="image" /></span>
              <span className="ds-sheet__col">Current<Thumb size="lg" kind="image" /></span>
            </div>
          </DialogFrame>
        </div>
      ),
    },
    {
      id: 'overlays/dialog-lg-popover-placed', title: 'Dialog lg, and the popover frame centered and placed at a point',
      render: () => (
        <div className="ds-sheet__col">
          <DialogFrame size="lg" title="Export settings" titleId="sheet-d6" description="Large dialog for a long form." descriptionId="sheet-d6d" busy={false} explained={false} close={close()}
            footer={<>{button('Cancel')}{button('Export', 'primary')}</>}>
            <span>The large dialog is for forms with several groups.</span>
          </DialogFrame>
          <div className="ds-sheet__row">
            {/* the centered form positions itself by left/top 50% and a translate: it needs a positioned box, as in the layer */}
            <div style={{ position: 'relative', width: 300, height: 140 }}>
              <PopoverFrame floating={false} modal={false} size="sm" centred title="Centered" titleId="sheet-pop-c" descriptionId="sheet-pop-c-d" close={close()} style={{ position: 'absolute' }}><span>Centered on its anchor.</span></PopoverFrame>
            </div>
            <PopoverFrame floating={false} modal={false} size="sm" atPoint title="At a point" titleId="sheet-pop-p" descriptionId="sheet-pop-p-d" close={close()}><span>Corner on the point, no gap.</span></PopoverFrame>
          </div>
        </div>
      ),
      wide: true,
    },
  ],
}
