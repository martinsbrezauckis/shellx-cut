import assert from 'node:assert/strict'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import test from 'node:test'
import { chromium } from 'playwright'
import { createServer } from 'vite'
import react from '@vitejs/plugin-react'

const oldScan = '2026-10-04T08:00:00Z'
const newScan = '2026-10-04T08:01:00Z'
const doctor = (matte, premium = 'missing', scanned_at = oldScan) => ({
  ok: true,
  result: { schema: 'shellx-cut/doctor/1', scanned_at, cards: [
    { id: 'matte', status: matte, hint: matte === 'missing' ? 'Install RVM' : null, details: {} },
    { id: 'matte_premium', status: premium, details: {} },
  ] },
})
const fulfill = (route, body) => route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify(body) })

async function mounted(t, fixturePath = '/__matte_refresh__') {
  const cacheDir = mkdtempSync(join(tmpdir(), 'cut-matte-refresh-'))
  t.after(() => rmSync(cacheDir, { recursive: true, force: true }))
  const server = await createServer({
    root: fileURLToPath(new URL('..', import.meta.url)), cacheDir, configFile: false,
    plugins: [react(), { name: 'matte-refresh-fixture', configureServer(vite) {
      vite.middlewares.use('/__matte_owner__', (_request, response) => {
        response.setHeader('content-type', 'text/html')
        response.end(`<div id="root"></div><script type="module">
          import RefreshRuntime from '/@react-refresh'
          RefreshRuntime.injectIntoGlobalHook(window)
          window.$RefreshReg$ = () => {}
          window.$RefreshSig$ = () => type => type
          window.__vite_plugin_react_preamble_installed__ = true
        </script><script type="module" src="/public-tests/fixtures/matte-doctor-owner-browser.tsx"></script>`)
      })
      vite.middlewares.use('/__matte_refresh__', (_request, response) => {
        response.setHeader('content-type', 'text/html')
        response.end(`<div id="root"></div><script type="module">
          import RefreshRuntime from '/@react-refresh'
          RefreshRuntime.injectIntoGlobalHook(window)
          window.$RefreshReg$ = () => {}
          window.$RefreshSig$ = () => type => type
          window.__vite_plugin_react_preamble_installed__ = true
        </script><script type="module" src="/public-tests/fixtures/matte-refresh-browser.tsx"></script>`)
      })
    } }], server: { host: '127.0.0.1', port: 0 },
  })
  t.after(() => server.close())
  await server.listen()
  const browser = await chromium.launch({ headless: true })
  t.after(() => browser.close())
  const page = await browser.newPage()
  const errors = []
  page.on('pageerror', error => errors.push(String(error)))
  const doctors = []
  const setups = []
  const jobs = []
  const edits = []
  await page.route('**/api/verb/**', route => {
    const verb = new URL(route.request().url()).pathname.split('/').at(-1)
    if (verb === 'system.doctor') { doctors.push(route); return }
    if (verb === 'system.setup_matte') { setups.push(route); return }
    if (verb === 'jobs.status') { jobs.push(route); return }
    if (verb === 'edit.matte') { edits.push(route); return }
    return fulfill(route, { ok: true, result: {} })
  })
  await page.goto(new URL(fixturePath, server.resolvedUrls.local[0]).href)
  const waitFor = async (items, count) => {
    for (let i = 0; i < 100 && items.length < count; i++) await page.waitForTimeout(25)
    assert.ok(items.length >= count, `expected request ${count}, saw ${items.length}`)
    return items[count - 1]
  }
  return { page, errors, doctors, setups, jobs, edits, waitFor }
}

