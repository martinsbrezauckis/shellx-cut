import { Button } from '../../ds/controls'
import { EmptyState, Loading } from '../../ds/feedback'

interface TranscriptSetupCardProps {
  hint: string | null
  error: string | null
  busy: boolean
  message: string
  onInstall: () => void
  /** Windows: Microsoft's Visual C++ runtime must be installed first. */
  runtimeMissing?: boolean
  onOpenRuntime?: () => void
}

const DEFAULT_HINT = 'Install captions to make word-by-word transcripts. Editing and export work without them.'
const RUNTIME_TEXT = "Captions on Windows need Microsoft's Visual C++ runtime first. Windows asks for administrator permission to install it."

/** The Transcript's empty place when the captions tools are missing and media
 * exists: the missing ingredient offered as its first step (GREYING.md P7). */
export default function TranscriptSetupCard({
  hint,
  error,
  busy,
  message,
  onInstall,
  runtimeMissing = false,
  onOpenRuntime,
}: TranscriptSetupCardProps) {
  const needsRuntime = runtimeMissing && !busy && !!onOpenRuntime
  return (
    <div className="tx__setup" data-cut-perception-setup>
      <EmptyState
        variant="no-content"
        title="Captions are not installed"
        text={hint ?? DEFAULT_HINT}
        action={busy ? undefined : needsRuntime ? (
          <Button variant="cut" data-cut-action="open-vc-runtime" onClick={() => onOpenRuntime?.()}>
            Get Microsoft runtime
          </Button>
        ) : (
          <Button variant="cut" data-cut-action="setup-perception" onClick={() => onInstall()}>
            Install captions
          </Button>
        )}
      />
      {error && <p className="tx__setup-err" role="status" data-cut-perception-setup-err>{error}</p>}
      {runtimeMissing && !busy && (
        <p className="tx__setup-body" data-cut-perception-setup-needs="vc-runtime">{RUNTIME_TEXT}</p>
      )}
      {busy && (
        <Loading
          label={message || 'Installing captions tools. This can take a few minutes.'}
          data-cut-perception-setup-progress
        />
      )}
    </div>
  )
}
