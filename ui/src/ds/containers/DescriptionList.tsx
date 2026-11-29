// DescriptionList, "Key / value list" (design "Key / value list"): facts about ONE thing (a clip's details,
// a service's status, the About page). A native <dl>: assistive technology reads term and description as a pair.
// The key is a caption in the secondary ink, the value the control text; ids and paths are `mono`; a value that
// does not fit wraps anywhere (a long path never widens the panel). A long value can carry a copy button: the
// CALLER does the copying (`onCopy`), because only the caller knows what text to put on the clipboard and what to
// tell the person afterwards ("Path copied"); the button is wired through the shared availability layer.
//
//   <DescriptionList items={[{ label: 'Codec', value: 'H.264' }, { label: 'Source', value: path, mono: true, onCopy: () => copy(path) }]} />
// Default text: `copyLabel` ("Copy"), spoken as "Copy <key>" when the key is plain text.
//
// FactList: the same <dl> for a list of PLAIN FACTS that has no control at all (a name and a value per row, no copy button). It is a display
// component for the coverage audit (nothing to operate, so a use needs no id); a list whose rows draw a copy button is a DescriptionList.
//   <FactList label="Advanced details" items={[{ label: 'Engine', value: 'cutd 0.6.200' }, { label: 'Path', value: path, mono: true }]} />

import { Copy } from 'lucide-react'
import type { HTMLAttributes, ReactNode, Ref } from 'react'
import type { ControlAnswer } from '../../lib/availability'
import { cx, useControlAvailability } from '../base'

export interface DescriptionItem {
  key?: string
  label: ReactNode
  value: ReactNode
  /** Ids, paths, hashes: the mono type. */
  mono?: boolean
  /** Draws a copy button after the value. */
  onCopy?: () => void
  /** The copy button's own answer (a rule can grey it). */
  availability?: ControlAnswer
}

export interface DescriptionListProps extends HTMLAttributes<HTMLDListElement> {
  ref?: Ref<HTMLDListElement>
  items: readonly DescriptionItem[]
  copyLabel?: string
}

/** What a copy button puts on its element (see useRow in List.tsx for why this is a hook of its own). */
export function useCopyButton(item: DescriptionItem, copyLabel: string) {
  const name = typeof item.label === 'string' ? `${copyLabel} ${item.label}` : copyLabel
  return useControlAvailability(
    { availability: item.availability, reason: 'tooltip', tip: { label: name } },
    { type: 'button' as const, 'aria-label': name, onClick: item.onCopy },
  )
}

function CopyButton({ item, copyLabel }: { item: DescriptionItem; copyLabel: string }) {
  const av = useCopyButton(item, copyLabel)
  return (
    <>
      <button {...av.props} data-cut-part="copy" data-cut-part-key={typeof item.label === 'string' ? item.label : undefined} className="ds-dl__copy ds-focusable ds-greyable">
        <Copy className="ds-icon ds-icon--sm" aria-hidden="true" focusable="false" />
      </button>
      {av.tooltip}
    </>
  )
}

export interface FactItem {
  key?: string
  label: ReactNode
  value: ReactNode
  mono?: boolean
}
export interface FactListProps extends HTMLAttributes<HTMLDListElement> {
  ref?: Ref<HTMLDListElement>
  items: readonly FactItem[]
}

/** Plain facts, no control: the same markup and classes as DescriptionList without its copy button. */
export function FactList({ items, className, ref, ...rest }: FactListProps) {
  return (
    <dl {...rest} ref={ref} className={cx('ds-dl', className)}>
      {items.map((item, index) => (
        <div className="ds-dl__row" key={item.key ?? (typeof item.label === 'string' ? item.label : index)}>
          <dt className="ds-dl__key">{item.label}</dt>
          <dd className={cx('ds-dl__value', item.mono && 'ds-dl__value--mono')}>
            <span className="ds-dl__text">{item.value}</span>
          </dd>
        </div>
      ))}
    </dl>
  )
}

export function DescriptionList({ items, copyLabel = 'Copy', className, ref, ...rest }: DescriptionListProps) {
  return (
    <dl {...rest} ref={ref} className={cx('ds-dl', className)}>
      {items.map((item, index) => (
        <div className="ds-dl__row" key={item.key ?? (typeof item.label === 'string' ? item.label : index)}>
          <dt className="ds-dl__key">{item.label}</dt>
          <dd className={cx('ds-dl__value', item.mono && 'ds-dl__value--mono')}>
            <span className="ds-dl__text">{item.value}</span>
            {item.onCopy ? <CopyButton item={item} copyLabel={copyLabel} /> : null}
          </dd>
        </div>
      ))}
    </dl>
  )
}
