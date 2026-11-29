// An open / value state that the caller may own (controlled) or leave to the component (uncontrolled).
import { useCallback, useRef, useState } from 'react'

export function useControllable<T>(controlled: T | undefined, initial: T, onChange?: (value: T) => void): [T, (value: T) => void] {
  const [own, setOwn] = useState<T>(initial)
  const isControlled = controlled !== undefined
  const value = isControlled ? controlled : own
  const latest = useRef({ value, isControlled, onChange })
  latest.current = { value, isControlled, onChange }
  const set = useCallback((next: T) => {
    if (Object.is(next, latest.current.value)) return
    if (!latest.current.isControlled) setOwn(next)
    latest.current.onChange?.(next)
  }, [])
  return [value, set]
}
