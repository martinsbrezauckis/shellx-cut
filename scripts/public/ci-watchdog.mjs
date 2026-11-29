#!/usr/bin/env node
// CI watchdog: runs a test command and ends it, with a saved diagnosis, when it stops making progress.
//
// Why it exists: a test that waits without limit on a stuck child process leaves a CI job silent until the CI
// service's own time limit ends it, an hour or more later, and nothing says where it stuck. This wrapper
//   - passes the command's output through unchanged and keeps its exit code;
//   - ends the run when (a) the output has been silent for the quiet limit, (b) a test has run longer than the
//     per-test limit, or (c) the total limit has passed;
//   - before ending it, saves a diagnosis folder: the process tree, a stack sample of every test program and its
//     children, open files where the system makes them cheap to read, the tail of the output, and a summary that
//     names the test program and, when the test harness's own output says so, the test;
//   - prints one clear line (and a GitHub annotation when it runs in GitHub Actions) and exits with code 124.
//
// Usage:
//   node scripts/public/ci-watchdog.mjs [options] -- <command> [args...]
//
// Options (minutes may be fractions):
//   --quiet-minutes N        end the run after N minutes without any output (default 5)
//   --total-minutes N        end the run after N minutes in all (default 80)
//   --test-limit-minutes N   Rust test harness only: end the run when a test that the harness reported as "has been
//                            running for over 60 seconds" is still not finished N minutes after that report
//                            (default 0 = off; the 60 seconds before the report are not counted)
//   --arm-on-test-process    count the quiet time only while a test program (an executable inside a "deps" folder,
//                            as cargo builds it) is running, so a long silent compile is not taken for a stall
//   --out DIR                diagnosis folder (default ci-stall-diagnosis); it is created only when a limit is hit
//   --sample-seconds N       length of one stack sample on macOS (default 5)
//
// No dependencies beyond Node 20. The Rust test harness's output format used here is the stable one: cargo's
// "Running ... (path)" lines, "test NAME ... ok", and "test NAME has been running for over 60 seconds".
import { execFile, spawn } from 'node:child_process'
import { appendFileSync, existsSync, mkdirSync, readdirSync, readFileSync, readlinkSync, writeFileSync } from 'node:fs'
import os from 'node:os'
import { basename, join, resolve } from 'node:path'

const EXIT_LIMIT = 124
const TAIL_BYTES = 256 * 1024
const MAX_TARGETS = 24
const IS_WINDOWS = process.platform === 'win32'

// ---------------------------------------------------------------------------------------------------------------
// Arguments

function usage(message) {
  if (message) process.stderr.write(`ci-watchdog: ${message}\n`)
  process.stderr.write('usage: node scripts/public/ci-watchdog.mjs [--quiet-minutes N] [--total-minutes N] [--test-limit-minutes N]\n'
    + '       [--arm-on-test-process] [--out DIR] [--sample-seconds N] -- <command> [args...]\n')
  process.exit(2)
}

function parseArgs(argv) {
  const options = { quietMinutes: 5, totalMinutes: 80, testLimitMinutes: 0, armOnTestProcess: false, out: 'ci-stall-diagnosis', sampleSeconds: 5 }
  const split = argv.indexOf('--')
  if (split < 0 || split === argv.length - 1) usage('give the command after "--"')
  const own = argv.slice(0, split)
  const command = argv.slice(split + 1)
  const number = (name, value) => {
    const n = Number(value)
    if (!Number.isFinite(n) || n < 0) usage(`${name} needs a number of zero or more`)
    return n
  }
  for (let i = 0; i < own.length; i += 1) {
    const flag = own[i]
    const value = () => {
      if (i + 1 >= own.length) usage(`${flag} needs a value`)
      i += 1
      return own[i]
    }
    if (flag === '--quiet-minutes') options.quietMinutes = number(flag, value())
    else if (flag === '--total-minutes') options.totalMinutes = number(flag, value())
    else if (flag === '--test-limit-minutes') options.testLimitMinutes = number(flag, value())
    else if (flag === '--sample-seconds') options.sampleSeconds = Math.max(1, Math.round(number(flag, value())))
    else if (flag === '--out') options.out = value()
    else if (flag === '--arm-on-test-process') options.armOnTestProcess = true
    else usage(`unknown option ${flag}`)
  }
  if (options.quietMinutes === 0) usage('--quiet-minutes must be above zero')
  return { options, command }
}

