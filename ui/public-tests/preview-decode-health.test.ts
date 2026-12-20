import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { cannotDecodeProblem, isDecodeErrorCode, MediaDecodeHealth, NO_VIDEO_PICTURE, reportPausedProxyFrame, unsupportedTitleStream } from '../src/panels/Preview/mediaDecodeHealth'
import { composedFrameOnTop, liveOverlayVideoSource, resolveOverlays, resolveUpcomingOverlays, type OverlayLayer } from '../src/panels/Preview/composite'
import { activeVideo } from '../src/panels/Preview/model'
import { hiddenInLivePreview, livePreviewNotice } from '../src/panels/Preview/livePreviewCoverage'
import { createUiObservableState, readPreviewMediaProblem, readUiDomState, type UiStateSource } from '../src/app/uiControlState'

// A system without an H.264 decoder for the webview (Linux without the GStreamer
// avdec_h264 / openh264dec plugin) cannot play any preview proxy. The monitor
// must say so in plain words, and ui.state must carry the same fact. A
// transient element error that a reload fixes must not be reported.

// --- the verdict
assert.equal(isDecodeErrorCode(3), true)
assert.equal(isDecodeErrorCode(4), true)
assert.equal(isDecodeErrorCode(2), false, 'a network error is not "cannot decode"')
let health = new MediaDecodeHealth()
assert.equal(health.failed('/p/a1.mp4', 4), 'retry', 'the first failure is retried with a reload')
assert.equal(health.failed('/p/a1.mp4', 4), 'cannot_decode', 'the same failure after the reload is reported')
assert.equal(health.decoded(), true, 'a decoded frame clears the problem')
assert.equal(health.failed('/p/a1.mp4', 3), 'ignore', 'once any proxy decoded, a later error is transient (the clock recovers it)')

// WebKitGTK without an H.264 decoder may load the proxy and play only its AAC
// track: data, but no picture (videoWidth 0). That counts like a decode error.
health = new MediaDecodeHealth()
assert.equal(health.failed('/p/a1.mp4', NO_VIDEO_PICTURE), 'retry')
assert.equal(health.failed('/p/a1.mp4', NO_VIDEO_PICTURE), 'cannot_decode')

health = new MediaDecodeHealth()
assert.equal(health.failed('/p/a1.mp4', 2), 'ignore')
assert.equal(health.failed('/p/a1.mp4', 3), 'retry')
assert.equal(health.decoded(), true)
assert.equal(health.failed('/p/a1.mp4', 3), 'ignore', 'a reload that then plays is not "cannot decode"')

// Returning from Library can yield loadeddata before WebKitGTK exposes a
// picture. Both proxies were reported bad, even after the base frame painted.
health = new MediaDecodeHealth()
for (const src of ['/p/a1.mp4', '/p/a2.mp4']) {
  assert.equal(health.failed(src, NO_VIDEO_PICTURE), 'retry')
  assert.equal(health.failed(src, NO_VIDEO_PICTURE), 'cannot_decode')
}
const base = { kind: 'proxy', assetId: 'a1' } as const
const picture = { videoWidth: 640, videoHeight: 360 } as HTMLVideoElement
const unexpected = () => assert.fail('only a settled proxy picture proves H.264 decode')
reportPausedProxyFrame(false, base, picture, unexpected)
reportPausedProxyFrame(true, { ...base, kind: 'source' }, picture, unexpected)
reportPausedProxyFrame(true, base, { videoWidth: 0, videoHeight: 0 } as HTMLVideoElement, unexpected)
assert.equal(health.failed('/p/a1.mp4', 4), 'cannot_decode')
reportPausedProxyFrame(true, base, picture, (element, assetId) => {
  assert.equal(element, picture)
  assert.equal(assetId, 'a1')
  assert.equal(health.decoded(), true, 'the first proven picture clears both warnings')
})
assert.equal(health.failed('/p/a2.mp4', 3), 'ignore', 'the overlay cannot reinstate a missing system decoder')
assert.equal(health.failed('/p/a1.mp4', NO_VIDEO_PICTURE), 'ignore', 'a later seek retains the proof')

