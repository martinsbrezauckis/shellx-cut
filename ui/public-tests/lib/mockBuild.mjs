// A test-only editor build that retains the Manual's mock runtime. Never writes ui/dist.
import { spawnSync } from 'node:child_process'
import { mkdtemp, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { after } from 'node:test'
import { fileURLToPath } from 'node:url'

const uiRoot = resolve(fileURLToPath(new URL('../..', import.meta.url)))
let buildPromise
let scratch
after(async () => { if (scratch) await rm(scratch, { recursive: true, force: true }) })

export function mockBuild() {
  if (!buildPromise) {
    buildPromise = (async () => {
      scratch = await mkdtemp(join(tmpdir(), 'cut-manual-mode-'))
      const output = join(scratch, 'dist')
      const result = spawnSync(process.execPath, [join(uiRoot, 'node_modules/vite/bin/vite.js'), 'build', '--mode', 'manual-publication', '--outDir', output, '--emptyOutDir'], { cwd: uiRoot, encoding: 'utf8', timeout: 180_000 })
      if (result.status !== 0) throw new Error(`mock build failed: ${result.stderr || result.stdout}`)
      return output
    })()
  }
  return buildPromise
}