const { options, command } = parseArgs(process.argv.slice(2))
const quietMs = options.quietMinutes * 60_000
const totalMs = options.totalMinutes * 60_000
const testLimitMs = options.testLimitMinutes * 60_000
const outDir = resolve(options.out)

function minutes(ms) {
  return ms < 60_000 ? `${Math.max(1, Math.round(ms / 1000))} s` : `${Math.round((ms / 60_000) * 10) / 10} min`
}

// ---------------------------------------------------------------------------------------------------------------
// What the test harness has said so far

const TEST_PROGRAM_PATTERN = /[\\/]deps[\\/][^\\/]+$/
const state = {
  program: '', // from the last "Running ..." / "Doc-tests ..." line
  finished: 0,
  started: new Map(), // single-threaded harness: "test NAME ... " printed before the result
  slow: new Map(), // NAME -> time the harness first said it ran over 60 s
  partial: '',
}
let lastOutputAt = Date.now()
const tail = []
let tailBytes = 0

function programFromPath(path) {
  return basename(path).replace(/\.exe$/i, '').replace(/-[0-9a-f]{12,}$/i, '')
}

function readLine(line) {
  let m = /^\s*Running\s.*\((.+)\)\s*$/.exec(line)
  if (m) {
    state.program = programFromPath(m[1])
    state.started.clear()
    state.slow.clear()
    return
  }
  m = /^\s*Doc-tests\s+(\S+)/.exec(line)
  if (m) {
    state.program = `doc tests of ${m[1]}`
    state.started.clear()
    state.slow.clear()
    return
  }
  m = /^test (.+) has been running for over \d+ seconds\s*$/.exec(line)
  if (m) {
    if (!state.slow.has(m[1])) state.slow.set(m[1], Date.now())
    return
  }
  m = /^test (.+?) \.\.\. (ok|FAILED|ignored.*|bench.*)\s*$/.exec(line)
  if (m) {
    state.finished += 1
    state.started.delete(m[1])
    state.slow.delete(m[1])
    return
  }
  m = /^test (\S+) \.\.\.\s*$/.exec(line)
  if (m) state.started.set(m[1], Date.now())
}

function feed(text) {
  lastOutputAt = Date.now()
  tail.push(text)
  tailBytes += text.length
  while (tailBytes > TAIL_BYTES && tail.length > 1) tailBytes -= tail.shift().length
  const lines = (state.partial + text).split(/\r?\n/)
  state.partial = lines.pop() ?? ''
  for (const line of lines) readLine(line)
}

// ---------------------------------------------------------------------------------------------------------------
// Processes

function probe(file, args, { timeout = 30_000 } = {}) {
  return new Promise((done) => {
    execFile(file, args, { timeout, maxBuffer: 16 * 1024 * 1024, windowsHide: true }, (error, stdout, stderr) => {
      done({ ok: !error, code: error?.code ?? 0, out: `${stdout ?? ''}${stderr ? `\n${stderr}` : ''}` })
    })
  })
}

const toolCache = new Map()
async function hasTool(name) {
  if (!toolCache.has(name)) toolCache.set(name, (await probe(IS_WINDOWS ? 'where' : 'which', [name], { timeout: 5000 })).ok)
  return toolCache.get(name)
}

