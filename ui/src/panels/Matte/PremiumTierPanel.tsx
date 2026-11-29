// panels/Matte/PremiumTierPanel — the Premium (cleaner edges, choose the subject) offer inside the
// Remove background drawer: what it gives, what it needs, the licence the install accepts, and the
// one step that fits the Doctor's answer. Outcome first; no engine words.
// While a tier installs, this offer is greyed with the rule drawers.matte-installing by the group `matte-installing`
// that Matte/index.tsx draws around it.
import { Button } from '../../ds/controls'
import { Notice } from '../../ds/feedback'
import { useControl } from '../../lib/availability'
import type { PremiumMatteAvailability } from '../../lib/doctor'
import './matte.css'

const fallback: Record<Exclude<PremiumMatteAvailability, 'missing' | 'ready'>, string> = {
  'hardware-unavailable': 'Premium is installed, but this computer has no NVIDIA graphics card. Use Standard, or run Premium on a computer that has one.',
  unverified: 'Premium could not be checked. Check again before using it.',
  unavailable: 'Premium could not be prepared. Check again, or read the hint above.',
}

export function PremiumTierPanel({ availability, hint, setupBlocked = false, installing, error, context, onInstall, onRecheck }: {
  availability: PremiumMatteAvailability
  hint: string | null
  setupBlocked?: boolean
  installing: string | null
  error: string | null
  context: 'requirements' | 'controls'
  onInstall: () => void
  onRecheck: () => void
}) {
  const unsupported = useControl('matte-install-premium-blocked', { 'drawers.matte-premium-unsupported': setupBlocked })
  if (availability === 'ready') return null
  const missing = availability === 'missing'
  return (
    <div
      className="mt-card"
      data-cut-matte-premium-consent={context === 'controls' && missing ? '' : undefined}
      data-cut-matte-premium-status={availability}
    >
      <div className="mt-card__title">Premium: cleaner edges and subject picking</div>
      {missing ? (
        <>
          <p className="mt-card__text">Cleaner edges + temporal stability + click-to-pick WHICH subject. NVIDIA GPU. Models: 141 MB + 323 MB + 323 MB (about 790 MB), plus several GB for tools;
            <strong> non-commercial license (NTU S-Lab 1.0)</strong> — installing accepts it.</p>
          {!setupBlocked && (
            <Button
              data-cut-matte-install-premium
              data-cut-action="matte-install-premium"
              busy={installing === 'matanyone'}
              onClick={onInstall}
            >
              {installing === 'matanyone' ? 'Installing…' : 'Install Premium (accept non-commercial)'}
            </Button>
          )}
        </>
      ) : (
        <p className="mt-card__text">{hint || fallback[availability]}
          {availability === 'hardware-unavailable' && hint && ' Use Standard, or run Premium on a computer that has an NVIDIA graphics card.'}
        </p>
      )}
      {setupBlocked && (
        <Button
          variant="primary"
          data-cut-action="matte-install-premium-blocked"
          availability={unsupported}
          reasonPlace="inline"
        >
          Install Premium
        </Button>
      )}
      {context === 'controls' && (
        <Button size="sm" variant="quiet" data-cut-action="matte-premium-recheck" data-cut-matte-premium-recheck onClick={onRecheck}>
          Check again
        </Button>
      )}
      {context === 'controls' && error && <Notice tone="error" live="assertive"><span data-cut-matte-error="">{error}</span></Notice>}
    </div>
  )
}
