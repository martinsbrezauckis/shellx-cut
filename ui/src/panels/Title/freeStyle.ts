/** The engine's free-title default is 7% of the project height. Keep the
 * editable starting value inside the engine's accepted 1–512 px range. */
export function defaultFreeTitleSize(height: number): number {
  return Math.min(512, Math.max(1, Math.round(height * 0.07)))
}

/** Forward the chosen look to title.add without changing the engine's units. */
export function freeTitleStyle(fontPx: number, color: string, background: boolean) {
  return { font_px: fontPx, color, bg: background }
}

/** Project pixels scaled to the contain-fitted preview frame, not the drawer. */
export function freeTitlePreviewFontSize(fontPx: number, projectHeight: number, stageHeight: number): number {
  if (!Number.isFinite(fontPx) || !Number.isFinite(projectHeight) || !Number.isFinite(stageHeight) ||
      fontPx <= 0 || projectHeight <= 0 || stageHeight <= 0) return 1
  return Math.max(1, fontPx * stageHeight / projectHeight)
}
