import { useState } from 'react'
import { createRoot } from 'react-dom/client'
import { useRecordingExport } from '../../src/panels/Record/useRecordingExport'

function Fixture() {
  const [project, setProject] = useState('project-a')
  const [capture, setCapture] = useState('capture-1')
  const [mounted, setMounted] = useState(true)
  Object.assign(window, {
    changeExportOwner: () => { setProject('project-b'); setCapture('capture-2') },
    returnExportOwner: () => { setProject('project-a'); setCapture('capture-1') },
    unmountExportHook: () => setMounted(false),
  })
  return mounted ? <ExportFixture project={project} owner={`${project}/${capture}`} /> : <div data-test-unmounted />
}

function ExportFixture({ project, owner }: { project: string; owner: string }) {
  const { exportJob, exportRunning, exportCancelable, exportBlocked, exportNote, exportClip, cancelExport } = useRecordingExport({
    capture: { source: '/fixture/capture/source.mp4', plan: '/fixture/capture/plan.json' },
    projectKey: project,
    ownerKey: owner,
    format: 'mp4',
    outputPath: null,
  })
  return <div data-test-owner={owner}>
    <button data-test-export disabled={exportRunning || !!exportBlocked} onClick={() => void exportClip()}>Export</button>
    {exportCancelable && <button data-test-cancel onClick={() => void cancelExport()}>Cancel</button>}
    <span data-test-job={exportJob?.id ?? ''} />
    <p data-test-note>{exportNote}</p>
  </div>
}

createRoot(document.getElementById('root')!).render(<Fixture />)
