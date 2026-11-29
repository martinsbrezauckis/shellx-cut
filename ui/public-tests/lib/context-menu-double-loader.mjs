// Test-only module hook: the shared ContextMenu draws into a portal layer, which a server render skips, so a markup test
// would see no menu. This hook swaps ONLY the `./ContextMenu` import of `ds/overlays/index.ts` for an in-flow double
// (context-menu-double.tsx) that draws the same entries through the same MenuPanel and renderEntries. Product code is untouched.
export async function resolve(specifier, context, nextResolve) {
  if ((specifier === './ContextMenu' || specifier === './ContextMenu.tsx') && context.parentURL?.includes('/ds/overlays/index.ts')) {
    return nextResolve('./context-menu-double.tsx', { ...context, parentURL: new URL('./context-menu-double.tsx', import.meta.url).href })
  }
  return nextResolve(specifier, context)
}
