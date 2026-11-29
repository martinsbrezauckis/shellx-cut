import type { DoctorReport } from '../../lib/doctor'
import type { GreyConditions } from '../../lib/availability'

// The conditions of the video tools of the Inspector, as pure functions of the
// doctor report and the clip. A condition is `true` only when it DEFINITELY
// holds; an unknown fact keeps the control usable (GREYING.md P6). The first
// true entry (in written order) decides which sentence a person reads.

/** Stabilize: what blocks it. Removing a stabilization is never blocked here. */
export function stabilizeConditions(
  doctor: DoctorReport | null,
  clip: { speed_ramp?: unknown },
): GreyConditions {
  const ffmpeg = doctor?.cards.find((card) => card.id === 'ffmpeg')
  return {
    'tools.video-checking': !doctor,
    'tools.video-unverified': !!doctor && (!ffmpeg || ffmpeg.status === 'unknown'),
    'tools.video-missing': ffmpeg?.status === 'missing',
    'inspector.stabilize-unsupported': !!ffmpeg && ffmpeg.status !== 'missing' && ffmpeg.status !== 'unknown' && ffmpeg.details.can_stabilize !== true,
    'clip.speed-ramp': !!clip.speed_ramp,
  }
}

/** Blur faces needs the captions tool (its computer-vision part). Unknown keeps it usable. */
export function blurFacesConditions(doctor: DoctorReport | null): GreyConditions {
  const perception = doctor?.cards.find((card) => card.id === 'perception')
  return { 'captions.not-installed': perception?.status === 'missing' }
}

/** "No face was found" is an ok answer of the engine with `found: 0`. */
export function noFaceFound(result: unknown): boolean {
  return typeof result === 'object' && result !== null && (result as { found?: unknown }).found === 0
}
