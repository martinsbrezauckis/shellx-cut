import { useState } from 'react'
import { createRoot } from 'react-dom/client'
import { VoiceoverTrackControl } from '../../src/panels/Timeline/VoiceoverTrackControl'
import { callVerb, setEditorProjectOrigin, type Project } from '../../src/lib/client'

function Fixture({ projectRevision }: { projectRevision: string }) {
  const [mounted, setMounted] = useState(true)
  Object.assign(window, { voiceoverDoctorMount: () => setMounted(true), voiceoverDoctorUnmount: () => setMounted(false) })
  return mounted
    ? <VoiceoverTrackControl trackId="audio-1" locked={false} projectRevision={projectRevision} playheadMs={0} exportRange={null} />
    : <div data-test-unmounted />
}

const reply = await callVerb('project.state', {})
if (!reply.ok) throw new Error('Voiceover fixture could not load its project')
const project = reply.result as Project
setEditorProjectOrigin(project.project_identity?.origin_path_sha256)
createRoot(document.getElementById('root')!).render(<Fixture projectRevision={project.project_revision ?? ''} />)
