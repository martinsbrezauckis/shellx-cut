import { API_BASE } from './clientUrls'
import { editorFetch } from './editorSession'
import { displayMediaPath } from './mediaPath'

export interface AgentDiscovery {
  schema: 'shellx-cut/agent-docs/2'
  product: string
  version: string
  runtime: {
    addr?: string | null
    executable: string
    mcp_proxy: {
      command: string
      args: ['mcp']
      mode: 'proxy'
      authority: string
    }
    standalone: {
      available?: boolean
      command: string | null
      args: string[]
      advanced_only: true
      reason?: string
      warning: string
    }
  }
  mcp_client_config: {
    mcpServers: {
      'shellx-cut': {
        command: string
        args: ['mcp']
      }
    }
  }
  self_test: {
    verb: 'system.mcp_test'
    read_only: true
    checks: string[]
  }
}

export async function fetchAgentDiscovery(signal?: AbortSignal): Promise<AgentDiscovery> {
  const response = await editorFetch(`${API_BASE}/api/agent`, { signal })
  if (!response.ok) throw new Error(`Agent discovery returned HTTP ${response.status}`)
  const value = await response.json() as AgentDiscovery
  if (value.schema !== 'shellx-cut/agent-docs/2') {
    throw new Error(`Unsupported agent discovery schema: ${String(value.schema)}`)
  }
  return value
}

export function mcpConfigText(discovery: AgentDiscovery): string {
  return JSON.stringify(discovery.mcp_client_config, null, 2)
}

/** Shell-quote the MCP proxy command line without double-quote `$()` or backtick expansion. */
export function formatMcpCommand(executable: string): string {
  const displayed = displayMediaPath(executable)
  const isWindows = /^[A-Za-z]:[\\/]|^\\\\/.test(displayed) || displayed.includes('\\')
  if (isWindows) {
    return `& '${displayed.replaceAll("'", "''")}' mcp`
  }
  return `'${displayed.replaceAll("'", "'\\''")}' mcp`
}
