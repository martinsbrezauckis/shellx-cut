import { useLayoutEffect, useState, type CSSProperties, type RefObject } from 'react'
import type { Project } from '../../lib/client'
import type { ActiveVideo } from './model'
import type { DeckSlot } from './baseDeckPlan'

// Some decoders guess the YUV matrix from the decoded height even when the
// file names its matrix but omits primaries or transfer. A 540p proxy of an
// untagged HD clip also needs the ORIGINAL size rule used in video_color.rs.
export type SdrMatrix = 'bt709' | 'bt470bg'

export function pausedSourceMatrix(probe: unknown): SdrMatrix | undefined {
  const streams = (probe as { raw?: { streams?: unknown } } | undefined)?.raw?.streams
  if (!Array.isArray(streams)) return
  const stream = streams.find(s => s?.codec_type === 'video' && !s.disposition?.attached_pic)
  if (!stream || !/^(yuv|yuyv|uyvy|nv|p0)/.test(stream.pix_fmt)) return
  if (stream.color_transfer === 'smpte2084' || stream.color_transfer === 'arib-std-b67') return
  switch (stream.color_space) {
    case 'bt709': return 'bt709'
    case 'smpte170m':
    case 'bt470bg': return 'bt470bg'
    case undefined:
    case 'unknown':
    case 'unspecified':
      if (stream.width > 0 && stream.height > 0) return stream.width >= 1280 || stream.height >= 720 ? 'bt709' : 'bt470bg'
  }
}

export type PausedSource = { assetId: string; matrix?: SdrMatrix; opaque: boolean; live709?: boolean; gtk709?: boolean }

// GTK may need a paint to reveal a hidden decoder on Play. It is safe to
// keep it under a settled canvas only if the picture cannot carry alpha.
// Limit this to one unambiguous AVC stream. Other formats keep the guard.
export function opaqueAvc(probe: unknown): boolean {
  return plainAvc(probe)?.single === true
}

// Playing an ordinary AVC clip with audio uses the same video planes.
// Keep the stricter single-stream requirement for the GTK pause guard.
function plainAvc(probe: unknown) {
  const media = probe as { kind?: string; raw?: {
    streams?: unknown
    stream_groups?: unknown
    format?: { nb_streams?: number; nb_stream_groups?: number; tags?: unknown }
  } } | undefined
  const { streams, format, stream_groups: groups } = media?.raw ?? {}
  if (media?.kind !== 'video' || !Array.isArray(streams) || streams.length === 0
    || format?.nb_streams !== streams.length || format.nb_stream_groups !== 0 || (groups != null && (!Array.isArray(groups) || groups.length))) return
  const pictures = streams.filter(s => s?.codec_type !== 'audio')
  if (pictures.length !== 1) return
  const stream = pictures[0]
  const flags = stream?.disposition
  if (stream?.codec_type !== 'video' || stream.codec_name !== 'h264' || stream.codec_tag_string !== 'avc1'
    || stream.pix_fmt !== 'yuv420p' || flags?.attached_pic !== 0 || flags.dependent !== 0 || flags.multilayer !== 0
    || flags.still_image !== 0 || flags.timed_thumbnails !== 0 || stream.side_data_list != null) return
  const extraPlane = /alpha|aux/i
  if (Object.keys(stream).some(key => extraPlane.test(key))) return
  if (![stream.tags, format.tags].every(tags => tags == null || (typeof tags === 'object' && !Array.isArray(tags)
    && Object.entries(tags).every(([key, value]) => typeof value === 'string' && !extraPlane.test(key) && !extraPlane.test(value))))) return
  return { stream, single: streams.length === 1 }
}

