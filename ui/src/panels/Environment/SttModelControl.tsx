import { useState } from 'react'
import { Button } from '../../ds/controls'
import { Disclosure } from '../../ds/containers'
import { Select } from '../../ds/inputs'
import { useControl } from '../../lib/availability'
import { sttDefaultConditions } from './settingsConditions'
import { CaptionDownloadLicences } from '../../components/DownloadLicenceNotes'
import {
  setSttModel,
  STT_DEFAULT_MODEL,
  STT_MODELS,
  STT_V3_LANGUAGES,
  type DoctorCard,
} from '../../lib/doctor'

export function SttModelControl({ card, onChanged }: { card: DoctorCard; onChanged: () => void }) {
  if (card.id !== 'perception') return null
  return <SttModelRow card={card} onChanged={onChanged} />
}

function SttModelRow({ card, onChanged }: { card: DoctorCard; onChanged: () => void }) {
  const [sttBusy, setSttBusy] = useState(false)
  const [sttNote, setSttNote] = useState<string | null>(null)

  const sttModel = card.details?.stt_model as string | undefined
  const sttIsDefault = card.details?.stt_model_default === true
  const sttIsRecommended = !!sttModel && STT_MODELS.some((m) => m.id === sttModel)
  const useDefault = useControl('env-stt-reset', sttDefaultConditions({ known: !!sttModel, isDefault: sttIsDefault }))
  const changeStt = async (model: string | null) => {
    setSttBusy(true)
    setSttNote(null)
    const ok = await setSttModel(model)
    setSttBusy(false)
    if (ok) {
      const label = STT_MODELS.find((entry) => entry.id === (model ?? STT_DEFAULT_MODEL))?.label ?? 'Custom model'
      setSttNote(
        `${model ? 'Caption model set to' : 'Caption model reset to'} ${label}. ` +
        'This applies to new transcripts only.',
      )
      onChanged()
    } else {
      setSttNote('Could not change the transcription model.')
    }
  }

  return (
    <div
      className="env-row-detail env-ff"
      data-cut-env-stt-control
      data-cut-env-stt-busy={sttBusy ? 'true' : 'false'}
    >
      <div className="env-ff-row">
        <span className="env-ff-label">Caption model:</span>
        {sttIsRecommended ? (
          <Select
            size="sm"
            fit="widest"
            data-cut-env-stt-model
            aria-label="Caption model"
            value={sttModel}
            loading={sttBusy}
            options={STT_MODELS.map((m) => ({ value: m.id, label: m.label }))}
            onChange={(value) => { if (!sttBusy) void changeStt(value) }}
          />
        ) : (
          // The picker does not include custom IDs. Keep them in Model details.
          <span className="env-ff-label" data-cut-env-stt-custom>Custom model</span>
        )}
        <Button
          size="sm"
          variant="quiet"
          data-cut-action="env-stt-reset" data-cut-env-stt-reset
          availability={useDefault}
          busy={sttBusy}
          tooltip="Return to the recommended caption model"
          onClick={() => void changeStt(null)}
        >
          Use default
        </Button>
      </div>
      <div className="env-ff-note" data-cut-env-stt-langs>
        {!sttIsRecommended
          ? 'See Model details for the custom selection. Use default to return to Fast captions.'
          : sttModel?.startsWith('nemo-canary')
            ? 'Downloads the speech model and word aligner for offline use.'
            : sttModel?.startsWith('whisper')
              ? 'Covers more languages with a larger download and slower first run.'
              : 'Recommended for most edits. Check Model details for supported languages.'}
      </div>
      <CaptionDownloadLicences settings className="env-ff-note" />
      <Disclosure variant="details" keepMounted title="Model details" className="env-advanced env-advanced--nested" data-cut-env-stt-advanced-toggle containerProps={{ 'data-cut-env-stt-advanced': '' }}>
        <div className="env-advanced-note">
          {!sttIsRecommended && sttModel && <>Current custom model: <code>{sttModel}</code>. </>}
          {STT_MODELS.map(({ id, label }) => (
            <div key={id}>{label} — <code>{id}</code>{id === 'nemo-canary-1b-v2' && ' with MMS_FA word alignment'}</div>
          ))}
          Fast captions covers {STT_V3_LANGUAGES}.
        </div>
      </Disclosure>
      {sttNote && <div className="env-ff-note" data-cut-env-stt-note>{sttNote}</div>}
    </div>
  )
}
