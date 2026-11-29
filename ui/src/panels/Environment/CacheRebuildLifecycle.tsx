import { mediaBasename } from '../../lib/mediaPath'
import { Button } from '../../ds/controls'
import { Card, Disclosure } from '../../ds/containers'
import { ReasonLine, useControl, type ControlAnswer } from '../../lib/availability'
import { cacheRebuildConditions, type HealthCheckState } from './settingsConditions'
import type { ProjectCacheRebuildResult } from '../../lib/clientResults'
import {
  attentionAssetCount,
  rebuildCostSummary,
  rebuildSkips,
  rebuildSummary,
  type RebuildSkippedAsset,
} from './cacheLifecyclePresentation'

interface CacheRebuildLifecycleProps {
  assetPaths?: Readonly<Record<string, string>>
  /** True for the one frame in which a project switch has not yet reset this place. */
  sessionCurrent: boolean
  /** The Health & recovery check, as this area sees it. */
  health: HealthCheckState
  /** The finished check found no missing cache. */
  nothingMissing: boolean
  remainingAssets: number
  /** A rebuild or a cleanup is running (its block below has the progress and Cancel). */
  taskRunning: boolean
  /** The step of rule settings.health-check-needed: run the check again. */
  onCheckAgain: () => void
  /** The step of rule settings.cache-task-running: cancel that task. */
  onCancelTask: () => void
  estimateLoading: boolean
  loading: boolean
  result: ProjectCacheRebuildResult | null
  success: string | null
  error: string | null
  onEstimate: () => Promise<void>
  onRebuild: () => Promise<void>
}

function skipReason(item: RebuildSkippedAsset): string {
  switch (item.reason) {
    case 'source_changed': return 'source changed'
    case 'source_unavailable': return 'source unavailable'
    case 'unowned_output': return 'this preview file was not made by Cut'
    case 'legacy_output': return 'this preview file is from an older version'
    case 'unsupported_asset': return 'this kind of media has no preview files to rebuild'
  }
}

export default function CacheRebuildLifecycle({
  assetPaths = {},
  sessionCurrent,
  health,
  nothingMissing,
  remainingAssets,
  taskRunning,
  onCheckAgain,
  onCancelTask,
  estimateLoading,
  loading,
  result,
  success,
  error,
  onEstimate,
  onRebuild,
}: CacheRebuildLifecycleProps) {
  const skips = result ? rebuildSkips(result) : []
  const attentionCount = result ? attentionAssetCount(result) : 0
  // One frame after a project switch the place is not yet reset: the click is
  // ignored by the handlers, and the buttons do not blink grey (P6).
  void sessionCurrent
  const conditions = cacheRebuildConditions({ taskRunning, health, nothingMissing })
  const estimateAnswer = useControl('cache-rebuild-estimate', conditions)
  const rebuildAnswer = useControl('cache-rebuild', conditions)
  const blocked: ControlAnswer | null = rebuildAnswer.state === 'ready' ? null : rebuildAnswer
  const step = blocked?.rule === 'settings.health-check-needed'
    ? onCheckAgain
    : blocked?.rule === 'settings.cache-task-running' ? onCancelTask : undefined

  return (
    <Card
      as="article"
      className="settings-cache-lifecycle-rebuild"
      aria-labelledby="settings-cache-rebuild-title"
      data-cut-cache-rebuild-section
      title={<span id="settings-cache-rebuild-title">Rebuild missing preview files</span>}
    >
      <p>Rebuild the preview files that are missing. Your original media is never changed.</p>
      <div className="settings-cache-lifecycle-actions">
        <Button

          data-cut-action="cache-rebuild-estimate" data-cut-cache-rebuild-estimate
          availability={estimateAnswer}
          busy={estimateLoading}
          onClick={() => void onEstimate()}
          aria-describedby="cut-cache-rebuild-status"
        >
          {estimateLoading ? 'Checking…' : 'Check rebuild size'}
        </Button>
        <Button

          data-cut-action="cache-rebuild"
          data-cut-cache-rebuild
          availability={rebuildAnswer}
          busy={loading}
          onClick={() => void onRebuild()}
          aria-describedby="cut-cache-rebuild-status"
        >
          {loading ? 'Scheduling…' : 'Rebuild missing files'}
        </Button>
        {blocked && (
          <span data-cut-cache-rebuild-disabled>
            <ReasonLine answer={blocked} onNext={step} />
          </span>
        )}
      </div>
      {result && (
        <div
          id="cut-cache-rebuild-status"
          data-cut-cache-rebuild-status
          data-cut-cache-rebuild-state={result.status}
          data-cut-cache-rebuild-queued={result.scheduled_assets}
          data-cut-cache-rebuild-up-to-date={result.counts.fresh_assets}
          data-cut-cache-rebuild-attention-count={attentionCount}
          aria-live="polite"
        >
          <p>{rebuildSummary(result, remainingAssets)}</p>
          {result.estimate.assets > 0 && <p data-cut-cache-rebuild-cost>{rebuildCostSummary(result.estimate)}. Cut checks your media again before it saves anything.</p>}
          {skips.length > 0 && (
            <Disclosure
              variant="details"
              keepMounted
              className="settings-cache-lifecycle-attention"
              title={`${attentionCount} skipped item${attentionCount === 1 ? '' : 's'}`}
              data-cut-cache-rebuild-attention-toggle
              containerProps={{ 'data-cut-cache-rebuild-attention': '' }}
            >
              <ul>
                {skips.map((item, index) => (
                  <li key={`${item.asset_id}-${item.kind ?? 'source'}-${item.reason}-${index}`} data-cut-cache-rebuild-skipped-asset={item.asset_id}>
                    {assetPaths[item.asset_id] ? mediaBasename(assetPaths[item.asset_id]) : 'Unavailable file'}: {skipReason(item)}. {item.action}
                  </li>
                ))}
              </ul>
            </Disclosure>
          )}
        </div>
      )}
      {success && <p className="settings-cache-lifecycle-success" data-cut-cache-rebuild-success aria-live="polite">{success}</p>}
      {error && <p className="settings-cache-lifecycle-error" data-cut-cache-rebuild-error role="alert">{error}</p>}
    </Card>
  )
}
