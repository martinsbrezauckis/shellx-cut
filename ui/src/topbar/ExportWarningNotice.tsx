import { Notice } from '../ds/feedback/index'

export interface ExportWarningNoticeState {
  filename: string | null
  warnings: ReadonlyArray<{ code: string; message: string }>
}

/** A saved interchange file can be usable while still omitting edit state. The shared Notice, warning tone, with a dismiss. */
export default function ExportWarningNotice({ filename, warnings, onDismiss }: ExportWarningNoticeState & { onDismiss: () => void }) {
  return (
    <Notice
      tone="warning"
      form="panel"
      className="tb-export-warnings"
      data-cut-export-warnings
      live="polite"
      title="Exported with warnings"
      onDismiss={onDismiss}
      dismissProps={{ 'data-cut-export-warnings-dismiss': '' }}
    >
      {filename && <span className="tb-export-warnings__file" data-cut-export-warning-file>Saved {filename}</span>}
      <ul>
        {warnings.map((warning, index) => (
          <li key={`${warning.code}-${index}`} data-cut-export-warning>
            {warning.message}
          </li>
        ))}
      </ul>
    </Notice>
  )
}
