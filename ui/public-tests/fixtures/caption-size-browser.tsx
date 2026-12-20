import { createRoot } from 'react-dom/client'
import ProjectCaptionsSection from '../../src/panels/Inspector/ProjectCaptionsSection'
import type { Project } from '../../src/lib/client'
import '../../src/panels/Inspector/inspector.css'

const project = {
  name: 'caption-size-test',
  tracks: [{ id: 'txt1', kind: 'caption', visible: true, clips: [
    { id: 'text1', kind: 'caption', style_ref: 'txt_bottom', text: 'Example', range_ms: [0, 1000] },
  ] }],
  assets: {},
} as unknown as Project
createRoot(document.getElementById('root')!).render(
  <ProjectCaptionsSection project={project} playheadMs={0} onSeek={() => {}} />,
)
