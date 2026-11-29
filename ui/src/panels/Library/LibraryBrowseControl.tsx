import { Icon } from '../../icons'
import { Availability } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { LIBRARY_WORDS, WORK_WORDS } from './model'

export interface LibraryBrowseControlProps {
  /** Adding files runs now (this control's own work). */
  adding: boolean
  onBrowse: () => void
  /** The browser build says it once, in the empty state; with items the add bar carries the note. */
  showDesktopNote: boolean
  /** The page's one starting action is this button (the Library has items); in the empty Library the empty state holds it. */
  starting: boolean
}

/** Desktop-only native file chooser for adding Library items. Another running operation is refused after the click by the handler. */
export default function LibraryBrowseControl({ adding, onBrowse, showDesktopNote, starting }: LibraryBrowseControlProps) {
  return (
    <Availability
      rule="shell.desktop"
      replacement={showDesktopNote ? (
        <span className="lb-desktop-note" data-cut-library-desktop-note>
          {LIBRARY_WORDS.emptyBrowser}
        </span>
      ) : null}
    >
      <Button
        variant={starting ? 'cut' : 'secondary'}
        className="lb-browse"
        data-cut-library-browse
        data-cut-library-addbtn
        data-cut-action="library-browse"
        busy={adding}
        icon={<Icon name="import" size={14} />}
        onClick={onBrowse}
      >
        {adding ? WORK_WORDS['add-files'] : LIBRARY_WORDS.addFiles}
      </Button>
    </Availability>
  )
}
