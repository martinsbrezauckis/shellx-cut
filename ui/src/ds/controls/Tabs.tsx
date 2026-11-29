// Tabs (design 8.2 Tabs): move between PANELS or workspaces; the tab strip is navigation and the
// content below changes (a value choice is a Segmented control).
//
//   <Tabs label="Left panel" variant="underline" value={tab} onChange={setTab} idBase="left"
//     tabs={[{ value: 'assets', label: 'Assets', count: 12 }, { value: 'library', label: 'Library', availability: noProject }]} />
//   <TabPanel idBase="left" value="assets" selected={tab === 'assets'}>...</TabPanel>
//
// Variants: pill (workspace tabs in the top bar), underline (default; panel strips), vertical
// (Settings categories). Sizes md 32 (default) and lg 40 (the Review strip). WAI-ARIA tabs: role
// tablist > role tab with aria-selected, ONE tab stop (the selected tab), Left/Right (Up/Down when
// vertical) move AND select (automatic activation, wrapping), Home / End jump, Tab leaves the strip.
// A greyed tab (aria-disabled) can be focused so its reason shows, but it is never selected by the
// arrows and a click only explains. The strip never wraps and never scrolls. aria-controls points at the panel of the selected tab (`panelId`, or
// <idBase>-panel-<value>, which TabPanel and tabPanelProps() draw).
//
// Overflow (dsfix1, replaces the scrolling strip): when the tabs do not fit, the strip draws only WHOLE tabs (see tabsFit.ts), the
// chosen tab is always one of them, and every other tab is in the "More tabs" menu (part `more`, the overlays family's Menu; it lists
// exactly the tabs that are not drawn, a greyed one with its reason as the second line). A tab that is not drawn stays in the DOM as
// `visibility: hidden` and keeps its natural width, so the strip can measure it; it is out of the accessibility tree and takes no
// focus. The arrow keys walk ALL tabs in order: walking onto a tab that is not drawn selects it (a greyed one is only walked onto),
// which brings it into the drawn set. Nothing is reachable only by scrolling. The button is outside the tablist, so the one tab stop
// of the strip does not change. A vertical strip has no sideways overflow and no button. A single tab wider than the strip is kept
// whole by ellipsis of its label (its full text is the tooltip), the one case where a label can be shortened.

import { useEffect, useLayoutEffect, useRef, useState, type ButtonHTMLAttributes, type HTMLAttributes, type KeyboardEvent, type MouseEvent, type ReactNode, type Ref } from 'react'
import { ChevronDown } from 'lucide-react'
import type { ControlAnswer } from '../../lib/availability/types'
import { cx, useControlAvailability, useMergedRefs, useStableId } from '../base'
import { Menu } from '../overlays/Menu'
import { IconButton, type IconButtonProps } from './IconButton'
import { IconSlot, isBusy, tipOf, useCutOffText, type BusyProp } from './parts'
import type { DataAttributes } from './Radio'
import { isRovingKey, isTypingTarget, nextRovingIndex } from './roving'
import { chooseShownTabs } from './tabsFit'

export interface TabSpec {
  value: string
  label: ReactNode
  icon?: ReactNode
  /** A count after the label (a small mono pill). */
  count?: ReactNode
  availability?: ControlAnswer
  busy?: BusyProp
  tooltip?: string
  shortcut?: string
  /** `data-cut-*` hooks of the count pill (today's `data-cut-asset-badge`). */
  countProps?: HTMLAttributes<HTMLSpanElement> & DataAttributes
  /** The id of this tab's panel when it is not <idBase>-panel-<value>. */
  panelId?: string
  /** Native attributes and `data-cut-*` hooks of this tab's button. */
  props?: Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'title' | 'disabled' | 'role' | 'children' | 'type'> & DataAttributes
}

export interface TabsProps extends Omit<HTMLAttributes<HTMLDivElement>, 'onChange' | 'role' | 'children'> {
  ref?: Ref<HTMLDivElement>
  /** The strip's accessible name ("Left panel"). Or aria-labelledby. */
  label?: string
  value: string | null
  onChange: (value: string) => void
  tabs: readonly TabSpec[]
  variant?: 'pill' | 'underline' | 'vertical'
  size?: 'md' | 'lg'
  /** The prefix of the tab and panel ids. Default: a generated id. */
  idBase?: string
  /** The name of the overflow button ("More tabs"). Default "More tabs". */
  moreLabel?: string
  /** Native attributes and `data-cut-*` hooks of the overflow button (the part `more`). */
  moreProps?: Omit<IconButtonProps, 'label' | 'icon' | 'glyph' | 'size' | 'variant' | 'ref' | 'pressed'>
}

