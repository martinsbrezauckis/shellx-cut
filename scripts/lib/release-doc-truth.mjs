import { readFileSync } from 'node:fs'
import { join, resolve } from 'node:path'

export const RELEASE_DOC_TRUTH_GUARD = 'RELEASE-DOC-TRUTH-01'
export const RELEASE_TRUTH_SCHEMA = 'shellx-cut/release-truth@1'

export const MARKER_PATHS = [
  'README.md',
  'SECURITY.md',
  'docs/public/FEATURES.md',
  'docs/public/DEBUG_API.md',
  'docs/public/shellx-cut-threat-model.md',
  'skill/shellx-cut/SKILL.md',
  'skill/shellx-cut/reference.md',
]

const MARKER_RE = /<!-- shellx-cut-release-truth: (?:candidate|published); version=[^;]+; published=[^\s]+ -->/g
const MUTABLE_LATEST_RE = /\b(?:is|remains) the latest published release\b/i

export function renderReleaseTruthMarker(truth) {
  return `<!-- shellx-cut-release-truth: ${truth.status}; version=${truth.version}; published=${truth.published_version} -->`
}

export function withReleaseTruthDocs(path, source, truth) {
  if (!truth || typeof truth !== 'object') return source
  const marker = renderReleaseTruthMarker(truth)
  let next = source.replace(MARKER_RE, marker)
  const isPublished = truth.status === 'published'
  if (path === 'README.md') {
    const statusLine = isPublished
      ? `> **STATUS — v${truth.version} published.**`
      : `> **STATUS — v${truth.version} candidate.** Prepublication source (release status is recorded in the marker above).`
    next = next
      .replace(/^> \*\*STATUS — v[^\n]+$/m, statusLine)
      .replace(/^STATUS — v[^\n]+$/m, `STATUS — v${truth.version} ${truth.status}`)
      .replace(
        /^> \*\*Installing:\*\* v[0-9.]+ is the current published installer\/package from the$/m,
        `> **Installing:** v${truth.published_version} is the current published installer/package from the`,
      )
  } else if (path === 'SECURITY.md') {
    const line = isPublished
      ? `This policy covers the published v${truth.version} release.`
      : `This policy covers the v${truth.version} prepublication source and the v${truth.published_version} release.`
    next = next.replace(/^This policy covers [^\n]+$/m, line)
  } else if (path === 'docs/public/FEATURES.md') {
    const summary = isPublished
      ? `This section records the published v${truth.version} release.`
      : `Prepublication feature list for ${truth.version} (see the release-truth marker above).`
    next = next.replace(
      /^## v\d+\.\d+\.\d+ (?:candidate|published)\n(?:\n[^\n]+\n)?/m,
      `## v${truth.version} ${truth.status}\n\n${summary}\n`,
    )
  } else if (path === 'docs/public/shellx-cut-threat-model.md') {
    const line = isPublished
      ? `This v${truth.version} published contract covers the current release and the local`
      : `This v${truth.version} source contract covers the current source and the local`
    next = next.replace(/^This v\d+\.\d+\.\d+ (?:source|published) contract covers the current (?:source|release) and the local$/m, line)
  } else if (path === 'docs/public/DEBUG_API.md') {
    const line = isPublished
      ? `This reference describes the Debug API in ShellX Cut ${truth.version}.`
      : `This reference describes the Debug API in v${truth.version} prepublication source (release status is recorded in the marker above).`
    next = next.replace(/^This reference describes the Debug API in [^\n]+$/m, line)
  } else if (path === 'skill/shellx-cut/SKILL.md') {
    const line = isPublished
      ? `> **Engine v${truth.version} published.** ShellX Cut ${truth.version} is the release this guide describes.`
      : `> **Engine v${truth.version} candidate.** Prepublication source guide (release status is recorded in the marker above).`
    next = next.replace(/^> \*\*Engine v[^\n]+$/m, line)
  } else if (path === 'skill/shellx-cut/reference.md') {
    const line = isPublished
      ? `> **v${truth.version} published.** Synced to \`schema/verbs.json\`, which is the`
      : `> **v${truth.version} candidate.** Prepublication source reference (release status is recorded in the marker above). Synced to \`schema/verbs.json\`, which is the`
    next = next.replace(/^> \*\*v\d+\.\d+\.\d+ (?:candidate|published)\.\*\*[^\n]*Synced to `schema\/verbs\.json`, which is the$/m, line)
  }
  return next
}

