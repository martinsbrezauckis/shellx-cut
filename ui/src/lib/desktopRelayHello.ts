/** Build the private announcement without exposing the identity on browser pages. */
export async function desktopRelayHello(
  read: () => Promise<string | null>,
  onLateIdentity: (identity: string) => void = () => {},
): Promise<{ type: 'ui_hello'; desktop_identity?: string }> {
  let timer: ReturnType<typeof setTimeout> | undefined
  let timedOut = false
  let lookup: Promise<string | null>
  try { lookup = read().catch(() => null) } catch { lookup = Promise.resolve(null) }
  void lookup.then(identity => { if (timedOut && identity) onLateIdentity(identity) })
  const identity = await Promise.race([
    lookup,
    new Promise<null>(resolve => { timer = setTimeout(() => { timedOut = true; resolve(null) }, 500) }),
  ])
  if (timer !== undefined) clearTimeout(timer)
  return identity ? { type: 'ui_hello', desktop_identity: identity } : { type: 'ui_hello' }
}