// One row per process: { pid, ppid, pgid, stat, etime, rss, command, exe }.
async function listProcesses() {
  if (IS_WINDOWS) {
    const script = 'Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,Name,ExecutablePath,CommandLine,WorkingSetSize,ThreadCount | ConvertTo-Json -Compress'
    const r = await probe('powershell', ['-NoProfile', '-NonInteractive', '-Command', script], { timeout: 60_000 })
    try {
      const parsed = JSON.parse(r.out.slice(r.out.indexOf('[')).trim() || '[]')
      return (Array.isArray(parsed) ? parsed : [parsed]).map((p) => ({
        pid: p.ProcessId,
        ppid: p.ParentProcessId,
        pgid: 0,
        stat: `${p.ThreadCount ?? '?'}thr`,
        etime: '',
        rss: Math.round((p.WorkingSetSize ?? 0) / 1024),
        command: p.CommandLine || p.ExecutablePath || p.Name || '',
        exe: p.ExecutablePath || p.Name || '',
      }))
    } catch {
      return []
    }
  }
  const r = await probe('ps', ['-axo', 'pid=,ppid=,pgid=,stat=,etime=,pcpu=,rss=,command='], { timeout: 30_000 })
  const rows = []
  for (const line of r.out.split('\n')) {
    const m = /^\s*(\d+)\s+(\d+)\s+(\d+)\s+(\S+)\s+(\S+)\s+(\S+)\s+(\d+)\s+(.*)$/.exec(line)
    if (m) rows.push({ pid: +m[1], ppid: +m[2], pgid: +m[3], stat: m[4], etime: m[5], rss: +m[7], command: m[8], exe: m[8].split(/\s+/)[0] })
  }
  return rows
}

function descendants(rows, rootPid) {
  const byParent = new Map()
  for (const row of rows) {
    if (!byParent.has(row.ppid)) byParent.set(row.ppid, [])
    byParent.get(row.ppid).push(row)
  }
  const found = new Map()
  const root = rows.find((row) => row.pid === rootPid)
  if (root) found.set(root.pid, root)
  const queue = [rootPid]
  while (queue.length) {
    for (const row of byParent.get(queue.shift()) ?? []) {
      if (row.pid !== process.pid && !found.has(row.pid)) {
        found.set(row.pid, row)
        queue.push(row.pid)
      }
    }
  }
  if (!IS_WINDOWS) {
    // A program that left its parent still shares the command's process group.
    for (const row of rows) if (row.pgid === rootPid && row.pid !== process.pid) found.set(row.pid, row)
  }
  return [...found.values()]
}

const isTestProgram = (row) => TEST_PROGRAM_PATTERN.test(row.exe)

function formatRows(rows) {
  const lines = ['PID      PPID     PGID     STAT   ETIME        RSS(KB)  COMMAND']
  for (const r of rows) lines.push(`${String(r.pid).padEnd(8)} ${String(r.ppid).padEnd(8)} ${String(r.pgid).padEnd(8)} ${String(r.stat).padEnd(6)} ${String(r.etime).padEnd(12)} ${String(r.rss).padEnd(8)} ${r.command}`)
  return `${lines.join('\n')}\n`
}

// ---------------------------------------------------------------------------------------------------------------
// Per-system records of one process. Each writes into the diagnosis folder; none may take long or throw.

// Some tools (gdb) exit with success even when they could not attach, so a refusal is also read from the text.
const REFUSED = /could not attach|operation not permitted|permission denied|ptrace/i
async function withSudo(file, args, opts) {
  const plain = await probe(file, args, opts)
  if ((plain.ok && !REFUSED.test(plain.out)) || IS_WINDOWS || !(await hasTool('sudo'))) return plain
  const elevated = await probe('sudo', ['-n', file, ...args], opts)
  return elevated.ok && !REFUSED.test(elevated.out) ? elevated : plain
}

function readText(path, limit = 64 * 1024) {
  try {
    return readFileSync(path, 'utf8').slice(0, limit)
  } catch (error) {
    return `(not readable: ${error.code ?? error.message})\n`
  }
}

const threadNames = new Map() // pid -> names of its threads (Linux)

