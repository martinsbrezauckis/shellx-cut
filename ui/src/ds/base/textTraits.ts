// THE ONE RULE for what the system may do to text typed into a field (macOS web views capitalize, correct and
// autofill typed text unless a field says it is not prose; a clip id "c1" came back as "C1").
//
//   EXACT (the default): the text is an identifier or a value the program reads back: ids, clip and track names used as
//     references, file names and paths, model names, URLs, keys, numbers, timecodes, hex colors, search and find boxes,
//     command input. The system gets no say: no capital letters added, no corrections, no autofill, no spell check.
//   PROSE (`prose` on the field): a person writes words for people: prompts, notes, comments, descriptions, chat, caption
//     and title text, names meant as words. The system's help stays on (the browser's own default).
//
// A field that is not marked prose is exact, so a new field cannot be "corrected" by accident. A caller's own attribute
// (autoComplete, spellCheck, autoCapitalize, autoCorrect) always wins over this default.

export interface TextTraits {
  autoCapitalize?: string
  autoCorrect?: string
  autoComplete?: string
  spellCheck?: boolean
}

/** What an exact field carries. */
export const EXACT_TEXT_TRAITS: Readonly<TextTraits> = Object.freeze({
  autoCapitalize: 'off', autoCorrect: 'off', autoComplete: 'off', spellCheck: false,
})

/** The default attributes for a field: all four off for an exact field, none for a prose field. Spread it BEFORE the caller's props. */
export function textTraits(prose?: boolean): TextTraits {
  return prose ? {} : { ...EXACT_TEXT_TRAITS }
}
