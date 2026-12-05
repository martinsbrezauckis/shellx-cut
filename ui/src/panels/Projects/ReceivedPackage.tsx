import { useEffect, useState } from 'react'
import NativeFolderPicker from '../../components/NativeFolderPicker'
import { Button } from '../../ds/controls'
import { Notice, Progress } from '../../ds/feedback'
import { TextField } from '../../ds/inputs'
import { Dialog } from '../../ds/overlays'
import { callVerb, type JobRecord } from '../../lib/client'
import { displayMediaPath } from '../../lib/mediaPath'
import { pickProjectPackage } from '../../lib/tauri'
import { portableErrorMessage, portablePackageNameError } from './portableCopyModel'

export default function ReceivedPackage({ initialPath, onClose, onOpen }: {
  initialPath: string | null
  onClose: () => void
  onOpen: (path: string) => void
}) {
  const [path, setPath] = useState(initialPath ?? '')
  const [destination, setDestination] = useState('')
  const [name, setName] = useState('Received project')
  const [jobId, setJobId] = useState<string | null>(null)
  const [job, setJob] = useState<JobRecord | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const nameError = portablePackageNameError(name)

  useEffect(() => {
    if (!jobId) return
    let active = true
    let timer: number | undefined
    const poll = async () => {
      try {
        const reply = await callVerb('jobs.status', { job_id: jobId })
        if (!active) return
        if (!reply.ok || !reply.result || reply.result.job_id !== jobId) {
          setError(portableErrorMessage(reply.error, 'Package status could not be verified. It may still be unpacking.'))
          timer = window.setTimeout(() => { void poll() }, 1_000)
          return
        }
        setJob(reply.result)
        if (reply.result.state === 'failed') {
          setError(portableErrorMessage(reply.result.error, 'The package could not be opened.'))
          setJobId(null)
          setBusy(false)
          return
        }
        if (reply.result.state === 'done') {
          setJobId(null)
          setBusy(false)
          return
        }
        timer = window.setTimeout(() => { void poll() }, 400)
      } catch {
        if (active) {
          setError('Package status could not be verified. It may still be unpacking.')
          timer = window.setTimeout(() => { void poll() }, 1_000)
        }
      }
    }
    void poll()
    return () => { active = false; if (timer !== undefined) window.clearTimeout(timer) }
  }, [jobId])

  const choosePackage = async () => {
    setError(null)
    try {
      const selected = await pickProjectPackage()
      if (selected) setPath(selected)
    } catch {
      setError('The project package chooser could not open. Try again or restart Cut.')
    }
  }
  const unpack = async () => {
    if (!path || !destination || nameError || busy) return
    setError(null)
    setBusy(true)
    try {
      const reply = await callVerb('project.package_unpack', { path, destination, name })
      if (!reply.ok || !reply.result) {
        setError(portableErrorMessage(reply.error, 'Cut could not start opening the package.'))
        setBusy(false)
        return
      }
      setJob(null)
      setJobId(reply.result.job_id)
    } catch {
      setError('Cut could not reach the local engine. The package was not opened.')
      setBusy(false)
    }
  }
  const result = job?.state === 'done' && job.result && typeof job.result === 'object' && 'destination' in job.result
    && typeof job.result.destination === 'string' ? job.result.destination : null
  const warnings = job?.state === 'done' && job.result && typeof job.result === 'object' && 'warnings' in job.result
    && Array.isArray(job.result.warnings) ? job.result.warnings.filter((warning): warning is string => typeof warning === 'string') : []

  return (
    <Dialog title="Open project package" description="Choose where to unpack this project, then open the copy."
      data-cut-package-receive aria-label="Open project package" size="lg" onClose={onClose}
      footer={<>
        {result
          ? <Button variant="primary" data-cut-action="project-package-open" data-cut-package-open-project onClick={() => { onClose(); onOpen(result) }}>Open project</Button>
          : <Button variant="primary" data-cut-action="project-package-unpack" data-cut-package-unpack busy={busy}
              availability={path && destination && !nameError ? undefined : { state: 'not-now', rule: 'field.required-missing', reason: !path ? 'Choose a project package first.' : !destination ? 'Choose a destination folder first.' : nameError ?? 'Enter a project name.' }}
              onClick={() => { void unpack() }}>Unpack project</Button>}
        <Button variant="quiet" data-cut-action="project-package-close" onClick={onClose}>Close</Button>
      </>}>
      <div className="pj-portable-body">
        <div>
          <Button variant="quiet" data-cut-action="project-package-choose" data-cut-package-choose onClick={() => { void choosePackage() }}>Choose package…</Button>
          <p data-cut-package-path>{path ? displayMediaPath(path) : 'No package selected'}</p>
        </div>
        <TextField label="Project name" prose data-cut-package-name value={name} onChange={(event) => setName(event.target.value)}
          invalid={!!nameError} errorText={nameError ?? undefined} help="The unpacked project will use this name." />
        <NativeFolderPicker kind="portable" label="Destination folder" dialogTitle="Choose where to open the project package — ShellX Cut"
          value={destination} onDesktopRequired={() => setError('Open Cut as a desktop app to choose a destination folder.')}
          onSelected={setDestination} />
        {error && <Notice tone="error" data-cut-package-error>{error}</Notice>}
        {busy && (job
          ? <Progress value={Math.round(job.progress * 100)} label={job.message ?? 'Opening project package…'} />
          : <Progress label="Opening project package…" />)}
        {result && <Notice tone="success" data-cut-package-ready>Project is ready to open.</Notice>}
        {warnings.map((warning, index) => <Notice key={`${index}:${warning}`} tone="warning" data-cut-package-warning>{warning}</Notice>)}
      </div>
    </Dialog>
  )
}
