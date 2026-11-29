// The facts the page passes to the settings pages of the right rail, in one place.
// The lock itself is `RecordLock` of `recordLock.ts`: one lock for the whole page.

/** What the capture check knows about cameras: it is still running, it answered, or it failed. */
export type CameraRead = 'checking' | 'read' | 'failed'
