// Reopen a panel from a single narrow column. The count describes a selection,
// not a toggle state. Include that context in the accessible name as well.
import { ChevronsLeft, ChevronsRight } from 'lucide-react'
import { cx } from '../base'
import { Badge } from './Badge'
import { Button, type ButtonProps } from './Button'

export interface EdgeTabProps extends Omit<ButtonProps, 'variant' | 'size' | 'icon' | 'iconRight' | 'block' | 'pressed' | 'children'> {
  side: 'left' | 'right'
  word: string
  tooltip: string
  badge?: string
}

export function EdgeTab({ side, word, badge, className, onKeyDown, ...rest }: EdgeTabProps) {
  return (
    <Button
      {...rest}
      variant="quiet"
      onKeyDown={(event) => {
        // Leave Space to native activation while focused, ahead of the editor's Play shortcut.
        if (event.key === ' ') event.stopPropagation()
        onKeyDown?.(event)
      }}
      className={cx('ds-edge-tab', `ds-edge-tab--${side}`, badge !== undefined && 'ds-edge-tab--counted', 'ds-focusable--inset', className)}
      icon={side === 'left' ? <ChevronsRight /> : <ChevronsLeft />}
    >
      {badge !== undefined && <Badge status="count" aria-hidden="true">{badge}</Badge>}
      <span className="ds-edge-tab__word">{word}</span>
    </Button>
  )
}
