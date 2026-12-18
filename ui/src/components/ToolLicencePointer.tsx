import { useState, type MouseEvent } from 'react'
import { Notice } from '../ds/feedback'
import { downloadLicences, type DownloadLicence } from '../lib/downloadLicences'
import { isTauri, openAboutLink, type AboutLinkDestination } from '../lib/tauri'

const LICENCES = {
  vc_runtime: {
    description: 'Microsoft Visual C++ runtime has a separate license:',
    name: 'Microsoft Software License Terms for the Microsoft Visual C++ Redistributable',
    url: 'https://aka.ms/VCRedistLicense',
    destination: 'vc_runtime_licence',
    nonCommercial: false,
  },
  rvm: {
    description: 'Standard background removal has a separate license:',
    name: 'GPL-3.0',
    url: 'https://www.gnu.org/licenses/gpl-3.0.html',
    destination: 'ffmpeg_licence',
    nonCommercial: false,
  },
  mms_fa: {
    description: 'MMS_FA has a separate license:',
    ...downloadLicences.mms_fa_licence,
    destination: 'mms_fa_licence',
    nonCommercial: true,
  },
} as const

interface Licence {
  name: string
  url: string
  destination: AboutLinkDestination
}

function FixedLink({ name, url, destination }: Licence) {
  const [linkError, setLinkError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const onOpen = async (event: MouseEvent<HTMLAnchorElement>) => {
    if (!isTauri()) return
    event.preventDefault()
    if (busy) return
    setBusy(true)
    setLinkError(null)
    const result = await openAboutLink(destination)
    setBusy(false)
    if (!result.ok) setLinkError(result.message)
  }
  return (
    <>
      <a href={url} target="_blank" rel="noopener noreferrer" className="cut-premium-licence-link ds-focusable"
        data-cut-license-link={destination} aria-busy={busy} onClick={(event) => void onOpen(event)}>{name}</a>
      {linkError && <Notice tone="error" form="inline" live="assertive" data-cut-tool-licence-error>{linkError}</Notice>}
    </>
  )
}

export function LicenceLink({ to }: { to: DownloadLicence }) {
  return <FixedLink {...downloadLicences[to]} destination={to} />
}

/** Plain licence-name link; desktop opens only the corresponding fixed destination. */
export function ToolLicencePointer({ kind, className, description }: { kind: keyof typeof LICENCES; className?: string; description?: string }) {
  const licence = LICENCES[kind]
  return (
    <div className={className} data-cut-tool-licence={kind}>
      {description ?? licence.description}{' '}
      <FixedLink {...licence} />{licence.nonCommercial ? ' (non-commercial use).' : '.'}
    </div>
  )
}
