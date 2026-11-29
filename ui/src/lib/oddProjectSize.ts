// lib/oddProjectSize.ts — an older project with an odd frame size (641x361).
//
// Video needs an even width and height, so the engine refuses every video
// export at an odd project size up front (code `odd_project_size`) instead of
// rounding during the export. The person is told when the project opens and
// again when an export is refused, each time with ONE action: change the
// project to the even size just below (`project.format`). Pure helpers here;
// the notice is components/OddProjectSizeNotice.tsx.

import { callVerb } from './client'

/** Fired by `callVerb` when any verb is refused with that code. */
export const ODD_PROJECT_SIZE_EVENT = 'cut:odd-project-size'

export interface OddSize {
  width: number
  height: number
  evenWidth: number
  evenHeight: number
}

/** The odd size and its even replacement, or null for an even (or unknown) size. */
export function oddProjectSize(settings: { width?: number; height?: number } | null | undefined): OddSize | null {
  const width = settings?.width
  const height = settings?.height
  if (!Number.isInteger(width) || !Number.isInteger(height) || !width || !height) return null
  if (width % 2 === 0 && height % 2 === 0) return null
  return { width, height, evenWidth: width - (width % 2), evenHeight: height - (height % 2) }
}

export function oddSizeMessage(size: OddSize): string {
  return `This project is ${size.width}x${size.height}, but video exports need an even width and height. Change it to ${size.evenWidth}x${size.evenHeight} before exporting.`
}

export function changeSizeLabel(size: { evenWidth: number; evenHeight: number }): string {
  return `Change project to ${size.evenWidth}x${size.evenHeight}`
}

/** Apply the one fix: the project's size becomes the even size (frame rate unchanged). */
export function changeProjectToEven(size: { evenWidth: number; evenHeight: number }) {
  return callVerb('project.format', {
    width: size.evenWidth,
    height: size.evenHeight,
    rationale: 'user: video exports need an even frame size',
  })
}