export const DEFAULT_MORE_LABEL = 'More tabs'

/** What the strip decides from: the tabs' NATURAL widths, the width the whole control (strip + More) may use, and whether More is needed. */
interface StripMeasure { widths: number[]; gap: number; room: number; /** The room the More button takes with its gap. */ moreSpace: number; more: boolean }

/** Corrections one frame may make, and the flips of `more` that freeze the decision for a moment. A guard on top of the design below, never what makes it stable. */
const CORRECTIONS_PER_FRAME = 4
const FLIPS_BEFORE_FREEZE = 3
const FREEZE_MS = 1000

/**
 * The decision "do all tabs fit, or is More needed" and what it is built from (dsfix1, defect 19: a strip must not be able to loop):
 *  (a) it is a pure function of the room of the WHOLE control (the wrapper's box: strip + More button) and of the tabs' natural widths. A tab
 *      that is away stays in the strip's flow (invisible, in the same place of the order), so the sum of the natural widths, and with it the
 *      strip's own contribution to the wrapper, does not depend on which tabs are drawn. The strip's own current width is never an input.
 *  (b) hysteresis: with no More button, More is needed when the tabs are wider than the room; with the More button drawn, the tabs come back
 *      only when they fit WITH the More button's room still reserved. So a wrapper that is a little wider with the button than without it
 *      (a flex item that shrinks, a fit-content box) cannot make the answer flip.
 *  (c) hard stops: state is set only when the decision differs by value; at most CORRECTIONS_PER_FRAME corrections a frame; three flips of
 *      More within a second freeze it at "More needed" (which lists every tab, so nothing is lost) until the freeze ends.
 */
