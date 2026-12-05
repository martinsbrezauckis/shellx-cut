import type { Project } from '../lib/client'
import type { MediaCheckRow } from '../lib/offlineMedia'

export type HealthSnapshot = { project: Project | null; rows: MediaCheckRow[] }
export type ChangedApproval = { project: Project; assetId: string; path: string; hash: string }

export function changedApprovalStillCurrent(approval: ChangedApproval | null, project: Project | null): boolean {
  if (!approval || !project || !sameRevision(approval.project, project)) return false
  const asset = project.assets[approval.assetId]
  return !!asset && asset.path === approval.path && asset.hash === approval.hash
}

/** A successful relink may advance its own revision/hash before the HTTP reply reaches the UI. */
export function relinkReplyBelongsToCurrentProject(origin: Project, current: Project | null, requestScope: string, activeScope: string): boolean {
  return requestScope === activeScope && sameProject(origin, current)
}

export function sameProject(left: Project | null, right: Project | null): boolean {
  if (left === right) return true
  const a = left?.project_identity, b = right?.project_identity
  return !!a && !!b && a.schema === 'shellx-cut/project-identity/1' && b.schema === a.schema
    && a.origin_path_sha256 === b.origin_path_sha256 && a.project_name === b.project_name
}

export function sameRevision(left: Project | null, right: Project | null): boolean {
  return sameProject(left, right) && left?.project_revision === right?.project_revision
}

export function rowsForProject(snapshot: HealthSnapshot, project: Project | null): MediaCheckRow[] {
  return sameProject(snapshot.project, project) ? snapshot.rows.filter(row => !!project?.assets[row.asset]) : []
}

export function hasCompleteHealth(snapshot: HealthSnapshot, project: Project | null): boolean {
  if (!project) return true
  if (!sameProject(snapshot.project, project)) return false
  const ids = new Set(snapshot.rows.map(row => row.asset))
  return Object.keys(project.assets).every(id => ids.has(id))
}

export function relinkedSnapshot(snapshot: HealthSnapshot, project: Project, assetId: string): HealthSnapshot {
  if (!sameProject(snapshot.project, project)) return snapshot
  return { ...snapshot, rows: snapshot.rows.map(row => row.asset === assetId ? { ...row, exists: true, readable: true, changed: false, unverified: false, cause: undefined, suggested_action: undefined } : row) }
}

export class HealthRequests {
  private sequence = 0
  invalidate(): void { this.sequence++ }
  async check(project: Project, current: () => Project | null, call: () => Promise<MediaCheckRow[] | null>): Promise<{ current: boolean; snapshot: HealthSnapshot | null }> {
    const request = ++this.sequence
    const rows = await call()
    const isCurrent = request === this.sequence && sameRevision(project, current())
    return { current: isCurrent, snapshot: isCurrent && rows ? { project, rows } : null }
  }
}
