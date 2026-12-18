import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { test } from 'node:test'
import { fileURLToPath } from 'node:url'

import {
  dependencyAuditPlan,
  evaluateNpmAudit,
  evaluateRustAudit,
  NPM_TOOLING_EXCEPTION,
  RUST_WARNING_EXCEPTIONS,
  runDependencyAudit,
} from '../release/dependency-audit.mjs'
import {
  evaluateMacosScreenCaptureKitBridgeContract,
  macosScreenCaptureKitBridgeContract,
} from '../release/screencapturekit-bridge-contract.mjs'

const ROOT = fileURLToPath(new URL('../..', import.meta.url))

const SCREEN_CAPTURE_KIT_MANIFEST = [
  '[target.\'cfg(target_os = "macos")\'.dependencies]',
  'screencapturekit = { version = "8.0.1", optional = true, features = ["macos_15_0"] }',
].join('\n')

const SCREEN_CAPTURE_KIT_LOCK = [
  'version = 4',
  '',
  '[[package]]',
  'name = "screencapturekit"',
  'version = "8.0.1"',
].join('\n')

const cleanReport = JSON.stringify({
  vulnerabilities: { found: false, count: 0, list: [] },
  warnings: {},
})

function warningReport(advisoryId, packageName, version, kind = 'unmaintained') {
  return JSON.stringify({
    vulnerabilities: { found: false, count: 0, list: [] },
    warnings: {
      [kind]: [{
        advisory: { id: advisoryId },
        package: { name: packageName, version },
      }],
    },
  })
}

const cleanNpmReport = JSON.stringify({
  vulnerabilities: {},
  metadata: { vulnerabilities: { total: 0 } },
})

const ownedNpmException = Object.freeze({
  advisoryId: 'GHSA-test-test-test',
  source: 999999,
  package: 'test-glob',
  severity: 'high',
  affectedPackages: ['test-glob', 'test-runner'],
  directPackages: ['test-runner'],
  owner: 'Release owner',
  expires: '2026-09-30',
  reason: 'Synthetic policy used to prove the fail-closed exception evaluator.',
})

function npmToolingReport({
  policy = ownedNpmException,
  extra = [],
  severity = policy.severity,
  direct = policy.directPackages,
  source = policy.source,
  advisoryId = policy.advisoryId,
} = {}) {
  const names = [...policy.affectedPackages, ...extra]
  const vulnerabilities = Object.fromEntries(names.map((name) => [
    name,
    {
      severity,
      isDirect: direct.includes(name),
      via: name === policy.package
        ? [{
            source,
            name: policy.package,
            dependency: policy.package,
            title: 'owned test advisory',
            url: `https://github.com/advisories/${advisoryId}`,
            severity,
          }]
        : [policy.package],
      effects: [],
      range: '*',
      fixAvailable: false,
    },
  ]))
  return JSON.stringify({
    vulnerabilities,
    metadata: { vulnerabilities: { total: names.length } },
  })
}

const ownedException = {
  advisoryId: 'RUSTSEC-2099-0001',
  package: 'legacy-crate',
  version: '1.2.3',
  kind: 'unmaintained',
  owner: 'Release owner',
  expires: '2099-09-30',
  reason: 'Upstream replacement is scheduled.',
}

test('dependency audit covers all three Rust locks plus separate runtime and tooling npm graphs', () => {
  const plan = dependencyAuditPlan('/repo', 'linux')
  assert.deepEqual(plan.map(({ label, command, args, cwd }) => ({ label, command, args, cwd })), [
    {
      label: 'Rust workspace',
      command: 'cargo',
      args: ['audit', '--file', resolve('/repo', 'app', 'Cargo.lock'), '--json'],
      cwd: '/repo',
    },
    {
      label: 'Rust desktop',
      command: 'cargo',
      args: ['audit', '--file', resolve('/repo', 'app', 'desktop', 'src-tauri', 'Cargo.lock'), '--json'],
      cwd: '/repo',
    },
    {
      label: 'Rust test harness',
      command: 'cargo',
      args: ['audit', '--file', resolve('/repo', 'app', 'desktop', 'src-tauri', 'test-support', 'tauri-plugin-wdio-webdriver', 'Cargo.lock'), '--json'],
      cwd: '/repo',
    },
    {
      label: 'UI production dependencies',
      command: 'npm',
      args: ['audit', '--omit=dev', '--json'],
      cwd: resolve('/repo', 'ui'),
    },
    {
      label: 'UI optional test tooling',
      command: 'npm',
      args: ['audit', '--json'],
      cwd: resolve('/repo', 'ui'),
    },
  ])
})

test('dependency audit uses npm.cmd on Windows', () => {
  const plan = dependencyAuditPlan('/repo', 'win32')
  assert.equal(plan.at(-1).command, 'npm.cmd')
})

