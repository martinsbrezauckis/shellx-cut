// The webview owns the transport, including platform fullscreen and text tracks.
// Keep the original media element mounted while loading or reporting an error
// so scoped bindings, decoder cleanup and keyboard handlers keep their owner.
import { cloneElement, useState, type MediaHTMLAttributes, type ReactElement } from 'react'
import { cx } from '../base'
import { Loading, Notice } from '../feedback'

type State = 'ready' | 'loading' | 'error'

export interface MediaPlayerProps {
  children: ReactElement<MediaHTMLAttributes<HTMLMediaElement>>
  label: string
  failure: string
  className?: string
  /** Controlled feedback for a host that owns loading, or a sheet specimen. */
  state?: State
}

export function MediaPlayer({ label, failure, className, children, state }: MediaPlayerProps) {
  const [observed, setObserved] = useState<State>('ready')
  const status = state ?? observed
  return (
    <div
      className={cx('ds-player', className)}
      data-cut-media-player={status}
      onLoadStartCapture={() => setObserved('loading')}
      onLoadedMetadataCapture={() => setObserved('ready')}
      onErrorCapture={event => {
        if (event.target instanceof HTMLMediaElement) setObserved('error')
      }}
    >
      {cloneElement(children, {
        controls: true,
        'aria-label': label,
        className: cx('ds-focusable', 'ds-focusable--inset', children.props.className),
      })}
      {status !== 'ready' && (
        <div className="ds-player__feedback">
          {status === 'error'
            ? <Notice tone="error" form="compact">{failure}</Notice>
            : <Loading size="sm" label="Loading media…" />}
        </div>
      )}
    </div>
  )
}
