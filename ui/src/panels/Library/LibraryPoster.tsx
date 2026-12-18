import { Thumb } from '../../ds/containers'
import type { LibItem } from '../../lib/client'
import { posterSrc, shortDur } from './model'
import { useMediaUrl } from '../../lib/MediaImage'

export interface LibraryPosterProps {
  item: LibItem
  failed: boolean
  onFail: (id: string) => void
  size?: 'sm' | 'md' | 'lg' | 'fluid'
  /** Show the duration badge (cards do; rows and the Details pane do not). */
  showDuration?: boolean
}

/** The item's picture on the shared Thumb: the poster, else the kind glyph (a missing source or a failed image). */
export function LibraryPoster({ item, failed, onFail, size = 'fluid', showDuration = false }: LibraryPosterProps) {
  const src = useMediaUrl(failed ? undefined : posterSrc(item) ?? undefined)
  return (
    <Thumb
      className="lb-poster"
      size={size}
      kind={item.type}
      src={src}
      alt={item.name}
      state={item.media_ok === false ? 'offline' : 'ready'}
      offlineLabelPlacement="adjacent"
      duration={showDuration && item.type !== 'image' ? shortDur(item.probe?.duration_ms) || undefined : undefined}
      onImageError={() => onFail(item.id)}
    />
  )
}
