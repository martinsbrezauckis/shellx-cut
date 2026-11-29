import { createContext, useContext } from 'react'

/** The session this editor tree rendered and App's synchronous current session. */
export interface ProjectSessionFence {
  rendered: number
  current: () => number
}

export const ProjectSessionFenceContext = createContext<ProjectSessionFence | null>(null)

export function useProjectSessionFence() {
  return useContext(ProjectSessionFenceContext)
}
