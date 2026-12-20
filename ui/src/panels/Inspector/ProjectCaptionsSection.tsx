import { useEffect, useMemo, useState } from 'react'
import { Availability, AvailabilityGroup, availabilitySentence, useAvailability, useControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import { textTraits } from '../../ds/base'
import { ColorSwatch, ColorSwatches, Select, TextField } from '../../ds/inputs'
import { failureText } from './inspectorFeedback'
import { callVerb, type CaptionStyle, type Project } from '../../lib/client'
import { pickSubtitle } from '../../lib/tauri'
import {
  CAPTION_CARD_MS,
  CAPTION_POSITIONS,
  TRANSLATE_LANGS,
  captionPositionFromInput,
  type CaptionPosition,
} from './model'
import CaptionBulkSection from './CaptionBulkSection'
import { Hint } from '../../components/Hint'
import { TranslationLicenceNote } from '../../components/DownloadLicenceNotes'

interface ProjectCaptionsSectionProps {
  project: Project | null
  playheadMs: number
  onSeek: (atMs: number) => void
}

const CAPTION_COLOR_PRESETS = [
  { name: 'White', value: '#ffffff' },
  { name: 'Yellow', value: '#ffe14d' },
  { name: 'Mint', value: '#33cc88' },
] as const

export default function ProjectCaptionsSection({ project, playheadMs, onSeek }: ProjectCaptionsSectionProps) {
  const importAvailability = useAvailability('shell.desktop')
  const [capText, setCapText] = useState('')
  const [capPos, setCapPos] = useState<CaptionPosition>('bottom')
  const [capColor, setCapColor] = useState('#ffffff')
  const [capColorDraft, setCapColorDraft] = useState('#ffffff')
  const setCaptionColor = (value: string) => {
    setCapColorDraft(value)
    if (/^#[0-9a-fA-F]{6}$/.test(value)) setCapColor(value.toLowerCase())
  }
  // Keep the user's draft while typing. Clamping each intermediate digit turns
  // a valid entry such as 105 into 200 before the final digit can arrive.
  const [capSizeDraft, setCapSizeDraft] = useState('64')
  const capSize = Math.max(12, Math.min(200, Number(capSizeDraft) || 64))
  const [capNote, setCapNote] = useState<string | null>(null)
  const [transTargetLang, setTransTargetLang] = useState('es')
  const [transBusy, setTransBusy] = useState<'' | 'captions' | 'transcript'>('')
  const [transNote, setTransNote] = useState<string | null>(null)

  const hasCaptionSource = useMemo(
    () => (project?.tracks ?? []).some((t) => t.kind === 'caption' && t.id !== 'txt1' && (t.clips?.length ?? 0) > 0),
    [project],
  )
  const textCardTarget = `txt_${capPos}`
  const textCardCount = (project?.tracks ?? []).filter((t) => t.id === 'txt1')
    .flatMap((t) => t.clips ?? []).filter((clip) => 'style_ref' in clip && clip.style_ref === textCardTarget).length
  const speechTracks = (project?.tracks ?? []).filter((t) => t.kind === 'caption' && t.id !== 'txt1' && (t.clips?.length ?? 0) > 0)
  const [lookTarget, setLookTarget] = useState('')
  const selectedLookTarget = lookTarget === 'all' || speechTracks.some((track) => track.id === lookTarget)
    ? lookTarget : (speechTracks[0]?.id ?? 'all')

  const transcribedAssetIds = useMemo(
    () => Object.entries(project?.assets ?? {})
      .filter(([, a]) => !!(a as { transcript?: unknown }).transcript)
      .map(([id]) => id),
    [project],
  )
  const translateTranscriptAsset = transcribedAssetIds[0] ?? ''
  const hasTranscript = translateTranscriptAsset !== ''
  const addCaptionText = async () => {
    const text = capText.trim()
    if (!text) { setCapNote('Type the caption text first.'); return }
    const start = Math.max(0, Math.round(playheadMs))
    const r = await callVerb('captions.add_text', {
      text,
      range_ms: [start, start + CAPTION_CARD_MS],
      position: capPos,
      rationale: 'inspector: add caption text card',
    })
    if (r.ok) {
      setCapText('')
      setCapNote(`Added a caption at ${(start / 1000).toFixed(1)} s.`)
      document.dispatchEvent(new CustomEvent('cut:show-composed'))
    } else {
      setCapNote(failureText(r, 'The caption could not be added. Try again.'))
    }
    setTimeout(() => setCapNote(null), 4000)
  }

  const applyCaptionStyle = async () => {
    if (!textCardCount) {
      setCapNote(`No ${capPos} text cards use this style. Add a text card first, or use the gallery for speech captions.`)
      return
    }
    const r = await callVerb('captions.set_style', {
      ref: textCardTarget,
      style: { font: 'Inter', size: capSize, color: capColor, pos: capPos },
      rationale: 'inspector: set caption style',
    })
    setCapNote(r.ok ? `Updated ${textCardCount} ${capPos} text card${textCardCount === 1 ? '' : 's'}.` : failureText(r, 'The style could not be set. Try again.'))
    setTimeout(() => setCapNote(null), 4000)
  }

  // Caption STYLE GALLERY (the grade-gallery pattern): saved looks +
  // built-in catalog from captions.list_styles; Save snapshots the CURRENT
  // panel style (inline — no need to Set style first); Apply restyles every
  // caption in the project (apply_style with ref omitted).
  const [lookName, setLookName] = useState('')
  const [lookPick, setLookPick] = useState('')
  const [looks, setLooks] = useState<Array<{ name: string; builtin: boolean; style: CaptionStyle }>>([])
  const reloadLooks = async (signal?: AbortSignal) => {
    try {
      const r = await callVerb('captions.list_styles', {}, signal)
      if (!signal?.aborted && r.ok) setLooks((r.result as { presets?: typeof looks })?.presets ?? [])
    } catch {
      if (!signal?.aborted) setCapNote('The caption styles could not be loaded. Try again.')
    }
  }
  useEffect(() => {
    if (!project) return
    const controller = new AbortController()
    void reloadLooks(controller.signal)
    return () => controller.abort()
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [project?.name])

  const saveLook = async () => {
    const name = lookName.trim()
    if (!name) return
    const r = await callVerb('captions.save_style', {
      name,
      style: { font: 'Inter', size: capSize, color: capColor, pos: capPos },
      rationale: 'inspector: save caption look',
    })
    setCapNote(r.ok ? `Saved the look "${name}".` : failureText(r, 'The look could not be saved. Try again.'))
    if (r.ok) {
      setLookName('')
      void reloadLooks()
    }
    setTimeout(() => setCapNote(null), 4000)
  }

  const applyLook = async () => {
    if (!lookPick) return
    const r = await callVerb('captions.apply_style', { name: lookPick,
      ...(selectedLookTarget === 'all' ? {} : { track: selectedLookTarget }),
      rationale: 'inspector: apply caption look' })
    if (r.ok) {
      setCapNote(selectedLookTarget === 'all' ? `Applied "${lookPick}" to all captions and text cards.` : `Applied "${lookPick}" to speech captions on ${selectedLookTarget}.`)
      document.dispatchEvent(new CustomEvent('cut:show-composed'))
    } else {
      setCapNote(failureText(r, 'The look could not be applied. Try again.'))
    }
    setTimeout(() => setCapNote(null), 4000)
  }

  const importCaptions = async () => {
    if (importAvailability.state === 'absent') {
      setCapNote(availabilitySentence('shell.desktop'))
      return
    }
    const path = await pickSubtitle()
    if (!path) return
    setCapNote('Importing captions…')
    const r = await callVerb('captions.import', {
      path, rationale: 'inspector: import subtitle file',
      expected_project_origin_sha256: project?.project_identity?.origin_path_sha256,
    })
    if (r.ok) {
      const n = (r.result as { caption_count?: number } | undefined)?.caption_count
      setCapNote(typeof n === 'number' ? `Imported ${n} captions.` : 'Captions imported.')
      document.dispatchEvent(new CustomEvent('cut:show-composed'))
    } else {
      setCapNote(failureText(r, 'Captions could not be imported. Try again.'))
    }
    setTimeout(() => setCapNote(null), 4000)
  }

  const translateCaptions = async () => {
    if (transBusy) return
    setTransBusy('captions')
    setTransNote('Translating captions…')
    const r = await callVerb('captions.translate', { target_lang: transTargetLang, mode: 'track', position: 'top', rationale: 'inspector: translate captions' })
    setTransBusy('')
    if (r.ok) {
      const n = (r.result as { cues_translated?: number } | undefined)?.cues_translated
      setTransNote(typeof n === 'number' ? `Translated ${n} caption${n === 1 ? '' : 's'}.` : 'Captions translated.')
      document.dispatchEvent(new CustomEvent('cut:show-composed'))
    } else {
      setTransNote(failureText(r, 'Captions could not be translated. Try again.'))
    }
    setTimeout(() => setTransNote(null), 8000)
  }

  const translateTranscript = async () => {
    if (transBusy) return
    if (!transcribedAssetIds.length) {
      setTransNote('Transcribe a clip first.')
      setTimeout(() => setTransNote(null), 8000)
      return
    }
    setTransBusy('transcript')
    setTransNote('Translating the transcript…')
    let lastError = 'The transcript could not be translated. Try again.'
    for (const asset of transcribedAssetIds) {
      const r = await callVerb('transcript.translate', { asset, target_lang: transTargetLang, rationale: 'inspector: translate transcript' })
      if (r.ok) {
        setTransBusy('')
        const n = (r.result as { segments_translated?: number } | undefined)?.segments_translated
        setTransNote(typeof n === 'number' ? `Translated ${n} segment${n === 1 ? '' : 's'}.` : 'Transcript translated.')
        setTimeout(() => setTransNote(null), 8000)
        return
      }
      lastError = failureText(r, 'The transcript could not be translated. Try again.')
      if (!/(has no words|nothing to translate|silent footage|0-word transcript)/i.test(r.error?.message ?? '')) break
      lastError = 'This transcript has no words to translate.'
    }
    setTransBusy('')
    setTransNote(lastError)
    setTimeout(() => setTransNote(null), 8000)
  }

  const addAnswer = useControl('caption-add', { 'field.required-missing': !capText.trim() })
  const saveLookAnswer = useControl('caption-style-save', { 'field.required-missing': !lookName.trim() })
  const applyLookAnswer = useControl('caption-style-apply', { 'inspector.pick-caption-look': !lookPick })
  const translateCaptionsAnswer = useControl('translate-captions', {
    'operation.running': transBusy === 'transcript',
    'inspector.no-captions': !hasCaptionSource,
  })
  const translateTranscriptAnswer = useControl('translate-transcript', {
    'operation.running': transBusy === 'captions',
    'transcript.none': !hasTranscript,
  })

  // With no project the Inspector says so once ("Open or create a project first."): nothing of this section is drawn.
  if (!project) return null

  return (
    <div className="insp__group" data-cut-inspector-group="captions">
      <div className="insp__group-title">Captions</div>
      <div className="insp__field">
        <TextField prose
          data-cut-caption-text
          aria-label="Caption text"
          placeholder="Caption text…"
          value={capText}
          onChange={(e) => setCapText(e.target.value)}
          onKeyDown={(e) => { if (e.key === 'Enter') void addCaptionText() }}
        />
      </div>
      <div className="insp__row">
        <Select
          data-cut-caption-position
          aria-label="Where the caption card sits"
          value={capPos}
          options={CAPTION_POSITIONS.map(({ pos, label }) => ({ value: pos, label }))}
          onChange={(value) => setCapPos(captionPositionFromInput(value, capPos))}
        />
        <Button
          data-cut-caption-add
          data-cut-action="caption-add"
          tooltip="Place this text as a caption card at the playhead"
          availability={addAnswer}
          onClick={() => void addCaptionText()}
        >Add caption at playhead</Button>
      </div>
      <Availability rule="shell.desktop">
        <div className="insp__row">
          <Button
            data-cut-action="caption-import"
            data-cut-caption-import
            tooltip="Import an existing SRT, VTT or ASS subtitle file as caption clips"
            onClick={() => void importCaptions()}
          >Import captions (SRT/VTT)…</Button>
        </div>
      </Availability>
      <CaptionBulkSection project={project} onSeek={onSeek} />
      <div className="insp__group-title insp__group-title--sub">Style</div>
      <div className="insp__row">
        <Hint as="label" className="insp__inline" tip="Caption text color">
          <input type="color" data-cut-caption-color aria-label="Caption text color" value={capColor}
            onChange={(e) => setCaptionColor(e.target.value)} />
        </Hint>
        <ColorSwatches label="Caption color presets">
          {CAPTION_COLOR_PRESETS.map(({ name, value }) => (
            <ColorSwatch key={value} color={value} label={`${name} caption color`}
              data-cut-action="caption-color" value={value}
              pressed={capColor === value} onClick={() => setCaptionColor(value)} />
          ))}
        </ColorSwatches>
        <input type="text" className="insp__text" data-cut-caption-color-hex
          aria-label="Caption color hex" {...textTraits()} maxLength={7} placeholder="#RRGGBB"
          style={{ maxWidth: 96 }} value={capColorDraft}
          onChange={(e) => setCaptionColor(e.target.value)}
          onBlur={() => setCapColorDraft(capColor)} />
        <label className="insp__inline" style={{ gap: 'var(--space-1_5)' }}>
          <span className="ds-field__label">Size</span>
          <input type="number" className="insp__num" data-cut-caption-size {...textTraits()} min={12} max={200} step={2}
            value={capSizeDraft}
            onChange={(e) => setCapSizeDraft(e.target.value)}
            onBlur={() => setCapSizeDraft(String(capSize))} />
        </label>
        <Button data-cut-caption-style
          tooltip={`Update ${textCardCount} ${capPos} text card${textCardCount === 1 ? '' : 's'} with this color and size`}
          onClick={() => void applyCaptionStyle()}>Set style for {textCardCount} text card{textCardCount === 1 ? '' : 's'}</Button>
      </div>
      <div className="insp__hint">Set style changes text cards at the selected position. Use a look below for speech captions.</div>
      <div className="insp__group-title insp__group-title--sub">Style gallery</div>
      <div className="insp__row" data-cut-caption-gallery>
        <TextField
          className="insp__text--grow"
          data-cut-caption-save-name
          aria-label="Look name"
          placeholder="look name…"
          value={lookName}
          onChange={(e) => setLookName(e.target.value)}
        />
        <Button
          data-cut-action="caption-style-save"
          tooltip="Save the current color, size and position as a reusable caption look"
          availability={saveLookAnswer}
          onClick={() => void saveLook()}
        >Save look</Button>
      </div>
      <div className="insp__row">
        <Select data-cut-caption-look-target aria-label="Captions to style"
          value={selectedLookTarget}
          options={[...speechTracks.map((track) => ({ value: track.id, label: `Speech captions (${track.id})` })),
            { value: 'all', label: 'All captions and text cards' }]}
          onChange={setLookTarget} />
        <Select
          data-cut-caption-preset
          aria-label="Saved and built-in caption looks"
          placeholder="— pick a look —"
          value={lookPick || null}
          options={looks.map((l) => ({ value: l.name, label: l.builtin ? `${l.name} (built-in)` : l.name }))}
          onChange={(value) => setLookPick(value)}
        />
        <Button
          data-cut-action="caption-style-apply"
          tooltip={selectedLookTarget === 'all' ? 'Apply this look to every caption and text card' : `Apply this look to speech captions on ${selectedLookTarget}`}
          availability={applyLookAnswer}
          onClick={() => void applyLook()}
        >Apply</Button>
      </div>
      <div className="insp__group-title insp__group-title--sub">Translate</div>
      {/* With neither captions nor a transcript there is nothing to translate: one sentence, not three greyed controls. */}
      <AvailabilityGroup id="caption-translate-area" conditions={{ 'inspector.no-captions': !hasCaptionSource && !hasTranscript }} blocked="replace" reasonClassName="insp__hint">
      <div className="insp__row" data-cut-inspector-translate>
        <Select
          data-cut-translate-lang
          aria-label="Language to translate into"
          value={transTargetLang}
          options={TRANSLATE_LANGS.map(({ code, label }) => ({ value: code, label }))}
          onChange={(value) => setTransTargetLang(value)}
        />
        <Button
          data-cut-action="translate-captions"
          tooltip="Translate captions into the chosen language as a new track; timing is kept"
          busy={transBusy === 'captions'}
          availability={translateCaptionsAnswer}
          onClick={() => void translateCaptions()}
        >{transBusy === 'captions' ? 'Translating…' : 'Translate captions'}</Button>
        <Button
          data-cut-action="translate-transcript"
          data-cut-translate-transcript-asset={translateTranscriptAsset}
          tooltip={hasTranscript ? `Translate the transcript of ${translateTranscriptAsset}${transcribedAssetIds.length > 1 ? ' (the first transcribed clip)' : ''}` : 'Translate the transcript'}
          busy={transBusy === 'transcript'}
          availability={translateTranscriptAnswer}
          onClick={() => void translateTranscript()}
        >{transBusy === 'transcript' ? 'Translating…' : 'Translate transcript'}</Button>
      </div>
      <TranslationLicenceNote />
      </AvailabilityGroup>
      {transNote && <p className="insp__hint" data-cut-translate-note>{transNote}</p>}
      {capNote && <p className="insp__hint" data-cut-caption-note>{capNote}</p>}
    </div>
  )
}