test('Standard explains subject limits before installation and before applying a matte', async t => {
  const { page, errors, doctors, setups, edits, waitFor } = await mounted(t)
  const drawer = page.locator('[data-cut-matte]')
  for (const [index, state] of ['missing', 'ok'].entries()) {
    if (index) await page.locator('[data-cut-matte-recheck]').click()
    await fulfill(await waitFor(doctors, index + 1), doctor(state))
    await drawer.locator(state === 'missing' ? '[data-cut-matte-install-rvm]' : '[data-cut-matte-apply]').waitFor()
    const text = await drawer.innerText()
    assert.match(text, /Standard is designed for people/)
    assert.match(text, /animals or objects.*Premium.*subject picker/i)
    assert.match(text, state === 'missing' ? /Install Standard/ : /Standard \(people\)/)
    if (process.env.CUT_EVIDENCE_DIR) {
      for (const theme of ['dark', 'light']) {
        await page.evaluate(value => document.documentElement.setAttribute('data-theme', value), theme)
        await drawer.screenshot({ path: join(process.env.CUT_EVIDENCE_DIR, `standard-${state}-${theme}.png`), animations: 'disabled' })
      }
    }
  }
  assert.equal(setups.length, 0)
  assert.equal(edits.length, 0)
  assert.deepEqual(errors, [])
})

test('Matte cached open and forced Re-check honor latest success and failure', async t => {
  const { page, errors, doctors, waitFor } = await mounted(t)
  const initial = await waitFor(doctors, 1)
  assert.deepEqual(initial.request().postDataJSON(), {})
  await fulfill(initial, doctor('missing'))
  await page.locator('[data-cut-matte-requirements]').waitFor()
  await page.locator('[data-cut-matte-recheck]').click()
  const fresh = await waitFor(doctors, 2)
  assert.deepEqual(fresh.request().postDataJSON(), { refresh: true })
  assert.ok(Date.parse(newScan) > Date.parse(oldScan))
  await fulfill(fresh, doctor('ok', 'ok', newScan))
  await page.locator('[data-cut-matte-ready="true"]').waitFor()
  await page.locator('[data-test-project-b]').click()
  const bCached = await waitFor(doctors, 3)
  assert.deepEqual(bCached.request().postDataJSON(), {})
  await fulfill(bCached, doctor('missing'))
  await page.locator('[data-cut-matte-requirements]').waitFor()
  await page.locator('[data-test-project-a]').click()
  const aCached = await waitFor(doctors, 4)
  await fulfill(aCached, doctor('missing'))
  await page.locator('[data-cut-matte-requirements]').waitFor()
  await page.locator('[data-cut-matte-recheck]').click()
  const latestFailure = await waitFor(doctors, 5)
  await fulfill(latestFailure, { ok: false, error: { code: 'unavailable', message: 'Check could not run.', suggested_action: 'Restore the connection.' } })
  await page.locator('[data-cut-matte-probe-error]').waitFor()
  assert.match(await page.locator('[data-cut-matte-probe-error]').innerText(), /Check could not run\. · Restore the connection\./)
  if (process.env.CUT_EVIDENCE_DIR) {
    await page.setViewportSize({ width: 1366, height: 768 })
    for (const theme of ['dark', 'light']) {
      await page.evaluate(value => document.documentElement.setAttribute('data-theme', value), theme)
      await page.waitForTimeout(600)
      await page.screenshot({ path: join(process.env.CUT_EVIDENCE_DIR, `doctor-${theme}.png`) })
    }
  }
  assert.equal(await page.locator('[data-cut-matte]').getAttribute('data-cut-matte-ready'), 'false')
  await page.locator('[data-cut-matte-recheck]').click()
  const retry = await waitFor(doctors, 6)
  assert.deepEqual(retry.request().postDataJSON(), { refresh: true })
  await fulfill(retry, doctor('ok', 'ok', newScan))
  await page.locator('[data-cut-matte-ready="true"]').waitFor()
  assert.deepEqual(errors, [])
})

