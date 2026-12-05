// The base family on the sheet page (the test page that draws every shared component):
// tooltip in both variants forced open, the Reason line with and without its
// step, the spinner, the focus ring, and one greyed plain button per reason
// place. The plain button stands in for the controls family's Button; its look
// (ds-sheet-plain) belongs to the sheet page, its greyed paint and focus ring
// are the shared base classes.

import { useControl, AvailabilityGroup } from '../../lib/availability/Greying'
import { useState } from 'react'
import { greyAnswer } from '../../lib/availability/greyRules'
import type { ControlAnswer, GreyAnswer } from '../../lib/availability/types'
import { cx } from './cx'
import { ReasonLine } from './ReasonLine'
import type { SheetFamily } from './sheetTypes'
import { Spinner } from './Spinner'
import { Tooltip, useTooltip } from './Tooltip'
import { useControlAvailability, type ReasonPlace } from './useControlAvailability'

const grey = (rule: string) => greyAnswer({ [rule]: true }) as GreyAnswer
const noop = () => {}

function TipDemo({ label, shortcut, reason, side }: { label: string; shortcut?: string; reason?: string; side?: 'top' | 'bottom' }) {
  const tip = useTooltip({ label, shortcut, reason, side, open: true })
  return (
    <button type="button" className="ds-sheet-plain ds-focusable" {...tip.anchorProps} aria-describedby={tip.describedBy}>
      {label}
      {tip.node}
    </button>
  )
}

function TwoKeyTipDemo() {
  const [anchor, setAnchor] = useState<HTMLButtonElement | null>(null)
  return <>
    <button ref={setAnchor} type="button" className="ds-sheet-plain ds-focusable">Razor</button>
    <Tooltip id="ds-sheet-two-keys" open anchor={anchor} label={<span className="ds-tip__lines">
      <span className="ds-tip__line">Click a clip to split where you click. <kbd className="ds-tip__key">B</kbd></span>
      <span className="ds-tip__line">Split at playhead <kbd className="ds-tip__key">S</kbd></span>
    </span>} />
  </>
}

/** A plain greyed button wired exactly as a shared control wires itself. */
function PlainControl({ label, availability, place, busy, tipOpen, onNext }: {
  label: string
  availability?: ControlAnswer
  place?: Exclude<ReasonPlace, 'group'>
  busy?: boolean
  tipOpen?: boolean
  onNext?: () => void
}) {
  const av = useControlAvailability(
    { availability, busy, reason: place, tip: { label, shortcut: 'Ctrl+Z' }, tipOpen, onNext },
    { type: 'button' as const, onClick: noop, 'data-cut-action': `sheet-${label.toLowerCase().replace(/\s+/g, '-')}` },
  )
  return (
    <span className="ds-sheet-stack">
      <button {...av.props} className={cx('ds-sheet-plain', 'ds-focusable', 'ds-greyable', 'ds-greyable--filled')}>
        {busy && <Spinner size="sm" />}
        {label}
      </button>
      {av.reason}
      {av.tooltip}
    </span>
  )
}

function MenuItemDemo() {
  const av = useControlAvailability({ availability: grey('history.nothing-to-undo'), reason: 'menu' }, { role: 'menuitem', tabIndex: -1, onClick: noop })
  return (
    <div className="ds-sheet-menu" role="menu" aria-label="Sheet menu">
      <div role="menuitem" tabIndex={-1} className="ds-sheet-menu__item ds-focusable ds-focusable--inset">Copy</div>
      <div {...av.props} className="ds-sheet-menu__item ds-focusable ds-focusable--inset ds-greyable">
        <span>Undo</span>
        {av.reason}
      </div>
    </div>
  )
}

function GroupChild({ label }: { label: string }) {
  const answer = useControl(`sheet-group-${label.toLowerCase()}`, {})
  return <PlainControl label={label} availability={answer} />
}

export const sheet: SheetFamily = {
  family: 'base',
  examples: [
    {
      id: 'base/tooltip-label', title: 'Tooltip, label: name and shortcut (forced open, above and below)',
      render: () => <div className="ds-sheet__row ds-sheet__row--tips"><TipDemo label="Split" shortcut="S" /><TipDemo label="Ripple delete" shortcut="Shift+Delete" side="bottom" /></div>,
    },
    {
      id: 'base/tooltip-two-keys', title: 'Tooltip, two actions with separate key caps',
      render: () => <div className="ds-sheet__row ds-sheet__row--tips"><TwoKeyTipDemo /></div>,
    },
    {
      id: 'base/tooltip-reason', title: 'Tooltip, reason: name above the reason (forced open)',
      render: () => <div className="ds-sheet__row ds-sheet__row--tips"><TipDemo label="Undo" shortcut="Ctrl+Z" reason={grey('history.nothing-to-undo').reason} /><TipDemo label="Export" reason={grey('project.none').reason} side="bottom" /></div>,
    },
    {
      id: 'base/reason-line', title: 'Reason line: no step, a step from the place, a step that opens a surface',
      render: () => (
        <div className="ds-sheet__col">
          <ReasonLine answer={grey('history.nothing-to-undo')} />
          <ReasonLine answer={grey('track.locked')} onNext={noop} />
          <ReasonLine answer={grey('project.none')} onNext="surface" />
        </div>
      ),
    },
    {
      id: 'base/reason-line-narrow', title: 'Reason line in a narrow parent (wraps, the step moves under the sentence)',
      render: () => <div className="ds-sheet__narrow"><ReasonLine answer={grey('track.locked')} onNext={noop} /></div>,
    },
    {
      id: 'base/spinner', title: 'Spinner: sm, md, lg, and in the icon place of a busy control',
      render: () => (
        <div className="ds-sheet__row">
          <Spinner size="sm" /><Spinner /><Spinner size="lg" />
          <PlainControl label="Saving" busy />
        </div>
      ),
    },
    {
      id: 'base/focus-and-greyed', title: 'Focus ring (forced) and the grayed paint',
      render: () => (
        <div className="ds-sheet__row">
          <button type="button" className="ds-sheet-plain ds-focusable ds-sheet-force-focus">Focused</button>
          <PlainControl label="Ready" />
          <PlainControl label="Grayed" availability={grey('selection.no-clip')} />
        </div>
      ),
    },
    {
      id: 'base/greyed-plain-button', title: 'Grayed plain button, reason in its tooltip (forced open) and inline',
      render: () => (
        <div className="ds-sheet__row ds-sheet__row--tips">
          <PlainControl label="Undo" availability={grey('history.nothing-to-undo')} tipOpen />
          <PlainControl label="Trim" availability={grey('track.locked')} place="inline" onNext={noop} />
        </div>
      ),
    },
    {
      id: 'base/greyed-menu-and-group', title: 'Grayed menu item (reason as its second line) and a grayed group (one line, controls in place)',
      render: () => (
        <div className="ds-sheet__row">
          <MenuItemDemo />
          <div className="ds-sheet__col">
            <AvailabilityGroup id="sheet-locked-track" conditions={{ 'track.locked': true }} blocked="grey" onNext={noop}>
              <div className="ds-sheet__row"><GroupChild label="Cut" /><GroupChild label="Fade" /></div>
            </AvailabilityGroup>
          </div>
        </div>
      ),
      wide: true,
    },
  ],
}
