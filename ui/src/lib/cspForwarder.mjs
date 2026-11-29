// A small page-side guard protects the route; the engine owns deduplication.
export function installCspForwarder(target, send, now = () => Date.now()) {
  let start = now()
  let sent = 0
  target.addEventListener('securitypolicyviolation', event => {
    const time = now()
    if (time - start >= 1000 || time < start) { start = time; sent = 0 }
    if (sent >= 20) return
    sent++
    const field = value => String(value ?? '').slice(0, 256)
    send({
      violatedDirective: field(event.violatedDirective),
      effectiveDirective: field(event.effectiveDirective),
      blockedURI: field(event.blockedURI),
      sourceFile: field(event.sourceFile),
      lineNumber: Number(event.lineNumber) || 0,
      columnNumber: Number(event.columnNumber) || 0,
      disposition: field(event.disposition),
    })
  }, true)
}
