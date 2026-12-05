import { useEffect, useState } from 'react'
import { Button } from '../ds/controls'
import { Icon } from '../icons'
import { openUiSurface } from './uiSurfaceRegistry'

/** The editor may scroll below its working width; Chat must stay in the viewport. */
export function useNarrowRail() {
  const [narrow, setNarrow] = useState(() => window.innerWidth < 1100)
  useEffect(() => {
    const resize = () => setNarrow(window.innerWidth < 1100)
    window.addEventListener('resize', resize)
    return () => window.removeEventListener('resize', resize)
  }, [])
  return narrow
}

export default function NarrowChat({ open }: { open: boolean }) {
  return <Button
    className="app__narrow-chat"
    data-cut-open-chat
    aria-controls="cut-tools-rail"
    aria-expanded={open}
    icon={<Icon name="agent" size={16} />}
    onClick={() => openUiSurface('chat')}
  >Chat</Button>
}
