import { Button } from '../../ds/controls'
import { useControl, type ControlAnswer } from '../../lib/availability'

interface TimelineSaveActionsProps {
  /** Answer of the `save-range` control (greyed when nothing is selected). */
  availability: ControlAnswer
  savingRange: boolean
  saveNote: string | null
  onSaveRange: () => void
}

/** Fixed save action; GIF follows the fixed controls in the toolbar's changing tail.
 * A save that is running shows as the button's own busy state (spinner in its place). */
/** Save to Assets: greyed while no media clip is selected. */
export function useSaveRangeAnswer(noMedia: boolean): ControlAnswer {
  return useControl('save-range', { 'selection.no-clip': noMedia })
}

export default function TimelineSaveActions({ availability, savingRange, saveNote, onSaveRange }: TimelineSaveActionsProps) {
  return (
    <>
      <Button
        variant="quiet"
        size="sm"
        data-cut-action="save-range"
        tooltip="Render the selected timeline span as a reusable asset"
        availability={availability}
        busy={savingRange}
        onClick={() => void onSaveRange()}
      >
        {savingRange ? 'Saving…' : 'Save to Assets'}
      </Button>
      {saveNote && <span className="tl-save-note" data-cut-save-note>{saveNote}</span>}
    </>
  )
}

export function TimelineGifAction({ availability, savingGif, onSaveGif }: {
  'data-cut-action'?: 'save-gif'
  availability: ControlAnswer
  savingGif: boolean
  onSaveGif: () => void
}) {
  return <Button
    variant="quiet"
    size="sm"
    data-cut-action="save-gif"
    tooltip="Export the selected video clips as a looping GIF, up to 30 seconds"
    availability={availability}
    busy={savingGif}
    onClick={() => void onSaveGif()}
  >
    {savingGif ? 'GIF…' : 'GIF'}
  </Button>
}
