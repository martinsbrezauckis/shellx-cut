#!/usr/bin/env node
import { readFileSync, writeFileSync } from 'node:fs'
const check = process.argv.includes('--check')
function update(path, transform) {
  const before = readFileSync(path, 'utf8')
  const after = transform(before)
  if (before === after) return
  if (check) throw new Error(`${path} is stale; run node scripts/generate-update-contract.mjs`)
  writeFileSync(path, after)
}
update('skill/shellx-cut/reference.md', (text) => {
  text = text.replace(/^\| `ui\.state` \|.*$/m, (line) => line.includes('update?:') ? line : line.replace('state_revision, ', 'state_revision, update?:{offered_version,checking}, '))
  const row = '| `ui.update` | `{operation}` | Returns `applied`, `changed`, `verb`, `request_id`, `window:"desktop"`, `requested`, `state`, and `update` with `current`, `checked`, `checked_at`, `next_check_after`, `checking`, `offered_version`, `check_on_launch`, `sentence`, and `install` (on a Linux deb or rpm install it asks the person to open the release page and install the new package with the package manager; the app never installs it). `read` only reads status. `check` asks the update server and is rate-limited to one completed agent check per 60 seconds; it never downloads or installs. `next_check_after` is a Unix time in milliseconds, or null. Follow `install` for the current About options. It only suggests Install & restart for an available in-app update and points builds without an updater to the release page. Only the person can install or change Settings > Storage & privacy > Check for app updates automatically. If no desktop window is registered, wait a moment and call again. Refusals give `cause` and `suggested_action`. |'
  return /^\| `ui\.update` \|.*$/m.test(text) ? text.replace(/^\| `ui\.update` \|.*$/m, row) : text.replace(/(^\| `ui\.keymap` \|.*$)/m, `$1\n${row}`)
})
update('ui/src/lib/client.ts', (text) => {
  const line = "  'ui.update': { operation: 'read' | 'check' }"
  return /^  'ui\.update':.*$/m.test(text) ? text.replace(/^  'ui\.update':.*$/m, line) : text.replace(/(^  'ui\.keymap':.*$)/m, `$1\n${line}`)
})
update('skill/shellx-cut/SKILL.md', (text) => {
  const line = '- `ui.update` reads update status or asks the update server for the latest release. Follow `update.install` for the options currently available in About. Checks are rate-limited and never download or install updates. Only the person can install or change update settings.\n'
  return /^- `ui\.update`.*$/m.test(text) ? text.replace(/^- `ui\.update`.*$/m, line.trimEnd()) : text.replace(/(^- `ui\.keymap`.*\n)/m, `$1${line}`)
})
console.log(`PASS update contract ${check ? 'is current' : 'generated'}`)
