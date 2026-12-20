// Connection status is a singleton fact. Project-session remounts must receive
// the latest state without waiting for another socket transition.

import { strict as assert } from 'node:assert'

import { EventsClient, cutEventFrom } from '../src/lib/events'

assert.deepEqual(cutEventFrom({ type: 'event_gap', missed_events: 3 }), { type: 'event_gap', missed_events: 3 })
assert.equal(cutEventFrom({ type: 'event_gap', missed_events: 0 }), null)

class FakeWebSocket {
  static readonly OPEN = 1
  static instances: FakeWebSocket[] = []

  readyState = 0
  onopen: ((event: Event) => void | Promise<void>) | null = null
  onclose: ((event: CloseEvent) => void) | null = null
  onmessage: ((event: { data: string }) => void) | null = null

  constructor(readonly url: string) {
    FakeWebSocket.instances.push(this)
  }

  send(): void {}

  async open(): Promise<void> {
    this.readyState = FakeWebSocket.OPEN
    await this.onopen?.({} as Event)
  }

  closeFromServer(): void {
    this.readyState = 3
    this.onclose?.({} as CloseEvent)
  }

  close(): void {}
}

const priorWebSocket = Object.getOwnPropertyDescriptor(globalThis, 'WebSocket')
const priorLocation = Object.getOwnPropertyDescriptor(globalThis, 'location')
Object.defineProperty(globalThis, 'WebSocket', { configurable: true, value: FakeWebSocket })
Object.defineProperty(globalThis, 'location', { configurable: true, value: { protocol: 'http:', host: '127.0.0.1:6161' } })

async function main() {
try {
  const client = new EventsClient()
  const firstSubscriber: string[] = []
  client.onStatus((status) => firstSubscriber.push(status))
  client.connect()
  const socket = FakeWebSocket.instances.at(-1)
  assert.ok(socket, 'client constructed its WebSocket')
  await socket.open()
  socket.onmessage?.({ data: JSON.stringify({ type: 'ui_registered', desktop: false }) })

  const remountedSubscriber: string[] = []
  const unsubscribe = client.onStatus((status) => remountedSubscriber.push(status))
  assert.equal(typeof unsubscribe, 'function', 'late subscriber receives the usual unsubscribe callback')
  assert.deepEqual(remountedSubscriber, ['open'], 'post-open remount immediately receives the retained connection state')

  unsubscribe()
  socket.closeFromServer()
  assert.deepEqual(firstSubscriber, ['connecting', 'connecting', 'open', 'closed'], 'existing listener receives initial replay and later state transitions')
  assert.deepEqual(remountedSubscriber, ['open'], 'unsubscribed remount listener receives no later transition')
  let replayFailures = 0
  assert.throws(() => client.onStatus(() => { replayFailures += 1; throw new Error('listener failed') }), /listener failed/, 'a throwing replay listener propagates without becoming retained')
  assert.doesNotThrow(() => client.connect(), 'a throwing replay listener is not retained for later transitions')
  assert.equal(replayFailures, 1, 'throwing replay listener ran only during its failed registration')
  client.close()
} finally {
  if (priorWebSocket) Object.defineProperty(globalThis, 'WebSocket', priorWebSocket)
  else delete (globalThis as { WebSocket?: unknown }).WebSocket
  if (priorLocation) Object.defineProperty(globalThis, 'location', priorLocation)
  else delete (globalThis as { location?: unknown }).location
}

console.log('PASS events status replay')
}
main().catch((error) => { console.error(error); process.exitCode = 1 })
