// panels/Review/manualDemoMock.ts — the extra demo answers of the Manual's embedded editor.
// Role: the embedded Manual runs the real editor against the fake engine of mock.ts. A few places of the editor draw
// their controls only when the engine has something to show (best moments, a camera, its connection details); this
// file holds those demo values so the Manual can show the controls. Every value is a plain demo value: no path, token
// or device of the machine it runs on. Used only when the page is the embedded Manual (mock.ts decides).

import type { ClipCandidatesResult } from '../../lib/clientResults'
import type { AgentDiscovery } from '../../lib/agentControl'

/** The best moments of the demo clip: the Repurpose drawer lists them and offers the output formats. */
export function manualDemoClipCandidates(): ClipCandidatesResult {
  return {
    count: 3,
    scoring: 'heuristic',
    scoring_note: 'Demo values: the Manual does not analyze any media.',
    candidates: [
      { asset: 'a1', word_range: [0, 24], at_ms: 2_000, dur_ms: 28_000, hook_score: 0.82, retention_score: 0.7, score: 0.77, reason: 'Opens with a direct claim and keeps a steady pace.', transcript_excerpt: 'Here is the one change that made our releases calmer.' },
      { asset: 'a1', word_range: [60, 92], at_ms: 21_000, dur_ms: 24_000, hook_score: 0.64, retention_score: 0.66, score: 0.65, reason: 'A short demonstration with a clear result.', transcript_excerpt: 'Watch what happens when the check runs before the export.' },
      { asset: 'a1', word_range: [120, 150], at_ms: 40_000, dur_ms: 16_000, hook_score: 0.45, retention_score: 0.5, score: 0.48, reason: 'A closing summary that works on its own.', transcript_excerpt: 'So the short version: check first, then export.' },
    ],
  }
}

/** The demo camera of the Record page. It is a plain, ready device so the camera switch and the layout controls show. */
export const MANUAL_DEMO_CAMERA = {
  supported: true,
  devices: [{ id: 'demo-camera', label: 'Demo camera', state: 'ready', detail: 'A demo camera for the Manual.' }],
  detail: 'A demo camera is available in the Manual.',
}

/** The answer of /api/agent (Settings > Agent control): demo command names, never this machine's paths. */
export function manualDemoAgentDiscovery(): AgentDiscovery {
  return {
    schema: 'shellx-cut/agent-docs/2',
    product: 'ShellX Cut',
    version: 'demo',
    runtime: {
      addr: '127.0.0.1:0',
      executable: 'shellx-cut',
      mcp_proxy: { command: 'shellx-cut', args: ['mcp'], mode: 'proxy', authority: 'The running Cut engine' },
      standalone: { command: 'shellx-cut', args: ['mcp', '--standalone'], advanced_only: true, warning: 'Standalone mode starts a second engine. Use it only when no Cut window is open.' },
    },
    mcp_client_config: { mcpServers: { 'shellx-cut': { command: 'shellx-cut', args: ['mcp'] } } },
    self_test: { verb: 'system.mcp_test', read_only: true, checks: ['The agent connection answers', 'The tool list matches this release'] },
  }
}