async function recordLinux(pid) {
  let text = `== /proc/${pid}/status\n${readText(`/proc/${pid}/status`)}\n== threads (name is the OS thread name: the Rust test harness names a test's thread after the test, cut to 15 characters)\n`
  const names = new Set()
  try {
    for (const tid of readdirSync(`/proc/${pid}/task`)) {
      const comm = readText(`/proc/${pid}/task/${tid}/comm`).trim()
      const stat = readText(`/proc/${pid}/task/${tid}/stat`)
      const stateLetter = /\)\s+(\S)/.exec(stat)?.[1] ?? '?'
      const wchan = readText(`/proc/${pid}/task/${tid}/wchan`, 200).trim()
      names.add(comm)
      text += `${tid}\t${stateLetter}\t${comm}\twaiting in: ${wchan}\n`
    }
  } catch (error) {
    text += `(task list not readable: ${error.code ?? error.message})\n`
  }
  threadNames.set(pid, [...names])
  text += `\n== /proc/${pid}/stack (kernel side; needs privilege)\n${readText(`/proc/${pid}/stack`)}\n`
  if (await hasTool('eu-stack')) {
    const r = await withSudo('eu-stack', ['-p', String(pid)], { timeout: 60_000 })
    text += `\n== eu-stack -p ${pid}\n${r.out}\n`
  } else if (await hasTool('gdb')) {
    const r = await withSudo('gdb', ['-p', String(pid), '-batch', '-ex', 'thread apply all bt'], { timeout: 90_000 })
    text += `\n== gdb thread apply all bt\n${r.out}\n`
  } else {
    text += '\n(neither eu-stack nor gdb is installed: no user-space stack; the thread states above are what is known)\n'
  }
  writeFileSync(join(outDir, `stack-${pid}.txt`), text)
  let open = ''
  try {
    for (const fd of readdirSync(`/proc/${pid}/fd`)) {
      let target = '?'
      try { target = readlinkSync(`/proc/${pid}/fd/${fd}`) } catch { /* closed meanwhile */ }
      open += `${fd}\t${target}\n`
    }
  } catch (error) {
    open = `(not readable: ${error.code ?? error.message})\n`
  }
  writeFileSync(join(outDir, `open-${pid}.txt`), open)
}

async function recordMac(pid) {
  const file = join(outDir, `stack-${pid}.txt`)
  const r = await withSudo('sample', [String(pid), String(options.sampleSeconds), '-file', file], { timeout: (options.sampleSeconds + 60) * 1000 })
  if (!existsSync(file)) writeFileSync(file, `sample of ${pid} failed (${r.code}): ${r.out}\n`)
  const open = await withSudo('lsof', ['-p', String(pid)], { timeout: 30_000 })
  writeFileSync(join(outDir, `open-${pid}.txt`), open.out.slice(0, 256 * 1024))
}

async function recordWindows(pid) {
  // Windows has no built-in way to print another process's call stacks, and the runner image carries no debugger,
  // so this records what the operating system keeps: each thread's state, why it waits, and where it started.
  const script = `Get-Process -Id ${pid} -ErrorAction Stop | Select-Object -ExpandProperty Threads | `
    + 'Select-Object Id,ThreadState,WaitReason,StartAddress,PriorityLevel,TotalProcessorTime | Format-Table -AutoSize | Out-String -Width 250'
  const r = await probe('powershell', ['-NoProfile', '-NonInteractive', '-Command', script], { timeout: 60_000 })
  writeFileSync(join(outDir, `stack-${pid}.txt`), `Thread states of process ${pid} (no call stacks are available on this system without a debugger):\n${r.out}\n`)
}

function recordOne(pid) {
  if (process.platform === 'linux') return recordLinux(pid)
  if (process.platform === 'darwin') return recordMac(pid)
  return IS_WINDOWS ? recordWindows(pid) : Promise.resolve()
}

// ---------------------------------------------------------------------------------------------------------------
// Diagnosis and ending the run

let child = null
let finishing = false

async function savedProcesses() {
  const rows = await listProcesses()
  const mine = child?.pid ? descendants(rows, child.pid) : []
  return { rows, mine }
}

function describeTest(now) {
  const slow = [...state.slow].sort((a, b) => a[1] - b[1])
  const started = [...state.started.keys()]
  return { slow, started, now }
}

