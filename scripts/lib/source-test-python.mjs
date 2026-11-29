import { spawnSync } from 'node:child_process'

/** Oldest Python the bundled perception and judge scripts run on (`str | None` needs 3.10). */
export const MIN_SOURCE_PYTHON = [3, 10]

function candidateNames(env, platform) {
  if (env.CUTD_ADAPTER_PYTHON) return [env.CUTD_ADAPTER_PYTHON]
  if (platform === 'win32') return ['python']
  return ['python3.13', 'python3.12', 'python3.11', 'python3.10', 'python3']
}

function probe(command, run) {
  const result = run(command, ['-c', "import sys; print(sys.executable); print('%d.%d' % sys.version_info[:2])"], { encoding: 'utf8' })
  if (result.error || result.status !== 0) return null
  const [executable, version] = String(result.stdout).trim().split(/\r?\n/)
  const match = /^(\d+)\.(\d+)$/.exec(version ?? '')
  if (!executable || !match) return null
  return { executable, major: Number(match[1]), minor: Number(match[2]) }
}

const atLeastMinimum = ({ major, minor }) =>
  major > MIN_SOURCE_PYTHON[0] || (major === MIN_SOURCE_PYTHON[0] && minor >= MIN_SOURCE_PYTHON[1])

/**
 * The Python a source test run uses for the bundled scripts: the newest of python3.13 down to
 * python3.10, then python3 (or CUTD_ADAPTER_PYTHON / `python` when set / on Windows), accepted only
 * when it is 3.10 or newer. Returns { python } or { python: null, reason } where `reason` is one
 * plain sentence for a visible skip that names the newest version found and the version needed.
 */
export function findSourceTestPython({ env = process.env, platform = process.platform, run = spawnSync } = {}) {
  let newest = null
  for (const name of candidateNames(env, platform)) {
    const found = probe(name, run)
    if (!found) continue
    if (atLeastMinimum(found)) return { python: found.executable }
    if (!newest || found.major > newest.major || (found.major === newest.major && found.minor > newest.minor)) newest = found
  }
  const need = MIN_SOURCE_PYTHON.join('.')
  return {
    python: null,
    reason: newest
      ? `needs Python ${need} or newer, and the newest found is Python ${newest.major}.${newest.minor}`
      : `needs Python ${need} or newer, and no Python was found`,
  }
}
