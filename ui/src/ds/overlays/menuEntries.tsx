// The declarative form of a menu: `items={[...]}` instead of children. One list says what the menu holds; the same
// list answers the questions the owner's rules ask about a menu BEFORE it is drawn (GREYING.md P5 and section 6):
//   - entries that do not apply to this place are simply left out (`hidden`, or `false` / `null` from `cond && {...}`),
//     and the separators and section labels around them tidy themselves (never a leading, trailing or double separator,
//     never a label with nothing under it): a caller writes the full list with conditions and gets a clean menu;
//   - a menu with nothing in it is not drawn (see `usableCount`);
//   - a menu whose every item is greyed for the SAME reason is not drawn either; `commonGrey` names that reason, so
//     the place can offer its starting action, or grey the trigger with that one sentence.
import type { ReactNode } from 'react'
import type { ControlAnswer, GreyAnswer } from '../../lib/availability/types'
import { commonGrey } from './menuModel'
import { MenuGroup, MenuItem, MenuLabel, MenuRow, MenuSection, MenuSeparator, MenuSubmenu, type MenuGroupProps, type MenuItemProps, type MenuSectionProps } from './MenuParts'

type DataAttributes = { [attribute: `data-${string}`]: string | number | boolean | undefined }

export type MenuItemSpec = Omit<MenuItemProps, 'children' | 'ref' | 'type'> & DataAttributes & {
  type?: 'item'
  label: ReactNode
  /** Leave this entry out (the same as writing `false` in its place). */
  hidden?: boolean
}
export interface MenuSeparatorSpec { type: 'separator'; hidden?: boolean }
export interface MenuLabelSpec { type: 'label'; label: ReactNode; hidden?: boolean }
export interface MenuRowSpec { type: 'row'; label: string; render: () => ReactNode; className?: string; hidden?: boolean }
export type MenuGroupSpec = Omit<MenuGroupProps, 'children' | 'ref' | 'type'> & DataAttributes & { type: 'group'; items: readonly MenuEntry[]; hidden?: boolean }
export type MenuSubmenuSpec = Omit<MenuGroupProps, 'children' | 'open' | 'defaultOpen' | 'onOpenChange' | 'ref' | 'type'> & DataAttributes & { type: 'submenu'; items: readonly MenuEntry[]; hidden?: boolean }

/** Items greyed for one reason, the reason drawn once at the section's top (see MenuSection). */
export type MenuSectionSpec = Omit<MenuSectionProps, 'children'> & { type: 'section'; items: readonly MenuEntry[]; hidden?: boolean }

export type MenuSpec = MenuSectionSpec | MenuItemSpec | MenuSeparatorSpec | MenuLabelSpec | MenuRowSpec | MenuGroupSpec | MenuSubmenuSpec
export type MenuEntry = MenuSpec | false | null | undefined

const kindOf = (spec: MenuSpec) => spec.type ?? 'item'
const isDivider = (spec: MenuSpec) => kindOf(spec) === 'separator'
const isLabel = (spec: MenuSpec) => kindOf(spec) === 'label'
const isActionable = (spec: MenuSpec) => !isDivider(spec) && !isLabel(spec)

/** The entries that stay: no `hidden`, no falsy; groups and submenus tidied inside and dropped when empty; separators
 * and labels tidied between. */
export function cleanEntries(entries: readonly MenuEntry[]): MenuSpec[] {
  const kept: MenuSpec[] = []
  for (const entry of entries) {
    if (!entry || entry.hidden) continue
    const kind = kindOf(entry)
    if (kind === 'group' || kind === 'submenu' || kind === 'section') {
      const inner = cleanEntries((entry as MenuGroupSpec).items)
      if (!inner.some(isActionable)) continue
      kept.push({ ...entry, items: inner } as MenuSpec)
    } else kept.push(entry)
  }
  // Tidy the dividers: none first, none last, never two together, a label only with an actionable entry right under it.
  const hasContentAfter = (from: number) => from + 1 < kept.length && isActionable(kept[from + 1])
  const tidy: MenuSpec[] = []
  kept.forEach((spec, index) => {
    if (isDivider(spec)) {
      if (tidy.length > 0 && !isDivider(tidy[tidy.length - 1])) tidy.push(spec)
      return
    }
    if (isLabel(spec) && !hasContentAfter(index)) return
    tidy.push(spec)
  })
  while (tidy.length > 0 && isDivider(tidy[tidy.length - 1])) tidy.pop()
  return tidy
}

