import { useLayoutEffect, useRef, type CSSProperties, type RefObject } from 'react'
import type { DeckSlot } from './baseDeckPlan'
import type { PausedSource } from './pausedColor'
import { videoFrameCallbacks } from './model'

// Only use the direct conversion when both the source interpretation and
// the decoder agree. Never read back a hardware-only or high-resolution
// surface, or take ownership of a rotated, cropped or anamorphic picture.
export function canDraw709(frame: VideoFrame, width: number, height: number): boolean {
  const { colorSpace: color, visibleRect: rect } = frame
  return frame.format === 'I420' && color.matrix === 'bt709' && color.fullRange === false
    && color.primaries === 'bt709' && color.transfer === 'bt709'
    && !('rotation' in frame && frame.rotation) && !('flip' in frame && frame.flip) && !!rect && rect.x === 0 && rect.y === 0
    && rect.width === width && rect.height === height && width === frame.displayWidth && height === frame.displayHeight
    && width > 0 && height > 0 && width <= 1920 && height <= 1080 && !(width % 2 || height % 2)
}

// Chromium's native limited-range 709 conversion can clip the blue
// coefficient. Work from the decoded planes before RGB rounding or
// clipping. Use the same matrix on both sides of Play and Pause.
function makeRenderer(canvas: HTMLCanvasElement, width: number, height: number) {
  canvas.width = width
  canvas.height = height
  const gl = canvas.getContext('webgl2', { alpha: false, antialias: false, depth: false, failIfMajorPerformanceCaveat: true })
  if (!gl) return
  const program = gl.createProgram()
  if (!program) return
  const textures: WebGLTexture[] = []
  const dispose = () => {
    for (const texture of textures) gl.deleteTexture(texture)
    gl.useProgram(null)
    gl.deleteProgram(program)
  }
  const compile = (type: number, source: string) => {
    const shader = gl.createShader(type)
    if (!shader) return
    gl.shaderSource(shader, source)
    gl.compileShader(shader)
    gl.attachShader(program, shader)
    gl.deleteShader(shader)
  }
  compile(gl.VERTEX_SHADER, `#version 300 es
    void main() {
      gl_Position = vec4(gl_VertexID == 1 ? 3. : -1., gl_VertexID == 2 ? 3. : -1., 0., 1.);
    }`)
  compile(gl.FRAGMENT_SHADER, `#version 300 es
    precision highp float;
    uniform sampler2D luma, cb, cr;
    out vec4 color;
    void main() {
      vec2 size = vec2(textureSize(luma, 0));
      vec2 at = vec2(gl_FragCoord.x, size.y - gl_FragCoord.y);
      vec2 chroma = (at + vec2(0.5, 0.0)) / size;
      float y = (texelFetch(luma, ivec2(at), 0).r * 255. - 16.) / 219.;
      float u = (texture(cb, chroma).r * 255. - 128.) / 224.;
      float v = (texture(cr, chroma).r * 255. - 128.) / 224.;
      color = vec4(y + 1.5748*v, y - 0.1873243*u - 0.4681243*v, y + 1.8556*u, 1.);
    }`)
  gl.linkProgram(program)
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return dispose()
  gl.useProgram(program)
  gl.viewport(0, 0, width, height)
  gl.disable(gl.DITHER)
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1)
  for (const [k, name] of ['luma', 'cb', 'cr'].entries()) {
    const texture = gl.createTexture()
    if (!texture) return dispose()
    textures.push(texture)
    gl.activeTexture(gl.TEXTURE0 + k)
    gl.bindTexture(gl.TEXTURE_2D, texture)
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR)
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE)
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE)
    gl.texStorage2D(gl.TEXTURE_2D, 1, gl.R8, k ? width / 2 : width, k ? height / 2 : height)
    gl.uniform1i(gl.getUniformLocation(program, name), k)
  }
  const data = new Uint8Array(width * height * 3 / 2)
  return {
    data, dispose,
    draw(planes: PlaneLayout[]) {
      for (const [k, plane] of planes.entries()) {
        gl.activeTexture(gl.TEXTURE0 + k)
        gl.pixelStorei(gl.UNPACK_ROW_LENGTH, plane.stride)
        gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, k ? width / 2 : width, k ? height / 2 : height,
          gl.RED, gl.UNSIGNED_BYTE, data, plane.offset)
      }
      gl.drawArrays(gl.TRIANGLES, 0, 3)
      return gl.getError() === gl.NO_ERROR && !gl.isContextLost()
    },
  }
}

