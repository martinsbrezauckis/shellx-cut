import { Disclosure } from '../../ds/containers'

export interface ResultItem {
  label: string
  value: string | number
}

/** A plain label and value list (display only: no control in it). */
export function ResultList({ items, ...rest }: { items: readonly ResultItem[] } & Record<`data-${string}`, string | true | undefined>) {
  return (
    <dl className="gt-result" {...rest}>
      {items.map((item) => (
        <div className="gt-result__row" key={item.label}>
          <dt>{item.label}</dt>
          <dd>{item.value}</dd>
        </div>
      ))}
    </dl>
  )
}

/** A finished run: the plain sentence stays in the caller's place; the technical list
 *  (undo point, steps, ids) sits behind a collapsed "Details" and stays in the page
 *  for the agent and the tests. `listProps` carries the caller's `data-cut-*` id of the list. */
export default function ResultDetails({ items, listProps }: {
  items: readonly ResultItem[]
  listProps: Record<`data-${string}`, string | true>
}) {
  return (
    <Disclosure variant="details" title="Details" keepMounted data-cut-generate-result-details>
      <ResultList items={items} {...listProps} />
    </Disclosure>
  )
}
