/** Path-free server identity for the project currently open in Cut. */
export interface ProjectIdentity {
  schema: 'shellx-cut/project-identity/1'
  origin_path_sha256: string
  project_name: string
}

export function isProjectIdentity(value: unknown): value is ProjectIdentity {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return false
  const identity = value as Record<string, unknown>
  return identity.schema === 'shellx-cut/project-identity/1'
    && /^sha256:[a-f0-9]{64}$/.test(String(identity.origin_path_sha256 ?? ''))
    && typeof identity.project_name === 'string'
    && identity.project_name.length > 0
}

/** What identifies the open project for the engine (the hash of its origin path), for keys and ownership checks. The name is only a label:
 *  two different projects can share one. A project the engine sent without an identity falls back to its name; none open gives null. */
export function projectIdentityKey(project: { name: string; project_identity?: { origin_path_sha256?: string } | null } | null | undefined): string | null {
  if (!project) return null
  return project.project_identity?.origin_path_sha256 || `name:${project.name}`
}

/** An open project with an unproved origin cannot safely inherit another
 * project's editor state. Current engines send this digest on every pull. */
export function projectOriginChanged(
  current: { project_identity?: { origin_path_sha256?: string } | null } | null,
  incoming: { project_identity?: { origin_path_sha256?: string } | null },
): boolean {
  if (!current) return false
  const before = current.project_identity?.origin_path_sha256
  const after = incoming.project_identity?.origin_path_sha256
  return !before || !after || before !== after
}
