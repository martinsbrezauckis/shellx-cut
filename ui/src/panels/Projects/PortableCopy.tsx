import { displayMediaPath } from '../../lib/mediaPath'
import { useCallback, useEffect, useRef, useState } from 'react'
import NativeFolderPicker from '../../components/NativeFolderPicker'
import { Availability, AvailabilityGroup, useControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { Checkbox } from '../../ds/controls'
import { TextField } from '../../ds/inputs'
import { Notice, Progress } from '../../ds/feedback'
import { Dialog } from '../../ds/overlays'
import { Card } from '../../ds/containers'
import { toast } from '../../ds/feedback'
import { callVerb, type JobRecord, type PortableB5RelinkReceipt } from '../../lib/client'
import type { PortablePackagePlan } from '../../lib/clientResults'
import {
  formatPortableBytes,
  PORTABLE_NAME_HINT,
  portableErrorMessage,
  portableNameForProject,
  portablePackageCancellationMessage,
  portablePackageNameError,
  portablePreviewNeedsInvalidation,
  type PortableCopyPhase,
} from './portableCopyModel'
import './portableCopy.css'

interface PortableCopyDialogProps {
  projectName: string
  format: 'file' | 'folder'
  b5Receipt: PortableB5RelinkReceipt | null
  scopeKey: string
  onClose: () => void
  onOpenCopy: (path: string) => void
  onOpenPackage: (path: string) => void
}

function CopyDialog({ projectName, format, b5Receipt, scopeKey, onClose, onOpenCopy, onOpenPackage }: PortableCopyDialogProps) {
  const [name, setName] = useState(() => portableNameForProject(projectName))
  const [destination, setDestination] = useState<string | null>(null)
  const [phase, setPhase] = useState<PortableCopyPhase>('form')
  const [plan, setPlan] = useState<PortablePackagePlan | null>(null)
  const [planHash, setPlanHash] = useState('')
  const [reviewedSources, setReviewedSources] = useState(false)
  const [jobId, setJobId] = useState<string | null>(null)
  const [job, setJob] = useState<JobRecord | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [cancelPending, setCancelPending] = useState(false)
  const activeScope = useRef<string | null>(scopeKey)
  useEffect(() => {
    activeScope.current = scopeKey
    return () => { activeScope.current = null }
  }, [scopeKey])
  const nameError = portablePackageNameError(name)
  const targetOccupied = plan?.target_status === 'occupied'
  const sourceInventoryComplete = !!plan && Array.isArray(plan.assets)
    && plan.assets.length === plan.source_file_count
    && plan.assets.every((asset) => typeof asset.asset === 'string' && asset.asset.length > 0
      && typeof asset.source_path === 'string' && asset.source_path.length > 0)
  const b5ReceiptIdentity = b5Receipt
    ? `${b5Receipt.grouped_op_id}:${b5Receipt.post_revision}:${b5Receipt.plan_hash}`
    : ''

  const resetPreview = useCallback(() => {
    setPlan(null)
    setPlanHash('')
    setReviewedSources(false)
    setJob(null)
    setJobId(null)
    setPhase('form')
  }, [])

  const preview = useCallback(async () => {
    if (!destination || nameError) return
    setError(null)
    setPlan(null)
    setPlanHash('')
    setReviewedSources(false)
    setPhase('previewing')
    try {
      const response = await callVerb('project.package_plan', {
        destination,
        name,
        ...(format === 'file' ? { format } : {}),
        ...(b5Receipt ? { b5_receipt: b5Receipt } : {}),
      })
      if (activeScope.current !== scopeKey) return
      if (!response.ok || !response.result) {
        setError(portableErrorMessage(response.error, 'Cut could not inspect this copy.'))
        setPhase('form')
        return
      }
      const nextPlan = response.result.plan
      if (!Array.isArray(nextPlan.assets) || nextPlan.assets.length !== nextPlan.source_file_count
        || nextPlan.assets.some((asset) => typeof asset.source_path !== 'string' || !asset.source_path)) {
        setError('Cut could not show every source file. No copy was created; preview again after updating Cut.')
        setPhase('form')
        return
      }
      setPlan(nextPlan)
      setPlanHash(response.result.plan_hash)
      setPhase('ready')
    } catch {
      if (activeScope.current !== scopeKey) return
      setError('Cut could not reach the local engine. No copy was created.')
      setPhase('form')
    }
  }, [b5Receipt, destination, format, name, nameError, scopeKey])

  const create = useCallback(async () => {
    if (!destination || !plan || !planHash || targetOccupied || !sourceInventoryComplete || !reviewedSources) return
    setError(null)
    setPhase('creating')
    try {
      const response = await callVerb('project.package_create', {
        destination,
        name,
        plan_hash: planHash,
        ...(format === 'file' ? { format } : {}),
        ...(b5Receipt ? { b5_receipt: b5Receipt } : {}),
      })
      if (activeScope.current !== scopeKey) return
      if (!response.ok || !response.result) {
        setError(portableErrorMessage(response.error, 'Cut did not start the copy.'))
        resetPreview()
        return
      }
      setJobId(response.result.job_id)
      setJob(null)
    } catch {
      if (activeScope.current !== scopeKey) return
      setError('Cut could not reach the local engine. No copy was confirmed.')
      resetPreview()
    }
  }, [b5Receipt, destination, format, name, plan, planHash, resetPreview, reviewedSources, scopeKey, sourceInventoryComplete, targetOccupied])

  // A B5 receipt is current-revision-bound. Drop any plan created under an
  // earlier value instead of allowing a stale review dialog to imply it can
  // still publish.
  useEffect(() => {
    resetPreview()
  }, [b5ReceiptIdentity, resetPreview])

  useEffect(() => {
    if (!jobId) return
    let disposed = false
    let timer: number | null = null
    const poll = async () => {
      try {
        const response = await callVerb('jobs.status', { job_id: jobId })
        if (disposed) return
        if (!response.ok || !response.result || response.result.job_id !== jobId) {
          setError(portableErrorMessage(response.error, 'Copy status could not be verified. It may still be running.'))
          timer = window.setTimeout(() => { void poll() }, 1_000)
          return
        }
        const record = response.result
        setJob(record)
        const cancellation = portablePackageCancellationMessage(record)
        if (cancellation) {
          setJobId(null)
          setError(cancellation)
          resetPreview()
          return
        }
        if (record.state === 'done') {
          setJobId(null)
          setPhase('complete')
          return
        }
        if (record.state === 'failed') {
          setJobId(null)
          setError(portableErrorMessage(record.error, 'The copy did not finish.'))
          resetPreview()
          return
        }
        timer = window.setTimeout(() => { void poll() }, 400)
      } catch {
        if (!disposed) {
          setError('Copy status could not be verified. It may still be running.')
          timer = window.setTimeout(() => { void poll() }, 1_000)
        }
      }
    }
    void poll()
    return () => {
      disposed = true
      if (timer !== null) window.clearTimeout(timer)
    }
  }, [jobId, resetPreview])

  const cancel = async () => {
    // The job number arrives a moment after Create: say so instead of a click that does nothing.
    if (!jobId) {
      toast.show({ tone: 'info', text: 'The copy is still starting. Try again in a moment.', key: 'portable-copy-starting' })
      return
    }
    setCancelPending(true)
    setError(null)
    try {
      const response = await callVerb('jobs.cancel', { job_id: jobId })
      if (!response.ok) setError(portableErrorMessage(response.error, 'Cut could not cancel the copy.'))
    } catch {
      setError('Cut could not cancel the copy.')
    } finally {
      setCancelPending(false)
    }
  }

  const updateName = (next: string) => {
    setName(next)
    if (portablePreviewNeedsInvalidation(phase)) resetPreview()
  }
  const updateDestination = (next: string) => {
    setDestination(next)
    if (portablePreviewNeedsInvalidation(phase)) resetPreview()
  }

  const duplicateReferences = plan ? plan.source_file_count - plan.unique_media_count : 0
  const savedBytes = plan ? plan.total_source_bytes - plan.total_package_bytes : 0
  const finishedPath = job?.state === 'done' && job.result && typeof job.result === 'object'
    && 'destination' in job.result && typeof job.result.destination === 'string'
    && job.result.destination === plan?.target ? job.result.destination : null
  const packageExtension = format === 'file' ? '.cutpackage' : '.cutproj'
  const insufficientSpace = format === 'file' && plan?.available_bytes != null
    && plan.estimated_required_bytes != null && plan.available_bytes < plan.estimated_required_bytes
  // The form gives way to the progress and then to the result; it is drawn while the copy is being set up.
  const showForm = phase === 'form' || phase === 'previewing' || phase === 'ready' || phase === 'confirming'

  return (
    <Dialog
      title={format === 'file' ? 'Save project package' : 'Take this project with you'}
      description="Collect used media and available recording editing files. Originals stay where they are."
      size="lg"
      className="pj-portable-dialog"
      data-cut-portable-copy
      data-cut-portable-state={phase}
      aria-label={format === 'file' ? 'Save project package' : 'Make a portable copy'}
      closeLabel="Close portable copy"
      closeProps={{ 'data-cut-action': 'portable-copy', 'data-cut-portable-close': '' }}
      scrimProps={{ 'data-cut-portable-scrim': '' }}
      onClose={() => onClose()}
      footer={(
        <>
          {phase === 'form' && <PreviewButton destination={destination} nameError={nameError} failed={!!error} onClick={() => void preview()} />}
          {phase === 'previewing' && <span className="pj-portable-wait" aria-live="polite">Checking used media…</span>}
          {phase === 'ready' && <>
            <Button data-cut-action="portable-copy" data-cut-portable-edit onClick={resetPreview}>Edit copy</Button>
            <ReviewButton taken={targetOccupied} noSpace={insufficientSpace} onClick={() => setPhase('confirming')} />
          </>}
          {phase === 'confirming' && <>
            <Button data-cut-action="portable-copy" data-cut-portable-confirm-cancel onClick={() => setPhase('ready')}>Back</Button>
            <CreateButton reviewed={reviewedSources} onClick={() => void create()} />
          </>}
          {phase === 'creating' && <Button data-cut-action="portable-copy" data-cut-portable-background onClick={onClose}>Continue in background</Button>}
          {phase === 'complete' && <>
            {finishedPath && <Button variant="primary" data-cut-action="portable-copy-open" data-cut-portable-open-copy onClick={() => { onClose(); if (format === 'file') onOpenPackage(finishedPath); else onOpenCopy(finishedPath) }}>{format === 'file' ? 'Open package…' : 'Open the copy'}</Button>}
            <Button variant="quiet" data-cut-action="portable-copy" data-cut-portable-done onClick={onClose}>Done</Button>
          </>}
        </>
      )}
    >
      <div className="pj-portable-body">
        {showForm && (
          <AvailabilityGroup id="portable-copy-checking" conditions={{ 'operation.running': phase === 'previewing' }} blocked="grey">
            <TextField
              label="Copy name"
              className="pj-portable-name"
              data-cut-action="portable-copy"
              data-cut-portable-name
              value={name}
              invalid={!!nameError}
              errorText={nameError ?? undefined}
              help={nameError ? undefined : `${PORTABLE_NAME_HINT}. Cut adds ${packageExtension}.`}
              onChange={(event) => updateName(event.target.value)}
            />
            <NativeFolderPicker
              kind="portable"
              label="Destination folder"
              dialogTitle="Choose a folder for the portable copy — ShellX Cut"
              value={destination ?? ''}
              onChooseStart={() => setError(null)}
              onDesktopRequired={() => setError('Portable copies need the desktop app to choose a local destination folder.')}
              onSelected={updateDestination}
            />
          </AvailabilityGroup>
        )}
        {error && <Notice tone="error" data-cut-portable-error>{error}</Notice>}

        {plan && showForm && (
          <section className="pj-portable-preview" data-cut-portable-preview>
            <div className="pj-portable-preview-title"><strong>Copy preview</strong><span>{plan.name}{packageExtension}</span></div>
            <dl>
              <div><dt>Files to carry</dt><dd data-cut-portable-source-files>{plan.source_file_count}</dd></div>
              <div><dt>Unique files to copy</dt><dd data-cut-portable-unique-files>{plan.unique_media_count}</dd></div>
              <div><dt>Copy size</dt><dd data-cut-portable-size>{formatPortableBytes(plan.total_package_bytes)}</dd></div>
              {format === 'file' && <div><dt>Space needed</dt><dd data-cut-package-space-needed>{plan.estimated_required_bytes == null ? 'Estimate unavailable' : formatPortableBytes(plan.estimated_required_bytes)}</dd></div>}
              {format === 'file' && <div><dt>Space available</dt><dd data-cut-package-space-available>{plan.available_bytes == null ? 'Unavailable' : formatPortableBytes(plan.available_bytes)}</dd></div>}
              <div><dt>Duplicates avoided</dt><dd>{duplicateReferences > 0 ? `${duplicateReferences} · ${formatPortableBytes(savedBytes)} saved` : 'None'}</dd></div>
            </dl>
            {insufficientSpace && <Notice tone="error" data-cut-package-space-error>There is not enough space for this project package. Choose another destination with more free space.</Notice>}
            <div className="pj-portable-sources" data-cut-portable-source-list>
              <strong>Source files included</strong>
              {plan.assets.length === 0 ? <p>No media files are referenced by this project.</p> : (
                <ul>{plan.assets.map((asset, index) => (
                  <li key={`${asset.package_path}:${index}`}><span>{asset.asset}</span><code>{displayMediaPath(asset.source_path)}</code></li>
                ))}</ul>
              )}
            </div>
            {plan.recordings_not_carried.length > 0 && (
              <Notice tone="warning" title="Some recordings will lose editing controls in this copy" data-cut-portable-recordings-not-carried>
                <p>Their rendered clips will still play.</p>
                <ul>{plan.recordings_not_carried.map(({ take, reason }) => (
                  <li key={take}>{take}: {reason}</li>
                ))}</ul>
              </Notice>
            )}
            <ul className="pj-portable-policy" aria-label="Copy safeguards">
              <li>Timeline media and available recording editing files are included.</li>
              <li>Offline timeline media refuses the copy; unavailable recording editing files are listed above.</li>
              <li>Rebuildable caches are excluded; original files are never changed.</li>
              <li>{targetOccupied ? 'That copy name already exists in this folder.' : `The name is free now; Cut checks it again before saving and never replaces an existing ${format === 'file' ? 'file' : 'folder'}.`}</li>
            </ul>
          </section>
        )}

        {phase === 'confirming' && plan && !targetOccupied && (
          <section className="pj-portable-confirm" data-cut-portable-confirm>
            <strong>Ready to create this copy?</strong>
            <p>Cut will copy {plan.unique_media_count} used media file{plan.unique_media_count === 1 ? '' : 's'}, check the used media, then save the new project copy as {plan.name}{packageExtension}. Your open project will not change.</p>
            {plan.recordings_not_carried.length > 0 && <p>{plan.recordings_not_carried.length} recording{plan.recordings_not_carried.length === 1 ? '' : 's'} will have rendered clips only.</p>}
            <Checkbox data-cut-action="portable-copy" data-cut-portable-source-reviewed checked={reviewedSources} onChange={(event) => setReviewedSources(event.target.checked)} label="I reviewed the source files listed above." />
          </section>
        )}

        {phase === 'creating' && (
          <section className="pj-portable-progress" data-cut-portable-job data-cut-portable-job-state={job?.state ?? 'queued'} aria-live="polite">
            {job
              ? <Progress value={Math.round(job.progress * 100)} label={job.message ?? 'Copying'} cancelLabel="Cancel copy" cancelBusy={cancelPending} onCancel={() => void cancel()} cancelProps={{ 'data-cut-action': 'portable-copy', 'data-cut-portable-cancel': true }} />
              : <Progress label="Copy is queued." cancelLabel="Cancel copy" cancelBusy={cancelPending} onCancel={() => void cancel()} cancelProps={{ 'data-cut-action': 'portable-copy', 'data-cut-portable-cancel': true }} />}
            <p>You can close this window and keep editing; the copy continues in the job indicator.</p>
          </section>
        )}

        {phase === 'complete' && (
          <Notice tone="success" title="Portable copy is ready." data-cut-portable-success>
            <p>{plan?.name}{packageExtension} was saved in the selected folder. The original project and media were not changed.</p>
            {format === 'folder' && (
              <p>
                {finishedPath
                  ? <>Choose <strong>Open the copy</strong> now. To open it later, choose </>
                  : <>Cut could not confirm the copy's location. Choose </>}
                <strong>Projects → Open project folder…</strong> and select the .cutproj folder.
                {' '}Opening the copy adds it to Projects so you can search for it by name.
              </p>
            )}
            {format === 'file' && !finishedPath && <p>Cut could not confirm the package's location. Choose Projects → Open project package… and select the saved .cutpackage file.</p>}
            {plan && plan.recordings_not_carried.length > 0 && <p>{plan.recordings_not_carried.length} recording{plan.recordings_not_carried.length === 1 ? '' : 's'} kept rendered clips without recording edit controls.</p>}
          </Notice>
        )}
      </div>
    </Dialog>
  )
}

function PreviewButton({ destination, nameError, failed, onClick }: { destination: string | null; nameError: string | null; failed: boolean; onClick: () => void }) {
  const answer = useControl('portable-copy-preview', { 'library.projects-no-destination': !destination, 'library.projects-copy-name-invalid': !!nameError })
  return <Button variant="primary" data-cut-action="portable-copy-preview" data-cut-portable-preview availability={answer} onClick={onClick}>{failed ? 'Try preview again' : 'Preview copy'}</Button>
}

function ReviewButton({ taken, noSpace, onClick }: { taken: boolean; noSpace?: boolean; onClick: () => void }) {
  const answer = useControl('portable-copy-review', { 'library.projects-copy-name-taken': taken, 'library.projects-insufficient-space': !!noSpace })
  return <Button variant="primary" data-cut-action="portable-copy-review" data-cut-portable-review availability={answer} onClick={onClick}>Review copy</Button>
}

function CreateButton({ reviewed, onClick }: { reviewed: boolean; onClick: () => void }) {
  const answer = useControl('portable-copy-create', { 'library.projects-sources-not-reviewed': !reviewed })
  return <Button variant="primary" data-cut-action="portable-copy-create" data-cut-portable-create availability={answer} onClick={onClick}>Create portable copy</Button>
}

/** Discoverable Projects route for the verified, non-destructive package flow. The card is drawn only with an open
 * project, and only where a folder can be chosen (the desktop app). */
export default function PortableCopy({ projectName, b5Receipt, scopeKey, onOpenCopy, onOpenPackage }: { projectName: string | null; b5Receipt: PortableB5RelinkReceipt | null; scopeKey: string; onOpenCopy: (path: string) => void; onOpenPackage: (path: string) => void }) {
  const [format, setFormat] = useState<'file' | 'folder' | null>(null)
  useEffect(() => setFormat(null), [scopeKey])
  if (!projectName) return null
  return (
    <Availability rule="shell.desktop">
      <Card className="pj-portable-launch" data-cut-portable-launch title="Take this project with you" footer={<><Button variant="secondary" data-cut-action="portable-copy" data-cut-portable-open onClick={() => setFormat('folder')}>Make a copy…</Button><Button variant="secondary" data-cut-action="project-package-save" data-cut-package-save-open onClick={() => setFormat('file')}>Save project package…</Button></>}>
        <span>Collect the media this project uses into a new copy.</span>
        {format && <CopyDialog key={format} projectName={projectName} format={format} b5Receipt={b5Receipt} scopeKey={scopeKey} onClose={() => setFormat(null)} onOpenCopy={onOpenCopy} onOpenPackage={onOpenPackage} />}
      </Card>
    </Availability>
  )
}