test('Matte rejects old project replies and stale install completion without a Doctor refresh', async t => {
  const { page, errors, doctors, setups, jobs, waitFor } = await mounted(t)
  const oldA = await waitFor(doctors, 1)
  await page.locator('[data-test-project-b]').click()
  const currentB = await waitFor(doctors, 2)
  await fulfill(currentB, doctor('ok', 'ok', newScan))
  await page.locator('[data-cut-matte-ready="true"]').waitFor()
  await fulfill(oldA, doctor('missing'))
  assert.equal(await page.locator('[data-cut-matte]').getAttribute('data-cut-matte-ready'), 'true')
  await page.locator('[data-test-project-a]').click()
  const aCached = await waitFor(doctors, 3)
  await fulfill(aCached, doctor('missing'))
  await page.locator('[data-cut-matte-requirements]').waitFor()
  await page.locator('[data-cut-matte-install-rvm]').click()
  const setup = await waitFor(setups, 1)
  await fulfill(setup, { ok: true, result: { job_id: 'setup-a' } })
  const status = await waitFor(jobs, 1)
  await page.locator('[data-test-project-b]').click()
  const bAgain = await waitFor(doctors, 4)
  await fulfill(bAgain, doctor('ok', 'ok', newScan))
  await fulfill(status, { ok: true, result: { state: 'failed', error: { message: 'Old project failed', suggested_action: 'Try again' } } })
  await page.waitForTimeout(150)
  assert.equal(doctors.length, 4, 'A install completion cannot start a B-scoped Doctor read')
  assert.equal(await page.locator('[data-cut-matte-error]').count(), 0, 'A install failure cannot paint B error')
  assert.equal(await page.locator('[data-cut-matte]').getAttribute('data-cut-matte-ready'), 'true')
  await page.locator('[data-test-unmount]').click()
  await page.locator('[data-cut-matte]').waitFor({ state: 'detached' })
  assert.deepEqual(errors, [])
})

test('Premium Re-check is fresh; latest failure revokes readiness and later retry restores it', async t => {
  const { page, errors, doctors, waitFor } = await mounted(t)
  const initial = await waitFor(doctors, 1)
  await fulfill(initial, doctor('ok', 'missing'))
  await page.locator('[data-cut-matte-model-premium]').click()
  await page.locator('[data-cut-matte-premium-consent]').waitFor()
  await page.locator('[data-cut-matte-premium-recheck]').click()
  const premiumRecheck = await waitFor(doctors, 2)
  assert.deepEqual(premiumRecheck.request().postDataJSON(), { refresh: true })
  await fulfill(premiumRecheck, doctor('ok', 'ok', newScan))
  await page.locator('[data-cut-matte-model-premium]').waitFor()
  await page.locator('[data-test-project-b]').click()
  const bCached = await waitFor(doctors, 3)
  await fulfill(bCached, doctor('ok', 'missing'))
  await page.locator('[data-cut-matte-model-premium]').click()
  await page.locator('[data-cut-matte-premium-consent]').waitFor()
  await page.locator('[data-test-rename]').click()
  assert.equal(doctors.length, 3, 'same-origin rename does not restart global Doctor')
  await page.locator('[data-test-project-a]').click()
  const aCached = await waitFor(doctors, 4)
  await fulfill(aCached, doctor('missing', 'ok'))
  await page.locator('[data-cut-matte-ready="true"]').waitFor()
  // A failed current read must not reuse the earlier Premium-ready card.
  await page.locator('[data-test-project-b]').click()
  const currentA = await waitFor(doctors, 5)
  await fulfill(currentA, { ok: false, error: { code: 'unavailable', message: 'Doctor failed' } })
  await page.locator('[data-cut-matte-probe-error]').waitFor()
  assert.equal(await page.locator('[data-cut-matte]').getAttribute('data-cut-matte-ready'), 'false')
  await page.locator('[data-cut-matte-recheck]').click()
  const recovery = await waitFor(doctors, 6)
  assert.deepEqual(recovery.request().postDataJSON(), { refresh: true })
  await fulfill(recovery, doctor('missing', 'ok', newScan))
  await page.locator('[data-cut-matte-ready="true"]').waitFor()
  assert.deepEqual(errors, [])
})

