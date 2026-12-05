import { forwardRef, useEffect, useRef, useState } from 'react'
import type { ImgHTMLAttributes, Ref } from 'react'
import { editorMedia } from './editorMedia'
import { safeMediaPath } from './mediaUrl'
import { toast } from '../ds/feedback'

type Props = ImgHTMLAttributes<HTMLImageElement>

function assignRef(ref: Ref<HTMLImageElement> | undefined, image: HTMLImageElement | null) {
  if (typeof ref === 'function') ref(image)
  else if (ref) ref.current = image
}

const mintable = (src: string | null | undefined) => safeMediaPath(src)?.split('#', 1)[0]
const reportMediaFailure = (message: string) => toast.show({ tone: 'error', text: message, key: 'media-link-error' })

/** An engine image gets an opaque, short-lived URL before the browser loads it. */
export const MediaImage = forwardRef<HTMLImageElement, Props>(function MediaImage(
  { src, onError, ...props }, forwardedRef,
) {
  const resource = mintable(src)
  const [resolved, setResolved] = useState<{ source: string | undefined; url: string | undefined }>()
  const expires = useRef(0)
  const renewing = useRef(false)
  const generation = useRef(0)
  const image = useRef<HTMLImageElement | null>(null)
  useEffect(() => {
    generation.current += 1
    if (!resource) { setResolved(undefined); return }
    let active = true
    setResolved({ source: src, url: undefined })
    const renew = async () => {
      try {
        const ticket = await editorMedia.mint(resource)
        if (active) {
          expires.current = ticket.expiresAt
          setResolved({ source: src, url: ticket.url })
        }
      } catch (error) {
        if (active) {
          expires.current = Infinity
          reportMediaFailure(error instanceof Error ? error.message : 'Cut could not open this picture.')
          if (onError) image.current?.dispatchEvent(new Event('error'))
        }
      }
    }
    void renew()
    return () => { active = false }
  }, [resource, src])
  const ticketUrl = resolved && resolved.source === src ? resolved.url : undefined
  return <img {...props} ref={(node) => { image.current = node; assignRef(forwardedRef, node) }}
    src={resource ? ticketUrl : src} onError={(event) => {
      if (resource && Date.now() >= expires.current && !renewing.current) {
        const current = generation.current
        renewing.current = true
        void editorMedia.mint(resource).then((ticket) => {
          if (current === generation.current) {
            expires.current = ticket.expiresAt
            setResolved({ source: src, url: ticket.url })
          }
        }).catch((error) => {
          reportMediaFailure(error instanceof Error ? error.message : 'Cut could not reload this picture.')
          onError?.(event)
        }).finally(() => { renewing.current = false })
      } else if (onError) onError(event)
      else reportMediaFailure('Cut could not display this picture. Try again.')
    }} />
})

/** CSS backgrounds and off-DOM Image probes use the same scoped capability. */
export function useMediaUrl(src: string | null | undefined, onFailure: (message: string) => void = reportMediaFailure): string | undefined {
  const failure = useRef(onFailure)
  failure.current = onFailure
  const resource = mintable(src)
  const [resolved, setResolved] = useState<{ source: string | null | undefined; url: string | undefined }>()
  useEffect(() => {
    if (!resource) { setResolved(undefined); return }
    let active = true
    let timer: ReturnType<typeof setTimeout> | undefined
    const renew = async () => {
      try {
        const ticket = await editorMedia.mint(resource)
        if (!active) return
        setResolved({ source: src, url: ticket.url })
        if (Number.isFinite(ticket.expiresAt)) {
          timer = setTimeout(renew, Math.max(1000, ticket.expiresAt - Date.now()))
        }
      } catch (error) {
        if (!active) return
        failure.current(error instanceof Error ? error.message : 'Cut could not open this media.')
        setResolved(previous => previous?.source === src ? previous : { source: src, url: undefined })
        timer = setTimeout(renew, 5000)
      }
    }
    setResolved({ source: src, url: undefined })
    void renew()
    return () => { active = false; if (timer) clearTimeout(timer) }
  }, [resource, src])
  if (!resource) return src ?? undefined
  return resolved && resolved.source === src ? resolved.url : undefined
}
