export function recordingResultTitle(
  outcome: 'saved' | 'processing' | 'partial' | 'recovery',
  raw: boolean,
  standaloneSaved: boolean,
): string {
  if (outcome === 'saved') {
    if (raw) return 'Unedited raw MP4 saved'
    return standaloneSaved ? 'Polished MP4 saved' : 'Editable clip added to current project'
  }
  if (outcome === 'processing') return 'Finishing your recording'
  return outcome === 'recovery' ? 'Stop needs attention' : 'Recording needs attention'
}