test('Current setup completion forces fresh Doctor, while unmounted replies are ignored', async t => {
  const { page, errors, doctors, setups, jobs, waitFor } = await mounted(t)
  await fulfill(await waitFor(doctors, 1), doctor('missing'))
  await page.locator('[data-cut-matte-install-rvm]').click()
  await fulfill(await waitFor(setups, 1), { ok: true, result: { job_id: 'setup-current' } })
  await fulfill(await waitFor(jobs, 1), { ok: true, result: { state: 'done', progress: 1 } })
  const completed = await waitFor(doctors, 2)
  assert.deepEqual(completed.request().postDataJSON(), { refresh: true })
  await fulfill(completed, doctor('ok', 'missing', newScan))
  await page.locator('[data-cut-matte-ready="true"]').waitFor()
  await page.locator('[data-test-project-b]').click()
  const pending = await waitFor(doctors, 3)
  await page.locator('[data-test-unmount]').click()
  await fulfill(pending, { ok: false, error: { code: 'unavailable', message: 'stale error' } })
  await page.locator('[data-test-remount]').click()
  const newMount = await waitFor(doctors, 4)
  assert.deepEqual(newMount.request().postDataJSON(), {})
  await fulfill(newMount, doctor('ok'))
  await page.locator('[data-cut-matte-ready="true"]').waitFor()
  assert.deepEqual(errors, [])
})

test('Doctor owner accepts only latest same-scope success or failure', async t => {
  const { page, errors, doctors, waitFor } = await mounted(t, '/__matte_owner__')
  await fulfill(await waitFor(doctors, 1), doctor('missing', 'ok'))
  await page.locator('[data-test-owner-ready="true"]').waitFor()
  await page.locator('[data-test-refresh]').click()
  const older = await waitFor(doctors, 2)
  assert.deepEqual(older.request().postDataJSON(), { refresh: true })
  await page.locator('[data-test-owner-ready="false"]').waitFor()
  await page.locator('[data-test-refresh]').click()
  const newer = await waitFor(doctors, 3)
  await fulfill(newer, doctor('missing', 'ok', newScan))
  await page.locator('[data-test-owner-ready="true"]').waitFor()
  await older.abort('failed')
  assert.equal(await page.locator('[data-test-owner-state]').getAttribute('data-test-owner-state'), 'absent')
  await page.locator('[data-test-refresh]').click()
  const latestError = await waitFor(doctors, 4)
  await fulfill(latestError, { ok: false, error: { code: 'unavailable', message: 'latest failed' } })
  await page.locator('[data-test-owner-state="error"]').waitFor()
  assert.equal(await page.locator('[data-test-owner-ready]').getAttribute('data-test-owner-ready'), 'false')
  await page.locator('[data-test-refresh]').click()
  await fulfill(await waitFor(doctors, 5), doctor('missing', 'ok', newScan))
  await page.locator('[data-test-owner-ready="true"]').waitFor()
  assert.deepEqual(errors, [])
})