// WebView2 has no decoder for the transparent MOV that Cut draws. A file
// on the same track, or another error with code 4, must still be reported.
const project = {
  assets: { t: { path: 'C:\\p.cutproj\\titles\\title_b3bd1b14f7f70a2c.mov' }, f: { path: '/media/title_intro.mov' } },
  tracks: [
    { id: 'v1', kind: 'video', clips: [] },
    { id: 'title1', kind: 'video', clips: [
      { id: 'c3', asset: 'f', src_in_ms: 0, src_out_ms: 1000 },
      { id: 'c4', asset: 't', src_in_ms: 0, src_out_ms: 5000 },
    ] },
  ],
} as any
const source = resolveOverlays(project, 0, 'v1', new Set()).overlays[0]
const parked = resolveUpcomingOverlays(project, 0, 'v1', new Set(), [source])[0]
const title = resolveOverlays(project, 1200, 'v1', new Set()).overlays[0]
const message = 'PipelineStatus::DEMUXER_ERROR_NO_SUPPORTED_STREAMS: FFmpegDemuxer: no supported streams'
const video = (code = 4, detail = message) => ({ videoWidth: 0, error: { code, message: detail } as MediaError })
assert.equal(unsupportedTitleStream(parked, video()), true)
assert.equal(unsupportedTitleStream(title, video()), true)
assert.equal(unsupportedTitleStream(source, video()), false)
assert.equal(unsupportedTitleStream({ ...title, kind: 'proxy' }, video()), false)
assert.equal(unsupportedTitleStream(title, video(4, 'MEDIA_ELEMENT_ERROR: Format error')), false)
assert.equal(unsupportedTitleStream(title, video(2)), false)
assert.equal(unsupportedTitleStream(title, video(3)), false)
assert.equal(unsupportedTitleStream(title, { videoWidth: 640, error: null }), false)
assert.deepEqual(hiddenInLivePreview(project, 1200), ['titles'])
assert.deepEqual(hiddenInLivePreview(project, 1200, undefined, new Set(['c4'])), [])

// After unpacking, a verified overlay still needs the composed fallback on
// an ordinary video track. A neighboring packaged MOV keeps its decode error.
const unpacked = {
  ...project,
  assets: {
    t: { path: `media/sha256/${'a'.repeat(64)}.mov`, portable_overlay: true },
    f: { path: `media/sha256/${'b'.repeat(64)}.mov` },
  },
  tracks: [project.tracks[0], { ...project.tracks[1], id: 'v2' }],
}
const ordinary = resolveOverlays(unpacked, 0, 'v1', new Set()).overlays[0]
const overlay = resolveOverlays(unpacked, 1200, 'v1', new Set()).overlays[0]
assert.equal(unsupportedTitleStream(ordinary, video()), false)
assert.equal(unsupportedTitleStream(overlay, video()), true)
assert.equal(unsupportedTitleStream(overlay, video(2)), false)
assert.equal(unsupportedTitleStream(resolveUpcomingOverlays(unpacked, 0, 'v1', new Set(), [ordinary])[0], video()), true)
assert.deepEqual(hiddenInLivePreview(unpacked, 0), [])
assert.deepEqual(hiddenInLivePreview(unpacked, 1200), ['titles'])

