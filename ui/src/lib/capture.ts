// capture.ts — in-app screenshot capture for the ui.screenshot verb
// (UI contract: "ui.screenshot is a verification PRIMITIVE, not a nice-to-have").
//
// Role: when the server relays a screenshot request, capture a detached copy
// of the page. Decoded media and repaired backgrounds are inserted into that
// copy so the browser paints controls, overlays and clipping in page order.
// Missing media and repairs are reported in notes.
//
// getDisplayMedia is explicitly NOT used (UI contract — breaks headless-adjacent
// flows). Callers: events.ts (screenshot_request handler). Deps: html-to-image.

import { mediaSvg } from './captureClone'
import { atPreviewTime, previewContentRect, previewFrameUnverified } from './capturePreviewFrame'
import { OpaqueMediaCovers } from './captureOpaque'
import { TOTAL_BUDGET_MS, backgroundNotes, collectBackgrounds, repairBackgrounds } from './captureBackgrounds'

function visibleOpacity(el: Element, root: Element, view: Window): number {
  let alpha = 1
  for (let cur: Element | null = el; cur; cur = cur === root ? null : cur.parentElement) {
    const cs = view.getComputedStyle(cur)
    if (cs.display === 'none' || cs.visibility !== 'visible' || cs.contentVisibility === 'hidden') return 0
    const op = Number(cs.opacity)
    if (!Number.isFinite(op) || op <= 0) return 0
    alpha *= Math.min(1, op)
  }
  return alpha
}

/** What a capture returns — png as raw base64 (no data: prefix) + caveats. */
export interface CaptureResult {
  png_base64: string
  /** Human/agent-readable caveats: composited videos, skipped elements. */
  notes: string[]
  preview_frame_unverified?: boolean
}

/** Pipeline stage a capture failure is attributed to (structured error
 *  contract — ui.screenshot is a verification PRIMITIVE, so its failures must
 *  be diagnosable, never "[object Event]"). */
export type CaptureStage = 'root-missing' | 'dom-rasterize' | 'canvas-context' | 'png-encode'

/** A capture failure that names its pipeline stage + a human-readable detail.
 *  Thrown by captureApp(); events.ts relays {code, stage, message} to the
 *  server so the ui.screenshot verb can fail actionably. A raw html-to-image
 *  rejection can stringify to "[object Event]",
 *  hiding both the stage and the failing resource). */
export class CaptureError extends Error {
  readonly stage: CaptureStage
  constructor(stage: CaptureStage, detail: string) {
    super(`capture failed at ${stage}: ${detail}`)
    this.name = 'CaptureError'
    this.stage = stage
  }
}

/**
 * Normalize an unknown thrown/rejected value into a human-readable detail.
 * html-to-image rejects with the raw resource-load EVENT (its onerror
 * argument), whose default String() is the useless "[object Event]" — for
 * events, extract the event type and the failing element (tag + src/href) so
 * the error names the culprit resource. Exported for unit tests.
 */
export function captureFailureDetail(err: unknown): string {
  if (err instanceof Error) return err.message || String(err)
  if (typeof Event !== 'undefined' && err instanceof Event) {
    const parts = [`${err.type || 'unknown'} event`]
    const target = err.target as
      | (Partial<Pick<HTMLElement, 'tagName'>> & { src?: unknown; currentSrc?: unknown; href?: unknown })
      | null
    if (target && typeof target === 'object') {
      if (typeof target.tagName === 'string') parts.push(`on <${target.tagName.toLowerCase()}>`)
      const src = [target.currentSrc, target.src, target.href].find(
        (v): v is string => typeof v === 'string' && v.length > 0,
      )
      if (src) parts.push(`(${src})`)
    }
    return parts.join(' ')
  }
  return String(err)
}

/** Structured {stage, message} for any capture rejection — CaptureError keeps
 *  its stage; anything else (a bug before staging) is reported honestly as
 *  stage "unknown". Exported for events.ts (the WS error frame) and tests. */
export function describeCaptureError(err: unknown): { stage: string; message: string } {
  if (err instanceof CaptureError) return { stage: err.stage, message: err.message }
  return { stage: 'unknown', message: captureFailureDetail(err) }
}

/**
 * Wait (bounded) for a video to have a decodable current frame — a seek may
 * be in flight exactly when the screenshot lands. Resolves true when
 * readyState reaches HAVE_CURRENT_DATA and the seek has finished, false on timeout.
 */
