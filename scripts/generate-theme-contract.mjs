#!/usr/bin/env node
// Project the appearance contract into the maintained reference and typed client.
import { readFileSync, writeFileSync } from 'node:fs'
const check = process.argv.slice(2).join(' ') === '--check'
const schema = JSON.parse(readFileSync('schema/verbs.json', 'utf8'))
const verb = schema.verbs.find((entry) => entry.name === 'ui.theme')
if (!verb) throw new Error('ui.theme is missing from the registry')
const values = verb.args.properties.theme.enum
const type = values.map((value) => `'${value}'`).join(' | ')
const row = `| \`ui.theme\` | \`{theme: "${values.join('"|"')}"}\` | Returns \`window:"desktop"|"browser"\` after applying the appearance. Returns \`changed:false\` when already active. Read \`ui.state.theme\` and \`ui.state.state_window\`; the choice is remembered when storage is available. |`
function update(path, transform) {
  const before = readFileSync(path, 'utf8')
  const after = transform(before)
  if (before === after) return
  if (check) throw new Error(`${path} is stale; run node scripts/generate-theme-contract.mjs`)
  writeFileSync(path, after)
}
update('skill/shellx-cut/reference.md', (text) => {
  text = text.replace(/Current contract: \*\*\d+ verbs across \d+ domains\*\*/, `Current contract: **${schema.verbs.length} verbs across ${new Set(schema.verbs.map((v) => v.domain)).size} domains**`)
  text = text.replace(/\| `ui\.state` \|[^\n]*/, (line) => {
    let updated = line.includes('theme?:') ? line : line.replace('state_revision, active_workspace', "state_revision, theme?:'dark'\\|'light', active_workspace")
    if (!updated.includes('state_window')) updated = updated.replace('desktop_connected, ', "desktop_connected, state_window:'desktop'\\|'browser', ")
    else updated = updated.replace(/state_window(?:\s*:\s*'desktop'\\\|'browser')?, /, "state_window:'desktop'\\|'browser', ")
    if (!updated.includes('state_message?')) updated = updated.replace('state_revision, ', 'state_message?, cause?, suggested_action?, state_revision, ')
    if (!updated.includes('cause?')) updated = updated.replace('state_message?, ', 'state_message?, cause?, suggested_action?, ')
    if (!updated.includes('window_covered?:')) updated = updated.replace('window_visible?:boolean, ', 'window_visible?:boolean, window_covered?:boolean, ')
    if (!updated.includes('`window_covered` distinguishes')) updated = updated.replace('`right.body_status`', '`window_covered` distinguishes a fully covered desktop window from a minimized or hidden one when reported. `right.body_status`')
    return updated
  })
  if (/^\| `ui\.theme` \|.*$/m.test(text)) return text.replace(/^\| `ui\.theme` \|.*$/m, row)
  return text.replace(/(^\| `ui\.preview` \|.*$)/m, `$1\n${row}`)
})
update('ui/src/lib/client.ts', (text) => {
  const line = `  'ui.theme': { theme: ${type} }`
  return /^  'ui\.theme':.*$/m.test(text) ? text.replace(/^  'ui\.theme':.*$/m, line) : text.replace(/(^  'ui\.preview':.*$)/m, `$1\n${line}`)
})
update('skill/shellx-cut/SKILL.md', (text) => {
  text = text.replace(/\b\d+(?= verbs across)|(?<=full )\d+(?=-verb table)|(?<=all )\d+(?= tools)|(?<=Verb API \()\d+(?= verbs)/g, String(schema.verbs.length))
  const line = '- `ui.theme {theme:"dark"|"light"}` applies the selected window\'s appearance. Its reply has `window`; read `ui.state.theme` and `ui.state.state_window`. A current choice succeeds with `changed:false`.'
  return /^- `ui\.theme.*$/m.test(text) ? text.replace(/^- `ui\.theme.*$/m, line) : text.replace('- `ui.highlight {selector|clip|panel|clear:true}`', `${line}\n- \`ui.highlight {selector|clip|panel|clear:true}\``)
})
update('docs/public/DEBUG_API.md', (text) => {
  const line = 'The optional `theme` field is `dark` or `light` on current clients. `state_window` says which window supplied the ordinary state fields; `state_message`, `cause`, and `suggested_action` explain when the selected window has not shared state yet and what to do. `ui.theme {theme}` sets the selected window\'s appearance and returns `window`; an already-current choice succeeds with `changed:false`.\n\n'
  return /The optional `theme` field is `dark` or `light` on current clients\.[^\n]*\n\n/.test(text) ? text.replace(/The optional `theme` field is `dark` or `light` on current clients\.[^\n]*\n\n/, line) : text.replace('More fields say what the person faces outside the panels:', `${line}More fields say what the person faces outside the panels:`)
})
update('README.md', (text) => text.replace(/\b\d+(?= verbs across)|(?<=full )\d+(?=-verb table)|(?<=all )\d+(?= tools)|(?<=Verb API \()\d+(?= verbs)/g, String(schema.verbs.length)))
console.log(`PASS appearance contract ${check ? 'is current' : 'generated'}`)