test('Old installer status cannot clear newer install or refresh after A-B-A', async t => {
  const { page, errors, doctors, setups, jobs, waitFor } = await mounted(t)
  await fulfill(await waitFor(doctors, 1), doctor('missing'))
  await page.locator('[data-cut-matte-install-rvm]').click()
  await fulfill(await waitFor(setups, 1), { ok: true, result: { job_id: 'old-a' } })
  const oldStatus = await waitFor(jobs, 1)
  await page.locator('[data-test-project-b]').click()
  await fulfill(await waitFor(doctors, 2), doctor('missing'))
  await page.locator('[data-cut-matte-install-rvm]').click()
  await fulfill(await waitFor(setups, 2), { ok: true, result: { job_id: 'new-b' } })
  const newStatus = await waitFor(jobs, 2)
  await oldStatus.abort('failed')
  await page.waitForTimeout(75)
  assert.equal(await page.locator('[data-cut-matte-install-rvm]').isDisabled(), true, 'A rejection cannot clear B install')
  assert.equal(await page.locator('[data-cut-matte-error]').count(), 0, 'A rejection cannot paint B error')
  await fulfill(newStatus, { ok: true, result: { state: 'done', progress: 1 } })
  const bFresh = await waitFor(doctors, 3)
  assert.deepEqual(bFresh.request().postDataJSON(), { refresh: true })
  await fulfill(bFresh, doctor('ok', 'missing', newScan))
  await page.locator('[data-cut-matte-ready="true"]').waitFor()

  await page.locator('[data-test-project-a]').click()
  await fulfill(await waitFor(doctors, 4), doctor('missing'))
  await page.locator('[data-cut-matte-install-rvm]').click()
  await fulfill(await waitFor(setups, 3), { ok: true, result: { job_id: 'aba-a' } })
  const abaStatus = await waitFor(jobs, 3)
  await page.locator('[data-test-project-b]').click()
  await fulfill(await waitFor(doctors, 5), doctor('ok'))
  await page.locator('[data-test-project-a]').click()
  const newA = await waitFor(doctors, 6)
  await page.locator('[data-cut-availability-rule="drawers.matte-checking"]').waitFor()
  assert.equal(await page.locator('[data-cut-matte]').getAttribute('data-cut-matte-ready'), 'false')
  await fulfill(newA, doctor('missing'))
  await fulfill(abaStatus, { ok: false, error: { code: 'unavailable', message: 'old A status refused' } })
  await page.waitForTimeout(75)
  assert.equal(doctors.length, 6, 'A-B-A return does not re-authorize old A completion')
  assert.equal(await page.locator('[data-cut-matte-error]').count(), 0, 'old A refusal cannot paint new A scope')
  assert.deepEqual(errors, [])
})

test('Matte shows setup refusal, failed job and progress refusal with their next steps and fallbacks', async t => {
  const { page, errors, doctors, setups, jobs, waitFor } = await mounted(t)
  await fulfill(await waitFor(doctors, 1), doctor('missing'))
  const install = () => page.locator('[data-cut-matte-install-rvm]').click()
  const error = page.locator('[data-cut-matte-error]').last()
  await install()
  await fulfill(await waitFor(setups, 1), { ok: false, error: { code: 'missing', message: 'Video tools are missing', suggested_action: 'Install video tools' } })
  await error.waitFor()
  assert.equal(await error.innerText(), 'Video tools are missing · Install video tools')
  await install()
  await fulfill(await waitFor(setups, 2), { ok: true, result: { job_id: 'failed' } })
  await fulfill(await waitFor(jobs, 1), { ok: true, result: { state: 'failed', error: { message: 'The tool is not ready', suggested_action: 'Repair the tool' } } })
  await error.waitFor()
  assert.equal(await error.innerText(), 'The tool is not ready · Repair the tool')
  await install()
  await fulfill(await waitFor(setups, 3), { ok: true, result: { job_id: 'status-refused' } })
  await fulfill(await waitFor(jobs, 2), { ok: false, error: { code: 'missing', message: 'Progress is unavailable', suggested_action: 'Try later' } })
  await error.waitFor()
  assert.equal(await error.innerText(), 'Progress is unavailable · Try later The setup may still be running (job status-refused); check the Jobs list before starting another.')
  assert.equal(await page.locator('[data-cut-matte-install-rvm]').getAttribute('aria-disabled'), 'true')
  await fulfill(await waitFor(jobs, 3), { ok: false, error: { code: 'not_found', message: 'any wording' } })
  await fulfill(await waitFor(doctors, 2), doctor('missing'))
  await page.getByText('This setup is no longer running. Check again, and start it again if it is still needed.').waitFor()
  await install()
  await fulfill(await waitFor(setups, 4), { ok: false, error: { code: 'missing' } })
  await error.waitFor()
  assert.equal(await error.innerText(), 'The installation could not be applied. Try again.')
  await install()
  await fulfill(await waitFor(setups, 5), { ok: true, result: { job_id: 'no-message' } })
  await fulfill(await waitFor(jobs, 4), { ok: true, result: { state: 'failed' } })
  await error.waitFor()
  assert.equal(await error.innerText(), 'The installation did not finish. Try again.')
  assert.deepEqual(errors, [])
})


