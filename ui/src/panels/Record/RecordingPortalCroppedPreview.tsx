import { useEffect, useRef } from 'react'
import type { RecordingRegionRect } from './recordingRegionSelection'

export interface RecordingPortalCrop {
  frameUrl: string
  streamWidth: number
  streamHeight: number
  rect: RecordingRegionRect
}

/** Draw the chosen pixels from the SAME bounded live Portal frame, only in memory. */
export function RecordingPortalCroppedPreview({ crop }: { crop: RecordingPortalCrop }) {
  const canvas = useRef<HTMLCanvasElement | null>(null)
  useEffect(() => {
    let stale = false
    const image = new Image()
    image.onload = () => {
      const target = canvas.current
      if (stale || !target || !image.naturalWidth || !image.naturalHeight) return
      const scaleX = image.naturalWidth / crop.streamWidth
      const scaleY = image.naturalHeight / crop.streamHeight
      target.width = Math.max(1, Math.round(crop.rect.width * scaleX))
      target.height = Math.max(1, Math.round(crop.rect.height * scaleY))
      target.getContext('2d')?.drawImage(image, crop.rect.left * scaleX, crop.rect.top * scaleY,
        crop.rect.width * scaleX, crop.rect.height * scaleY, 0, 0, target.width, target.height)
    }
    image.src = crop.frameUrl
    return () => { stale = true; image.onload = null; image.src = '' }
  }, [crop.frameUrl, crop.streamWidth, crop.streamHeight, crop.rect.left, crop.rect.top, crop.rect.width, crop.rect.height])
  return <canvas ref={canvas} className="rec-studio-preview__native-frame" style={{ objectFit: 'contain' }}
    role="img" aria-label="Current preview of only the selected display area" data-cut-rec-native-preview-frame data-cut-rec-portal-cropped-preview />
}
