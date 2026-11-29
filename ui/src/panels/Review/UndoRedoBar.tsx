import { availabilitySentence, useControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { Icon } from '../../icons'
import type { OpRecord } from '../../lib/client'
import { editActionLabel, operationLabel } from './opGroupModel'
import { undoRedoConditions, type UndoRedoAvailability } from './useUndoRedoAvailability'

/** The Edit history Undo / Redo bar (model 1 of the greying contract (GREYING.md)).
 * Greyed only when the engine has said there is nothing to undo or redo; while
 * that is being read, or when the read failed, both stay usable (P6). */
export default function UndoRedoBar({ availability, tipVerb, tipOp, onUndo, onRedo }: {
  availability: UndoRedoAvailability
  /** The verb of the edit Undo would step back over, when Undo can run. */
  tipVerb: string | null
  /** The whole record, when known: it earns a plain name of its own (a recording). */
  tipOp?: OpRecord | null
  onUndo: () => void
  onRedo: () => void
}) {
  const conditions = undoRedoConditions(availability)
  const undo = useControl('undo', conditions.undo)
  const redo = useControl('redo', conditions.redo)
  return (
    <div className="rr__undo" data-cut-undo-bar data-cut-history-read={availability.read}>
      <Button
        size="sm"
        data-cut-action="undo"
        icon={<Icon name="undo" size={14} />}
        tooltip="Undo — step back one edit"
        shortcut="Ctrl+Z"
        availability={undo}
        onClick={onUndo}
      >
        Undo
      </Button>
      <Button
        size="sm"
        data-cut-action="redo"
        icon={<Icon name="redo" size={14} />}
        tooltip="Redo — step forward one edit"
        shortcut="Ctrl+Shift+Z / Ctrl+Y"
        availability={redo}
        onClick={onRedo}
      >
        Redo
      </Button>
      <span className="rr__undo-tip" data-cut-undo-tip data-cut-undo-tip-verb={tipVerb ?? undefined}>
        {tipVerb ? (
          <>
            Next undo: <span className="rr__undo-verb">{tipOp ? operationLabel(tipOp) : editActionLabel(tipVerb)}</span>
          </>
        ) : undo.state !== 'ready'
          // The same sentence as the button's reason (one condition, one sentence),
          // in the tip's own ink (DS reason ink), not the fainter rr__undo-empty.
          ? availabilitySentence(undo.rule)
          : null}
      </span>
    </div>
  )
}
