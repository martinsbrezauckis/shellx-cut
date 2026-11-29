// The facts behind the greyed "Keep HDR" choice, as conditions only (no words: the sentences are the rules
// `topbar.keep-hdr-format` and `topbar.keep-hdr-tools`). Mirrors keepHdrAvailability in hdrExport.ts, same order.

import type { Project } from '../lib/client'
import type { DoctorReport } from '../lib/doctor'
import { inspectTimelineHdr } from './hdrExport'
import type { FileFormat } from './model'

export interface KeepHdrConditions {
  /** The timeline holds an HDR clip: without one the whole Color row is not shown. */
  hasHdr: boolean
  /** The file format cannot keep HDR (only H.265 and AV1 can). */
  formatCannot: boolean
  /** The installed video tools cannot convert HDR or encode 10-bit for this format. */
  toolsCannot: boolean
}

export function keepHdrConditions(project: Project | null, format: FileFormat, doctor: DoctorReport | null): KeepHdrConditions {
  const hasHdr = inspectTimelineHdr(project).hasHdr
  const tools = doctor?.cards.find((card) => card.id === 'ffmpeg')?.details
  const formatCannot = hasHdr && format !== 'hevc' && format !== 'av1'
  const toolsCannot = hasHdr && !formatCannot && (
    tools?.zscale === false
    || (format === 'hevc' && tools?.can_export_hevc_10bit === false)
    || (format === 'av1' && tools?.can_export_av1_10bit === false)
  )
  return { hasHdr, formatCannot, toolsCannot }
}
