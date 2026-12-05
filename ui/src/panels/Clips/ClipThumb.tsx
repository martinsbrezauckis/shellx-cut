import { useEffect, useState } from 'react'
import { Thumb } from '../../ds/containers'
import { scopeMediaUrl } from '../../lib/mediaScope'
import { takeThumbTurn } from './thumbTurns'
import { useMediaUrl } from '../../lib/MediaImage'

/** One suggestion's frame. Cards take turns asking for it (thumbTurns); the shared Thumb shows the picture, a
 * spinner while it waits, and the video glyph when the frame cannot be loaded. */
export default function ClipThumb({ atMs }: { atMs: number }) {
  const [resource, setResource] = useState<string | null>(null)
  const [failed, setFailed] = useState(false)
  const [release, setRelease] = useState<(() => void) | null>(null)
  const src = useMediaUrl(resource, () => { setFailed(true); release?.() })

  useEffect(() => {
    let cancelled = false
    const turn = takeThumbTurn()
    setResource(null)
    setFailed(false)
    setRelease(() => turn.release)
    void turn.ready.then(() => {
      if (!cancelled) setResource(scopeMediaUrl(`/api/frame?at_ms=${atMs}&h=120`))
    })
    return () => {
      cancelled = true
      turn.release()
    }
  }, [atMs])

  // The turn is held until the frame has loaded or failed; a probe image watches the same address the Thumb draws.
  useEffect(() => {
    if (!src) return
    const probe = new Image()
    probe.onload = () => release?.()
    probe.onerror = () => { setFailed(true); release?.() }
    probe.src = src
    return () => { probe.onload = null; probe.onerror = null }
  }, [src, release])

  return (
    <Thumb
      size="md"
      kind="video"
      state={!src && !failed ? 'loading' : failed ? 'missing' : 'ready'}
      src={src ?? undefined}
      alt="A frame from this moment"
      data-cut-clip-thumb-wrap
      data-cut-thumb-error={failed ? 'true' : undefined}
      data-cut-clip-thumb
      onImageError={() => { setFailed(true); release?.() }}
    />
  )
}
