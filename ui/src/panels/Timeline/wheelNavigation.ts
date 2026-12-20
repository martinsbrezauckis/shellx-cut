/** Ordinary wheels over track headers move through tracks. Horizontal trackpad
 * gestures still pan through time, including when started over a header. */
export function wheelPan(input: { header: boolean; shift: boolean; deltaX: number; deltaY: number }, clamp: number): { axis: 'vertical' | 'horizontal'; delta: number } {
  // WebKitGTK moves Shift+wheel motion to deltaX. Prefer the vertical
  // component when the device supplies both axes.
  if (input.shift) return { axis: 'vertical', delta: input.deltaY || input.deltaX }
  if (input.header && Math.abs(input.deltaY) >= Math.abs(input.deltaX)) {
    return { axis: 'vertical', delta: input.deltaY }
  }
  const delta = Math.abs(input.deltaX) > Math.abs(input.deltaY) ? input.deltaX : input.deltaY
  return { axis: 'horizontal', delta: Math.sign(delta) * Math.min(Math.abs(delta), clamp) }
}
