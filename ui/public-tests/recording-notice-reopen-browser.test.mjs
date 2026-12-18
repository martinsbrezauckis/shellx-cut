import assert from 'node:assert/strict'
import { mkdtemp, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import test from 'node:test'
import { chromium } from 'playwright'
import { createServer } from 'vite'

const bannerText = 'Raw MP4 saved and polished clip added to the current project.'
const projects = ['a', 'b'].map(id => ({
  id, name: `Project ${id.toUpperCase()}`, path: `/projects/${id}.cutproj`,
  created_ms: 1000, last_opened_ms: 1000,
}))
const recordingDoctor = {
  ready: true, start_allowed: true, cards: [],
  monitors: [{ id: 'display-A', index: 1, primary: true, name: 'Primary display' }],
  windows: [], window_capture_supported: true,
  camera: { supported: false, detail: 'Camera unavailable', devices: [] },
  pause: { supported: false, incompatible: [] },
}

test('the delivery notice belongs to one open project session', { timeout: 120_000 }, async t => {
  const cacheDir = await mkdtemp(join(tmpdir(), 'cut-recording-notice-'))
  t.after(() => rm(cacheDir, { recursive: true, force: true }))
  const server = await createServer({
    root: resolve(import.meta.dirname, '..'), cacheDir,
    server: { host: '127.0.0.1', port: 0 },
  })
  t.after(() => server.close())
  await server.listen()
  const browser = await chromium.launch({ headless: true })
  t.after(() => browser.close())

  for (const [scenario, opens] of [
    ['switch away and back', ['b', 'a']],
    ['reopen the current project', ['a']],
    ['dismiss one clean save and keep warnings, recovery and errors', []],
  ]) {
    await t.test(scenario, async () => {
      const page = await browser.newPage({ viewport: { width: 1440, height: 980 } })
      page.setDefaultTimeout(10_000)
      const errors = []
      page.on('pageerror', error => errors.push(error.message))
      let current = projects[0]
      let openCount = 0
      let take = 0
      let stopOutcome = 'saved'
      const projectState = () => ({
        schema: 'shellx-cut/project/1', name: current.name,
        project_identity: {
          schema: 'shellx-cut/project-identity/1', project_name: current.name,
          origin_path_sha256: `sha256:${current.id.repeat(64)}`,
        },
        project_revision: `revision-${openCount}`,
        settings: { width: 1920, height: 1080, fps: 30, audio_rate: 48000 },
        assets: {}, tracks: [], markers: [], caption_styles: {}, checkpoints: [],
      })
      await page.addInitScript(() => {
        window.WebSocket = class {
          static OPEN = 1
          readyState = 1
          constructor() { queueMicrotask(() => this.onopen?.()) }
          send() {}
          close() {}
        }
        localStorage.setItem('shellx-cut.recording-preset.v1', JSON.stringify({
          schema: 'shellx-cut/recording-preset/1', source: { kind: 'display', monitorId: 'display-A' },
          fps: 30, durationMs: null, startCountdownSeconds: 0, audio: false, systemAudio: false,
          keys: false, raw: false, studio: { background: 'gradient' },
        }))
      })
      await page.route('**/api/verb/**', async route => {
        const verb = new URL(route.request().url()).pathname.split('/').at(-1)
        let result = {}
        if (verb === 'project.open') {
          current = projects.find(project => project.path === route.request().postDataJSON().path)
          openCount += 1
          result = { project: projectState(), path: current.path }
        }
        if (verb === 'project.state') result = projectState()
        if (verb === 'project.list') result = { projects }
        if (verb === 'project.ops') result = { ops: [], has_more: false, limit: 100, encoded_bytes: 0 }
        if (verb === 'system.doctor') result = { essential_ok: true, cards: [], os: 'linux' }
        if (verb === 'screen_record.doctor') result = recordingDoctor
        if (verb === 'screen_record.start') result = { capture_id: `take-${++take}` }
        if (verb === 'screen_record.status') result = { capture_id: `take-${take}`, ready: true, terminal: false, since_first_screen_frame_ms: 0 }
        if (verb === 'screen_record.stop') {
          if (stopOutcome === 'retry') return route.fulfill({ json: { ok: false, error: { code: 'busy', message: 'Try again.' } } })
          result = { capture_id: `take-${take}`, raw_path: '/fixture/raw.mp4', source: '/fixture/source.mp4', plan: '/fixture/plan.json' }
          if (stopOutcome === 'warning') result.notes = ['Check the sound.']
          if (stopOutcome === 'input') result.input_hook = { state: 'unavailable', backend: 'rdevin_x11', reason: 'startup_failed', capture_keys: false }
          if (stopOutcome === 'error') result.raw_path = null
        }
        if (verb === 'screen_record.studio_event') result = { last_event: route.request().postDataJSON().event }
        if (verb === 'screen_record.polish') result = { placed: true, clip_id: `clip-${take}` }
        if (verb === 'screen_record.pending') result = { recordings: [] }
        if (verb === 'screen_record.recovery_status') result = { captures: [] }
        if (verb === 'jobs.list') result = { jobs: [] }
        return route.fulfill({ json: { ok: true, result } })
      })

      try {
        await page.goto(server.resolvedUrls.local[0])
        const app = page.locator('[data-cut-app-root]')
        const banner = page.locator('[data-cut-recording-session="done"]')
        const record = async (another = false) => {
          await page.locator('[data-cut-mode="record"]').click()
          if (another) await page.locator('[data-cut-action="record-new-take"]').click()
          await page.locator('[data-cut-action="record-start"]').click()
          await page.locator('[data-cut-record-phase="recording"]').waitFor()
          await page.locator('[data-cut-action="record-stop"]').click()
          await page.locator('[data-cut-action="record-open-edit"]').click().catch(async error => {
            throw new Error(await page.locator('[data-cut-panel="record"]').innerText(), { cause: error })
          })
          await banner.getByText(bannerText, { exact: true }).waitFor()
          assert.equal(await banner.getAttribute('role'), 'status')
          assert.equal(await banner.getAttribute('data-ds-notice'), 'success')
          assert.match(await banner.getAttribute('class'), /ds-notice--banner/)
        }
        const open = async id => {
          await page.getByRole('tab', { name: 'Projects', exact: true }).click()
          await page.locator(`[data-cut-project-open="${id}"]`).click()
          await app.locator('[data-cut-panel="preview"]').waitFor()
          await page.locator('[data-cut-left-tab="assets"][aria-selected="true"]').waitFor()
        }
        await open('a')
        await record()
        const dismiss = page.locator('[data-cut-action="record-session-dismiss"]')
        if (!opens.length) {
          await dismiss.press('Enter')
          await banner.waitFor({ state: 'detached' })
          assert.equal(await app.getAttribute('data-cut-recording-banner'), null)
          // Record still owns its result, and returning to Edit keeps this confirmation hidden.
          await page.locator('[data-cut-mode="record"]').click()
          await page.locator('[data-cut-action="record-open-edit"]').click()
          await app.locator('[data-cut-panel="preview"]').waitFor()
          assert.equal(await banner.count(), 0)
        }
        for (const id of opens) {
          await open(id)
          assert.equal(await banner.count(), 0, `stale delivery notice after opening project ${id}`)
        }
        assert.equal(openCount, opens.length + 1)
        await record(true)
        await dismiss.waitFor()
        if (!opens.length) {
          await dismiss.click()
          await page.clock.install()
          for (const outcome of ['warning', 'input', 'error']) {
            // Separate F9 presses beyond the recording toggle's 400 ms deduplication window.
            await page.clock.fastForward(500)
            await page.keyboard.press('F9')
            await page.locator('[data-cut-recording-session="recording"]').waitFor()
            assert.equal(await page.locator('[data-cut-recording-session="recording"]').getAttribute('data-ds-notice'), 'live')
            assert.equal(await dismiss.count(), 0)
            const stop = page.locator('[data-cut-action="record-session-stop"]')
            stopOutcome = 'retry'
            await stop.click()
            await page.locator('[data-cut-recording-session="recovery"]').waitFor()
            assert.equal(await page.locator('[data-cut-recording-session="recovery"]').getAttribute('data-ds-notice'), 'warning')
            assert.equal(await dismiss.count(), 0)
            stopOutcome = outcome
            await stop.click()
            if (outcome === 'warning') await banner.getByText(/Check the sound/).waitFor()
            else if (outcome === 'input') await banner.locator('[data-cut-rec-input-hook-warning]').waitFor()
            else await page.locator('[data-cut-recording-session="error"][data-ds-notice="error"]').waitFor()
            if (outcome !== 'error') assert.equal(await banner.getAttribute('data-ds-notice'), 'warning')
            assert.equal(await dismiss.count(), 0)
          }
        }
        assert.deepEqual(errors, [])
      } finally {
        await page.close()
      }
    })
  }
})