function awaitFrame(video: HTMLVideoElement, timeoutMs = 600): Promise<boolean> {
  const ready = () => video.readyState >= 2 && !video.seeking
  if (ready()) return Promise.resolve(true)
  return new Promise((resolve) => {
    const done = (ok: boolean) => {
      video.removeEventListener('loadeddata', onReady)
      video.removeEventListener('seeked', onReady)
      clearTimeout(timer)
      resolve(ok)
    }
    const onReady = () => { if (ready()) done(true) }
    const timer = setTimeout(() => done(ready()), timeoutMs)
    video.addEventListener('loadeddata', onReady)
    video.addEventListener('seeked', onReady)
  })
}

/** The paused front video must have reached the source time for the playhead. */
function previewTimeReady(video: HTMLVideoElement, currentMs = video.currentTime * 1000): boolean {
  if (!video.hasAttribute('data-cut-video')) return true
  const stage = video.closest<HTMLElement>('[data-cut-preview-surface]')
  if (!stage) return false
  const rate = Number(stage.dataset.cutPreviewRate)
  if (!Number.isFinite(rate)) return false
  if (rate !== 0) return true
  const target = stage.dataset.cutPreviewSourceMs
  const frame = stage.dataset.cutPreviewFrameMs
  return target !== undefined && frame !== undefined && atPreviewTime(currentMs, Number(target), Number(frame))
}

async function awaitPreviewTime(video: HTMLVideoElement, deadline: number): Promise<boolean> {
  while (performance.now() < deadline) {
    if (!video.seeking && video.readyState >= 2 && previewTimeReady(video)) return true
    await new Promise(resolve => setTimeout(resolve, Math.min(40, Math.max(0, deadline - performance.now()))))
  }
  return !video.seeking && video.readyState >= 2 && previewTimeReady(video)
}

/** 1×1 transparent PNG — the fallback an inlined <img> rasterizes to when its
 * real source can't be fetched. Without it, html-to-image REJECTS the whole
 * capture on a single failed image load ([object Event]) — one broken poster
 * would blind the agent entirely. The poster region is reported in notes. */
const TRANSPARENT_PX =
  'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=='

function loadTempImage(img: HTMLImageElement, url: string): Promise<void> {
  return new Promise((resolve, reject) => {
    img.crossOrigin = 'anonymous'
    img.decoding = 'async'
    img.onload = () => {
      void img.decode().catch(() => {}).then(() => resolve())
    }
    // An iframe's Event is from another realm; normalize it before teardown.
    img.onerror = (ev) => reject(new Error(typeof ev === 'string' ? ev : `${ev.type || 'error'} event on <img> while decoding the app picture`))
    img.src = url
  })
}

async function rasterizeElementToCanvas(
  root: HTMLElement,
  skipped: Set<Element>,
  frames: Map<HTMLVideoElement | HTMLImageElement, string>,
  backgrounds?: Map<Element, string>,
  size?: { width: number, height: number, backgroundColor?: string },
): Promise<HTMLCanvasElement> {
  const backgroundColor = size?.backgroundColor ?? '#0a0a0a'
  // Keep data: SVGs origin-clean; blob: foreignObject pictures taint canvases.
  // Decode in a short-lived same-origin document: WebKit otherwise retains the
  // SVG's foreignObject document in the editor after the Image source is cleared.
  const svgDataUrl = await mediaSvg(root, frames, {
    pixelRatio: 1,
    ...(size ? { width: size.width, height: size.height } : {}),
    ...(backgroundColor !== 'transparent' ? { backgroundColor } : {}), // --bg; SVG rasterization defaults transparent
    // html-to-image keeps every fetched resource in a module-level cache keyed
    // by URL WITHOUT its query string. Project-scoped media URLs differ only
    // by `?p=<project scope>` (asset ids such as a1 repeat between projects),
    // so without this the first project's thumbnails would be pasted into
    // every later capture, and the agent's screenshot would show the wrong
    // project's pictures while the live window is correct.
    includeQueryParams: true,
    // Belt: a failed image fetch falls back to a transparent pixel.
    imagePlaceholder: TRANSPARENT_PX,
    // Exclude unavailable media and active audio/source nodes; the latter can
    // retain detached playback pipelines when cloned.
    filter: (el) =>
      !(skipped.has(el))
      && !(el instanceof HTMLAudioElement)
      && !(el instanceof HTMLSourceElement)
      && !(el instanceof HTMLTrackElement),
  }, backgrounds)
  // Only WebKit needs the isolated SVG decoder; other engines keep the
  // ordinary image path.
  const webkit = typeof navigator !== 'undefined' && /AppleWebKit/.test(navigator.userAgent) && !/Chrome|Chromium|Edg\//.test(navigator.userAgent)
  const decoder = webkit ? document.createElement('iframe') : null
  if (decoder) {
    decoder.setAttribute('aria-hidden', 'true')
    decoder.style.cssText = 'position:fixed;left:-10000px;top:0;width:1px;height:1px;border:0;pointer-events:none'
  }
  let img: HTMLImageElement | null = null
  let canvas: HTMLCanvasElement | null = null
  try {
    if (decoder) {
      document.body.appendChild(decoder)
      const decodingDocument = decoder.contentDocument
      if (!decodingDocument) throw new Error('the picture decoding view is unavailable')
      img = decodingDocument.createElement('img')
    } else img = new Image()
    await loadTempImage(img, svgDataUrl)
    const rect = root.getBoundingClientRect()
    const w = Math.max(1, Math.round(size?.width || img.naturalWidth || rect.width))
    const h = Math.max(1, Math.round(size?.height || img.naturalHeight || rect.height))
    canvas = document.createElement('canvas')
    canvas.width = w
    canvas.height = h
    const ctx = canvas.getContext('2d')
    if (ctx) {
      if (backgroundColor !== 'transparent') {
        ctx.fillStyle = backgroundColor
        ctx.fillRect(0, 0, w, h)
      }
      ctx.drawImage(img, 0, 0, w, h)
    }
    return canvas
  } catch (error) {
    if (canvas) { canvas.width = 0; canvas.height = 0 }
    throw error
  } finally {
    if (img) {
      img.onload = null
      img.onerror = null
      img.src = ''
      img.remove()
    }
    decoder?.remove()
  }
}