/** Video remains the clock and the fallback. Only uncover the canvas for
 * a successful copy from the current source, seek and presented frame. */
export function mountLiveColor(video: HTMLVideoElement, canvas: HTMLCanvasElement) {
  const hide = () => { canvas.style.visibility = 'hidden' }
  hide()
  const callbacks = videoFrameCallbacks(video)
  if (!callbacks || typeof VideoFrame === 'undefined') return
  let renderer: ReturnType<typeof makeRenderer>
  let pending = false
  let retry = false
  let revision = 0
  let handle: number | undefined
  let stopped = false
  const invalidate = () => { revision++; hide() }
  const stop = () => {
    stopped = true
    invalidate()
    if (handle !== undefined) callbacks.cancel(handle)
    renderer?.dispose()
    renderer = undefined
  }
  const ready = () => !video.error && !video.seeking && video.readyState >= 2 && video.currentSrc === video.src
  const paint = async () => {
    if (stopped) return
    const id = ++revision
    if (!ready()) return hide()
    if (pending) {
      // A seek can finish while the previous sample is still being copied.
      // Keep at most one copy in flight and retry only the latest sample.
      retry = true
      return hide()
    }
    const src = video.currentSrc
    let frame: VideoFrame | undefined
    pending = true
    try {
      const { videoWidth: w, videoHeight: h } = video
      if (w > 1920 || h > 1080) return stop()
      frame = new VideoFrame(video)
      if (!canDraw709(frame, w, h) || (renderer && (canvas.width !== w || canvas.height !== h))) return stop()
      renderer ??= makeRenderer(canvas, w, h)
      if (!renderer) return stop()
      const planes = await frame.copyTo(renderer.data)
      if (stopped || id !== revision) return
      if (!ready() || src !== video.currentSrc) return hide()
      if (!renderer.draw(planes)) return stop()
      canvas.style.visibility = 'visible'
    } catch {
      if (!stopped) stop()
    } finally {
      frame?.close()
      pending = false
      if (retry && !stopped) {
        retry = false
        void paint()
      }
    }
  }
  const next = () => {
    if (stopped) return
    handle = callbacks.request(next)
    void paint()
  }
  const reset = ['seeking', 'emptied', 'loadstart', 'error']
  const update = ['loadeddata', 'seeked', 'pause']
  for (const name of reset) video.addEventListener(name, invalidate)
  for (const name of update) video.addEventListener(name, paint)
  canvas.addEventListener('webglcontextlost', stop)
  next()
  return () => {
    stop()
    for (const name of reset) video.removeEventListener(name, invalidate)
    for (const name of update) video.removeEventListener(name, paint)
    canvas.removeEventListener('webglcontextlost', stop)
  }
}

export function useLiveColor(
  ref: RefObject<HTMLVideoElement | null>, slot: DeckSlot | null, mediaSrc: string | undefined,
  source: PausedSource | undefined, style?: CSSProperties,
) {
  const canvas = useRef<HTMLCanvasElement | null>(null)
  const enabled = source?.live709 && source.assetId === slot?.video.assetId
    && !style?.filter && (style?.opacity ?? 1) === 1 && typeof document !== 'undefined'
    && !document.documentElement.classList.contains('engine-webkit')
  useLayoutEffect(() => {
    if (enabled && ref.current && canvas.current) return mountLiveColor(ref.current, canvas.current)
  }, [enabled, ref, slot, mediaSrc])
  return enabled ? canvas : null
}
