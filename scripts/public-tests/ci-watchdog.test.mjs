// Tests of the CI watchdog (scripts/public/ci-watchdog.mjs). Every command here is a small Node program, so the
// tests run the same on Linux, macOS and Windows and need no Rust, no ffmpeg and no browser.
import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join, resolve } from 'node:path'
import test from 'node:test'
import { fileURLToPath } from 'node:url'

const HERE = dirname(fileURLToPath(import.meta.url))
const WATCHDOG = resolve(HERE, '../public/ci-watchdog.mjs')

function run(args, command) {
  const out = mkdtempSync(join(tmpdir(), 'ci-watchdog-test-'))
  const started = Date.now()
  const result = spawnSync(process.execPath, [WATCHDOG, '--out', join(out, 'diagnosis'), '--sample-seconds', '1', ...args, '--', process.execPath, '-e', command], {
    encoding: 'utf8',
    timeout: 300_000,
  })
  const dir = join(out, 'diagnosis')
  return {
    ...result,
    seconds: (Date.now() - started) / 1000,
    dir,
    files: existsSync(dir) ? readdirSync(dir) : [],
    read: (name) => readFileSync(join(dir, name), 'utf8'),
    cleanup: () => rmSync(out, { recursive: true, force: true }),
  }
}

test('a command that prints and then goes silent is ended at the limit with a diagnosis', () => {
  const r = run(['--quiet-minutes', '0.05'], `console.log('hello before the stall'); setInterval(() => {}, 1000)`)
  try {
    assert.equal(r.status, 124, `exit code ${r.status}, stderr: ${r.stderr}`)
    assert.ok(r.seconds < 60, `ended after ${r.seconds}s`)
    assert.match(r.stderr, /ci-watchdog: STALL: no output for/)
    assert.match(r.stdout, /hello before the stall/, 'the command output is passed through')
    for (const name of ['summary.txt', 'processes.txt', 'tree.txt', 'output-tail.log']) {
      assert.ok(r.files.includes(name), `${name} is in the diagnosis (${r.files.join(', ')})`)
    }
    assert.match(r.read('output-tail.log'), /hello before the stall/)
    assert.ok(r.files.some((name) => /^stack-\d+\.txt$/.test(name)), `the silent command itself has a stack record (${r.files.join(', ')})`)
    assert.match(r.read('summary.txt'), /no output for/)
  } finally {
    r.cleanup()
  }
})

test('a command that keeps printing is not ended', () => {
  const r = run(['--quiet-minutes', '0.5'], `let n = 0; const t = setInterval(() => { console.log('tick ' + (++n)); if (n === 80) { clearInterval(t) } }, 400)`)
  try {
    assert.equal(r.status, 0, `exit code ${r.status}, stderr: ${r.stderr}`)
    assert.ok(r.seconds > 30, 'the command ran longer than the quiet limit')
    assert.deepEqual(r.files, [], 'no diagnosis without a stall')
  } finally {
    r.cleanup()
  }
})

test('a command that fails keeps its own exit code', () => {
  const r = run(['--quiet-minutes', '1'], `console.log('failing'); process.exit(7)`)
  try {
    assert.equal(r.status, 7)
    assert.deepEqual(r.files, [])
  } finally {
    r.cleanup()
  }
})

test('a program started by the command that hangs is found in the process tree', () => {
  const command = `
    const { spawn } = require('node:child_process')
    const child = spawn(process.execPath, ['-e', "console.log('ready'); setInterval(() => {}, 1000) /* grandchild-marker */"], { stdio: ['ignore', 'pipe', 'ignore'] })
    child.stdout.once('data', () => console.log('grandchild pid ' + child.pid))
    setInterval(() => {}, 1000)`
  const r = run(['--quiet-minutes', '0.1'], command)
  try {
    assert.equal(r.status, 124, `exit code ${r.status}, stderr: ${r.stderr}`)
    const pid = /grandchild pid (\d+)/.exec(r.stdout)?.[1]
    assert.ok(pid, 'the command printed the pid')
    assert.match(r.read('tree.txt'), new RegExp(`\\b${pid}\\b`), 'the process tree lists the grandchild')
    assert.match(r.read('tree.txt'), /grandchild-marker/, 'with its command line')
    assert.ok(r.files.includes(`stack-${pid}.txt`), `a stack record of the grandchild (${r.files.join(', ')})`)
    assert.match(r.read('summary.txt'), /Processes still running/)
  } finally {
    r.cleanup()
  }
})

