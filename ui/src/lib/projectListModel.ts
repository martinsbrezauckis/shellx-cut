/** One project in the recent-projects index (project.list). `missing` = the
 *  .cutproj vanished on disk (greyed out, not auto-removed). */
export interface ProjectEntry {
  id: string
  name: string
  path: string
  created_ms: number
  last_opened_ms: number
  thumb?: string
  duration_ms?: number
  clip_count?: number
  missing?: boolean
}
