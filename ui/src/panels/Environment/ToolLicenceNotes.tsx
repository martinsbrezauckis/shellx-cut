import { ToolLicencePointer } from '../../components/ToolLicencePointer'
import { hasFetchAction, hasMatteSetupAction, type DoctorCard } from '../../lib/doctor'

/** Licence and installation details for the two separate tool installs. */
export function ToolLicenceNotes({ card, os, arch, busy }: { card: DoctorCard; os: string; arch: string; busy: boolean }) {
  if (card.id === 'vc-runtime' && hasFetchAction(card, os, arch) && !busy) {
    return (
      <div className="env-row-detail env-ff" data-cut-env-vc-runtime-about>
        {typeof card.details?.about === 'string' && <div className="env-ff-note">{card.details.about}</div>}
        <ToolLicencePointer kind="vc_runtime" className="env-ff-note" />
      </div>
    )
  }
  if (card.id === 'matte' && hasMatteSetupAction(card)) {
    return <div className="env-row-detail env-ff"><ToolLicencePointer kind="rvm" className="env-ff-note" /></div>
  }
  return null
}
