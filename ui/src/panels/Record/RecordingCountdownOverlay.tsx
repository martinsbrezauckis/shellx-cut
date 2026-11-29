import { Button } from '../../ds/controls'
import { Dialog } from '../../ds/overlays'
import { matchesFixedAction } from '../../lib/keymap'
import './recordingCountdown.css'

interface RecordingCountdownOverlayProps {
  remaining: number
  onCancel: () => void
  /** F9 shares Record's stamped transport path with native and document events. */
  onToggle: () => void
}

/**
 * This is setup only: no capture id, backend reservation, or elapsed recording
 * time exists while it is visible. The shared Dialog owns the layer, the focus
 * trap and Escape; F9 is a recorder transport action, not an editor shortcut,
 * so the countdown takes it as cancellation before a capture exists.
 */
export function RecordingCountdownOverlay({ remaining, onCancel, onToggle }: RecordingCountdownOverlayProps) {
  return (
    <Dialog
      size="sm"
      title="Get ready"
      description="Recording has not started yet."
      data-cut-rec-countdown-overlay
      className="rec-count"
      onClose={onCancel}
      closeProps={{ 'data-cut-action': 'record-countdown-close' }}
      onKeyDown={(event) => {
        if (matchesFixedAction(event.nativeEvent, 'recording.toggle')) {
          event.preventDefault()
          event.stopPropagation()
          onToggle()
        }
      }}
      footer={(
        <Button data-cut-action="record-countdown-cancel" onClick={onCancel}>Cancel (Esc)</Button>
      )}
    >
      <strong className="rec-count__number" data-cut-rec-countdown-remaining={remaining}>{remaining}</strong>
    </Dialog>
  )
}
