// app/shellColumns.ts — the widths of the three editor columns (left panel, center preview, right rail) as one pure function.
//
// Why it exists (release 0.6.200, round 2, Windows 1366 x 768): the Properties rail is drawn over the editor (position: absolute,
// shell.css .app__rail--overlay) in every window narrower than 1600 px, and only a window of 1600 px or more kept the preview
// out from under it. At 1366 px the preview kept its full width, so the right part of the picture, of the caption and of the
// empty state lay under the rail. The center is now always exactly the room that is left.
//
// The order in which the layout gives way when the room is short (read from the floors the shell already had, shell.css):
//   1. the left panel shrinks, down to its floor (320 px; 260 px in a window of 1279 px or less);
//   2. the rail narrows, down to its own minimum (345 px, the drag floor of useLayout);
//   3. only if the center would still be under its floor (never at a window the app allows: 1100 px and wider) the rail floats
//      over the center again (reserve 0), as it did before.
// A persisted width that no longer fits (a left share saved in a big window, a 480 px rail) is clamped here, on every render.

export const LEFT_FLOOR = 320
export const LEFT_FLOOR_COMPACT = 260
export const CENTER_FLOOR = 480
export const CENTER_FLOOR_COMPACT = 380
export const RAIL_FLOOR = 345
export const RAIL_CEILING = 480
export const RAIL_CEILING_COMPACT = 345
/** The splitter between left panel and center, and between center and a pinned rail (ds .ds-resizer--x). */
export const DIVIDER_PX = 1
/** Window width at and under which the shell uses its compact floors (shell.css @media (max-width: 1279px)). */
export const COMPACT_MAX_WIDTH = 1279

export type RailMode = 'none' | 'overlay' | 'pinned'

export interface ShellColumnsInput {
  /** Width of the row the three columns share (the middle row's content width). */
  middleW: number
  /** Saved left share of the editor column (useLayout txFrac). */
  txFrac: number
  /** Saved rail width in px (useLayout railW). */
  railW: number
  rail: RailMode
  /** The left panel is collapsed to its edge tab: the center takes its place. */
  leftCollapsed?: boolean
  /** Window of COMPACT_MAX_WIDTH px or less. */
  compact: boolean
}

export interface ShellColumns {
  left: number
  center: number
  /** The rail's width (0 with no rail). */
  rail: number
  /** Width the center keeps clear at its right for a rail drawn over the editor (0 unless the rail overlays and fits beside). */
  reserve: number
  /** True when the center is under its floor even after both give-ways (the rail then floats over it). */
  floats: boolean
}

const clamp = (value: number, low: number, high: number) => Math.min(high, Math.max(low, value))

export function shellColumns(input: ShellColumnsInput): ShellColumns {
  const { middleW, txFrac, railW, rail, compact } = input
  const leftFloor = input.leftCollapsed ? 0 : compact ? LEFT_FLOOR_COMPACT : LEFT_FLOOR
  const leftDivider = input.leftCollapsed ? 0 : DIVIDER_PX
  const centerFloor = compact ? CENTER_FLOOR_COMPACT : CENTER_FLOOR
  const ceiling = compact ? RAIL_CEILING_COMPACT : RAIL_CEILING
  const room = Math.max(0, middleW)
  if (rail === 'none') {
    const left = input.leftCollapsed ? 0 : clamp(txFrac * room, leftFloor, Math.max(leftFloor, room - centerFloor - leftDivider))
    return { left, center: Math.max(0, room - left - leftDivider), rail: 0, reserve: 0, floats: false }
  }
  const railDivider = rail === 'pinned' ? DIVIDER_PX : 0
  // Give-way 2: the widest rail that still leaves the left panel at its floor and the center at its floor.
  const fits = room - leftFloor - leftDivider - centerFloor - railDivider
  const floats = fits < RAIL_FLOOR
  const railPx = floats ? clamp(railW, RAIL_FLOOR, ceiling) : clamp(railW, RAIL_FLOOR, Math.min(ceiling, fits))
  const reserve = rail === 'overlay' && !floats ? railPx : 0
  // The row the left panel and the center share: all of it when the rail floats, the rest after a pinned rail.
  const shared = rail === 'pinned' ? room - railPx - railDivider : room
  const available = shared - reserve
  // Give-way 1: the left panel gives up width first, down to its floor.
  const left = input.leftCollapsed ? 0 : clamp(txFrac * shared, leftFloor, Math.max(leftFloor, available - centerFloor - leftDivider))
  return { left, center: Math.max(0, available - left - leftDivider), rail: railPx, reserve, floats }
}
