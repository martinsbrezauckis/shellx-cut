import assert from 'node:assert/strict'
import { fileURLToPath } from 'node:url'
import test from 'node:test'
import { chromium } from 'playwright'
import { createServer } from 'vite'
import react from '@vitejs/plugin-react'
import { mkdir, readFile } from 'node:fs/promises'

test('rectangle source shape matches export; circle and rounded stay square and draggable', { timeout: 240000 }, async () => {
  let server, browser
  try {
    server = await createServer({ root: fileURLToPath(new URL('..', import.meta.url)), configFile: false, plugins: [react(), {
      name: 'overlay-shape-fixture',
      configureServer(vite) {
        vite.middlewares.use('/rect-evidence', async (req, res) => {
          const name = req.url.slice(1)
          if (!/^(camera|export)-[0-9x-]+(?:false)?\.png$/.test(name)) { res.statusCode = 404; res.end(); return }
          if (process.env.CUT_RECT_EVIDENCE) {
            try { res.setHeader('content-type', 'image/png'); res.end(await readFile(`${process.env.CUT_RECT_EVIDENCE}/${name}`)); return } catch { res.statusCode = 404; res.end(); return }
          }
          const [, sw, sh] = name.match(/camera-(\d+)x(\d+)/) ?? []
          res.setHeader('content-type', 'image/svg+xml')
          res.end(`<svg xmlns="http://www.w3.org/2000/svg" width="${sw}" height="${sh}"><path fill="red" d="M0 0h${sw}v${sh}H0z"/></svg>`)
        })
        vite.middlewares.use('/__overlay_shape__', (_req, res) => {
          res.setHeader('content-type', 'text/html')
          res.end(`<div id="root"></div><script type="module">
            import RefreshRuntime from '/@react-refresh'; RefreshRuntime.injectIntoGlobalHook(window);
            window.$RefreshReg$=()=>{}; window.$RefreshSig$=()=>type=>type; window.__vite_plugin_react_preamble_installed__=true;
            </script><script type="module" src="/public-tests/fixtures/overlay-shape.tsx"></script>`)
        })
      },
    }], server: { host: '127.0.0.1', port: 0, watch: null } })
    await server.listen()
    browser = await chromium.launch({ headless: true, args: ['--no-sandbox'] })
    const page = await browser.newPage({ viewport: { width: 1000, height: 800 } })
    page.setDefaultNavigationTimeout(120000)
    // A tall overlay can extend far below the monitor. The stage must crop it
    // without shrinking the layer to fit, just as the renderer does.
    for (const theme of ['dark', 'light']) {
      await page.goto(`http://127.0.0.1:${server.httpServer.address().port}/__overlay_shape__?shape=rect&sw=180&sh=320&pw=640&ph=360&full`)
      await page.evaluate(value => document.documentElement.dataset.theme = value, theme)
      const image = page.locator('img[data-cut-overlay-clip="camera"]')
      await image.evaluate(async el => { await el.decode() })
      const stage = page.locator('[data-rect-stage]')
      // Use the same decoded portrait for the video poster. This exercises
      // both monitor selectors independently of the browser's video codecs.
      const bounds = await image.evaluate(el => {
        const video = document.createElement('video')
        video.className = el.className
        video.style.cssText = el.style.cssText
        video.poster = el.src
        el.after(video)
        const box = node => { const { width, height, x, y } = node.getBoundingClientRect(); return { width, height, x, y } }
        return [box(el), box(video)]
      })
      const canvas = await stage.boundingBox()
      const evidence = process.env.CUT_SHAPE_EVIDENCE
      if (evidence) {
        await mkdir(evidence, { recursive: true })
        await page.screenshot({ path: `${evidence}/full-portrait-${theme}.png` })
      }
      for (const box of bounds) {
        assert.ok(Math.abs(box.width - 640) < 1 && Math.abs(box.height - 640 * 320 / 180) < 1, JSON.stringify(bounds))
        assert.ok(Math.abs(box.x - canvas.x) < 1 && Math.abs(box.y - canvas.y) < 1)
      }
    }
    for (const [pw, ph] of [[640, 360], [360, 640]]) {
      for (const [sw, sh] of [[320, 240], [320, 180], [180, 320]]) {
        await page.setViewportSize({ width: pw * 2 + 40, height: ph + 100 })
        await page.goto(`http://127.0.0.1:${server.httpServer.address().port}/__overlay_shape__?shape=rect&sw=${sw}&sh=${sh}&pw=${pw}&ph=${ph}`)
        const layer = page.locator('[data-cut-overlay-clip="camera"]')
        await layer.evaluate(async el => { await el.decode() })
        const stage = page.locator('[data-rect-stage]')
        const box = await layer.boundingBox(), canvas = await stage.boundingBox()
        assert.ok(Math.abs(box.width - pw * 0.25) < 1)
        assert.ok(Math.abs(box.height - pw * 0.25 * sh / sw) < 1)
        assert.ok(Math.abs(box.x - canvas.x - pw * 0.6) < 1)
        assert.ok(Math.abs(box.y - canvas.y - ph * 0.1) < 1)
        if (process.env.CUT_RECT_EVIDENCE) {
          await page.locator('[data-rect-export]').evaluate(async el => { await el.decode() })
          const shot = await stage.screenshot()
          const error = await page.evaluate(async data => {
            const live = new Image(); live.src = data; await live.decode()
            const exported = document.querySelector('[data-rect-export]')
            const c = document.createElement('canvas'); c.width = live.width; c.height = live.height
            const ctx = c.getContext('2d'); ctx.drawImage(live, 0, 0)
            const a = ctx.getImageData(0, 0, c.width, c.height).data
            ctx.drawImage(exported, 0, 0); const b = ctx.getImageData(0, 0, c.width, c.height).data
            let sum = 0; for (let i = 0; i < a.length; i++) sum += Math.abs(a[i] - b[i])
            return sum / a.length
          }, `data:image/png;base64,${shot.toString('base64')}`)
          assert.ok(error < 4, `live preview/export mean channel error ${error}`)
          console.log(`rectangle ${sw}x${sh} -> ${pw}x${ph}: live/export mean channel error ${error.toFixed(3)}`)
          if (process.env.CUT_SHAPE_EVIDENCE) {
            await mkdir(process.env.CUT_SHAPE_EVIDENCE, { recursive: true })
            await page.screenshot({ path: `${process.env.CUT_SHAPE_EVIDENCE}/rect-${sw}x${sh}-${pw}x${ph}.png` })
          }
        }
        await page.goto(page.url() + '&handles=1')
        const handles = page.locator('[data-cut-xform]')
        const before = await handles.boundingBox()
        assert.ok(Math.abs(before.width / before.height - sw / sh) < 0.02)
        const grip = await page.locator('[data-cut-xform-handle="br"]').boundingBox()
        await page.mouse.move(grip.x + grip.width / 2, grip.y + grip.height / 2)
        await page.mouse.down(); await page.mouse.move(grip.x + 12, grip.y + 12); await page.mouse.up()
        const resized = await handles.boundingBox()
        assert.ok(resized.width > before.width)
        assert.ok(Math.abs(resized.width / resized.height - sw / sh) < 0.02)
      }
    }
    await page.setViewportSize({ width: 1000, height: 800 })
    for (const shape of ['circle', 'rounded']) {
      await page.goto(`http://127.0.0.1:${server.httpServer.address().port}/__overlay_shape__?shape=${shape}`)
      const layer = page.locator('[data-cut-overlay-clip="camera"]')
      await layer.waitFor()
      const style = await layer.evaluate(el => { const s = getComputedStyle(el); return { width: el.clientWidth, height: el.clientHeight, radius: s.borderRadius, fit: s.objectFit } })
      assert.equal(style.width, style.height)
      assert.equal(style.radius, shape === 'circle' ? '50%' : '18%')
      assert.equal(style.fit, 'cover')
      const evidence = process.env.CUT_SHAPE_EVIDENCE
      if (evidence) { await mkdir(evidence, { recursive: true }); await page.screenshot({ path: `${evidence}/${shape}-preview.png` }) }
      const handles = page.locator('[data-cut-xform]')
      const before = await handles.boundingBox()
      await page.mouse.move(before.x + 30, before.y + 30)
      await page.mouse.down(); await page.mouse.move(before.x + 80, before.y + 60); await page.mouse.up()
      assert.ok((await handles.boundingBox()).x > before.x)
      assert.equal(await layer.evaluate(el => getComputedStyle(el).borderRadius), style.radius)
      const grip = page.locator('[data-cut-xform-handle="br"]')
      const box = await grip.boundingBox()
      await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2)
      await page.mouse.down(); await page.mouse.move(box.x + 35, box.y + 35); await page.mouse.up()
      const resized = await handles.boundingBox()
      assert.ok(resized.width > before.width)
      assert.ok(Math.abs(resized.width - resized.height) < 1)
    }
    for (const theme of ['dark', 'light']) {
      const fixture = `http://127.0.0.1:${server.httpServer.address().port}/__overlay_shape__?shape=rounded&pw=240&ph=160`
      const open = async (options = '') => {
        await page.goto(fixture + options)
        await page.evaluate(value => document.documentElement.dataset.theme = value, theme)
        await page.locator('[data-cut-xform]').waitFor()
      }
      await open()
      const stage = page.locator('[data-rect-stage]')
      const handles = page.getByRole('group', { name: 'Selected overlay' })
      const body = handles.getByRole('slider', { name: 'Move overlay' })
      const corner = handles.getByRole('slider', { name: 'Resize overlay from top left' })
      assert.equal(await handles.getByRole('slider').count(), 5)
      const before = await handles.boundingBox()
      const fill = () => corner.evaluate(el => getComputedStyle(el).backgroundColor)
      const ready = await fill()
      await corner.hover()
      assert.notEqual(await fill(), ready)
      await page.keyboard.press('Tab')
      assert.ok(await body.evaluate(el => el.matches(':focus-visible') && parseFloat(getComputedStyle(el).outlineWidth) > 0))
      await page.keyboard.down('ArrowRight')
      await page.keyboard.down('ArrowRight')
      assert.equal(await stage.getAttribute('data-commits'), '0')
      await page.keyboard.up('ArrowRight')
      assert.equal(await stage.getAttribute('data-commits'), '1')
      const moved = await handles.boundingBox()
      assert.ok(Math.abs(moved.x - before.x - 4.8) < 0.1)
      await page.keyboard.press('Tab')
      assert.ok(await corner.evaluate(el => el.matches(':focus-visible') && parseFloat(getComputedStyle(el).outlineWidth) > 0))
      await page.keyboard.press('Shift+ArrowUp')
      const resized = await handles.boundingBox()
      assert.ok(Math.abs(resized.width - moved.width - 24) < 0.1)
      assert.ok(Math.abs(resized.x + resized.width - moved.x - moved.width) < 0.1)
      assert.ok(Math.abs(resized.y + resized.height - moved.y - moved.height) < 0.1)
      assert.equal(await stage.getAttribute('data-commits'), '2')
      await corner.hover()
      await corner.evaluate(el => el.addEventListener('pointerdown', e => el.dataset.pointer = e.pointerId, { once: true }))
      await page.mouse.down()
      assert.equal(await corner.getAttribute('data-ds-dragging'), 'true')
      await page.mouse.move(resized.x + 15, resized.y + 15)
      assert.ok((await handles.boundingBox()).width < resized.width)
      await corner.evaluate(el => el.dispatchEvent(new PointerEvent('pointercancel', { bubbles: true, pointerId: Number(el.dataset.pointer) })))
      await page.mouse.up()
      assert.deepEqual(await handles.boundingBox(), resized)
      assert.equal(await stage.getAttribute('data-commits'), '2')
      assert.equal(await corner.getAttribute('data-ds-dragging'), null)

      await body.hover()
      await page.mouse.down()
      assert.equal(await body.getAttribute('data-ds-dragging'), 'true')
      await page.mouse.up()
      assert.equal(await body.getAttribute('data-ds-dragging'), null)
      assert.equal(await stage.getAttribute('data-commits'), '2', 'a click alone must not commit an edit')

      await open('&pinned')
      await corner.press('ArrowUp')
      const pinned = await handles.boundingBox()
      assert.equal(pinned.x, before.x)
      assert.equal(pinned.y, before.y)
      assert.ok(pinned.width > before.width)

      await open('&locked')
      assert.equal(await handles.locator('[aria-disabled=true][data-cut-availability-rule="track.locked"]').count(), 5)
      await page.keyboard.press('Tab')
      await page.keyboard.press('ArrowRight')
      await page.keyboard.press('Tab')
      assert.ok(await corner.evaluate(el => el === document.activeElement))
      await page.keyboard.press('Shift+ArrowUp')
      await page.getByRole('tooltip').filter({ hasText: 'Unlock the track to change this clip.' }).first().waitFor({ state: 'visible' })
      for (const target of [body, corner]) {
        await target.hover()
        await page.mouse.down()
        await page.mouse.move(before.x + 65, before.y + 65)
        assert.equal(await target.getAttribute('data-ds-dragging'), null)
        await page.mouse.up()
      }
      assert.deepEqual(await handles.boundingBox(), before)
      assert.equal(await stage.getAttribute('data-commits'), '0')
    }
  } finally { await browser?.close(); await server?.close() }
})
