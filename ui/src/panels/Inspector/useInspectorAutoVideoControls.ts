import { useMemo, useState } from 'react'
import { callVerb, type Project } from '../../lib/client'
import { layoutTrack } from '../Timeline/layout'
import { mediaBasename } from '../../lib/mediaPath'
import { ADJ_LOOKS } from './model'
import { clipLabels, failureText } from './inspectorFeedback'

export interface InspectorAutoVideoSelection {
  clip: {
    id: string
    recording?: { take: string }
  }
  trackId: string
}

interface InspectorAutoVideoControlsArgs {
  project: Project | null
  sel: InspectorAutoVideoSelection | null
}

const WAIT = 'Wait for the current operation to finish.'

export function useInspectorAutoVideoControls({ project, sel }: InspectorAutoVideoControlsArgs) {
  const [matchRef, setMatchRef] = useState('')
  const [zoomIntensity, setZoomIntensity] = useState(0.12)
  const [adjLook, setAdjLook] = useState('vignette')
  const [autoNote, setAutoNote] = useState<string | null>(null)
  const [autoBusy, setAutoBusy] = useState<'' | 'balance' | 'match' | 'zoom' | 'adjust'>('')

  const clearAutoNoteSoon = () => {
    setTimeout(() => setAutoNote(null), 5000)
  }

  const refCandidates = useMemo(() => {
    if (!project || !sel) return [] as { id: string; label: string }[]
    const out: { id: string; trackId: string; assetName: string }[] = []
    for (const t of project.tracks ?? []) {
      if (t.kind !== 'video') continue
      for (const c of t.clips ?? []) {
        if ('asset' in c && c.id !== sel.clip.id) {
          const asset = project.assets?.[c.asset] as { path?: string; name?: string } | undefined
          out.push({ id: c.id, trackId: t.id, assetName: mediaBasename(asset?.path ?? asset?.name ?? c.id) })
        }
      }
    }
    const labels = clipLabels(out)
    return out.map(({ id }) => ({ id, label: labels.get(id) ?? id }))
  }, [project, sel])

  const autoBalance = async () => {
    if (!sel) return
    if (autoBusy) { setAutoNote(WAIT); return }
    setAutoBusy('balance')
    setAutoNote(null)
    const r = await callVerb('edit.auto_balance', {
      clip: sel.clip.id,
      strength: 1.0,
      rationale: 'inspector: auto balance',
    })
    setAutoBusy('')
    if (r.ok) {
      setAutoNote('Balanced the color.')
      document.dispatchEvent(new CustomEvent('cut:show-composed'))
    } else {
      setAutoNote(failureText(r, 'The colors could not be balanced. Try again.'))
    }
    clearAutoNoteSoon()
  }

  const colorMatch = async () => {
    if (!sel || !matchRef) return
    if (autoBusy) { setAutoNote(WAIT); return }
    setAutoBusy('match')
    setAutoNote(null)
    const r = await callVerb('edit.color_match', {
      clip: sel.clip.id,
      reference: matchRef,
      strength: 1.0,
      rationale: `inspector: match color to ${matchRef}`,
    })
    setAutoBusy('')
    if (r.ok) {
      setAutoNote(`Matched the color to ${refCandidates.find((c) => c.id === matchRef)?.label ?? 'the other clip'}.`)
      document.dispatchEvent(new CustomEvent('cut:show-composed'))
    } else {
      setAutoNote(failureText(r, 'The color could not be matched. Try again.'))
    }
    clearAutoNoteSoon()
  }

  const autoZoom = async () => {
    if (!sel || sel.clip.recording) return
    if (autoBusy) { setAutoNote(WAIT); return }
    setAutoBusy('zoom')
    setAutoNote(null)
    const r = await callVerb('edit.auto_zoom', {
      clip: sel.clip.id,
      intensity: zoomIntensity,
      rationale: `inspector: auto zoom ${zoomIntensity}`,
    })
    setAutoBusy('')
    if (r.ok) {
      const n = (r.result as { count?: number } | undefined)?.count
      setAutoNote(typeof n === 'number' ? (n > 0 ? `Added ${n} zoom${n === 1 ? '' : 's'}.` : 'No clear emphasis was found, so no zoom was added.') : 'Zooms added.')
      document.dispatchEvent(new CustomEvent('cut:show-composed'))
    } else {
      setAutoNote(failureText(r, 'The zooms could not be added. Try again.'))
    }
    clearAutoNoteSoon()
  }

  const addAdjustment = async () => {
    if (!sel || !project) return
    if (autoBusy) { setAutoNote(WAIT); return }
    const track = (project.tracks ?? []).find((t) => t.id === sel.trackId)
    if (!track) {
      setAutoNote('The adjustment layer could not be added. Try again.')
      return
    }
    const item = layoutTrack(track).find((i) => i.id === sel.clip.id)
    if (!item) {
      setAutoNote('The adjustment layer could not be added. Try again.')
      return
    }
    const range_ms: [number, number] = [Math.round(item.startMs), Math.round(item.startMs + item.durMs)]
    const preset = ADJ_LOOKS.find((l) => l.key === adjLook) ?? ADJ_LOOKS[0]
    setAutoBusy('adjust')
    setAutoNote(null)
    const r = await callVerb('edit.adjustment', {
      range_ms,
      ...preset.look,
      rationale: `inspector: adjustment layer (${adjLook})`,
    })
    setAutoBusy('')
    if (r.ok) {
      setAutoNote(`Added the "${preset.label}" adjustment over this clip.`)
      document.dispatchEvent(new CustomEvent('cut:show-composed'))
    } else {
      setAutoNote(failureText(r, 'The adjustment layer could not be added. Try again.'))
    }
    clearAutoNoteSoon()
  }

  return {
    matchRef,
    zoomIntensity,
    adjLook,
    autoNote,
    autoBusy,
    refCandidates,
    setMatchRef,
    setZoomIntensity,
    setAdjLook,
    autoBalance,
    colorMatch,
    autoZoom,
    addAdjustment,
  }
}
