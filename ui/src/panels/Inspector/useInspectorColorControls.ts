import { useCallback, useEffect, useRef, useState } from 'react'
import { callVerb, type ClipGrade, type ClipGradeWindow, type ColorSpace, type Project } from '../../lib/client'
import { failureText } from './inspectorFeedback'
import {
  COLOR_SPACES,
  GRADE_STACK_LAYERS,
  WINDOW_LOOKS,
  WINDOW_REGIONS,
  colorSpaceFromInput,
  toGradeLayer,
} from './model'

export interface InspectorColorSelection {
  clip: {
    id: string
    grade?: ClipGrade | null
    grade_stack?: ClipGrade[]
    grade_windows?: ClipGradeWindow[]
    input_color_space?: ColorSpace
  }
}

interface InspectorColorControlsArgs {
  project: Project | null
  sel: InspectorColorSelection | null
}

export function useInspectorColorControls({ project, sel }: InspectorColorControlsArgs) {
  const [colorBusy, setColorBusy] = useState(false)
  // Which of this hook's calls is running: the button that started it shows its own busy state.
  const [colorWork, setColorWork] = useState<'' | 'space' | 'input' | 'save' | 'apply' | 'layer' | 'window'>('')
  const colorEditPending = useRef(false)
  const colorEditRefused = useRef(false)
  const [colorNote, setColorNote] = useState<string | null>(null)
  const [presets, setPresets] = useState<{ name: string }[]>([])
  const [selPreset, setSelPreset] = useState('')
  const [saveName, setSaveName] = useState('')
  const [stackLayer, setStackLayer] = useState('contrast')
  const [winRegion, setWinRegion] = useState('center')
  const [winLook, setWinLook] = useState('brighten')

  const WAIT_COLOR = 'Wait for the current color edit to finish.'

  const clearColorNoteSoon = () => {
    setTimeout(() => setColorNote(null), 5000)
  }

  const setProjectSpace = async (field: 'working' | 'output', value: ColorSpace) => {
    setColorBusy(true); setColorWork('space')
    setColorNote(null)
    const base = field === 'working' ? { working: value } : { output: value }
    const r = await callVerb('project.color', { ...base, rationale: `inspector: ${field} space -> ${value}` })
    setColorBusy(false); setColorWork('')
    if (r.ok) {
      setColorNote(`${field === 'working' ? 'Working' : 'Output'} color space set to ${COLOR_SPACES.find((c) => c.value === value)?.label ?? value}.`)
      document.dispatchEvent(new CustomEvent('cut:show-composed'))
    } else {
      setColorNote(failureText(r, 'The color space could not be changed. Try again.'))
    }
    clearColorNoteSoon()
  }

  const setClipInputSpace = async (value: string) => {
    if (!sel) return
    const input = value ? colorSpaceFromInput(value) : null
    if (value && !input) {
      setColorNote('The input color space could not be changed. Try again.')
      clearColorNoteSoon()
      return
    }
    setColorBusy(true); setColorWork('input')
    setColorNote(null)
    const args = input ? { clip: sel.clip.id, input } : { clip: sel.clip.id }
    const r = await callVerb('edit.color_space', { ...args, rationale: `inspector: input space -> ${value || 'clear'}` })
    setColorBusy(false); setColorWork('')
    if (r.ok) {
      setColorNote(value ? `Input color space set to ${COLOR_SPACES.find((c) => c.value === value)?.label ?? value}.` : 'Input color space cleared.')
      document.dispatchEvent(new CustomEvent('cut:show-composed'))
    } else {
      setColorNote(failureText(r, 'The input color space could not be changed. Try again.'))
    }
    clearColorNoteSoon()
  }

  const reloadPresets = useCallback(async (signal?: AbortSignal) => {
    try {
      const r = await callVerb('grade.list', {}, signal)
      if (signal?.aborted || !r.ok) return
      const ps = ((r.result as { presets?: { name: string }[] } | undefined)?.presets ?? []).map((p) => ({ name: p.name }))
      setPresets(ps)
      setSelPreset((cur) => (cur && ps.some((p) => p.name === cur) ? cur : ps[0]?.name ?? ''))
    } catch {
      if (!signal?.aborted) setColorNote('The saved looks could not be loaded. Try again.')
    }
  }, [])

  useEffect(() => {
    const controller = new AbortController()
    void reloadPresets(controller.signal)
    return () => controller.abort()
  }, [reloadPresets, project?.name])

  const saveLook = async () => {
    if (!sel || colorBusy) return
    const name = saveName.trim() || `look ${presets.length + 1}`
    setColorBusy(true); setColorWork('save')
    setColorNote(null)
    const r = await callVerb('grade.save', { clip: sel.clip.id, name, rationale: `inspector: save look "${name}"` })
    setColorBusy(false); setColorWork('')
    if (r.ok) {
      setSaveName('')
      setSelPreset(name)
      setColorNote(`Saved the look "${name}".`)
      await reloadPresets()
    } else {
      setColorNote(failureText(r, 'The look could not be saved. Try again.'))
    }
    clearColorNoteSoon()
  }

  const applyLook = async () => {
    if (!sel || !selPreset || colorBusy) return
    setColorBusy(true); setColorWork('apply')
    setColorNote(null)
    const r = await callVerb('grade.apply', { clip: sel.clip.id, name: selPreset, rationale: `inspector: apply look "${selPreset}"` })
    setColorBusy(false); setColorWork('')
    if (r.ok) {
      setColorNote(`Applied the look "${selPreset}".`)
      document.dispatchEvent(new CustomEvent('cut:show-composed'))
    } else {
      setColorNote(failureText(r, 'The look could not be applied. Try again.'))
    }
    clearColorNoteSoon()
  }

  // The rendered selection can lag a successful write. Read the authoritative
  // clip and bind the replacement to that snapshot's revision.
  const freshColorClip = async (clipId: string) => {
    const result = await callVerb('project.state', {})
    if (!result.ok || !result.result?.project_revision) throw new Error('The clip could not be refreshed. Try again.')
    const current = result.result
    if (project?.project_identity && JSON.stringify(project.project_identity) !== JSON.stringify(current.project_identity)) {
      throw new Error('The project changed. Select the clip and try again.')
    }
    for (const track of current.tracks ?? []) {
      const clip = track.clips?.find((item) => 'id' in item && item.id === clipId)
      if (clip && 'asset' in clip) return { clip, revision: current.project_revision }
    }
    throw new Error('The clip is no longer available. Select it and try again.')
  }

  const stackBase = (clip: InspectorColorSelection['clip']): (ClipGrade | Partial<ClipGrade>)[] => {
    const st = clip.grade_stack ?? []
    return st.length ? st : clip.grade ? [clip.grade] : []
  }

  const editStack = async (kind: 'add' | 'remove', idx?: number) => {
    if (!sel) return
    if (colorBusy || colorEditPending.current) {
      colorEditRefused.current = true
      setColorNote(WAIT_COLOR)
      return
    }
    const selected = sel.clip
    const preset = GRADE_STACK_LAYERS.find((l) => l.key === stackLayer) ?? GRADE_STACK_LAYERS[0]
    colorEditPending.current = true
    colorEditRefused.current = false
    setColorBusy(true); setColorWork('layer')
    setColorNote(null)
    try {
      const { clip, revision } = await freshColorClip(selected.id)
      const base = stackBase(clip)
      if (kind === 'remove' && (idx === undefined || idx < 0 || idx >= base.length || JSON.stringify(stackBase(selected).map(toGradeLayer)) !== JSON.stringify(base.map(toGradeLayer)))) {
        throw new Error('The layers changed. Wait for the list to refresh, then try again.')
      }
      const grades = (kind === 'add' ? [...base, preset.grade] : base.filter((_, i) => i !== idx)).map(toGradeLayer)
      const r = await callVerb('edit.grade_stack', {
        clip: selected.id, grades, expected_project_origin_sha256: project?.project_identity?.origin_path_sha256, request_id: `inspector-color-${crypto.randomUUID()}`, expected_revision: revision,
        rationale: kind === 'add' ? `inspector: add grade layer (${preset.label})` : `inspector: remove grade layer ${idx! + 1}`,
      })
      if (!r.ok) throw new Error(failureText(r, 'The grade layers could not be changed. Try again.'))
      if (!colorEditRefused.current) setColorNote(kind === 'add' ? `Added a grade layer (${grades.length} total).` : grades.length ? `Removed a grade layer (${grades.length} left).` : 'Removed the last grade layer.')
      document.dispatchEvent(new CustomEvent('cut:show-composed'))
    } catch (error) {
      setColorNote(error instanceof Error ? error.message : 'The grade layers could not be changed. Try again.')
    } finally {
      colorEditPending.current = false
      setColorBusy(false); setColorWork('')
      clearColorNoteSoon()
    }
  }

  const addStackLayer = () => editStack('add')
  const removeStackLayer = (idx: number) => editStack('remove', idx)

  const clipWindows: ClipGradeWindow[] = sel?.clip.grade_windows ?? []

  const addWindow = async () => {
    if (!sel || colorBusy) return
    const region = WINDOW_REGIONS.find((r) => r.key === winRegion) ?? WINDOW_REGIONS[0]
    const look = WINDOW_LOOKS.find((l) => l.key === winLook) ?? WINDOW_LOOKS[0]
    setColorBusy(true); setColorWork('window')
    setColorNote(null)
    const r = await callVerb('edit.grade_window', {
      clip: sel.clip.id,
      shape: region.shape,
      points: region.points,
      feather: 0.08,
      ...toGradeLayer(look.grade),
      rationale: `inspector: power window ${region.label} / ${look.label}`,
    })
    setColorBusy(false); setColorWork('')
    if (r.ok) {
      setColorNote(`Added a ${region.label.toLowerCase()} power window (${look.label}).`)
      document.dispatchEvent(new CustomEvent('cut:show-composed'))
    } else {
      setColorNote(failureText(r, 'The power window could not be added. Try again.'))
    }
    clearColorNoteSoon()
  }

  const removeWindow = async (idx: number) => {
    if (!sel) return
    if (colorBusy || colorEditPending.current) {
      colorEditRefused.current = true
      setColorNote(WAIT_COLOR)
      return
    }
    colorEditPending.current = true
    colorEditRefused.current = false
    setColorBusy(true); setColorWork('window')
    setColorNote(null)
    try {
      const { clip, revision } = await freshColorClip(sel.clip.id)
      const windows = clip.grade_windows ?? []
      if (idx < 0 || idx >= windows.length || JSON.stringify(clipWindows) !== JSON.stringify(windows)) {
        throw new Error('The windows changed. Wait for the list to refresh, then try again.')
      }
      const r = await callVerb('edit.grade_window', {
        clip: sel.clip.id, remove_index: idx, expected_project_origin_sha256: project?.project_identity?.origin_path_sha256, request_id: `inspector-color-${crypto.randomUUID()}`, expected_revision: revision,
        rationale: `inspector: remove power window ${idx + 1}`,
      })
      if (!r.ok) throw new Error(failureText(r, 'The power window could not be removed. Try again.'))
      if (!colorEditRefused.current) setColorNote(windows.length > 1 ? `Removed a power window (${windows.length - 1} left).` : 'Removed the last power window.')
      document.dispatchEvent(new CustomEvent('cut:show-composed'))
    } catch (error) {
      setColorNote(error instanceof Error ? error.message : 'The power window could not be removed. Try again.')
    } finally {
      colorEditPending.current = false
      setColorBusy(false); setColorWork('')
      clearColorNoteSoon()
    }
  }

  const clearWindows = async () => {
    if (!sel || colorBusy) return
    setColorBusy(true); setColorWork('window')
    setColorNote(null)
    const r = await callVerb('edit.grade_window', { clip: sel.clip.id, enabled: false, rationale: 'inspector: clear all power windows' })
    setColorBusy(false); setColorWork('')
    if (r.ok) {
      setColorNote('Cleared all power windows.')
      document.dispatchEvent(new CustomEvent('cut:show-composed'))
    } else {
      setColorNote(failureText(r, 'The power windows could not be cleared. Try again.'))
    }
    clearColorNoteSoon()
  }

  return {
    colorBusy,
    colorWork,
    colorNote,
    presets,
    selPreset,
    saveName,
    stackLayer,
    winRegion,
    winLook,
    clipWindows,
    setSelPreset,
    setSaveName,
    setStackLayer,
    setWinRegion,
    setWinLook,
    setProjectSpace,
    setClipInputSpace,
    saveLook,
    applyLook,
    addStackLayer,
    removeStackLayer,
    addWindow,
    removeWindow,
    clearWindows,
  }
}
