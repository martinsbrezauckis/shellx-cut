// When a tooltip opens and closes (design contract "Tooltip"), as a small state
// machine with an injectable clock so tests run it without a browser.
//
//   pointer enters the control   opens after TIP_DELAY_MS
//                                 at once when another tooltip is open or one
//                                 closed less than TIP_SKIP_MS ago (moving
//                                 between neighbours)
//   pointer leaves               closes after TIP_GRACE_MS, kept open while the
//                                 pointer is on the tooltip itself (WCAG 1.4.13:
//                                 the person can move onto it to read it)
//   keyboard focus               at once
//   asked from code (show)       at once (a greyed control was activated)
//   blur, Escape, dismiss        at once
// Only one tooltip of the group is open: opening one closes the other at once.
// These are behaviour timings of the contract, not visual tokens.

export const TIP_DELAY_MS = 500
export const TIP_SKIP_MS = 300
export const TIP_GRACE_MS = 100

export interface TipClock {
  now(): number
  set(run: () => void, ms: number): unknown
  clear(handle: unknown): void
}

export const realClock: TipClock = {
  now: () => Date.now(),
  set: (run, ms) => setTimeout(run, ms),
  clear: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
}

/** Tooltips that share the "warm" state (one per app; tests make their own). */
export interface TipGroup { active: TipTiming | null; lastClosedAt: number }
export const appTipGroup: TipGroup = { active: null, lastClosedAt: Number.NEGATIVE_INFINITY }

export interface TipTiming {
  pointerEnter(): void
  pointerLeave(): void
  /** The pointer is on the tooltip (cancels a pending close) / left it. */
  tipEnter(): void
  tipLeave(): void
  focusVisible(): void
  blur(): void
  /** Escape, a pointer press on the control, the control going away. */
  dismiss(): void
  /** From code: open at once and stay until leave, blur, Escape or dismiss. */
  show(): void
  isOpen(): boolean
}

export function createTipTiming(onChange: (open: boolean) => void, clock: TipClock = realClock, group: TipGroup = appTipGroup): TipTiming {
  let open = false
  let timer: unknown = null
  const cancel = () => {
    if (timer !== null) clock.clear(timer)
    timer = null
  }
  const setOpen = (next: boolean) => {
    cancel()
    if (open === next) return
    open = next
    if (next) {
      const other = group.active
      group.active = self
      if (other && other !== self) other.dismiss()
    } else {
      if (group.active === self) group.active = null
      group.lastClosedAt = clock.now()
    }
    onChange(next)
  }
  const later = (next: boolean, ms: number) => {
    cancel()
    timer = clock.set(() => { timer = null; setOpen(next) }, ms)
  }
  const self: TipTiming = {
    pointerEnter() {
      if (open) return cancel()
      const warm = group.active !== null || clock.now() - group.lastClosedAt < TIP_SKIP_MS
      if (warm) setOpen(true)
      else later(true, TIP_DELAY_MS)
    },
    pointerLeave() {
      if (open) later(false, TIP_GRACE_MS)
      else cancel()
    },
    tipEnter() { if (open) cancel() },
    tipLeave() { if (open) later(false, TIP_GRACE_MS) },
    focusVisible() { setOpen(true) },
    blur() { setOpen(false) },
    dismiss() { setOpen(false) },
    show() { setOpen(true) },
    isOpen: () => open,
  }
  return self
}
