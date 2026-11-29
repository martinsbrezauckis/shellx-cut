import assert from 'node:assert/strict'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import test from 'node:test'
import { chromium } from 'playwright'
import { createServer } from 'vite'
import react from '@vitejs/plugin-react'
import { openStripTab } from './lib/openStripTab.mjs'

test('mounted Review greys only a known empty history, never a failed or pending read, and ignores old project and unmounted work', async t => {
  const cacheDir = mkdtempSync(join(tmpdir(), 'cut-review-availability-'))
  t.after(() => rmSync(cacheDir, { recursive: true, force: true }))
  const server = await createServer({
    root: fileURLToPath(new URL('..', import.meta.url)), cacheDir, configFile: false,
    plugins: [react(), { name: 'review-availability-fixture', configureServer(vite) {
      vite.middlewares.use('/__review_availability__', (_request, response) => {
        response.setHeader('content-type', 'text/html')
        response.end(`<div id="root"></div><script type="module">
          import RefreshRuntime from '/@react-refresh'
          RefreshRuntime.injectIntoGlobalHook(window)
          window.$RefreshReg$ = () => {}
          window.$RefreshSig$ = () => type => type
          window.__vite_plugin_react_preamble_installed__ = true
        </script><script type="module" src="/public-tests/fixtures/review-availability-browser.tsx"></script>`)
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
  await page.addInitScript(() => {
    window.__reviewUnhandled = []
    window.addEventListener('unhandledrejection', event => window.__reviewUnhandled.push(String(event.reason)))
  })
  const requests = []
  await page.route('**/api/verb/project.ops', route => { requests.push(route) })
  const nextRequest = async count => {
    for (let i = 0; i < 120; i += 1) {
      if (requests.length >= count) return requests[count - 1]
      await page.waitForTimeout(25)
    }
    assert.fail(`expected request ${count}, saw ${requests.length}; ${errors.join('; ')}`)
  }
  const reply = (route, undo, redo) => route.fulfill({ status: 200, contentType: 'application/json',
    body: JSON.stringify({ ok: true, result: { undo_available: undo, redo_available: redo } }) })
  const refresh = async () => {
    await openStripTab(page, '[data-cut-review-tab="receipts"]')
    await openStripTab(page, '[data-cut-review-tab="ops"]')
  }
  // The shared tooltip (ds base layer) replaces the native title: hover, wait for the tooltip the control is described by, read its text.
  const tipText = async control => {
    await control.hover()
    const handle = await page.waitForFunction(element => {
      const ids = (element.getAttribute('aria-describedby') ?? '').split(/\s+/).filter(Boolean)
      return ids.map(id => document.getElementById(id)).find(node => node?.getAttribute('role') === 'tooltip' && node.textContent)?.textContent ?? false
    }, await control.elementHandle())
    return handle.jsonValue()
  }
  const undo = page.locator('[data-cut-undo-bar] [data-cut-action="undo"]')
  const redo = page.locator('[data-cut-undo-bar] [data-cut-action="redo"]')

  // Greying model 1: only a KNOWN "nothing to
  // undo/redo" greys (aria-disabled, focusable); a read in flight or a failed read
  // leaves both usable. data-cut-history-read says which answer is shown.
  const read = state => page.waitForFunction(value => document.querySelector('[data-cut-undo-bar]')?.getAttribute('data-cut-history-read') === value, state)
  const greyed = locator => locator.getAttribute('aria-disabled').then(value => value === 'true')

  await page.goto(new URL('/__review_availability__', server.resolvedUrls.local[0]).href)
  await reply(await nextRequest(1), true, true)
  await undo.waitFor({ state: 'visible' })
  await read('known')
  assert.equal(await greyed(undo), false)
  assert.equal(await greyed(redo), false)

  await refresh()
  await (await nextRequest(3)).abort('failed')
  await read('failed')
  assert.equal(await greyed(undo), false, 'a failed read never greys: the engine answers the click')
  assert.equal(await greyed(redo), false)
  assert.match(await tipText(undo), /^Undo — step back one edit\s*Ctrl\+Z$/)
  await reply(requests[1], true, true) // Older same-project read cannot replace the newer answer.
  await page.waitForTimeout(30)
  assert.equal(await page.locator('[data-cut-undo-bar]').getAttribute('data-cut-history-read'), 'failed')

  await refresh()
  await (await nextRequest(5)).fulfill({ status: 200, contentType: 'application/json', body: '{bad json' })
  await read('failed')
  assert.doesNotMatch(await page.locator('[data-cut-undo-tip]').textContent(), /unavailable|nothing to/i)
  await reply(requests[3], true, true)
  await refresh()
  await reply(await nextRequest(7), true, false)
  await page.waitForFunction(() => document.querySelector('[data-cut-action="redo"]')?.getAttribute('aria-disabled') === 'true')
  assert.equal(await greyed(undo), false)
  assert.equal(await redo.getAttribute('data-cut-availability-rule'), 'history.nothing-to-redo')
  assert.match(await tipText(redo), /There is nothing to redo\.$/)
  await reply(requests[5], false, true)
  await page.waitForTimeout(30)
  assert.equal(await greyed(undo), false, 'older response cannot overwrite recovery')

  await refresh()
  const oldProject = await nextRequest(9)
  await page.locator('[data-test-switch]').click()
  assert.equal(await page.locator('[data-test-origin]').textContent(), 'origin-B')
  await read('pending')
  assert.equal(await greyed(undo), false, 'same-name project switch clears old availability (unknown, not an old answer)')
  await reply(await nextRequest(10), false, true)
  await page.waitForFunction(() => document.querySelector('[data-cut-action="undo"]')?.getAttribute('aria-disabled') === 'true')
  assert.equal(await greyed(redo), false)
  assert.equal(await page.locator('[data-cut-undo-tip]').textContent(), 'There is nothing to undo.')
  await reply(oldProject, true, false)
  await page.waitForTimeout(30)
  assert.equal(await greyed(undo), true, 'old origin response cannot change new origin')
  // A greyed control stays focusable and says its reason instead of running.
  const verbCalls = requests.length
  await undo.focus()
  assert.equal(await page.evaluate(() => document.activeElement?.getAttribute('data-cut-action')), 'undo')
  // Playwright treats aria-disabled as disabled and would wait: force the person's click.
  await undo.click({ force: true })
  await page.keyboard.press('Enter')
  await page.waitForTimeout(30)
  assert.equal(requests.length, verbCalls, 'a greyed Undo starts no refresh and no undo')

  await redo.click()
  const beforeUnmount = requests.length
  await page.locator('[data-test-unmount]').click()
  await page.waitForTimeout(450)
  assert.equal(requests.length, beforeUnmount, 'delayed action refresh is canceled on unmount')
  assert.deepEqual(await page.evaluate(() => window.__reviewUnhandled), [])
  assert.deepEqual(errors, [])
})
