import { UI_RELAY_ARGUMENT_KEYS } from '../lib/events'
import { KEY_ACTIONS, conflictsFor, getBinding, isRemapped, isSupportedBinding, resetKeymap, setBinding } from '../lib/keymap'
import { applyKeymapPreset, importKeymapProfile, KEYMAP_PRESETS, serializeKeymapProfile } from '../lib/keymapProfile'
import { buildShortcutSettingsRows, shortcutGroupLabel } from '../panels/Environment/keymapSettingsModel'

type RefusalCode = 'invalid_args' | 'not_found' | 'conflict'
type Result = { ok: boolean; changed?: boolean; data?: unknown; message?: string; suggested_action?: string; code?: RefusalCode }
const fail = (message: string, suggested_action: string, code: RefusalCode = 'invalid_args'): Result => ({ ok: false, message, suggested_action, code })
const snapshot = () => buildShortcutSettingsRows(getBinding, isRemapped).map((row) => {
  const defaultBinding = KEY_ACTIONS.find((action) => action.id === row.id)?.def ?? row.binding
  return { id: row.id, label: row.label, group: shortcutGroupLabel(row.group), binding: row.binding, default_binding: defaultBinding, changed: row.binding !== defaultBinding, overridden: row.changed, editable: row.editable, conflict: row.conflict }
})
const rowOf = (id: string) => snapshot().find((row) => row.id === id)
export function handleKeymapCommand(args: Record<string, unknown>): Result {
  const before = JSON.stringify(snapshot())
  const operation = args.operation
  const allowed: Record<string, string[]> = { read: [], bind: ['action', 'binding'], clear: ['action'], reset: ['action'], reset_all: [], export: [], import: ['profile'], preset: ['preset'] }
  if (typeof operation === 'string' && allowed[operation]) {
    const extra = Object.keys(args).filter((key) => !['operation', ...UI_RELAY_ARGUMENT_KEYS].includes(key) && !allowed[operation].includes(key))
    if (extra.length) return fail(`These fields are not used by ${operation}: ${extra.join(', ')}.`, 'Remove the listed fields and retry.')
  }
  if (operation === 'read') return { ok: true, changed: false, data: { actions: snapshot(), active_profile: null, presets: KEYMAP_PRESETS.map(({ id, label, description }) => ({ id, label, description })) } }
  if (operation === 'export') return { ok: true, changed: false, data: { profile: serializeKeymapProfile() } }
  if (operation === 'bind' || operation === 'clear' || operation === 'reset') {
    const action = KEY_ACTIONS.find((a) => a.id === args.action)
    if (!action) return fail('That shortcut action is unknown.', 'Read the shortcuts and choose an action id from the list.', 'not_found')
    if (operation === 'bind') {
      const binding = args.binding
      if (typeof binding !== 'string' || !isSupportedBinding(binding)) return fail('That shortcut is malformed or reserved.', 'Choose a supported single key or combination, such as Ctrl+Shift+K.')
      if (getBinding(action.id) === binding) return { ok: true, changed: false, data: { action: rowOf(action.id) } }
      const conflict = conflictsFor(binding, action.id)[0]
      if (conflict) return fail(`${binding} is already used by ${conflict.label} (${conflict.id}).`, 'def' in conflict ? `Choose another shortcut or change ${conflict.label} (${conflict.id}) first.` : 'That shortcut is fixed. Choose another combination.', 'conflict')
      if (!setBinding(action.id, binding)) return fail('The shortcut could not be saved.', 'Check that shortcut storage is available and retry.')
    } else if (operation === 'clear' && getBinding(action.id) === '') return { ok: true, changed: false, data: { action: rowOf(action.id) } }
    else if (!setBinding(action.id, operation === 'clear' ? '' : null)) return fail('The shortcut could not be saved.', 'Check that shortcut storage is available and retry.')
    // The row after the change travels back, so a reset that restores a default another action now uses is
    // visible to the caller as `conflict: true` (the person sees the same mark in Settings).
    return { ok: true, changed: before !== JSON.stringify(snapshot()), data: { action: rowOf(action.id) } }
  } else if (operation === 'reset_all') {
    if (!resetKeymap() || KEY_ACTIONS.some((a) => getBinding(a.id) !== a.def)) return fail('The shortcuts could not be saved.', 'Check that shortcut storage is available and retry.')
  } else if (operation === 'preset') {
    if (typeof args.preset !== 'string') return fail('A shortcut style is required.', 'Read the presets and choose one by id.')
    const result = applyKeymapPreset(args.preset)
    if (!result.ok) return fail(result.reason, 'Choose a listed shortcut style and check shortcut storage.')
  } else if (operation === 'import') {
    if (typeof args.profile !== 'string') return fail('A JSON shortcut profile is required.', 'Supply the profile JSON as a string.')
    if (new TextEncoder().encode(args.profile).byteLength > 65536) return fail('Shortcut profile is larger than 64 KiB.', 'Supply a profile of at most 64 KiB.')
    try {
      const parsed: unknown = JSON.parse(args.profile)
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
        const bindings = (parsed as { bindings?: unknown }).bindings
        if (bindings && typeof bindings === 'object' && !Array.isArray(bindings)) {
          const known = new Set(KEY_ACTIONS.map((a) => a.id))
          const issues = Object.entries(bindings).flatMap(([id, value]) => !known.has(id) ? [`${id}: unknown action`] : typeof value !== 'string' || (value !== '' && !isSupportedBinding(value)) ? [`${id}: malformed shortcut`] : [])
          if (issues.length) return { ...fail('The shortcut profile has unknown actions or malformed shortcuts.', 'Correct or remove every listed entry and retry.'), data: { issues } }
        }
      }
    } catch { /* The editor reports invalid JSON. */ }
    const result = importKeymapProfile(args.profile)
    if (!result.ok) return fail(result.reason, 'Correct the profile and retry; no shortcuts were changed.')
  } else return fail('That shortcut operation is unknown.', 'Choose read, bind, clear, reset, reset_all, export, import or preset.')
  return { ok: true, changed: before !== JSON.stringify(snapshot()) }
}
