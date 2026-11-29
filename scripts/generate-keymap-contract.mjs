#!/usr/bin/env node
// Project the keyboard shortcut verb into the agent reference and typed client.
import { readFileSync, writeFileSync } from 'node:fs'
const check = process.argv.slice(2).join(' ') === '--check'
const schema = JSON.parse(readFileSync('schema/verbs.json', 'utf8'))
if (!schema.verbs.some((entry) => entry.name === 'ui.keymap')) throw new Error('ui.keymap is missing')
function update(path, transform) {
  const before = readFileSync(path, 'utf8')
  const after = transform(before)
  if (before === after) return
  if (check) throw new Error(`${path} is stale; run node scripts/generate-keymap-contract.mjs`)
  writeFileSync(path, after)
}
update('skill/shellx-cut/reference.md', (text) => {
  text = text.replace(/^\| `ui\.state` \|.*$/m, (line) => line.includes('keymap?:') ? line : line.replace('state_revision, theme?', 'state_revision, keymap?:{active_profile,changed_count}, theme?'))
  const row = '| `ui.keymap` | `{operation, action?, binding?, profile?, preset?}` | Returns `applied`, `changed`, `verb`, `request_id`, `window:"desktop"|"browser"`, `requested`, `state`, and `keymap` for read/export. Read gives `actions` with `id`, `label`, `group`, `binding`, `default_binding`, `changed`, `overridden`, `editable`, `conflict`; `active_profile` is null and `presets` have `id`, `label`, `description`. Export returns `profile` JSON; import accepts JSON text. Operations: read, bind, clear, reset, reset_all, export, import, preset. Clear leaves an action unassigned; reset restores the default. Refusals include `cause` and `suggested_action`; rejected entries are listed in `keymap.issues`. |'
  return /^\| `ui\.keymap` \|.*$/m.test(text) ? text.replace(/^\| `ui\.keymap` \|.*$/m, row) : text.replace(/(^\| `ui\.theme` \|.*$)/m, `$1\n${row}`)
})
update('ui/src/lib/client.ts', (text) => {
  const line = "  'ui.keymap': { operation: 'read' | 'bind' | 'clear' | 'reset' | 'reset_all' | 'export' | 'import' | 'preset'; action?: string; binding?: string; profile?: string; preset?: string }"
  return /^  'ui\.keymap':.*$/m.test(text) ? text.replace(/^  'ui\.keymap':.*$/m, line) : text.replace(/(^  'ui\.theme':.*$)/m, `$1\n${line}`)
})
update('skill/shellx-cut/SKILL.md', (text) => {
  const line = '- `ui.keymap` reads and changes shortcuts in the selected window, applies presets, and transfers profile JSON without file paths. Its reply has `window`.\n'
  return /^- `ui\.keymap`.*$/m.test(text) ? text.replace(/^- `ui\.keymap`.*$/m, line.trimEnd()) : text.replace('- `ui.highlight {selector|clip|panel|clear:true}`', `${line}- \`ui.highlight {selector|clip|panel|clear:true}\``)
})
console.log(`PASS shortcut contract ${check ? 'is current' : 'generated'}`)
