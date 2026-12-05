export interface PortalPreviewLease { expected_generation: number; expected_lease_nonce: string }

/** Hold the exact preview lease while normal Start is deciding its ownership. */
export class RecordingPortalHandoff {
  private lease: PortalPreviewLease | null = null
  get pending(): boolean { return this.lease !== null }
  begin(lease: PortalPreviewLease): void { this.lease = { ...lease } }
  finish(): PortalPreviewLease | null {
    const lease = this.lease
    this.lease = null
    return lease
  }
}
import { useCallback, useRef } from 'react'
import { callVerb } from '../../lib/client'
import { recordingSourcePreviewControlArgs } from './recordingSourcePreviewLease'
import { type SourcePreviewOwnershipRefs } from './recordingSourcePreviewLifecycle'


export function usePortalPreviewHandoff(refs: SourcePreviewOwnershipRefs, invalidatePoll: () => void, clearFrame: () => void, reportFailure: () => void) {
  const handoff = useRef(new RecordingPortalHandoff())
  const begin = useCallback(() => {
    const lease = recordingSourcePreviewControlArgs(refs.activeGeneration.current, refs.activeLeaseNonce.current)
    if (refs.activeSourceKey.current === 'portal-region' && lease) {
      handoff.current.begin(lease)
      ++refs.commandEpoch.current
      invalidatePoll()
    } else {
      throw new Error('The selected area preview is no longer available. Choose the area again.')
    }
  }, [refs, invalidatePoll])
  const abort = useCallback(async () => {
    const lease = handoff.current.finish()
    if (!lease) return
    refs.activeSourceKey.current = null
    refs.activeGeneration.current = null
    refs.activeLeaseNonce.current = null
    if (refs.mounted.current) clearFrame()
    try {
      const result = await callVerb('screen_record.preview_stop', lease)
      if (!result.ok && refs.mounted.current) reportFailure()
    } catch { if (refs.mounted.current) reportFailure() }
  }, [refs, clearFrame, reportFailure])
  return { handoff, begin, abort }
}