function appRootSize(appRoot: HTMLElement): { width: number, height: number } {
  const style = getComputedStyle(appRoot)
  const border = (value: string) => Number.parseFloat(value) || 0
  return {
    width: Math.max(1, Math.floor(appRoot.clientWidth + border(style.borderLeftWidth) + border(style.borderRightWidth))),
    height: Math.max(1, Math.floor(appRoot.clientHeight + border(style.borderTopWidth) + border(style.borderBottomWidth))),
  }
}

async function rasterizeRootToCanvas(
  appRoot: HTMLElement,
  layers: HTMLElement | null,
  skipped: Set<Element>,
  frames: Map<HTMLVideoElement | HTMLImageElement, string>,
  backgrounds?: Map<Element, string>,
): Promise<HTMLCanvasElement> {
  if (!layers?.childElementCount) {
    return await rasterizeElementToCanvas(appRoot, skipped, frames, backgrounds)
  }
  // Rasterize #root and the floating layer separately so native scrollbars
  // inside #root cannot paint over fixed drawers or menus in the same SVG.
  const size = appRootSize(appRoot)
  const appRect = appRoot.getBoundingClientRect()
  const layerSize = {
    width: Math.max(1, Math.round((typeof window !== 'undefined' ? window.innerWidth : 0) || size.width)),
    height: Math.max(1, Math.round((typeof window !== 'undefined' ? window.innerHeight : 0) || size.height)),
    backgroundColor: 'transparent',
  }
  const scoped = <K extends Element, V>(el: HTMLElement, map: Map<K, V>): Map<K, V> =>
    new Map(Array.from(map.entries()).filter(([k]) => el.contains(k)))
  const baseCanvas = await rasterizeElementToCanvas(
    appRoot,
    skipped,
    scoped(appRoot, frames),
    backgrounds ? scoped(appRoot, backgrounds) : undefined,
    size,
  )
  let layerCanvas: HTMLCanvasElement | null = null
  try {
    layerCanvas = await rasterizeElementToCanvas(
      layers,
      skipped,
      scoped(layers, frames),
      backgrounds ? scoped(layers, backgrounds) : undefined,
      layerSize,
    )
    const ctx = baseCanvas.getContext('2d')
    if (!ctx) {
      throw new CaptureError('canvas-context', 'the app picture could not be prepared; try again')
    }
    ctx.drawImage(layerCanvas, Math.round(-appRect.left), Math.round(-appRect.top))
    return baseCanvas
  } catch (error) {
    baseCanvas.width = 0; baseCanvas.height = 0
    throw error
  } finally {
    if (layerCanvas) { layerCanvas.width = 0; layerCanvas.height = 0 }
  }
}

