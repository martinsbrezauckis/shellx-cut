import { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode } from 'react'
import { checkForUpdatesNow, getShellUpdateState, installUpdateNow as requestInstall, isTauri, onShellUpdateState } from '../lib/tauri'
import type { ShellUpdateState } from '../lib/updateState'

const UpdateStateContext = createContext<{
  snapshot: ShellUpdateState | null
  refresh: () => void
  checkNow: () => Promise<boolean>
  installUpdateNow: typeof requestInstall
  requestingInstall: boolean
}>({ snapshot: null, refresh: () => {}, checkNow: async () => false, installUpdateNow: async () => null, requestingInstall: false })

export function useUpdateState() {
  return useContext(UpdateStateContext)
}

export function UpdateStateProvider({ children }: { children: ReactNode }) {
  const [snapshot, setSnapshot] = useState<ShellUpdateState | null>(null)
  const revision = useRef(0)
  const installPending = useRef(false)
  const [requestingInstall, setRequestingInstall] = useState(false)

  // Keep the duplicate-click guard until the command returns. Only cover
  // the gap to the first broadcast with local busy feedback. The command
  // can still be waiting for Retry when the shell has stopped installing.
  const installUpdateNow = useCallback(async () => {
    if (installPending.current) return null
    installPending.current = true
    setRequestingInstall(true)
    try {
      return await requestInstall()
    } finally {
      installPending.current = false
      setRequestingInstall(false)
    }
  }, [])

  const acceptReply = useCallback(async (read: () => Promise<ShellUpdateState | null>) => {
    const started = ++revision.current
    const reply = await read()
    // A broadcast, a newer request, or disconnect wins over a pending reply.
    if (reply && started === revision.current) setSnapshot(reply)
    return reply !== null
  }, [])

  const refresh = useCallback(() => { void acceptReply(getShellUpdateState) }, [acceptReply])
  const checkNow = useCallback(() => acceptReply(checkForUpdatesNow), [acceptReply])

  useEffect(() => {
    let stop: (() => void) | undefined
    const connect = () => {
      stop?.()
      ++revision.current
      if (!isTauri()) {
        setSnapshot(null)
        return
      }
      stop = onShellUpdateState((next) => {
        ++revision.current
        setRequestingInstall(false)
        setSnapshot(next)
      }, refresh)
    }
    connect()
    // Private fixtures replace the bridge while the editor is mounted.
    document.addEventListener('cut:refresh-update-state', connect)
    return () => {
      ++revision.current
      stop?.()
      document.removeEventListener('cut:refresh-update-state', connect)
    }
  }, [refresh])

  return <UpdateStateContext.Provider value={{ snapshot, refresh, checkNow, installUpdateNow, requestingInstall }}>{children}</UpdateStateContext.Provider>
}
