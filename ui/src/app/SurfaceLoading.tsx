// app/SurfaceLoading.tsx — the one placeholder while a lazy surface (a panel, a drawer, the
// wizard) is being fetched. Role: fills the box its place gives it (`.app__loading`) and draws the
// shared Loading inside; `data-cut-loading` stays on the filling box, as the tests read it.
// Callers: App.tsx, AppRightRail.tsx, AppWorkspace.tsx, AppDrawerStack.tsx.

import { Loading } from '../ds/feedback'

export default function SurfaceLoading({ label = 'Loading' }: { label?: string }) {
  return (
    <div className="app__loading" data-cut-loading>
      <Loading label={label} />
    </div>
  )
}