function truthError(message) {
  throw new Error(`${RELEASE_DOC_TRUTH_GUARD}: ${message}`)
}

function read(root, path) {
  try {
    return readFileSync(join(root, path), 'utf8')
  } catch (error) {
    truthError(`cannot read ${path}: ${error.message}`)
  }
}

function requireMatch(source, pattern, path, expectation) {
  if (!pattern.test(source)) truthError(`${path} ${expectation}`)
}

function semver(value, path) {
  if (typeof value !== 'string' || !/^\d+\.\d+\.\d+$/.test(value)) truthError(`${path} must be an exact major.minor.patch version`)
  return value.split('.').map(Number)
}

function compareVersions(left, right) {
  for (let index = 0; index < left.length; index += 1) {
    if (left[index] !== right[index]) return left[index] - right[index]
  }
  return 0
}

function packageLockVersion(source) {
  const lock = JSON.parse(source)
  return [lock.version, lock.packages?.['']?.version]
}

function cargoPackageVersion(lockSource, name) {
  const blocks = lockSource.split('[[package]]').slice(1)
  const versions = blocks
    .filter((block) => new RegExp(`^name = ${JSON.stringify(name)}$`, 'm').test(block))
    .map((block) => block.match(/^version = "([^"]+)"$/m)?.[1])
    .filter(Boolean)
  if (versions.length !== 1) truthError(`app/Cargo.lock must contain exactly one ${name} package entry`)
  return versions[0]
}

function workspacePackageNames(root, appManifest) {
  const membersBlock = appManifest.match(/members\s*=\s*\[([\s\S]*?)\]/)?.[1]
  if (!membersBlock) truthError('app/Cargo.toml must declare workspace members')
  const memberPaths = [...membersBlock.matchAll(/"([^"]+)"/g)].map((match) => match[1])
  return memberPaths.flatMap((member) => {
    const manifest = read(root, `app/${member}/Cargo.toml`)
    if (!/version\.workspace\s*=\s*true/.test(manifest)) return []
    const name = manifest.match(/\[package\][\s\S]*?^name\s*=\s*"([^"]+)"/m)?.[1]
    if (!name) truthError(`app/${member}/Cargo.toml must declare a package name`)
    return [name]
  })
}

