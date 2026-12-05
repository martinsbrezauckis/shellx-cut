import assert from 'node:assert/strict'
import { EventEmitter, once } from 'node:events'
import test from 'node:test'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { chromium } from 'playwright'
import { createServer } from 'vite'

// Two 1 × 1 BMPs with different pixel values.
const firstBmp = Buffer.from('424d3a0000000000000036000000280000000100000001000000010018000000000004000000130b0000130b00000000000000000000ff000000', 'hex')
const secondBmp = Buffer.from(firstBmp)
secondBmp[55] = 255
const bmpUrl = bmp => `data:image/bmp;base64,${bmp.toString('base64')}`

test('MediaImage updates direct sources and waits for engine tickets', async t => {
  const cacheDir = mkdtempSync(join(tmpdir(), 'cut-media-image-'))
  t.after(() => rmSync(cacheDir, { recursive: true, force: true }))
  const server = await createServer({
    root: fileURLToPath(new URL('..', import.meta.url)), cacheDir, configFile: false,
    plugins: [{
      name: 'media-image-fixture',
      configureServer(vite) {
        vite.middlewares.use('/__media_image__', (_request, response) => {
          response.setHeader('content-type', 'text/html')
          response.end('<div id="root"></div><script type="module" src="/public-tests/fixtures/media-image-browser.tsx"></script>')
        })
      },
    }],
    server: { host: '127.0.0.1', port: 0 },
  })
  t.after(() => server.close())
  await server.listen()
  const browser = await chromium.launch({ headless: true })
  t.after(() => browser.close())

  async function openFixture(t) {
    const page = await browser.newPage()
    t.after(() => page.close())
    await page.goto(new URL('/__media_image__', server.resolvedUrls.local[0]).href)
    await page.waitForFunction(() => typeof window.renderImage === 'function')
    return page
  }

  await t.test('direct picture and hook URLs are current in the same commit', async t => {
    const page = await openFixture(t)
    const firstUrl = bmpUrl(firstBmp)
    const secondUrl = bmpUrl(secondBmp)
    const first = await page.evaluate(src => window.renderImage(src), firstUrl)
    const second = await page.evaluate(src => window.renderImage(src), secondUrl)
    assert.deepEqual(
      [first, second],
      [firstUrl, secondUrl].map(url => ({ src: url, hookUrl: url })),
      'the layout effect reads each new URL before passive effects can run',
    )
    assert.deepEqual(await page.evaluate(() => window.mintRequests()), [])
  })

  await t.test('an engine picture has no source until its own ticket resolves', async t => {
    const page = await openFixture(t)
    const path = '/filmstrip/picture.jpg'
    const ticketUrl = `/api/media/${'a'.repeat(64)}`
    await page.route('**/api/media/**', route => route.fulfill({
      contentType: 'image/bmp', body: firstBmp,
    }))
    const initial = await page.evaluate(src => window.renderImage(src), path)
    assert.equal(initial.src, null)
    assert.deepEqual(await page.evaluate(() => window.mintRequests()), [path])
    await page.evaluate(url => window.resolveMint(url), ticketUrl)
    const image = page.locator('[data-test-media-image]')
    await page.waitForFunction(url => document.querySelector('[data-test-media-image]')?.getAttribute('src') === url, ticketUrl)
    assert.equal(await image.getAttribute('src'), ticketUrl)

    await page.evaluate(src => window.renderImage(src), bmpUrl(firstBmp))
    const returned = await page.evaluate(src => window.renderImage(src), path)
    assert.equal(returned.src, null, 'returning to an engine path waits for a new ticket')
    assert.deepEqual(await page.evaluate(() => window.mintRequests()), [path])
  })

  await t.test('two successive ready Record frames update the same image without removing its source', async t => {
    const page = await openFixture(t)
    const requests = []
    const received = new EventEmitter()
    await page.route('**/api/verb/screen_record.live_frame', route => {
      requests.push(route)
      received.emit('frame')
    })
    const replyWithFrame = async (index, bmp, timestamp) => {
      if (!requests[index]) await once(received, 'frame', { signal: AbortSignal.timeout(5000) })
      await requests[index].fulfill({ json: {
        ok: true, result: {
          capture_id: 'live-take', state: 'ready', reason: null, generation: 7,
          frame_age_ms: 20, last_sample_cost_ms: 3, max_sample_cost_ms: 30,
          recursion: 'none', controller_exclusion: 'not_applicable',
          frame: { mime: 'image/bmp', bytes: bmp.length, generation: 7, captured_at_ms: timestamp, base64: bmp.toString('base64') },
        },
      } })
      await page.waitForFunction(url =>
        document.querySelector('img[data-cut-rec-native-preview-frame]')?.getAttribute('src') === url, bmpUrl(bmp))
    }

    await page.evaluate(() => window.renderStudio())
    await replyWithFrame(0, firstBmp, 42)
    await page.evaluate(() => {
      const image = document.querySelector('img[data-cut-rec-native-preview-frame]')
      const oldSources = []
      const observer = new MutationObserver(records => oldSources.push(...records.map(record => record.oldValue)))
      observer.observe(image, { attributes: true, attributeFilter: ['src'], attributeOldValue: true })
      window.readFrameChanges = () => ({
        sameImage: image === document.querySelector('img[data-cut-rec-native-preview-frame]'),
        oldSources,
      })
    })
    await replyWithFrame(1, secondBmp, 142)
    assert.deepEqual(await page.evaluate(() => window.readFrameChanges()), {
      sameImage: true, oldSources: [bmpUrl(firstBmp)],
    })
  })
})