export function pausedSourceInfo(video: ActiveVideo, project: Project | null): PausedSource {
  const probe = project?.assets[video.assetId]?.probe
  const matrix = pausedSourceMatrix(probe)
  const avc = plainAvc(probe)
  const stream = avc?.stream
  const live709 = !!stream && matrix === 'bt709' && !video.transform && !video.reverse
    && video.speed === 1 && video.freezeAtMs == null && stream.chroma_location === 'left'
    && (stream.color_range == null || stream.color_range === 'tv')
    && (stream.color_transfer == null || stream.color_transfer === 'bt709')
    && (stream.color_primaries == null || stream.color_primaries === 'bt709')
  const gtk709 = live709 && video.kind === 'source' && stream.color_space === 'bt709' && stream.color_range === 'tv'
    && stream.color_transfer === 'bt709' && stream.color_primaries === 'bt709'
  return { assetId: video.assetId, matrix, opaque: video.kind === 'source' && !!avc?.single, live709, gtk709 }
}

/** Reinterpret the original YUV planes, before the decoder's RGB conversion
 * clips saturated channels. Leave the video visible on unsupported webviews,
 * hardware-only surfaces or a seek while the copy is pending. */
async function correctPausedColor(
  video: HTMLVideoElement, canvas: HTMLCanvasElement, matrix: SdrMatrix, current: () => boolean,
): Promise<boolean> {
  if (typeof VideoFrame === 'undefined') return false
  let frame: VideoFrame | undefined
  let corrected: VideoFrame | undefined
  try {
    frame = new VideoFrame(video)
    const actual = frame.colorSpace.matrix
    if (actual === matrix || (actual === 'smpte170m' && matrix === 'bt470bg')) return false
    const { format, visibleRect } = frame
    if (!format || !visibleRect || !['I420', 'NV12', 'I422', 'I444'].includes(format)) return false
    const size = frame.allocationSize()
    if (size > 32 * 1024 * 1024) return false
    const data = new Uint8Array(size)
    const layout = await frame.copyTo(data)
    if (!current() || !video.paused || video.seeking) return false
    corrected = new VideoFrame(data, {
      format, layout, codedWidth: visibleRect.width, codedHeight: visibleRect.height,
      timestamp: frame.timestamp, colorSpace: { ...frame.colorSpace.toJSON(), matrix },
    })
    const scale = Math.min(1, 1920 / video.videoWidth, 1080 / video.videoHeight)
    canvas.width = Math.max(1, Math.floor(video.videoWidth * scale))
    canvas.height = Math.max(1, Math.floor(video.videoHeight * scale))
    const context = canvas.getContext('2d')
    if (!context) return false
    context.drawImage(corrected, 0, 0, canvas.width, canvas.height)
    return true
  } catch {
    return false
  } finally {
    corrected?.close()
    frame?.close()
  }
}

/** Tie a correction to its paused sample and discard late decoder results. */
export function usePausedColorLayers({
  ref, canvasRef, slot, visible, usesCanvas, pausedAtMs, pausedSource, opacity,
}: {
  ref: RefObject<HTMLVideoElement | null>
  canvasRef: RefObject<HTMLCanvasElement | null>
  slot: DeckSlot | null
  visible: boolean
  usesCanvas: boolean
  pausedAtMs?: number
  pausedSource?: PausedSource
  opacity: CSSProperties['opacity']
}) {
  const [corrected, setCorrected] = useState(false)
  // The deck can retain a previous slot while a replacement settles.
  const source = slot?.video.assetId === pausedSource?.assetId ? pausedSource : undefined
  const pausedMatrix = source?.matrix
  const checkColor = visible && pausedAtMs !== undefined && !usesCanvas && !!pausedMatrix
  useLayoutEffect(() => {
    setCorrected(false)
    if (!checkColor || !ref.current || !canvasRef.current) return
    let current = true
    void correctPausedColor(ref.current, canvasRef.current, pausedMatrix, () => current).then(ok => {
      if (current && ok) setCorrected(true)
    })
    return () => { current = false }
  }, [checkColor, pausedMatrix, pausedAtMs, slot, ref, canvasRef])
  const showCanvas = usesCanvas || (checkColor && corrected)
  const opaque = slot?.video.kind === 'proxy' || (visible && source?.opaque)
  const hideVideo = showCanvas && ((opacity ?? 1) !== 1 || (usesCanvas && !opaque))
  return { checkColor, showCanvas, hideVideo }
}