async function writeDiagnosis({ reason, sample }) {
  mkdirSync(outDir, { recursive: true })
  const now = Date.now()
  const { rows, mine } = await savedProcesses()
  const testPrograms = mine.filter(isTestProgram)
  writeFileSync(join(outDir, 'processes.txt'), formatRows(rows))
  writeFileSync(join(outDir, 'tree.txt'), formatRows(mine))
  writeFileSync(join(outDir, 'output-tail.log'), tail.join('') + state.partial)

  if (sample) {
    // Test programs and everything below them first; if no test program is found, every process of the command.
    const below = new Set()
    for (const program of testPrograms) {
      below.add(program.pid)
      for (const row of descendants(rows, program.pid)) below.add(row.pid)
    }
    const targets = (below.size ? mine.filter((row) => below.has(row.pid)) : mine).slice(0, MAX_TARGETS)
    const pool = targets.map((row) => row.pid)
    const workers = Array.from({ length: Math.min(8, pool.length) }, async () => {
      while (pool.length) {
        const pid = pool.shift()
        try { await recordOne(pid) } catch (error) { writeFileSync(join(outDir, `stack-${pid}.txt`), `record failed: ${error.message}\n`) }
      }
    })
    await Promise.all(workers)
  }

  const slowText = describeTest(now).slow.map(([name, since]) => `  ${name} (reported as running over 60 s ${minutes(now - since)} ago)`).join('\n')
  const startedText = [...state.started.keys()].map((name) => `  ${name}`).join('\n')
  const names = [...new Set([...threadNames.values()].flat())].filter((n) => n && !/^(main|tokio|rayon|thread)/i.test(n))
  const summary = [
    `Reason: ${reason}`,
    `Time: ${new Date(now).toISOString()}`,
    `System: ${process.platform} ${os.release()} ${process.arch}`,
    `Command: ${command.join(' ')}`,
    `Limits: quiet ${minutes(quietMs)}, total ${minutes(totalMs)}, per test ${testLimitMs ? minutes(testLimitMs) : 'off'}`,
    `Silent for: ${minutes(now - lastOutputAt)}`,
    '',
    `Test program running now: ${testPrograms.length ? testPrograms.map((p) => `${programFromPath(p.exe)} (pid ${p.pid})`).join(', ') : '(none found in the process list)'}`,
    `Last test program the output named: ${state.program || '(none)'}`,
    `Tests finished since then: ${state.finished}`,
    `Tests the harness reported as running over 60 s and not finished:\n${slowText || '  (none)'}`,
    `Tests started and not finished (single-threaded harness only):\n${startedText || '  (none)'}`,
    ...(names.length ? [`Thread names seen in the test programs (cut to 15 characters by the system): ${names.join(', ')}`] : []),
    '',
    `Processes still running under the command (${mine.length}); full list in tree.txt, all processes in processes.txt:`,
    formatRows(mine).trimEnd(),
    '',
    sample ? 'Stack records: stack-<pid>.txt per process (open files: open-<pid>.txt where the system makes them cheap).' : 'No stack records were taken (quick record after a cancel).',
    ...(IS_WINDOWS ? ['On Windows the records are thread states and wait reasons, not call stacks, and no open-file list is taken.'] : []),
    '',
  ].join('\n')
  writeFileSync(join(outDir, 'summary.txt'), summary)
  return { testPrograms, mine }
}

async function killTree(mine) {
  if (!child?.pid) return
  if (IS_WINDOWS) {
    await probe('taskkill', ['/PID', String(child.pid), '/T', '/F'], { timeout: 30_000 })
  } else {
    try { process.kill(-child.pid, 'SIGKILL') } catch { /* group already gone */ }
  }
  for (const row of mine) {
    try { process.kill(row.pid, 'SIGKILL') } catch { /* already gone */ }
  }
}

function announce(line) {
  process.stderr.write(`${line}\n`)
  if (process.env.GITHUB_ACTIONS) {
    process.stdout.write(`::error title=Test run ended by the watchdog::${line.replace(/\r?\n/g, ' ')}\n`)
    if (process.env.GITHUB_STEP_SUMMARY) {
      try { appendFileSync(process.env.GITHUB_STEP_SUMMARY, `### Test run ended by the watchdog\n\n${line}\n\nThe diagnosis folder is uploaded as a workflow artifact.\n\n`) } catch { /* summary is optional */ }
    }
  }
}

