// Bind a native editor media element to one scoped resource and renew on a
// later seek. Browser editor URLs keep their current route in this B0 slice.
import { useEffect, useRef, type RefObject } from 'react'
import { editorMedia } from './editorMedia'
import { releaseMediaElement } from './mediaElementRelease'
import { isTauri } from './tauri'

const owners = new WeakMap<HTMLMediaElement, object>()

export function useEditorMediaElement(
  ref: RefObject<HTMLMediaElement | null>,
  resource: string | null | undefined,
  onFailure: (message: string) => void,
): string | undefined {
  const native = isTauri()
  const failure = useRef(onFailure)
  failure.current = onFailure
  useEffect(() => {
    if (!native || !resource) return undefined
    const element = ref.current
    if (!element) return undefined
    const owner = {}
    owners.set(element, owner)
    let active = true
    let dispose: (() => void) | null = null
    let failureReported = false
    const abort = new AbortController()
    void editorMedia.bindMedia(element, resource, error => {
      failureReported = true
      failure.current(error.message)
    }, abort.signal)
      .then(binding => { if (active) dispose = binding.dispose; else binding.dispose() })
      .catch(error => { if (active && !failureReported) failure.current(error instanceof Error ? error.message : 'Cut media could not be loaded.') })
    return () => {
      active = false
      abort.abort()
      dispose?.()
      if (owners.get(element) === owner) {
        owners.delete(element)
        releaseMediaElement(element)
      }
    }
  }, [native, ref, resource])
  return native ? undefined : resource ?? undefined
}
