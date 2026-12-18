import assert from 'node:assert/strict'
import { chromium } from 'playwright'
import { gradeFilter } from '../src/panels/Preview/composite'

const neutral = { contrast: 1, brightness: 0, saturation: 1, gamma: 1 }
const filter = (brightness: number) => gradeFilter({ ...neutral, brightness })
assert.equal(gradeFilter(null), '')
assert.equal(filter(0), '')

// Gray patches through FFmpeg format=yuv420p,eq=brightness=…,format=rgb24.
// Allow a few levels for YUV conversion and eq's integer rounding.
const patches = [0, 64, 128, 191, 255]
const samples = [
  { brightness: -0.35, expected: [0, 0, 23, 86, 150] },
  { brightness: 0, expected: patches },
  { brightness: 0.25, expected: [73, 137, 201, 255, 255] },
  { brightness: -1, expected: patches.map(() => 0) },
  { brightness: 1, expected: patches.map(() => 255) },
]

const browser = await chromium.launch({ headless: true })
try {
  const page = await browser.newPage()
  for (const { brightness, expected } of samples) {
    const painted = await page.evaluate(({ css, patches }) => {
      const ctx = document.createElement('canvas').getContext('2d')!
      ctx.filter = css || 'none'
      return patches.map(gray => {
        ctx.fillStyle = `rgb(${gray},${gray},${gray})`
        ctx.fillRect(0, 0, 1, 1)
        return ctx.getImageData(0, 0, 1, 1).data[0]
      })
    }, { css: filter(brightness), patches })
    painted.forEach((value, i) => assert.ok(Math.abs(value - expected[i]) <= 3,
      `gray ${patches[i]}, brightness ${brightness}: painted ${value}, expected ${expected[i]} ±3`))
  }
} finally {
  await browser.close()
}
