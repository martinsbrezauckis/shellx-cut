import { displayMediaPath } from '../../lib/mediaPath'
import { useEffect, useMemo, useState } from 'react'
import { callVerb, type McpSelfTestResult } from '../../lib/client'
import {
  fetchAgentDiscovery,
  formatMcpCommand,
  mcpConfigText,
  type AgentDiscovery,
} from '../../lib/agentControl'
import { writeClipboardText } from '../../lib/clipboard'
import { Badge, Button } from '../../ds/controls'
import { Disclosure, FactList, List, Row } from '../../ds/containers'
import { EmptyState } from '../../ds/feedback'
import { AvailabilityGroup } from '../../lib/availability'
import { agentDetailsConditions } from './settingsConditions'
import type { DoctorReport } from '../../lib/doctor'

type CopyState = 'api' | 'mcp' | 'error' | null
type TestState = 'idle' | 'running' | 'ok' | 'error'

const MCP_BADGE: Record<string, 'success' | 'review' | 'error' | 'neutral'> = { ok: 'success', degraded: 'review', missing: 'error', unknown: 'neutral' }

export default function AgentControl({ report }: { report: DoctorReport | null }) {
  const [copyState, setCopyState] = useState<CopyState>(null)
  const [discovery, setDiscovery] = useState<AgentDiscovery | null>(null)
  const [discoveryError, setDiscoveryError] = useState('')
  const [testState, setTestState] = useState<TestState>('idle')
  const [testResult, setTestResult] = useState<McpSelfTestResult | null>(null)
  const [testError, setTestError] = useState('')
  const [attempt, setAttempt] = useState(0)
  const addr = report?.addr ?? discovery?.runtime.addr ?? ''
  const origin = addr ? (/^https?:\/\//.test(addr) ? addr : `http://${addr}`) : ''
  const restRoute = origin ? `${origin}/api/verb/{name}` : ''
  const loopback = /(?:127\.0\.0\.1|localhost|\[::1\])/.test(origin)
  const config = useMemo(
    () => discovery ? mcpConfigText(discovery) : '',
    [discovery],
  )

  useEffect(() => {
    const controller = new AbortController()
    setDiscoveryError('')
    void fetchAgentDiscovery(controller.signal)
      .then((value) => {
        setDiscovery(value)
        setDiscoveryError('')
      })
      .catch((error: unknown) => {
        if (!controller.signal.aborted) {
          setDiscoveryError(error instanceof Error ? error.message : 'Cut could not read its connection details.')
        }
      })
    return () => controller.abort()
  }, [attempt])

  const copy = async (kind: Exclude<CopyState, 'error' | null>, value: string) => {
    try {
      await writeClipboardText(value)
      setCopyState(kind)
    } catch {
      setCopyState('error')
    }
  }

  const testMcp = async () => {
    setTestState('running')
    setTestResult(null)
    setTestError('')
    try {
      const response = await callVerb('system.mcp_test', {})
      if (!response.ok || !response.result) {
        setTestState('error')
        setTestError(response.error?.message ?? 'The MCP self-test did not complete.')
        return
      }
      setTestResult(response.result)
      setTestState('ok')
    } catch (error) {
      setTestState('error')
      setTestError(error instanceof Error ? error.message : 'Could not reach the local engine.')
    }
  }

  const displayConfig = discovery ? mcpConfigText({ ...discovery, mcp_client_config: { mcpServers: { 'shellx-cut': { ...discovery.mcp_client_config.mcpServers['shellx-cut'], command: displayMediaPath(discovery.mcp_client_config.mcpServers['shellx-cut'].command) } } } }) : ''

  const loading = !discovery && !discoveryError
  const failed = !discovery && Boolean(discoveryError)
  const mcpStatus = testState === 'ok'
    ? 'ok'
    : testState === 'error'
      ? 'missing'
      : discovery
        ? 'degraded'
        : 'unknown'

  const rows = (
    <List label="Connections" selection="none">
      <Row
        as="li"
        role="group"
        rowKey="api"
        aria-label="Debug API"
        data-cut-agent-control-api
        leading={<Badge status={restRoute ? 'success' : 'neutral'} dot size="sm" aria-hidden="true" className={`settings-status settings-status--${restRoute ? 'ok' : 'unknown'}`} />}
        primary="Debug API"
        secondary={restRoute ? (loopback ? 'Connected locally to the running Cut engine.' : 'Warning: Cut is reachable from the network, not only from this computer.') : 'Waiting for the local engine.'}
        actions={restRoute ? (
          <Button data-cut-agent-control-copy-rest onClick={() => void copy('api', restRoute)}>
            Copy REST route
          </Button>
        ) : undefined}
      />
      <Row
        as="li"
        role="group"
        rowKey="mcp"
        aria-label="MCP proxy"
        data-cut-agent-control-mcp
        leading={<Badge status={MCP_BADGE[mcpStatus]} dot size="sm" aria-hidden="true" className={`settings-status settings-status--${mcpStatus}`} />}
        primary="MCP proxy"
        secondary={testState === 'ok'
          ? `Connected to this engine with ${testResult?.tools ?? 0} tools.`
          : testState === 'error'
            ? 'The test failed. Cut does not treat MCP as connected.'
            : 'Ready to test. Uses the same validated verbs and running project as the Debug API.'}
        actions={(
          <>
            <Button data-cut-agent-control-copy-mcp onClick={() => void copy('mcp', config)}>
              Copy MCP setup
            </Button>
            <Button
              data-cut-agent-control-test
              busy={testState === 'running'}
              onClick={() => void testMcp()}
            >
              {testState === 'running' ? 'Testing…' : 'Test MCP'}
            </Button>
          </>
        )}
      />
    </List>
  )

  return (
    <div className="settings-control-list" data-cut-agent-control>
      {loading && (
        <AvailabilityGroup id="settings-agent-details" conditions={agentDetailsConditions({ loading: true })} blocked="replace" />
      )}
      {failed && (
        <EmptyState
          variant="error"
          text="Cut could not read its connection details."
          data-cut-agent-control-failed
          action={<Button data-cut-action="settings-agent-retry" data-cut-agent-control-retry onClick={() => setAttempt((n) => n + 1)}>Try again</Button>}
        />
      )}
      {discovery && rows}

      {(copyState || testState === 'ok' || testState === 'error') && (
        <div
          className={`settings-copy-note${copyState === 'error' || testState === 'error' ? ' settings-copy-note--error' : ''}`}
          data-cut-agent-control-test-result
          role="status"
          aria-live="polite"
        >
          {testState === 'error'
            ? testError
            : testState === 'ok' && testResult
              ? `MCP connected · protocol ${testResult.protocol_version} · ${testResult.tools} tools · same engine confirmed.`
              : (copyState === 'error'
                ? 'Could not copy. Open Advanced connection details to select the value.'
                : `${copyState === 'api' ? 'REST route' : 'MCP setup'} copied.`)}
        </div>
      )}

      <div className="settings-authority-note" data-cut-agent-control-client-guide>
        <strong>Connect an MCP client or agent</strong>
        <p>A connected agent can edit your open project, open a panel, and point at a control in this window; press Escape to close the outline.</p>
        <p>Keep Cut open, copy the MCP setup, then add its <code>mcpServers</code> block to your MCP client configuration. Test MCP verifies this installed proxy returns to the same Cut engine; your external client should then list the <code>shellx-cut</code> tools.</p>
        <p>The Debug API and MCP both dispatch through that one running engine. Proxy mode does not open another project or keep separate edit state.</p>
      </div>

      <Disclosure
        variant="details"
        keepMounted title="Advanced connection details"
        className="settings-advanced"
        data-cut-agent-control-advanced-toggle
        containerProps={{ 'data-cut-agent-control-advanced': '' }}
      >
        <FactList
          items={[
            { label: 'REST route', value: restRoute || 'Not known yet', mono: true },
            { label: 'Installed executable', value: discovery ? displayMediaPath(discovery.runtime.executable) : 'Loading…', mono: true },
            { label: 'MCP command', value: discovery ? formatMcpCommand(discovery.runtime.executable) : 'Loading…', mono: true },
            { label: 'Default mode', value: 'Proxy to the running Cut engine (recommended).' },
            { label: 'Standalone', value: discovery?.runtime.standalone.reason ?? discovery?.runtime.standalone.warning ?? 'Separate-state mode; advanced testing only.' },
          ]}
        />
        {config && <pre className="settings-agent-config" data-cut-agent-control-config>{displayConfig}</pre>}
      </Disclosure>
    </div>
  )
}
