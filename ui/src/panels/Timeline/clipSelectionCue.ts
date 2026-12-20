export function clipSelectionCue(selected: boolean): string {
  return selected
    ? 'Selected clip. Click the ruler above tracks to move the playhead.'
    : 'Click to select. Click the ruler above tracks to move the playhead.'
}
