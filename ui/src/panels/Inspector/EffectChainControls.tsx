import { useEffect, useMemo, useRef, useState } from 'react'
import { callVerb, currentEditorProjectOrigin, type ClipEffect } from '../../lib/client'
import { messageWithNextStep } from '../../lib/jobFailureText'
import { Icon } from '../../icons'
import { Chip, IconButton } from '../../ds/controls'
import { useControl, type ControlAnswer } from '../../lib/availability'
import { clipEffectsOf } from './model'
import {
  effectParameterSummary,
  effectType,
  moveClipEffect,
  toggleClipEffect,
} from './effectChainModel'

export interface EffectOption {
  eff: ClipEffect
  label: string
  description?: string
}

interface EffectChainControlsProps {
  clipId: string
  effects: unknown
  kind: 'video' | 'audio'
  options: EffectOption[]
  extraOptions?: EffectOption[]
  onBusyChange?: (busy: boolean) => void
  onApplied?: () => void
}

interface QueuedChain {
  next: ClipEffect[]
  action: string
}

export default function EffectChainControls({
  clipId,
  effects,
  kind,
  options,
  extraOptions = [],
  onBusyChange,
  onApplied,
}: EffectChainControlsProps) {
  const canonical = clipEffectsOf(effects)
  const canonicalKey = JSON.stringify(canonical)
  const [displayEffects, setDisplayEffects] = useState<ClipEffect[]>(canonical)
  const [busy, setBusy] = useState(false)
  const [pending, setPending] = useState(0)
  const [error, setError] = useState<string | null>(null)
  const [showMore, setShowMore] = useState(false)

  const selectedClipRef = useRef(clipId)
  const confirmedRef = useRef<ClipEffect[]>(canonical)
  const projectedRef = useRef<ClipEffect[]>(canonical)
  const queueRef = useRef<QueuedChain[]>([])
  const drainRef = useRef<symbol | null>(null)
  const aliveRef = useRef(true)

  useEffect(() => {
    aliveRef.current = true
    return () => {
      aliveRef.current = false
      drainRef.current = null
      queueRef.current = []
      onBusyChange?.(false)
    }
  }, [])

  useEffect(() => {
    if (selectedClipRef.current !== clipId) {
      selectedClipRef.current = clipId
      drainRef.current = null
      queueRef.current = []
      setBusy(false)
      setPending(0)
      setError(null)
      setShowMore(false)
      onBusyChange?.(false)
    }
    if (drainRef.current === null) {
      confirmedRef.current = canonical
      projectedRef.current = canonical
      setDisplayEffects(canonical)
    }
  // canonicalKey is the stable semantic dependency; canonical is rebuilt on render.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [clipId, canonicalKey])

  const labels = useMemo(() => {
    const map = new Map<string, string>()
    for (const option of [...options, ...extraOptions]) map.set(effectType(option.eff), option.label)
    return map
  }, [options, extraOptions])

  const beginDrain = (targetClip: string) => {
    if (drainRef.current !== null) return
    const origin = currentEditorProjectOrigin()
    const drainId = Symbol('effect-chain')
    drainRef.current = drainId
    setBusy(true)
    onBusyChange?.(true)

    void (async () => {
      while (queueRef.current.length > 0) {
        const queued = queueRef.current[0]
        if (!queued) break
        let result
        try {
          result = await callVerb('edit.effect', {
            clip: targetClip,
            expected_project_origin_sha256: origin,
            effects: queued.next,
            rationale: `inspector: ${queued.action}`,
          })
        } catch {
          result = {
            ok: false,
            error: { code: 'request_failed', message: 'Cut did not answer.', cause: 'The effects could not be changed.', suggested_action: 'Try again.' },
          }
        }

        if (!aliveRef.current || drainRef.current !== drainId || selectedClipRef.current !== targetClip) return
        if (!result.ok) {
          queueRef.current = []
          projectedRef.current = confirmedRef.current
          setDisplayEffects(confirmedRef.current)
          setPending(0)
          setError(messageWithNextStep(result.error, 'The effects could not be changed.'))
          break
        }

        confirmedRef.current = queued.next
        queueRef.current.shift()
        setPending(queueRef.current.length)
        onApplied?.()
      }

      if (!aliveRef.current || drainRef.current !== drainId || selectedClipRef.current !== targetClip) return
      drainRef.current = null
      projectedRef.current = confirmedRef.current
      setDisplayEffects(confirmedRef.current)
      setBusy(false)
      onBusyChange?.(false)
    })()
  }

  const enqueue = (next: ClipEffect[], action: string) => {
    if (next === projectedRef.current) return
    projectedRef.current = next
    queueRef.current.push({ next, action })
    setDisplayEffects(next)
    setPending(queueRef.current.length)
    setError(null)
    beginDrain(clipId)
  }

  const toggle = (option: EffectOption) => {
    const type = effectType(option.eff)
    const removing = projectedRef.current.some((effect) => effectType(effect) === type)
    enqueue(
      toggleClipEffect(projectedRef.current, option.eff),
      `${removing ? 'remove' : 'add'} ${type}`,
    )
  }

  const removeAt = (index: number) => {
    const effect = projectedRef.current[index]
    if (!effect) return
    enqueue(
      projectedRef.current.filter((_, effectIndex) => effectIndex !== index),
      `remove ${effectType(effect)}`,
    )
  }

  const moveAt = (index: number, delta: -1 | 1) => {
    const effect = projectedRef.current[index]
    if (!effect) return
    enqueue(
      moveClipEffect(projectedRef.current, index, delta),
      `move ${effectType(effect)} ${delta < 0 ? 'up' : 'down'}`,
    )
  }

  // Inside a greyed group (a locked track, a running voice cleanup) this is the group's answer; ready otherwise.
  const answer = useControl('inspector-effect-chain', {})

  const renderChip = (option: EffectOption, extra = false) => {
    const type = effectType(option.eff)
    const on = displayEffects.some((effect) => effectType(effect) === type)
    return (
      <Chip
        key={`${extra ? 'extra' : 'primary'}:${type}`}
        pressed={on}
        data-cut-action="inspector-effect-toggle"
        data-cut-effect-on={on ? 'true' : 'false'}
        data-cut-inspector-effect={kind === 'video' ? type : undefined}
        data-cut-inspector-audio-effect={kind === 'audio' ? type : undefined}
        availability={answer}
        tooltip={option.description}
        onClick={() => toggle(option)}
      >
        {option.label}
      </Chip>
    )
  }

  return (
    <div
      className="insp__effect-chain"
      data-cut-effect-chain={kind}
      data-cut-effect-chain-busy={busy ? 'true' : 'false'}
      data-cut-effect-chain-pending={pending}
      aria-busy={busy}
    >
      <div className="insp__group-title insp__group-title--sub">Current chain</div>
      {displayEffects.length > 0 ? (
        <ul className="insp__list" data-cut-effect-chain-list>
          {displayEffects.map((effect, index) => {
            const type = effectType(effect)
            const label = labels.get(type) ?? type.replaceAll('_', ' ')
            return (
              <li className="insp__list-row" data-cut-effect-chain-item={type} key={`${type}:${index}`}>
                <span className="insp__chain-copy">
                  <span className="insp__list-label">{index + 1}. {label}</span>
                  <span className="insp__chain-params">{effectParameterSummary(effect)}</span>
                </span>
                <span className="insp__chain-actions">
                  <EffectMove direction="up" type={type} label={label} first={index === 0} last={index === displayEffects.length - 1} answer={answer} onMove={() => moveAt(index, -1)} />
                  <EffectMove direction="down" type={type} label={label} first={index === 0} last={index === displayEffects.length - 1} answer={answer} onMove={() => moveAt(index, 1)} />
                  <IconButton size="xs" label={`Remove ${label}`} icon={<Icon name="trash" size={14} />}
                    data-cut-action="inspector-effect-remove" data-cut-effect-chain-remove={type}
                    availability={answer} onClick={() => removeAt(index)} />
                </span>
              </li>
            )
          })}
        </ul>
      ) : (
        <p className="insp__hint" data-cut-effect-chain-empty>No clip effects</p>
      )}

      <div className="insp__group-title insp__group-title--sub">Add effects</div>
      <div className="insp__effects" data-cut-inspector-effects={kind === 'video' ? '' : undefined}
        data-cut-inspector-audio-effects={kind === 'audio' ? '' : undefined}>
        {options.map((option) => renderChip(option))}
        {extraOptions.length > 0 && (
          <Chip data-cut-action="inspector-effects-more" data-cut-inspector-effects-more
            availability={answer} tooltip={`${extraOptions.length} more effects`}
            onClick={() => setShowMore((value) => !value)}>
            {showMore ? 'Fewer effects' : `More effects… (${extraOptions.length})`}
          </Chip>
        )}
      </div>
      {showMore && extraOptions.length > 0 && (
        <div className="insp__effects" data-cut-inspector-effects-extra>
          {extraOptions.map((option) => renderChip(option, true))}
        </div>
      )}
      {busy && <p className="insp__hint" data-cut-effect-chain-status>Applying {pending} change{pending === 1 ? '' : 's'}…</p>}
      {error && <p className="insp__hint insp__hint--error" role="alert" data-cut-effect-chain-error>{error}</p>}
    </div>
  )
}

/** One Move up / Move down arrow. Own component so the first and last effect each get their own
 *  answer ("This effect is already first/last."); a chain answer (a locked track, a running
 *  cleanup) wins. */
function EffectMove({ direction, type, label, first, last, answer, onMove }: {
  direction: 'up' | 'down'
  type: string
  label: string
  first: boolean
  last: boolean
  answer: ControlAnswer
  onMove: () => void
}) {
  const up = direction === 'up'
  const upAnswer = useControl('inspector-effect-up', { 'inspector.effect-first': first })
  const downAnswer = useControl('inspector-effect-down', { 'inspector.effect-last': last })
  const own = up ? upAnswer : downAnswer
  return up ? (
    <IconButton size="xs" label={`Move ${label} up`} icon={<Icon name="chevronUp" size={14} />}
      data-cut-action="inspector-effect-up" data-cut-effect-chain-move-up={type}
      availability={answer.state !== 'ready' ? answer : own} onClick={onMove} />
  ) : (
    <IconButton size="xs" label={`Move ${label} down`} icon={<Icon name="chevronDown" size={14} />}
      data-cut-action="inspector-effect-down" data-cut-effect-chain-move-down={type}
      availability={answer.state !== 'ready' ? answer : own} onClick={onMove} />
  )
}