async function endRun(kind, headline) {
  if (finishing) return
  finishing = true
  const { testPrograms, mine } = await writeDiagnosis({ reason: headline, sample: true })
  const program = testPrograms.length
    ? testPrograms.map((p) => programFromPath(p.exe)).join(', ')
    : (state.program || 'unknown')
  const slow = [...state.slow].sort((a, b) => a[1] - b[1]).map(([name]) => name)
  const testPart = slow.length ? `test ${slow[0]} (reported as running over 60 s)` : (state.started.size ? `test ${[...state.started.keys()][0]}` : 'test not known')
  announce(`ci-watchdog: ${kind}: ${headline}; test program ${program}; ${testPart}. Diagnosis saved in ${outDir}`)
  await killTree(mine)
  setTimeout(() => process.exit(EXIT_LIMIT), 5000).unref()
  child?.once('exit', () => process.exit(EXIT_LIMIT))
  if (!child || child.exitCode !== null || child.signalCode) process.exit(EXIT_LIMIT)
}

async function onSignal(signal) {
  if (finishing) return
  finishing = true
  const { mine } = await writeDiagnosis({ reason: `the run was cancelled (${signal})`, sample: false })
  process.stderr.write(`ci-watchdog: the run was cancelled (${signal}); process list saved in ${outDir}\n`)
  await killTree(mine)
  process.exit(128 + (os.constants.signals[signal] ?? 15))
}

// ---------------------------------------------------------------------------------------------------------------
// Run

const startedAt = Date.now()
// On Windows npm and its relatives are .cmd files, which only the command interpreter can start.
const viaCmd = IS_WINDOWS && /^(npm|npx|yarn|pnpm)(\.cmd)?$/i.test(command[0])
const [file, ...fileArgs] = viaCmd ? ['cmd.exe', '/d', '/s', '/c', ...command] : command
child = spawn(file, fileArgs, { stdio: ['inherit', 'pipe', 'pipe'], detached: !IS_WINDOWS, windowsHide: true })
child.on('error', (error) => {
  process.stderr.write(`ci-watchdog: could not start ${command[0]}: ${error.message}\n`)
  process.exit(127)
})
child.stdout.on('data', (chunk) => { const text = chunk.toString('utf8'); process.stdout.write(text); feed(text) })
child.stderr.on('data', (chunk) => { const text = chunk.toString('utf8'); process.stderr.write(text); feed(text) })
child.on('close', (code, signal) => {
  if (finishing) return
  finishing = true
  clearInterval(timer)
  process.exit(code ?? 128 + (os.constants.signals[signal] ?? 1))
})
for (const signal of ['SIGINT', 'SIGTERM']) process.on(signal, () => { void onSignal(signal) })

let checking = false
const pollMs = Math.min(15_000, Math.max(500, quietMs / 3))
let lastPoll = 0
let armed = !options.armOnTestProcess
const timer = setInterval(async () => {
  if (finishing || checking) return
  checking = true
  try {
    const now = Date.now()
    if (totalMs > 0 && now - startedAt >= totalMs) {
      await endRun('TOTAL LIMIT', `the total limit of ${minutes(totalMs)} passed`)
      return
    }
    if (testLimitMs > 0) {
      for (const [name, since] of state.slow) {
        if (now - since >= testLimitMs) {
          await endRun('TEST LIMIT', `test ${name} was reported as running over 60 s and is still not finished ${minutes(now - since)} later (limit ${minutes(testLimitMs)} after the report)`)
          return
        }
      }
    }
    if (options.armOnTestProcess && now - lastPoll >= pollMs) {
      lastPoll = now
      const { mine } = await savedProcesses()
      armed = mine.some(isTestProgram)
    }
    if (!armed) lastOutputAt = Math.max(lastOutputAt, now)
    if (now - lastOutputAt >= quietMs) await endRun('STALL', `no output for ${minutes(now - lastOutputAt)}`)
  } finally {
    checking = false
  }
}, 500)
