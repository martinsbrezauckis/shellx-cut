// The question before a restore or a run's undo: the shared Dialog, laid out like "Transcribe again" (Cancel, then the
// one primary button; Escape, the close button and the scrim all cancel). ONE implementation for every place that asks;
// the places differ only in their words (restoreConfirmModel.ts) and in their literal action ids, which the
// action audit needs in the source of each place (the thin wrappers in restoreQuestions.tsx; the dialog's own configuration is restoreDialogProps).
import type { ReactNode } from 'react'
import { Button } from '../../ds/controls'
import { Dialog } from '../../ds/overlays'
import { RESTORE_POINT_WORDS, type RestoreWords } from './restoreConfirmModel'

/** The one configuration of the question (alertdialog, small, title and body from the place's words, every way out cancels). */
export function restoreDialogProps({ open, words = RESTORE_POINT_WORDS, onCancel, footer }: { open: boolean; words?: RestoreWords; onCancel: () => void; footer: ReactNode }) {
  return { open, role: 'alertdialog' as const, size: 'sm' as const, title: words.title, description: words.body, onClose: onCancel, footer }
}

export interface RestoreAnswerProps { open: boolean; onCancel: () => void; onConfirm: () => void }

/** Review: "Restore this point". */
export default function RestorePointDialog({ open, onCancel, onConfirm }: RestoreAnswerProps) {
  return (
    <Dialog
      {...restoreDialogProps({
        open, onCancel,
        footer: (
          <>
            <Button data-cut-action="restore-point-cancel" onClick={onCancel}>{RESTORE_POINT_WORDS.cancel}</Button>
            <Button variant="primary" data-cut-action="restore-point-confirm" onClick={onConfirm}>{RESTORE_POINT_WORDS.confirm}</Button>
          </>
        ),
      })}
      closeProps={{ 'data-cut-action': 'restore-point-close' }}
    />
  )
}
