import assert from 'node:assert/strict'
import test from 'node:test'
import { handleVoiceoverPlaybackCommand } from '../src/app/voiceoverPlaybackCommand'
import { clearVoiceoverOwner, rememberVoiceoverOwner } from '../src/app/voiceoverOwnerRuntime'
import { previewPlaybackCleanupPosition, previewPlaybackClockPosition } from '../src/panels/Preview/useVoiceoverPlayback'

type CommandArgs = Parameters<typeof handleVoiceoverPlaybackCommand>[0]

async function exercise(options: {
  playhead?: number
  commit?: boolean
  playing?: boolean
  delayFrames?: number
  staleEpoch?: boolean
  canceled?: boolean
  wrongOwner?: boolean
  staleProject?: boolean
  locked?: boolean
} = {}) {
  const saved = ['window', 'document'].map((key) => [key, Object.getOwnPropertyDescriptor(globalThis, key)] as const)
  const stateRef = { current: { state_revision: 7, playhead_ms: options.playhead ?? 0 } } as CommandArgs['stateRef']
  let samples = 0
  const calls: string[] = []
  const answers: unknown[][] = []
  const errors: Array<{ code: string; message: string }> = []
  const identity = {
    request_id: 'voiceover-owned-take', expected_revision: 'op_000001',
    audio_track: 'a1t', start_ms: 0, out_ms: null,
  }
  Object.defineProperty(globalThis, 'window', { configurable: true, value: {
    requestAnimationFrame: (callback: FrameRequestCallback) => setTimeout(() => callback(0), 0),
    cancelAnimationFrame: clearTimeout, setTimeout, clearTimeout,
  } })
  Object.defineProperty(globalThis, 'document', { configurable: true, value: {
    dispatchEvent(event: CustomEvent) {
      calls.push('playback')
      assert.equal(stateRef.current.playhead_ms, 0)
      assert.equal(event.type, 'cut:voiceover-playback')
      assert.equal(event.detail.request_id, identity.request_id)
      assert.equal(event.detail.bridge_epoch, 1)
      assert.equal(event.detail.owner_session_id, 'session-owned')
      return true
    },
    querySelector(selector: string) {
      assert.equal(selector, '[data-cut-panel="preview"][data-cut-playing="true"]')
      if (options.canceled) clearVoiceoverOwner()
      if (options.playing === false || samples++ < (options.delayFrames ?? 0)) return null
      return { getAttribute: () => identity.request_id + (options.staleEpoch ? ':2' : ':1') }
    },
  } })
  clearVoiceoverOwner()
  rememberVoiceoverOwner({ ...identity, request_id: options.wrongOwner ? 'other-take' : identity.request_id },
    { session_id: 'session-owned', capability: 'capability-owned' })
  let commitTimer: ReturnType<typeof setTimeout> | undefined
  try {
    await handleVoiceoverPlaybackCommand({
      command: { request_id: 11, args: {
        request_id: identity.request_id, request_fingerprint: 'c'.repeat(64), bridge_epoch: 1,
        accepted_revision: identity.expected_revision, audio_track: identity.audio_track,
        start_ms: 0, out_ms: null,
      } },
      project: { project_revision: options.staleProject ? 'op_stale' : identity.expected_revision,
        tracks: [{ id: 'a1t', kind: 'audio', locked: options.locked ?? false }] } as CommandArgs['project'],
      beforeRevision: 7, stateRef,
      setPlayheadMs(value) {
        assert.equal(value, 0)
        calls.push('seek')
        if (options.commit) commitTimer = setTimeout(() => {
          calls.push('commit')
          stateRef.current = { ...stateRef.current, state_revision: 8, playhead_ms: 0 }
        }, 20)
      },
      answer: (...args) => { calls.push('answer'); answers.push(args) },
      reject: (_requested, error) => { errors.push(error) },
    })
    return { calls, answers, errors, revision: stateRef.current.state_revision }
  } finally {
    if (commitTimer !== undefined) clearTimeout(commitTimer)
    clearVoiceoverOwner()
    for (const [key, descriptor] of saved) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor)
      else Reflect.deleteProperty(globalThis, key)
    }
  }
}

test('already committed Voiceover start position acknowledges playback without an unrelated revision', async () => {
  const result = await exercise()
  assert.deepEqual(result.errors, [])
  assert.equal(result.answers.length, 1)
  assert.equal(result.revision, 7)
  assert.deepEqual(result.calls, ['playback', 'answer'])
})

test('changed Voiceover position waits for the real committed seek before playback', async () => {
  const result = await exercise({ playhead: 900, commit: true })
  assert.deepEqual(result.errors, [])
  assert.deepEqual(result.calls, ['seek', 'commit', 'playback', 'answer'])
  assert.equal(result.revision, 8)
})