test('declared native tooling retains its security fix or stays outside the public dependency graph', () => {
  const packageJson = JSON.parse(readFileSync(new URL('../../ui/package.json', import.meta.url), 'utf8'))
  const packageLock = JSON.parse(readFileSync(new URL('../../ui/package-lock.json', import.meta.url), 'utf8'))
  const nativeRoot = name => name.startsWith('@wdio/') || name === 'webdriverio'
  const declared = { ...packageJson.dependencies, ...packageJson.devDependencies }
  if (!Object.keys(declared).some(nativeRoot)) {
    for (const name of ['@wdio/native-utils', '@puppeteer/browsers', 'deepmerge-ts', 'js-yaml', 'serialize-javascript']) {
      assert.equal(Object.hasOwn(packageJson.overrides ?? {}, name), false, `private override exported: ${name}`)
    }
    for (const path of Object.keys(packageLock.packages ?? {})) {
      assert.doesNotMatch(path, /(?:^|\/)node_modules\/(?:@wdio\/|webdriverio(?:\/|$)|deepmerge-ts(?:\/|$)|mocha(?:\/|$)|braces(?:\/|$))/, `private tooling exported: ${path}`)
    }
    assert.deepEqual(packageLock.packages?.['']?.devDependencies, packageJson.devDependencies)
    assert.deepEqual(packageLock.packages?.['']?.dependencies, packageJson.dependencies)
    return
  }
  const locked = packageLock.packages?.['node_modules/deepmerge-ts']
  assert.equal(packageJson.overrides?.['deepmerge-ts'], '8.0.1')
  assert.equal(locked?.version, '8.0.1')
  assert.match(locked?.resolved || '', /deepmerge-ts-8[.]0[.]1[.]tgz$/)
})

test('macOS ScreenCaptureKit bridge contract retains the fixed resolved release', () => {
  const result = macosScreenCaptureKitBridgeContract({ repo: ROOT })
  assert.deepEqual(result.failures, [])
  assert.equal(result.resolved.length, 1)
})

test('macOS ScreenCaptureKit bridge contract rejects a broad declaration and vulnerable lock', () => {
  const vulnerableLock = SCREEN_CAPTURE_KIT_LOCK.replace('8.0.1', '8.0.0')
  const result = evaluateMacosScreenCaptureKitBridgeContract({
    manifestText: SCREEN_CAPTURE_KIT_MANIFEST.replace('8.0.1', '8'),
    lockText: vulnerableLock,
  })
  assert.equal(result.resolved[0], '8.0.0')
  assert.equal(result.failures.length, 2)
  assert.match(result.failures.join('\n'), /minimum of 8\.0\.1/)
  assert.match(result.failures.join('\n'), /require 8\.0\.1 or newer in major 8/)
})

test('macOS ScreenCaptureKit bridge contract accepts a later compatible patch', () => {
  const result = evaluateMacosScreenCaptureKitBridgeContract({
    manifestText: SCREEN_CAPTURE_KIT_MANIFEST.replaceAll('8.0.1', '8.0.2'),
    lockText: SCREEN_CAPTURE_KIT_LOCK.replaceAll('8.0.1', '8.0.2'),
  })
  assert.deepEqual(result, { failures: [], resolved: ['8.0.2'] })
})

test('checked-in warning policy is exact, owned, and expiry-bound', () => {
  const policies = Object.values(RUST_WARNING_EXCEPTIONS).flat()
  assert.equal(policies.length, 7)
  for (const scopePolicies of Object.values(RUST_WARNING_EXCEPTIONS)) {
    assert.equal(new Set(scopePolicies.map((policy) => (
      `${policy.advisoryId}:${policy.package}@${policy.version}`
    ))).size, scopePolicies.length)
  }
  for (const policy of policies) {
    assert.match(policy.advisoryId, /^RUSTSEC-\d{4}-\d{4}$/)
    assert.ok(policy.owner)
    assert.match(policy.expires, /^\d{4}-\d{2}-\d{2}$/)
    assert.ok(policy.reason)
    assert.ok(['unmaintained', 'unsound'].includes(policy.kind))
  }
  assert.equal(NPM_TOOLING_EXCEPTION, null)
})

test('desktop and harness reject warnings removed from their locked graphs', () => {
  assert.deepEqual(RUST_WARNING_EXCEPTIONS.harness, [])
  for (const scope of ['desktop', 'harness']) {
    for (const [id, name, version, kind] of [
      ['RUSTSEC-2024-0370', 'proc-macro-error', '1.0.4', 'unmaintained'],
      ['RUSTSEC-2024-0429', 'glib', '0.18.5', 'unsound'],
      ['RUSTSEC-2026-0543', 'chrono', '0.4.45', 'unmaintained'],
    ]) {
      const result = evaluateRustAudit({
        label: scope,
        stdout: warningReport(id, name, version, kind),
        exceptions: RUST_WARNING_EXCEPTIONS[scope],
      })
      assert.ok(result.failures.includes(`${scope}: unexpected cargo-audit warning ${id}:${name}@${version}`))
      assert.deepEqual(result.accepted, [])
    }
  }
})

