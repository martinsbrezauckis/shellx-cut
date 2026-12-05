import type { AnchorHTMLAttributes, MouseEvent, ReactNode } from 'react'
import { editorMedia } from './editorMedia'
import { useMediaUrl } from './MediaImage'

type Props = Omit<AnchorHTMLAttributes<HTMLAnchorElement>, 'href'> & {
  resource: string
  filename?: string
  onFailure: (message: string) => void
  children: ReactNode
}

/** Reserve a tab during the click, then open a fresh one-resource link after
 * the async mint. An old href can have expired while the page was suspended. */
export function openFreshMediaLink(
  event: MouseEvent<HTMLAnchorElement>, resource: string, onFailure: (message: string) => void,
): void {
  event.preventDefault()
  const tab = window.open('about:blank', '_blank')
  if (!tab) {
    onFailure('Cut could not open this file. Allow a new tab and try again.')
    return
  }
  try {
    tab.opener = null
    const policy = tab.document.createElement('meta')
    policy.name = 'referrer'
    policy.content = 'no-referrer'
    tab.document.head.append(policy)
  } catch {
    tab.close()
    onFailure('Cut could not open this file safely. Try again.')
    return
  }
  void editorMedia.mint(resource).then((ticket) => {
    if (tab.closed) return
    const link = tab.document.createElement('a')
    link.href = new URL(ticket.url, location.href).href
    link.referrerPolicy = 'no-referrer'
    link.rel = 'noreferrer noopener'
    tab.document.body.append(link)
    link.click()
    link.remove()
  }).catch((error) => {
    tab.close()
    onFailure(error instanceof Error ? error.message : 'Cut could not open this file. Try again.')
  })
}

/** Scoped links retain the caller's normal open or explicit download behavior. */
export function MediaDownloadLink({ resource, filename, onFailure, onClick, children, ...props }: Props) {
  const href = useMediaUrl(resource, onFailure)
  const start = async (event: MouseEvent<HTMLAnchorElement>) => {
    onClick?.(event)
    if (event.defaultPrevented) return
    if (!filename && !props.download) {
      openFreshMediaLink(event, resource, onFailure)
      return
    }
    event.preventDefault()
    try {
      const ticket = await editorMedia.mint(resource)
      const link = document.createElement('a')
      link.href = ticket.url
      link.download = filename ?? (typeof props.download === 'string' ? props.download : '')
      document.body.append(link)
      link.click()
      link.remove()
    } catch (error) {
      onFailure(error instanceof Error ? error.message : 'Cut could not download this file. Try again.')
    }
  }
  return <a {...props} href={href ?? '#'} onClick={(event) => { void start(event) }}
    onAuxClick={(event) => { if (event.button === 1) openFreshMediaLink(event, resource, onFailure) }}>{children}</a>
}
