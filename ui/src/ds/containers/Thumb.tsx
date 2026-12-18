// Thumb (design "Thumbnail"): a 16:9 poster of a clip, an image or a sound, with its duration and its state.
// It is a picture, not a control: it is never a tab stop and carries no action; it inherits the row or card
// it sits in (a row names itself; the picture is decorative: alt="" unless `alt` is given).
//
// States (one at a time, `state`):
//   ready     the poster (`src`), or the kind's glyph when there is no picture or the picture failed to load
//   loading   a spinner on the well; aria-busy
//   missing   the picture could not be made or is gone: the glyph, quietly (a file that has no preview yet)
//   offline   the SOURCE is gone: hatched with an alert and label by default, or with a visible status beside the poster
// `selected` draws the 2 px inset outline and a check mark (a shape, not only a colour); the row or card says it
// to assistive technology (aria-selected / aria-pressed), the thumbnail only shows it.
// `duration` is text the caller formats ("0:42"); it sits bottom right on the media scrim.
// `children` are drawn over the picture (a select box, a favourite star, the hover-scrub strip of the Assets list):
// the Thumb does not own them. A picture that fails to load falls back to the glyph by itself and tells the
// caller through `onImageError` (Library keeps a "failed poster" set).
// Sizes: sm (a row's 64 px), md (a list's 96 px), lg (a card's 160 px), fluid (the width of the parent, 16:9).
// Long names never matter here: the Thumb has no text of its own beyond the duration and the state word.

import { AudioLines, Check, CircleAlert, Image as ImageIcon, Video } from 'lucide-react'
import { useState, type HTMLAttributes, type ReactNode, type Ref, type SyntheticEvent } from 'react'
import { cx, Spinner } from '../base'

export type ThumbKind = 'video' | 'audio' | 'image'
export type ThumbState = 'ready' | 'loading' | 'missing' | 'offline'

export interface ThumbProps extends HTMLAttributes<HTMLSpanElement> {
  ref?: Ref<HTMLSpanElement>
  src?: string
  alt?: string
  kind?: ThumbKind
  state?: ThumbState
  duration?: string
  selected?: boolean
  size?: 'sm' | 'md' | 'lg' | 'fluid'
  /** The word for the offline state. */
  stateLabel?: string
  /** Use adjacent only when the parent already displays the offline status beside the thumbnail. */
  offlineLabelPlacement?: 'overlay' | 'adjacent'
  onImageError?: (event: SyntheticEvent<HTMLImageElement>) => void
  children?: ReactNode
}

function KindGlyph({ kind }: { kind: ThumbKind }) {
  const Glyph = kind === 'audio' ? AudioLines : kind === 'image' ? ImageIcon : Video
  return <Glyph className="ds-icon ds-icon--xl ds-thumb__glyph" aria-hidden="true" focusable="false" />
}

export function Thumb({
  src, alt = '', kind = 'video', state = 'ready', duration, selected, size = 'fluid', stateLabel = 'Offline',
  offlineLabelPlacement = 'overlay', onImageError, className, children, ref, ...rest
}: ThumbProps) {
  const [failed, setFailed] = useState<string | null>(null)
  const showImage = state === 'ready' && Boolean(src) && failed !== src
  return (
    <span
      {...rest}
      ref={ref}
      className={cx('ds-thumb', `ds-thumb--${size}`, `ds-thumb--${state}`, selected && 'ds-thumb--selected', duration && !showImage && state !== 'offline' && 'ds-thumb--chip', className)}
      data-ds-thumb-state={state}
      data-ds-thumb-kind={kind}
      aria-busy={state === 'loading' || undefined}
    >
      {showImage ? (
        <img
          className="ds-thumb__img"
          src={src}
          alt={alt}
          loading="lazy"
          draggable={false}
          onDragStart={(event) => event.preventDefault()}
          onError={(event) => { setFailed(src ?? null); onImageError?.(event) }}
        />
      ) : state === 'loading' ? (
        <Spinner size="md" />
      ) : (
        <KindGlyph kind={kind} />
      )}
      {state === 'offline' && offlineLabelPlacement === 'overlay' && (
        <span className="ds-thumb__state"><CircleAlert className="ds-icon ds-icon--sm" aria-hidden="true" focusable="false" />{stateLabel}</span>
      )}
      {children}
      {selected && <Check className="ds-icon ds-icon--sm ds-thumb__check" aria-hidden="true" focusable="false" />}
      {duration ? <span className="ds-thumb__dur">{duration}</span> : null}
    </span>
  )
}
