import { messageWithNextStep } from '../../lib/jobFailureText'

type Refusal = { message?: string | null; suggested_action?: string | null }

/** One notice for the completed import batch; causes are never displayed. */
export function importResultSentence(imported: number, refused: Refusal[], libraryMisses = 0): string | null {
  const success = imported ? `Imported ${imported} file${imported === 1 ? '' : 's'}${libraryMisses ? `; ${libraryMisses} were not added to Library` : ''}.` : ''
  if (!refused.length) return success || null
  const reason = messageWithNextStep(refused[0], 'The file could not be imported.')
  const remaining = refused.length - 1
  const detail = `${reason}${remaining ? ` And ${remaining} more files were not imported.` : ''}`
  return imported ? `${success} ${refused.length} file${refused.length === 1 ? ' was' : 's were'} not imported: ${detail}` : detail
}