function useStripMeasure(wrap: { current: HTMLElement | null }, strip: { current: HTMLElement | null }, active: boolean, key: unknown): StripMeasure | null {
  const [measure, setMeasure] = useState<StripMeasure | null>(null)
  const decided = useRef<StripMeasure | null>(null)
  const budget = useRef(CORRECTIONS_PER_FRAME)
  const refill = useRef(0)
  const flips = useRef<number[]>([])
  const frozenUntil = useRef(0)
  const unfreeze = useRef<ReturnType<typeof setTimeout> | null>(null)
  const read = () => {
    const box = wrap.current
    const list = strip.current
    if (!box || !list) return
    const tabs = Array.from(list.querySelectorAll<HTMLElement>(':scope > [role="tab"]'))
    const widths = tabs.map((tab) => tab.getBoundingClientRect().width)
    const gap = Number.parseFloat(getComputedStyle(list).columnGap) || 0
    const moreButton = box.querySelector<HTMLElement>(':scope > [data-cut-part="more"]')
    const boxGap = Number.parseFloat(getComputedStyle(box).columnGap) || 0
    // The More button is as wide as a tab is high (a square icon button of the strip's size): used before it has been drawn once.
    const moreSpace = (moreButton ? moreButton.getBoundingClientRect().width : (tabs[0]?.getBoundingClientRect().height ?? 32)) + boxGap
    // The strip's own horizontal padding is room the tabs cannot use: counting it as room let a strip that was a few pixels too narrow
    // keep every tab and no More button, and the last tab was cut (found on Windows, where the tab text is narrower).
    const stripStyle = getComputedStyle(list)
    const room = box.getBoundingClientRect().width - (Number.parseFloat(stripStyle.paddingLeft) || 0) - (Number.parseFloat(stripStyle.paddingRight) || 0)
    const total = widths.reduce((sum, w) => sum + w, 0) + gap * Math.max(0, widths.length - 1)
    const before = decided.current
    const wasMore = before?.more ?? false
    let more = wasMore ? total + moreSpace > room + 0.01 : total > room + 0.01
    if (more !== wasMore && frozenUntil.current > Date.now()) more = wasMore
    const next: StripMeasure = { widths, gap, room, moreSpace, more }
    const same = before && before.more === more && Math.abs(before.gap - gap) < 0.5 && Math.abs(before.room - room) < 0.5 && Math.abs(before.moreSpace - moreSpace) < 0.5
      && before.widths.length === widths.length && before.widths.every((w, i) => Math.abs(w - widths[i]) < 0.5)
    if (same) return
    if (budget.current <= 0) return // a hard stop: no more than a few corrections in one frame
    budget.current -= 1
    if (!refill.current) refill.current = requestAnimationFrame(() => { refill.current = 0; budget.current = CORRECTIONS_PER_FRAME })
    if (more !== wasMore) {
      const now = Date.now()
      flips.current = [...flips.current.filter((at) => now - at < FREEZE_MS), now]
      if (flips.current.length > FLIPS_BEFORE_FREEZE) {
        // The container will not settle: stay on "More needed" (every tab is in the list) and look again after a moment.
        frozenUntil.current = now + FREEZE_MS
        next.more = true
        if (unfreeze.current) clearTimeout(unfreeze.current)
        unfreeze.current = setTimeout(() => { unfreeze.current = null; flips.current = []; read() }, FREEZE_MS + 20)
      }
    }
    decided.current = next
    setMeasure(next)
  }
  useLayoutEffect(() => {
    if (!active) return
    read()
  })
  useEffect(() => {
    const box = wrap.current
    if (!active || !box || typeof ResizeObserver === 'undefined') return
    const observer = new ResizeObserver(() => { budget.current = CORRECTIONS_PER_FRAME; read() })
    observer.observe(box)
    return () => observer.disconnect()
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [wrap, strip, active, key])
  useEffect(() => () => {
    if (unfreeze.current) clearTimeout(unfreeze.current)
    if (refill.current) cancelAnimationFrame(refill.current)
  }, [])
  return measure
}

/** The ids a tab and its panel use, for a site that draws its own panel element. */
export const tabId = (idBase: string, value: string) => `${idBase}-tab-${value}`
export const panelIdOf = (idBase: string, value: string) => `${idBase}-panel-${value}`
export const tabPanelProps = (idBase: string, value: string) => ({ id: panelIdOf(idBase, value), role: 'tabpanel' as const, 'aria-labelledby': tabId(idBase, value) })

export function TabPanel({ idBase, value, selected = true, className, children, ...rest }: { idBase: string; value: string; selected?: boolean } & Omit<HTMLAttributes<HTMLDivElement>, 'id' | 'role'>) {
  return <div {...rest} {...tabPanelProps(idBase, value)} hidden={!selected} className={className}>{children}</div>
}

export function Tabs({ label, value, onChange, tabs, variant = 'underline', size = 'md', idBase, moreLabel = DEFAULT_MORE_LABEL, moreProps, className, onKeyDown, ref, ...rest }: TabsProps) {
  const ownBase = useStableId('ds-tabs')
  const base = idBase ?? ownBase
  const vertical = variant === 'vertical'
  const list = useRef<HTMLDivElement | null>(null)
  const merged = useMergedRefs<HTMLDivElement>(ref, list)
  const selected = tabs.findIndex((tab) => tab.value === value)
  const stop = selected >= 0 ? selected : 0
  const wrap = useRef<HTMLDivElement | null>(null)
  const [walked, setWalked] = useState<string | null>(null)
  const pendingFocus = useRef<string | null>(null)
  const measure = useStripMeasure(wrap, list, !vertical, tabs.map((tab) => tab.value).join('|'))
  // Which tabs are drawn: all of them until measured, and always all of them when they fit.
  const fits = vertical || !measure || measure.widths.length !== tabs.length || !measure.more
  const shown = fits || !measure ? null : new Set(chooseShownTabs({
    widths: measure.widths, gap: measure.gap, available: measure.room - measure.moreSpace,
    required: [selected, tabs.findIndex((tab) => tab.value === walked)],
  }).map((index) => tabs[index].value))
  // A tab the keyboard walked onto that was not drawn: focus it once it is.
  useLayoutEffect(() => {
    const want = pendingFocus.current
    if (want === null) return
    const target = Array.from(list.current?.querySelectorAll<HTMLElement>('[role="tab"]') ?? []).find((item) => item.dataset.dsValue === want)
    if (!target || target.dataset.dsAway === 'true') return
    pendingFocus.current = null
    target.focus()
  })
  const keys = (event: KeyboardEvent<HTMLDivElement>) => {
    onKeyDown?.(event)
    if (event.defaultPrevented || isTypingTarget(event.target)) return
    const orientation = vertical ? 'vertical' : 'horizontal'
    if (!isRovingKey(event.key, orientation)) return
    // ALL tabs, drawn or not, in order.
    const items = [...event.currentTarget.querySelectorAll<HTMLElement>('[role="tab"]')]
    const here = items.indexOf(event.target as HTMLElement)
    if (here < 0) return
    const next = nextRovingIndex(event.key, here, items.length, { orientation, wrap: true })
    if (next === null) return
    event.preventDefault()
    const target = items[next]
    const greyed = target.getAttribute('aria-disabled') === 'true' || target.getAttribute('aria-busy') === 'true'
    if (target.dataset.dsAway === 'true') {
      // Not drawn yet: it joins the drawn set (chosen, or only walked onto when greyed) and takes the focus when it is drawn.
      pendingFocus.current = target.dataset.dsValue ?? null
      if (greyed) setWalked(target.dataset.dsValue ?? null)
      else onChange(target.dataset.dsValue ?? '')
      return
    }
    target.focus()
    if (!greyed) onChange(target.dataset.dsValue ?? '')
  }
  const strip = (
    <div
      {...rest}
      ref={merged}
      role="tablist"
      aria-label={label}
      aria-orientation={vertical ? 'vertical' : 'horizontal'}
      className={cx('ds-tabs', `ds-tabs--${variant}`, size === 'lg' && 'ds-tabs--lg', className)}
      onKeyDown={keys}
      onBlur={(event) => {
        rest.onBlur?.(event)
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) { setWalked(null); pendingFocus.current = null }
      }}
    >
      {tabs.map((tab, index) => (
        <TabItem key={tab.value} tab={tab} base={base} selected={index === selected} tabStop={index === stop} away={shown !== null && !shown.has(tab.value)} onChoose={onChange} />
      ))}
    </div>
  )
  if (vertical) return strip
  return (
    <div ref={wrap} className={cx('ds-tabs-wrap', `ds-tabs-wrap--${variant}`, size === 'lg' && 'ds-tabs-wrap--lg')}>
      {strip}
      {shown ? (
        <Menu
          label={moreLabel}
          align="end"
          items={tabs.filter((tab) => !shown.has(tab.value)).map((tab) => ({
            label: tab.label,
            icon: tab.icon,
            availability: tab.availability,
            'data-cut-more-tab': tab.value,
            onSelect: () => onChange(tab.value),
          }))}
          trigger={<IconButton {...moreProps} data-cut-part="more" size={size === 'lg' ? 'lg' : 'md'} label={moreLabel} icon={<ChevronDown />} />}
        />
      ) : null}
    </div>
  )
}