/** How many entries a person can act on (items, groups, submenus, rows). A menu with 0 is not drawn. */
export function usableCount(entries: readonly MenuEntry[]): number {
  return cleanEntries(entries).filter(isActionable).length
}

/** The answers of the entries that can be greyed: the commands, groups and submenus of the menu itself. */
function answersOf(clean: readonly MenuSpec[]): (ControlAnswer | undefined)[] {
  const answers: (ControlAnswer | undefined)[] = []
  for (const spec of clean.filter(isActionable)) {
    const kind = kindOf(spec)
    if (kind === 'section') {
      // every item of a section greyed for one reason counts with the section's answer
      const section = spec as MenuSectionSpec
      const inner = answersOf(cleanEntries(section.items))
      answers.push(...(section.availability && section.availability.state !== 'ready' ? inner.map(() => section.availability) : inner))
    } else answers.push(kind === 'row' ? undefined : (spec as MenuItemSpec).availability)
  }
  return answers
}

/** The one reason that greys EVERY entry of this menu, or null (see the file comment). */
export function menuCommonGrey(entries: readonly MenuEntry[]): GreyAnswer | null {
  return commonGrey(answersOf(cleanEntries(entries)))
}

/** Which columns the labels need so that items with and without a check mark or an icon line up. */
export function menuColumns(entries: readonly MenuEntry[]): { reserveMark: boolean; reserveIcon: boolean } {
  let reserveMark = false
  let reserveIcon = false
  const walk = (list: readonly MenuSpec[]) => {
    for (const spec of list) {
      const kind = kindOf(spec)
      if (kind === 'item') {
        const item = spec as MenuItemSpec
        if (item.checked !== undefined) reserveMark = true
        if (item.icon) reserveIcon = true
      } else if (kind === 'section') {
        walk(cleanEntries((spec as MenuSectionSpec).items))
      } else if (kind === 'group' || kind === 'submenu') {
        // Inside a group or a submenu the icon column of the group follows its own items; a group row itself counts.
        if ((spec as MenuGroupSpec).icon) reserveIcon = true
      }
    }
  }
  walk(cleanEntries(entries))
  return { reserveMark, reserveIcon }
}

/** The spec without the two fields that only steer this file (`type`, `hidden`). */
function withoutMeta<T extends { type?: string; hidden?: boolean }>(spec: T): Omit<T, 'type' | 'hidden'> {
  const { type, hidden, ...rest } = spec
  void type
  void hidden
  return rest
}

/** Draw the entries (cleaned). */
export function renderEntries(entries: readonly MenuEntry[]): ReactNode[] {
  return cleanEntries(entries).map((spec, index) => {
    switch (kindOf(spec)) {
      case 'separator': return <MenuSeparator key={`s${index}`} />
      case 'label': return <MenuLabel key={`l${index}`}>{(spec as MenuLabelSpec).label}</MenuLabel>
      case 'row': {
        const row = spec as MenuRowSpec
        return <MenuRow key={`r${index}`} label={row.label} className={row.className}>{row.render()}</MenuRow>
      }
      case 'section': {
        const { items, ...section } = withoutMeta(spec as MenuSectionSpec)
        return <MenuSection key={`n${index}`} {...section}>{renderEntries(items)}</MenuSection>
      }
      case 'group': {
        const { items, ...group } = withoutMeta(spec as MenuGroupSpec)
        return <MenuGroup key={`g${index}`} {...group}>{renderEntries(items)}</MenuGroup>
      }
      case 'submenu': {
        const { items, ...submenu } = withoutMeta(spec as MenuSubmenuSpec)
        return <MenuSubmenu key={`m${index}`} {...submenu}>{renderEntries(items)}</MenuSubmenu>
      }
      default: {
        const { label, ...item } = withoutMeta(spec as MenuItemSpec)
        return <MenuItem key={`i${index}`} {...(item as Omit<MenuItemProps, 'children'>)}>{label}</MenuItem>
      }
    }
  })
}
