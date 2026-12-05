import { useLayoutEffect, useRef } from 'react'
import { flushSync } from 'react-dom'
import { createRoot } from 'react-dom/client'
import { editorMedia } from '../../src/lib/editorMedia'
import type { MediaTicket } from '../../src/lib/privateMediaHandle'
import { MediaImage, useMediaUrl } from '../../src/lib/MediaImage'
import { StudioPreview } from '../../src/panels/Record/StudioPreview'
import { defaultStudioState } from '../../src/panels/Record/studioTypes'

const root = createRoot(document.getElementById('root')!)
const pendingMints: Array<{ resource: string; resolve: (ticket: MediaTicket) => void }> = []
editorMedia.mint = resource => new Promise(resolve => pendingMints.push({ resource, resolve }))

type ImageCommit = { src: string | null | undefined; hookUrl: string | null }

function ImageFixture({ src, onCommit }: { src: string; onCommit: (commit: ImageCommit) => void }) {
  const image = useRef<HTMLImageElement>(null)
  const hookUrl = useMediaUrl(src.startsWith('data:') ? src : undefined)
  useLayoutEffect(() => {
    onCommit({ src: image.current?.getAttribute('src'), hookUrl: hookUrl ?? null })
  })
  return <MediaImage ref={image} src={src} data-test-media-image />
}

Object.assign(window, {
  renderImage: (src: string) => {
    let firstCommit: ImageCommit | undefined
    flushSync(() => root.render(<ImageFixture src={src} onCommit={commit => { firstCommit ??= commit }} />))
    return firstCommit
  },
  mintRequests: () => pendingMints.map(mint => mint.resource),
  resolveMint: (url: string) => pendingMints.shift()!.resolve({ url, expiresAt: Date.now() + 30_000 }),
  renderStudio: () => root.render(<StudioPreview
    studio={defaultStudioState()} phase="recording" elapsed="0:02" sceneName="Screen only"
    sceneState="ready" pauseState="recording" activeCaptureId="live-take"
    cameraOnly={false} microphoneRecording
    sourcePreview={{ available: true, state: 'idle', detail: '', frameUrl: null }}
  />),
})
