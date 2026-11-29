import type { ReactNode } from 'react'
import { AvailabilityGroup } from '../../lib/availability'
import { runUserVerb } from '../../lib/userActionFeedback'
import { PropertyRowCommitAllowed } from '../../components/inspector/PropertyRow'
import './track-lock-gate.css'

export interface TrackLockGateProps {
  /** The selected clip's track is locked. */
  locked: boolean
  /** The locked track (the step unlocks THIS one). */
  trackId: string | undefined
  commitAllowed?: () => boolean
  children: ReactNode
}

/**
 * One condition blocks every EDIT of the selected clip: its track is locked. The gate draws the rule's
 * one line ("Unlock the track to change this clip.") with its step [Unlock track] and every shared control
 * below it greys in place with that reason (a `useControl` inside the group answers with the group's).
 * Reading stays possible: section headers open, and a control that does not use the group's answer
 * (Score, the drawer launchers) keeps working. No native `disabled`: a greyed control stays focusable
 * and explains itself.
 */
/** The step of the track-locked line: unlock THIS track (the gate's line and a control's own reason line share it). */
export function unlockTrack(trackId: string | undefined): void {
  if (!trackId) return
  void runUserVerb('edit.track_lock', { track: trackId, on: false, rationale: 'inspector: unlock track' }, 'The track could not be unlocked. Try again.')
}

export default function TrackLockGate({ locked, trackId, commitAllowed, children }: TrackLockGateProps) {
  const unlock = () => unlockTrack(trackId)
  return (
    <PropertyRowCommitAllowed.Provider value={commitAllowed ?? null}>
      <AvailabilityGroup id="inspector-track-locked" conditions={{ 'track.locked': locked }} blocked="grey" onNext={unlock}>
        <div className="insp__edit-gate" data-cut-inspector-edit-gate>
          {children}
        </div>
      </AvailabilityGroup>
    </PropertyRowCommitAllowed.Provider>
  )
}
