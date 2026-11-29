// The Transcript header's search field: when does it have room for its whole hint?
// A field too narrow for its hint is not a field (joins1 item 3): below this width the header
// shows a search button that opens the field over the row, so nothing is ever cut.

/** The narrowest the inline field may be: the glyph, "find phrase…" at the small field size, the clear button and the paddings. */
export const SEARCH_INLINE_MIN_PX = 150

/** Room the field would get in the header: the header's inner width, minus the other items and the gaps between all items. */
export function searchRoomPx(innerWidth: number, otherWidths: readonly number[], gap: number, itemCount: number): number {
  const others = otherWidths.reduce((sum, width) => sum + width, 0)
  return innerWidth - others - gap * Math.max(0, itemCount - 1)
}

/** True when the field is drawn inline (its whole hint fits); false when the search button stands in for it. */
export function searchIsInline(room: number): boolean {
  return room >= SEARCH_INLINE_MIN_PX
}
