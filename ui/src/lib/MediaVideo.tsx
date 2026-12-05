import { forwardRef, useEffect, useRef } from 'react'
import type { Ref, VideoHTMLAttributes } from 'react'
import { releaseMediaElement } from './mediaElementRelease'
import { useEditorMediaElement } from './useEditorMediaElement'
import { toast } from '../ds/feedback'

type Props = VideoHTMLAttributes<HTMLVideoElement> & { onMediaFailure?: (message: string) => void }

function assignRef(ref: Ref<HTMLVideoElement> | undefined, video: HTMLVideoElement | null) {
  if (typeof ref === 'function') ref(video)
  else if (ref) ref.current = video
}

export const MediaVideo = forwardRef<HTMLVideoElement, Props>(function MediaVideo(
  { src, onMediaFailure, ...props }, forwardedRef,
) {
  const video = useRef<HTMLVideoElement>(null)
  const resolved = useEditorMediaElement(video, src, onMediaFailure ?? (message => toast.show({ tone: 'error', text: message })))
  useEffect(() => {
    const element = video.current
    return () => { if (element) releaseMediaElement(element) }
  }, [])
  return <video {...props} ref={(node) => { video.current = node; assignRef(forwardedRef, node) }} src={resolved} />
})