test('the test program and the long-running test are named from the test harness output', () => {
  const command = `
    console.log('     Running unittests src/lib.rs (target/debug/deps/media_core-0123456789abcdef)')
    console.log('test fast::one ... ok')
    console.log('test slow::stuck_render has been running for over 60 seconds')
    setInterval(() => {}, 1000)`
  const r = run(['--quiet-minutes', '0.05'], command)
  try {
    assert.equal(r.status, 124)
    assert.match(r.stderr, /test program media_core/)
    assert.match(r.stderr, /slow::stuck_render/)
    assert.doesNotMatch(r.stderr, /fast::one/)
  } finally {
    r.cleanup()
  }
})

test('a test that runs past the per-test limit ends the run even while other tests print', () => {
  const command = `
    console.log('Running tests/api.rs (target/debug/deps/api-0123456789abcdef)')
    console.log('test slow::stuck has been running for over 60 seconds')
    setInterval(() => console.log('test other::x ... ok'), 300)`
  const r = run(['--quiet-minutes', '5', '--test-limit-minutes', '0.05'], command)
  try {
    assert.equal(r.status, 124, `exit code ${r.status}, stderr: ${r.stderr}`)
    assert.match(r.stderr, /ci-watchdog: TEST LIMIT: test slow::stuck/)
    assert.match(r.stderr, /test program api/)
  } finally {
    r.cleanup()
  }
})

test('a finished slow test is not named later', () => {
  const command = `
    console.log('test slow::done has been running for over 60 seconds')
    console.log('test slow::done ... ok')
    setTimeout(() => process.exit(0), 3500)
    setInterval(() => console.log('test other::x ... ok'), 300)`
  const r = run(['--quiet-minutes', '5', '--test-limit-minutes', '0.03'], command)
  try {
    assert.equal(r.status, 0, `stderr: ${r.stderr}`)
  } finally {
    r.cleanup()
  }
})

test('the total limit ends a command that keeps printing', () => {
  const r = run(['--quiet-minutes', '5', '--total-minutes', '0.05'], `setInterval(() => console.log('still going'), 300)`)
  try {
    assert.equal(r.status, 124)
    assert.match(r.stderr, /ci-watchdog: TOTAL LIMIT/)
    assert.ok(r.files.includes('summary.txt'))
  } finally {
    r.cleanup()
  }
})

test('with --arm-on-test-process a silent compile phase is not a stall', () => {
  const r = run(['--quiet-minutes', '0.03', '--total-minutes', '0.1', '--arm-on-test-process'], `console.log('Compiling something'); setInterval(() => {}, 1000)`)
  try {
    assert.equal(r.status, 124)
    assert.match(r.stderr, /ci-watchdog: TOTAL LIMIT/, 'only the total limit applies while no test program runs')
  } finally {
    r.cleanup()
  }
})

test('a running test program (an executable in a deps folder) is found, named, and arms the quiet limit', () => {
  const scratch = mkdtempSync(join(tmpdir(), 'ci-watchdog-deps-'))
  const deps = join(scratch, 'target', 'debug', 'deps')
  mkdirSync(deps, { recursive: true })
  const fake = join(deps, process.platform === 'win32' ? 'media_core-0123456789abcdef.exe' : 'media_core-0123456789abcdef')
  if (process.platform === 'win32') copyFileSync(process.execPath, fake)
  else symlinkSync(process.execPath, fake)
  const command = `
    const { spawn } = require('node:child_process')
    const child = spawn(${JSON.stringify(fake)}, ['-e', "console.log('ready'); setInterval(() => {}, 1000)"], { stdio: ['ignore', 'pipe', 'ignore'] })
    child.stdout.once('data', () => console.log('test program started'))
    setInterval(() => {}, 1000)`
  const r = run(['--quiet-minutes', '0.1', '--total-minutes', '3', '--arm-on-test-process'], command)
  try {
    assert.equal(r.status, 124, `exit code ${r.status}, stderr: ${r.stderr}`)
    assert.match(r.stderr, /ci-watchdog: STALL: no output for/)
    assert.match(r.stderr, /test program media_core/)
    assert.match(r.read('summary.txt'), /Test program running now: media_core \(pid \d+\)/)
  } finally {
    r.cleanup()
    rmSync(scratch, { recursive: true, force: true })
  }
})
