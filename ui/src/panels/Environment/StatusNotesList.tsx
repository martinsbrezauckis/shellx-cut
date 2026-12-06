import { Button } from '../../ds/controls'
import { List, Row } from '../../ds/containers'
import { toast } from '../../ds/feedback'
import { noteDismissFailureToast, useStatusNotes } from '../../topbar/useTopbarJobs'

/** Every current status note (shown and overflowed in the status bar, including
 * interrupted work), newest first, from the same store as the status bar. */
export default function StatusNotesList() {
  const { notes, dismiss } = useStatusNotes()
  if (notes.length === 0) return null

  return (
    <section
      className="settings-job-retry settings-status-notes"
      aria-labelledby="settings-status-notes-title"
      data-cut-health-status-notes
    >
      <div className="settings-job-retry-head">
        <div>
          <h4 id="settings-status-notes-title">Status notes</h4>
          <p>Every current note from the status bar, newest first.</p>
        </div>
      </div>
      <List label="Status notes" selection="none" className="settings-job-retry-list">
        {notes.map((note) => (
          <Row
            key={note.job_id}
            as="li"
            role="group"
            rowKey={note.job_id}
            aria-label={note.title}
            className="settings-job-retry-item settings-status-note-item"
            data-cut-health-status-note={note.job_id}
            data-cut-health-status-note-kind={note.kind}
            primary={<span className="settings-status-note-title" data-cut-health-status-note-title>{note.title}</span>}
            actions={(
              <Button
                size="sm"
                data-cut-health-status-note-dismiss={note.job_id}
                aria-label={`Dismiss: ${note.title.toLowerCase()}`}
                onClick={() => {
                  void Promise.resolve(dismiss(note.job_id)).then((result) => {
                    if (result && !result.ok) toast.show(noteDismissFailureToast(note.job_id, result.kind))
                  })
                }}
              >
                Dismiss
              </Button>
            )}
          >
            <p className="settings-status-note-text" data-cut-health-status-note-text>{note.text}</p>
          </Row>
        ))}
      </List>
    </section>
  )
}