// Mac WKWebView reports a decode error before metadata. Exercise the engine's
// short probe at title.add, the full probe on reopen and the packaged asset.
const fresh = { kind: 'video', width: 640, height: 360, duration_ms: 5000, has_audio: false, has_video: true }
const qtrle = { codec_type: 'video', codec_name: 'qtrle', pix_fmt: 'argb' }
const reopened = { kind: 'video', has_audio: false, format: 'mov,mp4,m4a,3gp,3g2,mj2 / qtrle', raw: { streams: [qtrle] } }
const local = { path: '/p.cutproj/titles/title_0123456789abcdef.mov' }
const editable = { title_text: 'Test title' }
const withOverlay = (probe: unknown, marker: object, asset: object = local) => ({
  assets: { f: { path: '/media/red.mp4', proxy: 'proxies/f.mp4' }, t: { ...asset, probe } },
  tracks: [
    { id: 'v1', kind: 'video', clips: [{ id: 'base', asset: 'f', src_in_ms: 0, src_out_ms: 6000 }] },
    { id: 'v2', kind: 'video', clips: [{ id: 'pip', asset: 'f', src_in_ms: 0, src_out_ms: 6000 }] },
    { id: asset === local ? 'title1' : 'v3', kind: 'video', clips: [
      { kind: 'gap', duration_ms: 1000 },
      { id: 'c4', asset: 't', src_in_ms: 0, src_out_ms: 5000, ...marker },
    ] },
  ],
}) as any
const macSource = (layer: OverlayLayer) => liveOverlayVideoSource(layer, 'MacIntel', null)
for (const scene of [
  withOverlay(fresh, editable), withOverlay(reopened, editable), withOverlay(fresh, { shape_kind: 'rect' }),
  withOverlay(reopened, {}, unpacked.assets.t), withOverlay(undefined, {}, unpacked.assets.t),
  // A cache rebuild can leave an opaque H.264 proxy alongside the title.
  withOverlay(reopened, editable, { ...local, proxy: 'proxies/t.mp4' }),
  withOverlay(fresh, { shape_kind: 'rect' }, { ...local, proxy: 'proxies/t.mp4' }),
  withOverlay(undefined, {}, { ...unpacked.assets.t, proxy: 'proxies/t.mp4' }),
]) {
  const before = resolveOverlays(scene, 0, 'v1', new Set()).overlays
  const next = resolveUpcomingOverlays(scene, 0, 'v1', new Set(), before)[0]
  assert.equal(next.src, '/api/source/t', 'preroll uses the transparent movie')
  assert.equal(macSource(next), null, 'no preroll decoder attempt')
  const [pip, drawn] = resolveOverlays(scene, 2000, 'v1', new Set()).overlays
  assert.equal(drawn.src, '/api/source/t', 'a proxy cannot preserve the alpha channel')
  assert.equal(pip.src, '/proxies/f.mp4', 'ordinary overlays still use editing proxies')
  assert.equal(macSource(drawn), null, 'no active decoder attempt, even before the first full probe')
  assert.equal(activeVideo(scene, 2000, new Set())?.kind, 'proxy')
  assert.equal(macSource(pip), pip.src, 'the other live overlay remains visible')
  assert.equal(composedFrameOnTop(true, 0, true), true)
  assert.equal(composedFrameOnTop(true, 1, true), false)
  const hidden = hiddenInLivePreview(scene, 2000)
  assert.deepEqual(hidden, ['titles'])
  assert.equal(livePreviewNotice(hidden, true), 'Playback preview: titles appear when paused')
  assert.match(livePreviewNotice(hidden, false)!, /Turn COMPOSED on/)
  assert.equal(macSource({ ...drawn, kind: 'proxy' }), drawn.src)
  assert.equal(liveOverlayVideoSource(next, 'Win32', null), null, 'no WebView2 title preroll')
  assert.equal(liveOverlayVideoSource(drawn, 'Win32', null), null, 'no WebView2 title bind')
  assert.equal(liveOverlayVideoSource(pip, 'Win32', null), pip.src)
  assert.equal(liveOverlayVideoSource({ ...drawn, kind: 'proxy' }, 'Win32', null), drawn.src)
  for (const platform of ['Linux x86_64', null]) {
    assert.equal(liveOverlayVideoSource(drawn, platform, null), drawn.src)
  }
  assert.equal(liveOverlayVideoSource(drawn, 'Win32', drawn.src), null, 'WebView2 stops after rejection')
}
for (const scene of [
  withOverlay(reopened, {}), // A title-like filename and track alone are insufficient.
  withOverlay(reopened, {}, unpacked.assets.f), withOverlay(undefined, {}, unpacked.assets.f),
  withOverlay(reopened, editable, { path: '/media/other.mov' }),
  withOverlay(undefined, editable), withOverlay({ kind: 'video', has_video: true, has_audio: false }, editable),
  withOverlay({ ...fresh, format: 'mov / hevc' }, editable),
  withOverlay({ ...reopened, raw: { streams: [{ ...qtrle, codec_name: 'prores' }] } }, editable),
  withOverlay({ ...reopened, raw: { streams: [{ ...qtrle, pix_fmt: 'rgb24' }] } }, editable),
  withOverlay({ ...reopened, raw: { streams: [qtrle, { codec_type: 'audio' }] } }, editable),
  withOverlay({ ...reopened, raw: { streams: [] } }, editable),
]) {
  const layer = resolveOverlays(scene, 2000, 'v1', new Set()).overlays[1]
  assert.equal(liveOverlayVideoSource(layer, 'Win32', null), layer.src)
  assert.equal(macSource(layer), layer.src, 'other formats and uncertain sources keep normal error reporting')
}