export function checkReleaseDocTruth({ repoRoot } = {}) {
  const root = resolve(repoRoot || '.')
  const schema = JSON.parse(read(root, 'schema/verbs.json'))
  const base = JSON.parse(read(root, 'schema/verbs/base.json'))
  const truth = schema.release_truth
  if (!truth || typeof truth !== 'object' || Array.isArray(truth)) truthError('schema/verbs.json must declare release_truth')
  if (truth.schema !== RELEASE_TRUTH_SCHEMA) truthError(`schema/verbs.json release_truth.schema must be ${RELEASE_TRUTH_SCHEMA}`)
  if (JSON.stringify(base.root?.release_truth) !== JSON.stringify(truth)) {
    truthError('generated schema/verbs.json release_truth differs from schema/verbs/base.json')
  }
  const version = semver(truth.version, 'schema/verbs.json release_truth.version')
  const published = semver(truth.published_version, 'schema/verbs.json release_truth.published_version')
  if (!['candidate', 'published'].includes(truth.status)) truthError('schema/verbs.json release_truth.status must be candidate or published')
  if (truth.status === 'candidate' && compareVersions(version, published) <= 0) {
    truthError(`candidate version ${truth.version} must be newer than published version ${truth.published_version}`)
  }
  if (truth.status === 'published' && compareVersions(version, published) !== 0) {
    truthError(`published version ${truth.version} must equal published_version ${truth.published_version}`)
  }

  const appManifest = read(root, 'app/Cargo.toml')
  const desktopManifest = read(root, 'app/desktop/src-tauri/Cargo.toml')
  const tauri = JSON.parse(read(root, 'app/desktop/src-tauri/tauri.conf.json'))
  const uiPackage = JSON.parse(read(root, 'ui/package.json'))
  const versioned = [
    ['app/Cargo.toml workspace.package.version', appManifest.match(/\[workspace\.package\][\s\S]*?^version\s*=\s*"([^"]+)"/m)?.[1]],
    ['app/desktop/src-tauri/Cargo.toml package.version', desktopManifest.match(/\[package\][\s\S]*?^version\s*=\s*"([^"]+)"/m)?.[1]],
    ['app/desktop/src-tauri/tauri.conf.json version', tauri.version],
    ['ui/package.json version', uiPackage.version],
  ]
  for (const [path, actual] of versioned) {
    if (actual !== truth.version) truthError(`${path} is ${JSON.stringify(actual)}; expected ${truth.version}`)
  }

  const [lockVersion, rootLockVersion] = packageLockVersion(read(root, 'ui/package-lock.json'))
  for (const [path, actual] of [
    ['ui/package-lock.json version', lockVersion],
    ['ui/package-lock.json packages[""] version', rootLockVersion],
  ]) {
    if (actual !== truth.version) truthError(`${path} is ${JSON.stringify(actual)}; expected ${truth.version}`)
  }
  const appLock = read(root, 'app/Cargo.lock')
  for (const name of workspacePackageNames(root, appManifest)) {
    const actual = cargoPackageVersion(appLock, name)
    if (actual !== truth.version) truthError(`app/Cargo.lock ${name} version is ${actual}; expected ${truth.version}`)
  }
  const desktopLockVersion = cargoPackageVersion(read(root, 'app/desktop/src-tauri/Cargo.lock'), 'shellx-cut')
  if (desktopLockVersion !== truth.version) truthError(`app/desktop/src-tauri/Cargo.lock shellx-cut version is ${desktopLockVersion}; expected ${truth.version}`)

  const marker = renderReleaseTruthMarker(truth)
  for (const path of MARKER_PATHS) {
    if (!read(root, path).includes(marker)) truthError(`${path} is missing exact release truth marker ${marker}`)
  }

  const readme = read(root, 'README.md')
  requireMatch(readme, new RegExp(`STATUS — v${truth.version.replaceAll('.', '\\.')} ${truth.status}`), 'README.md', 'must state the current candidate/published truth')
  if (truth.status === 'candidate' && new RegExp(`STATUS — ?v?${truth.version.replaceAll('.', '\\.')} release`).test(readme)) {
    truthError(`README.md must not describe candidate ${truth.version} as a published release`)
  }
  const features = read(root, 'docs/public/FEATURES.md')
  requireMatch(features, new RegExp(`## v${truth.version.replaceAll('.', '\\.')} ${truth.status}`), 'docs/public/FEATURES.md', 'must name the current source status')

  for (const path of MARKER_PATHS) {
    const content = read(root, path)
    if (withReleaseTruthDocs(path, content, truth) !== content) {
      truthError(`${path} release label disagrees with schema/verbs/base.json (run node scripts/generate-requirements-docs.mjs)`)
    }
  }
  for (const path of ['docs/public/FEATURES.md', 'docs/public/DEBUG_API.md', 'skill/shellx-cut/SKILL.md', 'skill/shellx-cut/reference.md']) {
    if (MUTABLE_LATEST_RE.test(read(root, path))) {
      truthError(`${path} must not carry a mutable latest-published-release claim`)
    }
  }
  const manual = read(root, 'docs/public/site/manual/cut/index.html')
  requireMatch(manual, new RegExp(`data-app-version="${truth.version}"`), 'docs/public/site/manual/cut/index.html', 'must bind data-app-version to the candidate version')
  requireMatch(manual, new RegExp(`data-release-status="${truth.status}"`), 'docs/public/site/manual/cut/index.html', 'must expose the source status')
  requireMatch(manual, new RegExp(`data-published-version="${truth.published_version}"`), 'docs/public/site/manual/cut/index.html', 'must expose the latest published version')
  const manualContent = JSON.parse(read(root, 'ui/src/manual/content.generated.json'))
  if (manualContent.appVersion !== truth.version) truthError(`ui/src/manual/content.generated.json appVersion is ${JSON.stringify(manualContent.appVersion)}; expected ${truth.version}`)

  return { version: truth.version, status: truth.status, publishedVersion: truth.published_version }
}
