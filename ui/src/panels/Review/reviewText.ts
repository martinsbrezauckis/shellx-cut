// panels/Review/reviewText.ts — the person's words for names the engine uses
// (F5, coordinator's GO). The raw name always stays in a data-cut-* attribute
// for agents and tests; this file is only what is READ on screen.

const CHECK_NAMES: Record<string, string> = {
  lufs: 'Loudness',
  black_or_frozen_frames: 'Black or frozen picture',
  uniform_border: 'Picture border',
  silence_at_edges: 'Silence at the start and end',
  duration_matches_receipt: 'Length matches the render',
  duration_matches_edl: 'Length matches the timeline',
  cut_on_word: 'Cuts land between words',
  caption_presence: 'Captions present',
  sources_decodable: 'Sources can be read',
  footage_profile: 'Content type',
}

/** "black_or_frozen_frames" -> "Black or frozen picture"; unknown names become plain words. */
export function checkLabel(name: string): string {
  if (CHECK_NAMES[name]) return CHECK_NAMES[name]
  const words = name.replaceAll('_', ' ').trim()
  return words ? words[0].toUpperCase() + words.slice(1) : name
}

const VIA_WORDS: Record<string, string> = {
  ui: 'in the editor',
  mcp: 'through an assistant',
  internal: 'by Cut itself',
  cli: 'from the command line',
  test: 'in a test',
}

/** The "via <route>" line of an edit row, in the person's words. */
export function viaLabel(via: string | undefined | null): string {
  if (!via) return 'by Cut'
  return VIA_WORDS[via] ?? `through ${via}`
}

/** The cost line of a visual review: sense words in plain language. */
export function senseLabel(listened: boolean | undefined): string {
  return listened ? 'Heard and watched' : 'Picture only'
}
