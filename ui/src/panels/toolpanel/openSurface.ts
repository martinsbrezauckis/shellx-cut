// panels/toolpanel/openSurface — the step of a modal tool panel that sends the person elsewhere ([Open Projects],
// [Open Transcript]): close the drawer first, then open the surface, so the page behind is not left inert.
import { OPEN_SURFACE_EVENT } from '../../ds/base'

export function closeThenOpenSurface(surface: string, close: () => void): void {
  close()
  document.dispatchEvent(new CustomEvent(OPEN_SURFACE_EVENT, { detail: { id: surface } }))
}
