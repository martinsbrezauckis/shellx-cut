import { useMediaUrl } from './MediaImage'

/** Resolve a read-only picture URL without placing the editor session in the URL. */
export function useEditorMediaUrl(resource: string | null | undefined, onFailure: (message: string) => void): string | undefined {
  return useMediaUrl(resource, onFailure)
}