test('Matte shows the reason and next step when applying is refused', async t => {
  const { page, errors, doctors, edits, waitFor } = await mounted(t)
  await fulfill(await waitFor(doctors, 1), doctor('ok'))
  await page.locator('[data-cut-matte-apply]').click()
  await fulfill(await waitFor(edits, 1), { ok: false, error: { code: 'unavailable', message: 'The clip is unavailable', suggested_action: 'Choose another clip' } })
  const error = page.locator('[data-cut-matte-error]').last()
  await error.waitFor()
  assert.equal(await error.innerText(), 'The clip is unavailable · Choose another clip')
  assert.deepEqual(errors, [])
})


test('Matte keeps a long-running setup unavailable and names the job', { timeout: 90000 }, async t => {
  const { page, doctors, setups, waitFor } = await mounted(t)
  await fulfill(await waitFor(doctors, 1), doctor('missing'))
  await page.evaluate(() => {
    const original = window.setTimeout
    window.setTimeout = (fn, ms, ...args) => original(fn, ms === 1000 ? 0 : ms, ...args)
  })
  let reads = 0
  await page.route('**/api/verb/jobs.status', route => {
    reads++
    return fulfill(route, { ok: true, result: { state: 'running', progress: 0.2 } })
  })
  const button = page.locator('[data-cut-matte-install-rvm]')
  await button.click()
  await fulfill(await waitFor(setups, 1), { ok: true, result: { job_id: 'matte-42' } })
  await page.getByText(/Background removal setup is still running in the background/).first().waitFor({ timeout: 80000 })
  assert.match(await page.locator('[data-cut-matte-error]').last().innerText(), /matte-42.*Jobs list/)
  assert.equal(await button.getAttribute('aria-disabled'), 'true')
  await button.click({ force: true })
  assert.equal(setups.length, 1)
  assert.ok(reads >= 720)
  if (process.env.CUT_EVIDENCE_DIR) {
    await page.setViewportSize({ width: 1366, height: 768 })
    for (const theme of ['dark', 'light']) {
      await page.evaluate(value => document.documentElement.setAttribute('data-theme', value), theme)
      await page.waitForTimeout(600)
      await page.screenshot({ path: join(process.env.CUT_EVIDENCE_DIR, `matte-${theme}.png`) })
    }
  }
})


test('reopening the drawer reconnects to a running setup', async t => {
  const { page, doctors, setups, waitFor } = await mounted(t)
  await fulfill(await waitFor(doctors, 1), doctor('missing'))
  await page.locator('[data-cut-matte-requirements]').waitFor()
  await page.route('**/api/verb/jobs.list', route => fulfill(route, { ok: true, result: { jobs: [
    { job_id: 'existing-42', kind: 'setup_matte', state: 'running', progress: 0.2 },
  ] } }))
  await page.route('**/api/verb/jobs.status', route => fulfill(route, { ok: true, result: { state: 'running', progress: 0.2 } }))
  await page.locator('[data-test-unmount]').click()
  await page.locator('[data-test-remount]').click()
  await fulfill(await waitFor(doctors, 2), doctor('missing'))
  await page.locator('[data-cut-matte-error]').last().waitFor()
  assert.match(await page.locator('[data-cut-matte-error]').last().innerText(), /existing-42.*Jobs list/)
  const button = page.locator('[data-cut-matte-install-rvm]')
  assert.equal(await button.getAttribute('aria-disabled'), 'true')
  await button.click({ force: true })
  assert.equal(setups.length, 0)
})
