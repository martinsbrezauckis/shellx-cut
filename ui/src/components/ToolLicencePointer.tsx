import { useState, type MouseEvent } from 'react'
import { Notice } from '../ds/feedback'
import { isTauri, openAboutLink } from '../lib/tauri'

const LICENCES = {
  vc_runtime: {
    description: 'Microsoft Visual C++ runtime has a separate licence:',
    name: 'Microsoft Software License Terms for the Microsoft Visual C++ Redistributable',
    url: 'https://aka.ms/VCRedistLicense',
    destination: 'vc_runtime_licence',
    nonCommercial: false,
  },
  rvm: {
    description: 'Standard background removal has a separate licence:',
    name: 'GPL-3.0',
    url: 'https://www.gnu.org/licenses/gpl-3.0.html',
    destination: 'ffmpeg_licence',
    nonCommercial: false,
  },
  mms_fa: {
    description: 'MMS_FA has a separate licence:',
    name: 'CC BY-NC 4.0',
    url: 'https://creativecommons.org/licenses/by-nc/4.0/',
    destination: 'mms_fa_licence',
    nonCommercial: true,
  },
} as const

/** Plain licence-name link; desktop opens only the corresponding fixed destination. */
export function ToolLicencePointer({ kind, className }: { kind: keyof typeof LICENCES; className?: string }) {
  const [linkError, setLinkError] = useState<string | null>(null)
  const licence = LICENCES[kind]
  const onOpen = async (event: MouseEvent<HTMLAnchorElement>) => {
    if (!isTauri()) return
    event.preventDefault()
    setLinkError(null)
    const result = await openAboutLink(licence.destination)
    if (!result.ok) setLinkError(result.message)
  }
  return (
    <>
      <div className={className} data-cut-tool-licence={kind}>
        {licence.description}{' '}
        <a href={licence.url} target="_blank" rel="noopener noreferrer" className="cut-premium-licence-link" onClick={(event) => void onOpen(event)}>{licence.name}</a>{licence.nonCommercial ? ' (non-commercial use).' : '.'}
      </div>
      {linkError && <Notice tone="error" form="inline" live="assertive" data-cut-tool-licence-error>{linkError}</Notice>}
    </>
  )
}
