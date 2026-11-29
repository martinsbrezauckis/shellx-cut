// The close button of a dialog, a drawer, a popover or a highlight chip: the controls family's IconButton
// (quiet, the X glyph) with the part name `close`. One button look for the whole layer; this file only fixes the
// glyph, the part and the name. A Close that is greyed shows its rule's sentence and never acts (IconButton's
// availability). `ds-close` stays as a hook class for tests and callers; it carries no rules of its own.
import { X } from 'lucide-react'
import type { ComponentProps } from 'react'
import { cx } from '../base'
import { IconButton } from '../controls'

export interface CloseButtonProps extends Omit<ComponentProps<typeof IconButton>, 'icon' | 'glyph' | 'variant' | 'children'> {
  /** The name of the button (assistive technology and tooltip). */
  label: string
}

export function CloseButton({ label, size = 'sm', className, ...rest }: CloseButtonProps) {
  return (
    <IconButton
      data-cut-part="close"
      {...rest}
      label={label}
      size={size}
      icon={<X className="ds-icon" aria-hidden="true" />}
      className={cx('ds-close', className)}
    />
  )
}