function TabItem({ tab, base, selected, tabStop, away, onChoose }: { tab: TabSpec; base: string; selected: boolean; tabStop: boolean; away: boolean; onChoose: (value: string) => void }) {
  const { props, countProps, label, icon, count, availability, busy, tooltip, shortcut, value, panelId } = tab
  const [labelRef, cutOff] = useCutOffText<HTMLSpanElement>()
  const av = useControlAvailability(
    { availability, busy: isBusy(busy), tip: tipOf(tooltip ?? cutOff ?? undefined, shortcut, tooltip === undefined) },
    {
      type: 'button' as const,
      ...props,
      id: props?.id ?? tabId(base, value),
      role: 'tab' as const,
      'aria-selected': selected,
      ...(selected || panelId ? { 'aria-controls': panelId ?? panelIdOf(base, value) } : {}),
      tabIndex: tabStop ? 0 : -1,
      'data-ds-value': value,
      ...(away ? { 'data-ds-away': 'true' } : {}),
      'data-cut-part': 'tab',
      'data-cut-part-key': value,
      onClick: (event: MouseEvent<HTMLButtonElement>) => {
        props?.onClick?.(event)
        if (!event.defaultPrevented) onChoose(value)
      },
    },
  )
  return (
    <>
      <button {...av.props} className={cx('ds-tab', 'ds-focusable', 'ds-focusable--inset', 'ds-greyable', away && 'ds-tab--away', props?.className)}>
        {(icon || busy === true) && <IconSlot box="md" busy={busy}>{icon}</IconSlot>}
        <span className="ds-tab__label" ref={labelRef}>{label}</span>
        {count !== undefined && count !== null && <span {...countProps} className={cx('ds-tab__count', countProps?.className)}>{count}</span>}
      </button>
      {av.reason}
      {av.tooltip}
    </>
  )
}
