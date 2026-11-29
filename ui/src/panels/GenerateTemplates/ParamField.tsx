import type { GenerateParam } from '../../lib/client'
import { Switch } from '../../ds/controls'
import { ColorField, NumberField, TextField } from '../../ds/inputs'
import { colorValue, fieldLabel, isBlank } from './model'

export const COLOR_PRESETS = [
  { name: 'Gold', value: '#FFD24A' },
  { name: 'Blue', value: '#22AAFF' },
  { name: 'Mint', value: '#33CC99' },
  { name: 'Coral', value: '#FF6B6B' },
  { name: 'White', value: '#FFFFFF' },
  { name: 'Black', value: '#000000' },
] as const

/** One template parameter, by its type. Every control carries `data-cut-generate-param`
 *  (the field name) and `data-cut-generate-param-control` so a test or an agent finds it
 *  as before; a color also has its text part `data-cut-generate-param-text`.
 *  Choice lists are drawn by TemplatePanel until the shared list control is wired. */
export function ParamControl({ name, param, value, onParam }: {
  name: string
  param: GenerateParam
  value: unknown
  onParam: (name: string, value: unknown) => void
}) {
  const label = fieldLabel(name)
  const invalid = Boolean(param.required && isBlank(value)) || undefined
  if (param.type === 'boolean') {
    return (
      <Switch
        showState
        aria-label={label}
        data-cut-generate-param-control={name}
        data-cut-generate-param={name}
        checked={Boolean(value)}
        onChange={(e) => onParam(name, e.target.checked)}
      />
    )
  }
  if (param.type === 'color') {
    return (
      <ColorField
        value={colorValue(value)}
        presets={COLOR_PRESETS}
        swatchLabel={`Choose ${label} color`}
        swatchProps={{ 'data-cut-generate-param-control': name, 'data-cut-generate-param': name } as Record<string, string>}
        aria-label={`${label} color value`}
        data-cut-generate-param-text={name}
        invalid={invalid}
        onChange={(hex) => onParam(name, hex)}
      />
    )
  }
  if (param.type === 'integer' || param.type === 'number') {
    const given = typeof value === 'number' ? value : value === '' || value == null ? null : Number(value)
    return (
      <NumberField
        data-cut-generate-param-control={name}
        data-cut-generate-param={name}
        aria-label={label}
        value={given != null && Number.isFinite(given) ? given : null}
        min={param.minimum ?? undefined}
        max={param.maximum ?? undefined}
        step={param.step ?? (param.type === 'integer' ? 1 : undefined)}
        integer={param.type === 'integer'}
        errorText={param.type === 'integer' ? 'Enter a whole number.' : undefined}
        invalid={invalid}
        onPreview={(n) => onParam(name, n)}
        onCommit={(n) => onParam(name, n)}
      />
    )
  }
  return (
    <TextField
      data-cut-generate-param-control={name}
      data-cut-generate-param={name}
      aria-label={label}
      value={String(value ?? '')}
      invalid={invalid}
      onChange={(e) => onParam(name, e.target.value)}
    />
  )
}