// A real imported overlay has a full stream probe but no generated-title marker.
// Landscape editing proxies lose transparency, even when the aspect fits.
for (const [width, height] of [[720, 1280], [1280, 720]]) {
  const probe = { ...reopened, width, height, duration_ms: 4000, raw: { streams: [{ ...qtrle, width, height }] } }
  const asset = { path: '/media/overlay.mov', proxy: 'proxies/t.mp4' }
  const scene = withOverlay(probe, {}, asset)
  const before = resolveOverlays(scene, 0, 'v1', new Set()).overlays
  const next = resolveUpcomingOverlays(scene, 0, 'v1', new Set(), before)[0]
  const layers = resolveOverlays(scene, 2000, 'v1', new Set()).overlays
  for (const layer of [next, layers[1]]) {
    assert.equal(layer.src, '/api/source/t')
    assert.equal(layer.isDrawnTitle, false)
    assert.equal(macSource(layer), null, 'WKWebView cannot decode the imported alpha overlay')
    assert.equal(liveOverlayVideoSource(layer, 'Win32', null), null)
    assert.equal(liveOverlayVideoSource(layer, 'Linux x86_64', null), layer.src)
    assert.equal(liveOverlayVideoSource(layer, null, null), layer.src)
  }
  assert.deepEqual(hiddenInLivePreview(scene, 0, undefined, undefined, before), [])
  const hidden = hiddenInLivePreview(scene, 2000, undefined, undefined, layers)
  assert.deepEqual(hidden, ['overlays'])
  assert.equal(livePreviewNotice(hidden, true), 'Playback preview: transparent overlays appear when paused')
  assert.match(livePreviewNotice(hidden, false)!, /Turn COMPOSED on/)
  assert.deepEqual(hiddenInLivePreview(scene, 2000, undefined, new Set(['c4']), layers), [])
  for (const other of [
    { ...probe, raw: undefined }, { ...probe, has_audio: true }, { ...probe, width: 0 },
    { ...probe, raw: { streams: [{ ...qtrle, width, height, pix_fmt: 'rgb24' }] } },
    { ...probe, raw: { streams: [{ ...qtrle, width, height, codec_name: 'prores' }] } },
  ]) {
    const normal = withOverlay(other, {}, asset)
    const layer = resolveOverlays(normal, 2000, 'v1', new Set()).overlays[1]
    assert.equal(macSource(layer), layer.src, 'unverified overlays retain live playback and errors')
  }
}

// --- the words
const linux = cannotDecodeProblem('linux', ['a2', 'a1'])
assert.equal(linux.kind, 'cannot_decode')
assert.deepEqual(linux.assetIds, ['a1', 'a2'])
assert.match(linux.title, /cannot play in the preview/)
assert.match(linux.detail, /gstreamer1\.0-libav \(Debian\/Ubuntu\)/)
assert.match(linux.detail, /gstreamer1-plugin-openh264 \(Fedora\)/)
assert.match(linux.detail, /restart ShellX Cut/)
assert.match(linux.detail, /Rendering and export are not affected/)
const other = cannotDecodeProblem('windows', ['a1'])
assert.doesNotMatch(other.detail, /GStreamer/, 'package names are Linux advice only')