export async function captureApp(): Promise<CaptureResult> {
  const appRoot = document.getElementById('root')
  if (!appRoot) throw new CaptureError('root-missing', 'app root #root not found')
  // Floating menus and drawers live beside the app root. Include their shared
  // layer when it has content, so the page picture does not silently omit it.
  const layers = document.querySelector<HTMLElement>('[data-ds-layer-root]')
  const layerRoot = layers?.childElementCount ? layers : null
  const root = layerRoot ? document.body : appRoot
  const notes: string[] = []

  // Snapshot visible decoded media at its natural size. The detached copy
  // applies its original fit, transforms, clipping and page stacking.
  const skipped = new Set<Element>()
  const frames = new Map<HTMLVideoElement | HTMLImageElement, string>()
  const previewSamples: Array<{ rect: DOMRect, pixels: Uint8ClampedArray, width: number, height: number, fit: string, position: string, media: HTMLVideoElement | HTMLImageElement, src: string, sampledTimeMs: number, front: boolean }> = []
  let previewUnverified = false
  const frameDeadline = performance.now() + 1200
  const view = root.ownerDocument.defaultView
  for (const media of Array.from(root.querySelectorAll('video, img'))) {
    if (!(media instanceof HTMLVideoElement) && !(media instanceof HTMLImageElement)) continue
    const rect = media.getBoundingClientRect()
    if (rect.width <= 0 || rect.height <= 0 || (view && visibleOpacity(media, root, view) <= 0)) {
      skipped.add(media)
      continue
    }
    const isPreview = !!media.closest('[data-cut-preview-surface]')
    if (media instanceof HTMLVideoElement && !(await awaitFrame(media, Math.max(0, Math.min(600, frameDeadline - performance.now()))))) {
      if (isPreview) previewUnverified = true
      skipped.add(media)
      notes.push(`video ${media.currentSrc || '(no src)'} had no decoded frame — region left blank`)
      continue
    }
    if (media instanceof HTMLImageElement && (!media.complete || !media.naturalWidth)) {
      if (isPreview) previewUnverified = true
      skipped.add(media)
      if (media.getAttribute('src')) notes.push(`poster image not ready/failed (${media.getAttribute('src')}) — region left blank`)
      continue
    }
    if (isPreview && media instanceof HTMLVideoElement && performance.now() < frameDeadline) {
      await new Promise<void>((resolve) => {
        let finished = false
        const done = () => { if (!finished) { finished = true; clearTimeout(timer); resolve() } }
        const timer = setTimeout(done, Math.min(100, Math.max(0, frameDeadline - performance.now())))
        requestAnimationFrame(() => requestAnimationFrame(done))
      })
    }
    if (isPreview && media instanceof HTMLVideoElement && !(await awaitPreviewTime(media, frameDeadline))) {
      skipped.add(media)
      previewUnverified = true
      notes.push('The preview frame was still changing while the picture was taken.')
      continue
    }
    const width = media instanceof HTMLVideoElement ? media.videoWidth : media.naturalWidth
    const height = media instanceof HTMLVideoElement ? media.videoHeight : media.naturalHeight
    const frame = document.createElement('canvas')
    frame.width = width; frame.height = height
    try {
      const frameContext = frame.getContext('2d')
      if (!frameContext || !width || !height) throw new Error('picture is not ready')
      frameContext.drawImage(media, 0, 0)
      frames.set(media, frame.toDataURL('image/png'))
      if (isPreview) {
        const sample = document.createElement('canvas')
        sample.width = 16; sample.height = 16
        try {
          const sampleContext = sample.getContext('2d')
          if (!sampleContext) throw new Error('preview picture could not be checked')
          sampleContext.drawImage(frame, 0, 0, 16, 16)
          previewSamples.push({ rect, pixels: sampleContext.getImageData(0, 0, 16, 16).data, width, height, fit: getComputedStyle(media).objectFit, position: getComputedStyle(media).objectPosition, media, src: media.currentSrc, sampledTimeMs: media instanceof HTMLVideoElement ? media.currentTime * 1000 : 0, front: media.hasAttribute('data-cut-video') })
        } finally {
          sample.width = 0; sample.height = 0
        }
      }
    } catch (error) {
      if (isPreview) previewUnverified = true
      frames.delete(media)
      skipped.add(media)
      notes.push(`media picture could not be captured: ${String(error)} — region left blank`)
    } finally {
      frame.width = 0; frame.height = 0
    }
  }

  const backgroundDeadlineAt = performance.now() + TOTAL_BUDGET_MS
  const backgrounds = collectBackgrounds(root, backgroundDeadlineAt)

  // Stage 'dom-rasterize': the html-to-image DOM→SVG→canvas pass. It rejects
  // with the raw resource-load Event on any inlining failure the belt/braces
  // above didn't cover (e.g. a CSS background-image or @font-face fetch) —
  // rethrow structured so the verb error names the stage + failing resource.
  let canvas: HTMLCanvasElement
  try {
    canvas = await rasterizeRootToCanvas(appRoot, layerRoot, skipped, frames)
  } catch (err) {
    throw new CaptureError('dom-rasterize', captureFailureDetail(err))
  }

  try {
    const ctx = canvas.getContext('2d')
    if (!ctx) throw new CaptureError('canvas-context', '2d context unavailable on capture canvas')
    const rootRect = appRoot.getBoundingClientRect()
    const covers = new OpaqueMediaCovers(backgroundDeadlineAt)

    // CSS background images (the media-bin thumbnail, the timeline filmstrip) go
    // through the same SVG pass, which some web views cannot rasterize: check each
    // one against the capture, redraw a blank one, and report what was redrawn or
    // missing (never a silent black box).
    const repaired = new Map<Element, string>()
    try {
      const report = await repairBackgrounds(ctx, backgrounds.elements, { x: rootRect.x, y: rootRect.y }, canvas.width / Math.max(1, rootRect.width), {
        deadlineAt: backgroundDeadlineAt,
        collectionPartial: backgrounds.partial,
        covers,
        onRepair: (element, picture) => repaired.set(element, picture),
      })
      notes.push(...backgroundNotes(report))
      if (repaired.size) {
        const redrawn = await rasterizeRootToCanvas(appRoot, layerRoot, skipped, frames, repaired)
        canvas.width = 0; canvas.height = 0
        canvas = redrawn
      }
    } catch (e) {
      notes.push(`CSS background images could not be checked: ${String(e)}`)
    }

    notes.push(...covers.notes())

    // Check the resulting page picture, not merely the successful drawImage call.
    // Compare the sampled frame with its fitted rectangle, excluding letterbox bars.
    for (const sample of previewSamples) {
      const check = document.createElement('canvas')
      check.width = 16; check.height = 16
      try {
        if (!sample.media.isConnected || sample.media.currentSrc !== sample.src) throw new Error('preview moved')
        if (sample.media instanceof HTMLVideoElement && ((sample.front && !sample.media.hasAttribute('data-cut-video')) || !previewTimeReady(sample.media, sample.sampledTimeMs) || !previewTimeReady(sample.media))) throw new Error('preview moved')
        const checkContext = check.getContext('2d')
        if (!checkContext) throw new Error('picture check unavailable')
        const scale = canvas.width / Math.max(1, rootRect.width)
        const fitted = previewContentRect(sample.rect, sample.width, sample.height, sample.fit, sample.position)
        if (!fitted) throw new Error('preview fit cannot be checked')
        const x = (fitted.left - rootRect.left) * scale
        const y = (fitted.top - rootRect.top) * scale
        const width = fitted.width * scale, height = fitted.height * scale
        if (x < 0 || y < 0 || x + width > canvas.width || y + height > canvas.height) throw new Error('preview moved')
        checkContext.drawImage(canvas, x, y, width, height, 0, 0, 16, 16)
        if (previewFrameUnverified(sample.pixels, checkContext.getImageData(0, 0, 16, 16).data)) previewUnverified = true
        else if (sample.media instanceof HTMLVideoElement) notes.push(`composited live <video> frame at ${sample.width}x${sample.height} in page order`)
      } catch {
        previewUnverified = true
      } finally {
        check.width = 0; check.height = 0
      }
    }
    if (previewUnverified) {
      // A naturally black frame is indistinguishable from a failed paint here.
      // Never make the stronger claim when either outcome is possible.
      for (let i = notes.length - 1; i >= 0; i--) if (notes[i].startsWith('composited live <video>')) notes.splice(i, 1)
      notes.push('The preview frame could not be verified in this picture; it may be black or missing. Use render.frame to inspect the composed frame.')
    }

    // Stage 'png-encode': toDataURL throws SecurityError when the canvas was
    // tainted by a cross-origin draw (should never happen — media is same-origin
    // via cutd — but a structured error beats a mystery if it ever does).
    let dataUrl: string
    try {
      dataUrl = canvas.toDataURL('image/png')
    } catch (err) {
      throw new CaptureError('png-encode', captureFailureDetail(err))
    }
    return { png_base64: dataUrl.slice('data:image/png;base64,'.length), notes, preview_frame_unverified: previewUnverified }
  } finally {
    canvas.width = 0; canvas.height = 0
    frames.clear()
    previewSamples.length = 0
  }
}