test('desktop warning policy omits withdrawn gtk3-rs unmaintained advisories', () => {
  const withdrawn = new Set([
    'RUSTSEC-2024-0411', 'RUSTSEC-2024-0412', 'RUSTSEC-2024-0413',
    'RUSTSEC-2024-0414', 'RUSTSEC-2024-0415', 'RUSTSEC-2024-0416',
    'RUSTSEC-2024-0417', 'RUSTSEC-2024-0418', 'RUSTSEC-2024-0419',
    'RUSTSEC-2024-0420',
  ])
  assert.equal(RUST_WARNING_EXCEPTIONS.desktop.some(({ advisoryId }) => withdrawn.has(advisoryId)), false)
  const result = evaluateRustAudit({
    label: 'Rust desktop',
    stdout: warningReport('RUSTSEC-2024-0413', 'atk', '0.18.2'),
    exceptions: RUST_WARNING_EXCEPTIONS.desktop,
    now: new Date('2026-09-08T12:00:00Z'),
  })
  assert.match(result.failures.join('\n'), /unexpected cargo-audit warning RUSTSEC-2024-0413:atk@0\.18\.2/)
  assert.equal(result.accepted.some(({ package: packageName }) => packageName === 'atk'), false)
})

test('dependency audit runs every check and fails when any process fails', () => {
  const calls = []
  const runner = (command, args, options) => {
    calls.push({ command, args, options })
    return {
      status: calls.length === 2 ? 1 : 0,
      stdout: command === 'cargo' ? cleanReport : cleanNpmReport,
      stderr: calls.length === 2 ? 'registry timeout' : '',
    }
  }

  const logger = { log() {}, error() {} }
  assert.equal(runDependencyAudit({
    repo: '/repo',
    runner,
    platform: 'linux',
    logger,
    rustWarningExceptions: { workspace: [], desktop: [], harness: [] },
    npmToolingException: null,
  }), 1)
  assert.equal(calls.length, 5)
  assert.deepEqual(calls.map(({ command }) => command), ['cargo', 'cargo', 'cargo', 'npm', 'npm'])
  assert.deepEqual(calls.map(({ options }) => options.stdio), [
    ['ignore', 'pipe', 'pipe'],
    ['ignore', 'pipe', 'pipe'],
    ['ignore', 'pipe', 'pipe'],
    ['ignore', 'pipe', 'pipe'],
    ['ignore', 'pipe', 'pipe'],
  ])
})

test('dependency audit admits the current ScreenCaptureKit bridge contract', () => {
  const logger = { log() {}, error() {} }
  const runner = (command) => ({
    status: 0,
    stdout: command === 'cargo' ? cleanReport : cleanNpmReport,
    stderr: '',
  })
  assert.equal(runDependencyAudit({
    repo: ROOT,
    runner,
    platform: 'linux',
    logger,
    rustWarningExceptions: { workspace: [], desktop: [], harness: [] },
    npmToolingException: null,
  }), 0)
})

test('npm production audit is zero-tolerance', () => {
  const clean = evaluateNpmAudit({
    label: 'UI production dependencies',
    stdout: cleanNpmReport,
  })
  assert.deepEqual(clean, { accepted: [], failures: [] })

  const vulnerable = evaluateNpmAudit({
    label: 'UI production dependencies',
    stdout: JSON.stringify({
      vulnerabilities: {
        runtime: { severity: 'moderate', isDirect: true, via: [], effects: [] },
      },
      metadata: { vulnerabilities: { total: 1 } },
    }),
  })
  assert.match(vulnerable.failures.join('\n'), /moderate vulnerability in runtime/)
})

test('exact owned npm tooling advisory graph is accepted before review', () => {
  const result = evaluateNpmAudit({
    label: 'UI optional test tooling',
    stdout: npmToolingReport(),
    exception: ownedNpmException,
    now: new Date('2026-09-30T23:59:59Z'),
  })
  assert.deepEqual(result.failures, [])
  assert.deepEqual(result.accepted, [ownedNpmException])
})

test('npm tooling policy fails on advisory, package, directness, severity, or expiry drift', () => {
  const cases = [
    npmToolingReport({ advisoryId: 'GHSA-drift-0000-0000' }),
    npmToolingReport({ extra: ['new-package'] }),
    npmToolingReport({ direct: [] }),
    npmToolingReport({ severity: 'critical' }),
  ]
  for (const stdout of cases) {
    const result = evaluateNpmAudit({
      label: 'UI optional test tooling',
      stdout,
      exception: ownedNpmException,
      now: new Date('2026-01-01T00:00:00Z'),
    })
    assert.notEqual(result.failures.length, 0)
  }

  const expired = evaluateNpmAudit({
    label: 'UI optional test tooling',
    stdout: npmToolingReport(),
    exception: ownedNpmException,
    now: new Date('2026-10-01T00:00:00Z'),
  })
  assert.match(expired.failures.join('\n'), /exception expired/)
})