// --- ui.state reads what the monitor renders
const notice = {
  dataset: { cutPreviewMediaProblem: 'cannot_decode', cutPreviewMediaAssets: 'a1 a2' },
  textContent: `${linux.title}${linux.detail}`,
  querySelector: (selector: string) => (selector === '[data-cut-preview-media-problem-title]' ? { textContent: linux.title }
    : selector === '[data-cut-preview-media-problem-detail]' ? { textContent: linux.detail } : null),
}
const doc = (el: unknown) => ({
  documentElement: { dataset: {} },
  querySelector: (selector: string) => (selector === '[data-cut-preview-media-problem]' ? el : null),
}) as unknown as Pick<Document, 'querySelector'>
assert.equal(readPreviewMediaProblem(doc(null)), null)
const read = readPreviewMediaProblem(doc(notice))
assert.deepEqual(read?.asset_ids, ['a1', 'a2'])
assert.equal(read?.kind, 'cannot_decode')
assert.match(read?.message ?? '', /gstreamer1\.0-libav/)
assert.equal(read?.message, `${linux.title}. ${linux.detail}`, 'title and detail stay separate words')
const observable = createUiObservableState({
  revision: 1,
  layout: { workspaceMode: 'edit', leftCollapsed: false, leftTab: 'assets', findSurface: 'find-media', railCollapsed: false, railPinned: false, rightTab: 'properties' },
  generateTab: 'templates', wizardOpen: false, envOpen: false, envCategory: 'about', commentsOpen: false,
  activeDrawer: null, highlight: null, playheadMs: 0, selectedClipIds: [], exportRange: null, project: null,
  dom: readUiDomState(doc(notice)),
} as unknown as UiStateSource)
assert.deepEqual(observable.preview.media_problem, read, 'ui.state carries the same fact as the monitor')

// --- wiring: proxy errors reach the verdict, the monitor renders the notice
const deck = readFileSync(new URL('../src/panels/Preview/BaseVideoDeck.tsx', import.meta.url), 'utf8')
const layers = readFileSync(new URL('../src/panels/Preview/PreviewLayers.tsx', import.meta.url), 'utf8')
const preview = readFileSync(new URL('../src/panels/Preview/index.tsx', import.meta.url), 'utf8')
assert.match(deck, /if \(video\.kind === 'proxy'\) \{\s*if \(\(code === 3 \|\| code === 4\) && !mediaHandleIsRecovering\(e\.currentTarget\)\) decode\.onDecodeError\(e\.currentTarget, video\.assetId\)/,
  'only current-ticket decode errors may mark the proxy decoder missing')
assert.match(deck, /onLoadedData=\{\(e\) => \{ if \(video\?\.kind === 'proxy'\) decode\.onDecoded\(e\.currentTarget, video\.assetId, shouldPark && !!onProxyReady\) \}\}/)
assert.match(deck, /reportPausedProxyFrame\(ready, slot\.video, element, onDecoded\)/,
  'a settled paused proxy frame must reach decode health even without another loadeddata event')
assert.match(layers, /if \(layer\.kind === 'proxy' && \(e\.currentTarget\.error\?\.code === 3 \|\| e\.currentTarget\.error\?\.code === 4\) && !mediaHandleIsRecovering\(e\.currentTarget\)\) decode\?\.onDecodeError\(e\.currentTarget, layer\.assetId\)/,
  'overlay proxy decode verdict must ignore an expired handle while retaining current-ticket decode errors')
assert.match(layers, /if \(unsupportedTitleStream\(layer, e.currentTarget\)\) setUnsupportedSrc\(layer.src\)/)
assert.match(layers, /const videoSrc = liveOverlayVideoSource\(layer, isTauri\(\) \? navigator.platform : null, unsupportedSrc\)/)
assert.match(layers, /if \(!videoSrc && !layer.isImage\) onLiveDrawn\?\.\(layer.clipId, false\)/, 'clear stale coverage when a clip changes')
assert.match(preview, /<ComposedFrameOverlay enabled=\{composedOnTop\}/)
assert.match(preview, /livePreviewNotice=\{showVideo && !composedOnTop \? livePreviewNotice\(hiddenLive, composed\)/)
const composed = readFileSync(new URL('../src/panels/Preview/ComposedFrameOverlay.tsx', import.meta.url), 'utf8')
assert.match(composed, /data-cut-composed-frame-failure/, 'engine frame failures remain visible')
assert.match(layers, /useEditorMediaElement\(ref, videoSrc,[\s\S]*!unsupportedTitleStream\(layer, ref.current\)/)
assert.equal(layers.match(/if \(!v \|\| !videoSrc \|\| !?preroll\)/g)?.length, 2, 'neither the parked nor active watchdog reloads a rejected source')
assert.match(preview, /<PreviewDecodeNotice problem=\{decodeProblem\} \/>/)

console.log('PASS preview names a system that cannot decode its video')
