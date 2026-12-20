import { callVerb } from '../lib/client'

/** Export the recording plan as a project-scoped file without placing an edit. */
export async function saveStandalonePolishedRecording(
  source: string, plan: string, projectKey: string,
  call: typeof callVerb = callVerb,
  wait: () => Promise<unknown> = () => new Promise(resolve => setTimeout(resolve, 2_000)),
): Promise<{ ok: boolean; message: string }> {
  const admitted = await call('screen_record.export', {
    source, plan, format: 'mp4', expected_origin_path_sha256: projectKey,
  })
  if (!admitted.ok) return { ok: false, message: admitted.error?.message ?? 'export refused' }
  const jobId = (admitted.result as { job_id?: unknown } | undefined)?.job_id
  if (typeof jobId !== 'string' || !jobId) return { ok: false, message: 'export admission could not be confirmed; check Jobs before trying again' }
  for (;;) {
    await wait()
    const reply = await call('jobs.status', { job_id: jobId, expected_origin_path_sha256: projectKey })
    if (!reply.ok) return { ok: false, message: `export status unavailable; check job ${jobId} before trying again` }
    const job = reply.result as { state?: string; outcome?: string; error?: { message?: string }; result?: { path?: string } } | undefined
    if (job?.state === 'failed') return { ok: false, message: job.error?.message ?? `export job ${jobId} failed` }
    if (job?.state === 'done') return job.outcome === 'succeeded' && typeof job.result?.path === 'string'
      ? { ok: true, message: 'saved' }
      : { ok: false, message: `export job ${jobId} did not confirm a complete file` }
  }
}