/** The native picture can also omit a hardware video layer. Check its pixels
 * against the visible preview without retaining a full-sized canvas. */
function visiblePreviewMedia(root: HTMLElement): Array<HTMLVideoElement | HTMLImageElement> {
  const view = root.ownerDocument.defaultView
  return Array.from(root.querySelectorAll<HTMLVideoElement | HTMLImageElement>('[data-cut-preview-surface] video, [data-cut-preview-surface] img')).filter(media => {
    const rect = media.getBoundingClientRect()
    return rect.width > 0 && rect.height > 0 && (!view || visibleOpacity(media, root, view) > 0)
  })
}

export async function waitForNativePreview(): Promise<void> {
  const root = document.getElementById('root')
  if (!root) return
  const deadline = performance.now() + 1200
  for (const media of visiblePreviewMedia(root)) {
    if (media.tagName === 'VIDEO') {
      const video = media as HTMLVideoElement
      await awaitFrame(video, Math.max(0, Math.min(600, deadline - performance.now())))
      await awaitPreviewTime(video, deadline)
    }
  }
}

export async function verifyNativePreview(png: string): Promise<CaptureResult> {
  const root = document.getElementById('root')
  if (!root) throw new CaptureError('root-missing', 'app root #root not found')
  const media = visiblePreviewMedia(root)
  if (!media.length) return { png_base64: png, notes: [] }
  let image: HTMLImageElement | null = null
  let unverified = false
  const small = document.createElement('canvas')
  small.width = 16; small.height = 16
  try {
    // Loading a local data URL is normally immediate; bound failure or decode
    // stalls so a native verification never consumes the bridge's deadline.
    image = new Image()
    const picture = image
    await new Promise<void>((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error('picture check timed out')), 800)
      picture.onload = () => { clearTimeout(timer); resolve() }
      picture.onerror = () => { clearTimeout(timer); reject(new Error('picture check failed')) }
      picture.src = `data:image/png;base64,${png}`
    })
    const context = small.getContext('2d')
    if (!context) throw new Error('picture check unavailable')
    const rootRect = root.getBoundingClientRect()
    const scaleX = image.naturalWidth / Math.max(1, rootRect.width)
    const scaleY = image.naturalHeight / Math.max(1, rootRect.height)
    for (const item of media) {
      const video = item.tagName === 'VIDEO' ? item as HTMLVideoElement : null
      const still = video ? null : item as HTMLImageElement
      if ((video && (video.seeking || video.readyState < 2 || !previewTimeReady(video))) || (still && (!still.complete || !still.naturalWidth))) { unverified = true; continue }
      const style = getComputedStyle(item)
      const fitted = previewContentRect(item.getBoundingClientRect(), video ? video.videoWidth : still!.naturalWidth, video ? video.videoHeight : still!.naturalHeight, style.objectFit, style.objectPosition)
      if (!fitted) { unverified = true; continue }
      const x = (fitted.left - rootRect.left) * scaleX, y = (fitted.top - rootRect.top) * scaleY
      const width = fitted.width * scaleX, height = fitted.height * scaleY
      if (x < 0 || y < 0 || x + width > image.naturalWidth || y + height > image.naturalHeight) { unverified = true; continue }
      context.clearRect(0, 0, 16, 16)
      context.drawImage(item, 0, 0, 16, 16)
      const source = context.getImageData(0, 0, 16, 16).data
      context.clearRect(0, 0, 16, 16)
      context.drawImage(image, x, y, width, height, 0, 0, 16, 16)
      if (previewFrameUnverified(source, context.getImageData(0, 0, 16, 16).data) || (video !== null && !previewTimeReady(video))) unverified = true
    }
  } catch {
    unverified = true
  } finally {
    small.width = 0; small.height = 0
    if (image) { image.onload = null; image.onerror = null; image.src = '' }
  }
  return {
    png_base64: png,
    notes: unverified ? ['The preview frame could not be verified in this picture; it may be black or missing. Use render.frame to inspect the composed frame.'] : [],
    preview_frame_unverified: unverified,
  }
}