test('a changed position that never commits refuses playback', async () => {
  const result = await exercise({ playhead: 900 })
  assert.deepEqual(result.calls, ['seek'])
  assert.equal(result.answers.length, 0)
  assert.match(result.errors[0].message, /playhead did not commit/)
})

for (const [name, options, error] of [
  ['wrong owner', { wrongOwner: true }, /does not own/],
  ['stale project', { staleProject: true }, /stale/],
  ['locked track', { locked: true }, /unlocked audio track/],
] as const) test(`${name} refuses before seeking or playback`, async () => {
  const result = await exercise(options)
  assert.deepEqual(result.calls, [])
  assert.equal(result.answers.length, 0)
  assert.match(result.errors[0].message, error)
})

test('committed no-op seek still refuses when Preview did not actually begin playback', async () => {
  const result = await exercise({ playing: false })
  assert.equal(result.answers.length, 0)
  assert.match(result.errors[0].message, /Preview did not begin/)
  assert.ok(result.calls.includes('playback'))
})

test('voiceover waits for a delayed Preview commit before acknowledging the take', async () => {
  const result = await exercise({ delayFrames: 2 })
  assert.deepEqual(result.errors, [])
  assert.deepEqual(result.calls, ['playback', 'answer'])
})

test('ordinary playback or a stale Preview epoch cannot acknowledge a new take', async () => {
  const result = await exercise({ staleEpoch: true })
  assert.equal(result.answers.length, 0)
  assert.match(result.errors[0].message, /Preview did not begin/)
})

test('a take canceled while Preview commits cannot start recording', async () => {
  const result = await exercise({ delayFrames: 1, canceled: true })
  assert.equal(result.answers.length, 0)
  assert.match(result.errors[0].message, /does not own/)
})

test('ordinary Preview still clamps and stops at either content boundary', () => {
  assert.deepEqual(previewPlaybackClockPosition(1500, 1000, null), { positionMs: 1000, stop: true })
  assert.deepEqual(previewPlaybackClockPosition(-10, 1000, null), { positionMs: 0, stop: true })
  assert.deepEqual(previewPlaybackClockPosition(500, 1000, null), { positionMs: 500, stop: false })
})

test('owned open-ended Voiceover advances actual Preview clock beyond empty content', () => {
  assert.deepEqual(previewPlaybackClockPosition(100, 0, { outMs: null }), { positionMs: 100, stop: false })
  assert.deepEqual(previewPlaybackClockPosition(3100, 0, { outMs: null }), { positionMs: 3100, stop: false })
})

test('valid Voiceover start beyond current content is preserved', () => {
  assert.deepEqual(previewPlaybackClockPosition(2000, 0, { outMs: null }), { positionMs: 2000, stop: false })
})

test('finite Voiceover Out beyond content reaches observed boundary without stopping before owned acknowledgement', () => {
  assert.deepEqual(previewPlaybackClockPosition(2000, 1000, { outMs: 3000 }), { positionMs: 2000, stop: false })
  assert.deepEqual(previewPlaybackClockPosition(3100, 1000, { outMs: 3000 }), { positionMs: 3000, stop: false })
})

test('released Voiceover owner restores normal duration boundary decisions', () => {
  assert.deepEqual(previewPlaybackClockPosition(3100, 1000, null), { positionMs: 1000, stop: true })
})

const clockOwner = {
  requestId: 'voiceover-a', requestFingerprint: 'a'.repeat(64), bridgeEpoch: 1,
  ownerSessionId: 'session-a', ownerCapability: 'capability-a', outMs: null,
}

test('normal clock cleanup cannot overwrite a newly admitted Voiceover start', () => {
  assert.equal(previewPlaybackCleanupPosition(500, 1000, null, clockOwner), null)
  assert.equal(previewPlaybackCleanupPosition(500, 0, null, clockOwner), null)
})

test('old Voiceover clock cleanup cannot overwrite a new epoch or replacement take', () => {
  assert.equal(previewPlaybackCleanupPosition(500, 1000, clockOwner,
    { ...clockOwner, bridgeEpoch: 2 }), null)
  assert.equal(previewPlaybackCleanupPosition(500, 1000, clockOwner,
    { ...clockOwner, requestId: 'voiceover-b', requestFingerprint: 'b'.repeat(64),
      ownerSessionId: 'session-b', ownerCapability: 'capability-b' }), null)
})

test('terminal Voiceover cleanup preserves the finishing take position beyond old content', () => {
  assert.equal(previewPlaybackCleanupPosition(3100, 0, clockOwner, null), 3100)
  assert.equal(previewPlaybackCleanupPosition(3100, 1000, { ...clockOwner, outMs: 3000 }, null), 3000)
})

test('unchanged ordinary and unchanged owner clock cleanup still publish their correct positions', () => {
  assert.equal(previewPlaybackCleanupPosition(1500, 1000, null, null), 1000)
  assert.equal(previewPlaybackCleanupPosition(3100, 0, clockOwner, { ...clockOwner }), 3100)
})
