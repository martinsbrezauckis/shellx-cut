import type { ReactNode } from 'react'

/** What every family's `ui/src/ds/<family>/sheet.tsx` exports as `sheet`. The
 * sheet page (the test page that draws every shared component) finds every such file
 * by a glob import: a family adds its file and edits nothing shared. Each
 * example is drawn on the page theme (Dark or Light) and again inside the dark
 * media scope. Examples are real components with fixed props (forced states via
 * props such as a tooltip's `open`), never screenshots of the app. */
export interface SheetExample {
  /** The specimen's stable name: `<family>/<kebab-name>`, unique on the sheet. The manifest
   * of the sheet names its states by this id, the sheet page puts it in the DOM
   * (`data-ds-specimen-id`), and the freshness test keys its snapshot by it. Never reuse an id for another picture. */
  id: string
  /** What it shows, in plain words ("Tooltip, reason, forced open"). */
  title: string
  render: () => ReactNode
  /** Takes a whole row (wide examples: a narrow-parent test strip). */
  wide?: boolean
}

export interface SheetFamily {
  /** The family folder name: base, controls, inputs, overlays, feedback, containers. */
  family: string
  examples: readonly SheetExample[]
}
