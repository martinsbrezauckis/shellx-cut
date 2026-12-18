import { useState, type MouseEvent } from 'react'
import { PremiumDownloadLicences } from './DownloadLicenceNotes'
import { Notice } from '../ds/feedback'
import { isTauri, openAboutLink } from '../lib/tauri'

/** Recorded licence name for the optional MatAnyone2 premium model. */
export const PREMIUM_LICENCE_NAME = 'S-Lab License 1.0'

/** Proposed GitHub licence address for pq-yang/MatAnyone2 (see about_links.rs). */
export const PREMIUM_LICENCE_URL = 'https://github.com/pq-yang/MatAnyone2/blob/main/LICENSE.txt'

/** Plain pointer to the separate Premium licence and its GitHub link. */
export function PremiumLicencePointer({ className }: { className?: string }) {
  const [linkError, setLinkError] = useState<string | null>(null)

  const onOpen = async (event: MouseEvent<HTMLAnchorElement>) => {
    if (!isTauri()) return
    event.preventDefault()
    setLinkError(null)
    const result = await openAboutLink('premium_licence')
    if (!result.ok) setLinkError(result.message)
  }

  return (
    <>
      <div className={className} data-cut-premium-licence>
        Premium has a separate license:{' '}
        <a
          href={PREMIUM_LICENCE_URL}
          target="_blank"
          rel="noopener noreferrer"
          className="cut-premium-licence-link"
          data-cut-premium-licence-link
          onClick={(event) => void onOpen(event)}
        >
          {PREMIUM_LICENCE_NAME}
        </a>{' '}
        (non-commercial use).
      </div>
      <PremiumDownloadLicences className={className} />
      {linkError && (
        <Notice tone="error" form="inline" live="assertive" data-cut-premium-licence-error>
          {linkError}
        </Notice>
      )}
    </>
  )
}
