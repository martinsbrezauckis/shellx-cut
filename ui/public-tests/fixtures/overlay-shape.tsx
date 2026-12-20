import { useRef, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { OverlayVideo } from '../../src/panels/Preview/PreviewLayers'
import { TransformHandles } from '../../src/panels/Preview/TransformHandles'
import type { ClipTransform } from '../../src/lib/client'
import '../../src/theme.css' // the tokens: the handles' stacking order is a layer token
import '../../src/panels/Preview/preview.css'

function Fixture() {
  const stage = useRef<HTMLDivElement>(null)
  const params = new URLSearchParams(location.search)
  const shape = params.get('shape') as 'circle' | 'rounded' | 'rect'
  const proof = shape === 'rect'
  const full = params.has('full')
  const sw = Number(params.get('sw') ?? 320), sh = Number(params.get('sh') ?? 240)
  const pw = Number(params.get('pw') ?? 960), ph = Number(params.get('ph') ?? 720)
  const sourceAspect = sw / sh
  const [saved, setSaved] = useState<ClipTransform & { opacity: number }>({ x: proof ? 0.6 : 0.2, y: proof ? 0.1 : 0.2, scale: proof ? 0.25 : 0.4, opacity: 1, shape, ...(!proof ? { ring: { width: 0.04, colour: '#ffffff' } } : {}) })
  const [live, setLive] = useState<typeof saved | null>(null)
  const [commits, setCommits] = useState(0)
  const transform = full ? { ...saved, x: 0, y: 0, scale: 1 } : live ?? saved
  return <div style={{ display: 'flex', gap: 8 }}>
    <div><p>Live preview</p><div className="pv-monitor"><div className="pv-stage" data-rect-stage data-commits={commits} ref={stage} style={{ width: pw, height: ph, position: 'relative', background: 'blue', containerType: 'size', overflow: 'hidden' }}>
      <OverlayVideo rate={0} playheadMs={500} layer={{ clipId: 'camera', trackId: 'v2', src: proof ? `/rect-evidence/camera-${sw}x${sh}.png` : 'data:image/svg+xml,' + encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="320" height="240"><path fill="red" d="M0 0h320v240H0z"/></svg>'), kind: 'source', sourceAspect, assetId: 'camera', startMs: 0, srcInMs: 0, srcOutMs: 1000, durMs: 1000, speed: 1, reverse: false, isImage: true, transform }} />
      {(!proof || params.has('handles')) && <TransformHandles clipId="camera" transform={transform} sourceAspect={sourceAspect} stageRef={stage}
        locked={params.has('locked')} pinResizePosition={params.has('pinned')} onLive={setLive} onCancel={() => setLive(null)}
        onCommit={value => { setSaved(value); setLive(null); setCommits(n => n + 1) }} />}
    </div></div></div>
    {proof && <div><p>Exported frame</p><img data-rect-export src={`/rect-evidence/export-${sw}x${sh}-${pw}x${ph}-false.png`} width={pw} height={ph} /></div>}
  </div>
}
createRoot(document.getElementById('root')!).render(<Fixture />)