test('npm tooling policy rejects malformed output, audit errors, count drift, and stale exceptions', () => {
  assert.match(evaluateNpmAudit({
    label: 'UI tooling',
    stdout: 'not json',
    exception: ownedNpmException,
  }).failures.join('\n'), /invalid npm audit JSON/)

  assert.match(evaluateNpmAudit({
    label: 'UI tooling',
    stdout: JSON.stringify({ error: { code: 'ENOLOCK', summary: 'missing lockfile' } }),
    exception: ownedNpmException,
  }).failures.join('\n'), /npm audit error ENOLOCK/)

  assert.match(evaluateNpmAudit({
    label: 'UI tooling',
    stdout: JSON.stringify({
      vulnerabilities: { unexpected: { severity: 'high', isDirect: false, via: [] } },
      metadata: { vulnerabilities: { total: 2 } },
    }),
    exception: ownedNpmException,
  }).failures.join('\n'), /summary\/detail count mismatch/)

  assert.match(evaluateNpmAudit({
    label: 'UI tooling',
    stdout: cleanNpmReport,
    exception: ownedNpmException,
  }).failures.join('\n'), /stale npm tooling exception/)
})

test('exact owned warning exception is accepted before its review date', () => {
  const result = evaluateRustAudit({
    label: 'Rust test',
    stdout: warningReport('RUSTSEC-2099-0001', 'legacy-crate', '1.2.3'),
    exceptions: [ownedException],
    now: new Date('2099-09-30T23:59:59Z'),
  })
  assert.deepEqual(result.failures, [])
  assert.deepEqual(result.accepted, [ownedException])
})

test('warning exception rejects advisory or version drift', () => {
  const result = evaluateRustAudit({
    label: 'Rust test',
    stdout: warningReport('RUSTSEC-2099-0001', 'legacy-crate', '1.2.4'),
    exceptions: [ownedException],
    now: new Date('2099-01-01T00:00:00Z'),
  })
  assert.match(result.failures.join('\n'), /unexpected cargo-audit warning/)
  assert.match(result.failures.join('\n'), /stale warning exception/)
})

test('maintenance exceptions cannot accept a changed warning kind', () => {
  for (const kind of ['unsound', 'yanked', 'new-category']) {
    const result = evaluateRustAudit({
      label: 'Rust test',
      stdout: warningReport('RUSTSEC-2099-0001', 'legacy-crate', '1.2.3', kind),
      exceptions: [ownedException],
      now: new Date('2099-01-01T00:00:00Z'),
    })
    assert.match(result.failures.join('\n'), /warning kind changed/)
    assert.deepEqual(result.accepted, [])
  }
})

test('expired and stale warning exceptions fail closed', () => {
  const expired = evaluateRustAudit({
    label: 'Rust test',
    stdout: warningReport('RUSTSEC-2099-0001', 'legacy-crate', '1.2.3'),
    exceptions: [ownedException],
    now: new Date('2099-10-01T00:00:00Z'),
  })
  assert.match(expired.failures.join('\n'), /warning exception expired/)

  const stale = evaluateRustAudit({
    label: 'Rust test',
    stdout: cleanReport,
    exceptions: [ownedException],
    now: new Date('2099-01-01T00:00:00Z'),
  })
  assert.match(stale.failures.join('\n'), /stale warning exception/)
})

test('vulnerabilities and malformed cargo-audit output fail closed', () => {
  const vulnerable = evaluateRustAudit({
    label: 'Rust test',
    stdout: JSON.stringify({
      vulnerabilities: {
        list: [{
          advisory: { id: 'RUSTSEC-2099-0002' },
          package: { name: 'unsafe-crate', version: '4.5.6' },
        }],
      },
      warnings: {},
    }),
    exceptions: [],
  })
  assert.match(vulnerable.failures.join('\n'), /vulnerability RUSTSEC-2099-0002/)

  const incomplete = evaluateRustAudit({
    label: 'Rust test',
    stdout: JSON.stringify({
      vulnerabilities: { count: 1, list: [] },
      warnings: {},
    }),
    exceptions: [],
  })
  assert.match(incomplete.failures.join('\n'), /without complete details/)

  const malformed = evaluateRustAudit({
    label: 'Rust test',
    stdout: 'not json',
    exceptions: [],
  })
  assert.match(malformed.failures.join('\n'), /invalid cargo-audit JSON/)
})
