import assert from 'node:assert/strict'
import { saveStandalonePolishedRecording } from '../src/app/saveStandalonePolishedRecording'
import { callVerb } from '../src/lib/client'
import { recordingResultTitle } from '../src/panels/Record/recordingResultTitle'

type Reply = { ok: boolean; result?: unknown; error?: { message?: string } }
async function exercise(status: Reply) {
  const calls: Array<{ verb: string; args: unknown }> = []
  const fake = (async (verb: string, args: unknown) => {
    calls.push({ verb, args })
    return verb === 'screen_record.export'
      ? { ok: true, result: { job_id: 'job-1' } }
      : status
  }) as typeof callVerb
  const result = await saveStandalonePolishedRecording('recording.mp4', 'plan.json', 'sha256:project', fake, async () => {})
  assert.deepEqual(calls.map(call => call.verb), ['screen_record.export', 'jobs.status'])
  assert.deepEqual(calls[0].args, {
    source: 'recording.mp4', plan: 'plan.json', format: 'mp4', expected_origin_path_sha256: 'sha256:project',
  })
  assert.deepEqual(calls[1].args, { job_id: 'job-1', expected_origin_path_sha256: 'sha256:project' })
  return result
}

assert.equal((await exercise({ ok: true, result: { state: 'done', outcome: 'succeeded', result: { path: 'exports/polished.mp4' } } })).ok, true)
assert.equal((await exercise({ ok: true, result: { state: 'done', outcome: 'partial', result: { path: 'exports/polished.mp4' } } })).ok, false)
assert.equal((await exercise({ ok: true, result: { state: 'failed', outcome: 'failed', error: { message: 'encoder failed' } } })).message, 'encoder failed')
assert.equal((await exercise({ ok: true, result: { state: 'failed', outcome: 'cancelled' } })).ok, false)

assert.equal(recordingResultTitle('saved', false, true), 'Polished MP4 saved')
assert.equal(recordingResultTitle('saved', false, false), 'Editable clip added to current project')
assert.equal(recordingResultTitle('saved', true, false), 'Unedited raw MP4 saved')
console.log('PASS standalone polished export states')
