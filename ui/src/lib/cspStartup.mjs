import { installCspForwarder } from './cspForwarder.mjs'
import { events } from './events'
import { editorFetch } from './editorSession'

installCspForwarder(document, payload => {
  if (events.reportCspViolation(payload)) return
  void editorFetch('/api/internal/csp-violation', {
    method: 'POST',
    keepalive: true,
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify(payload),
  }).catch(() => {})
})
