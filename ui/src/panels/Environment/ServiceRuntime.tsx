import type { DoctorCard } from '../../lib/doctor'
import { Notice } from '../../ds/feedback'
import { Badge, Button } from '../../ds/controls'
import { Disclosure, FactList } from '../../ds/containers'

interface ServiceRuntimeInfo {
  model: string
  verb: string
  readyActionLabel: string
  readyActionTitle: string
  setupPrompt: string
  setupSteps: string[]
}

export function serviceInfo(card: DoctorCard): ServiceRuntimeInfo | null {
  if (card.id === 'dub') {
    return {
      model: String(card.details?.model ?? 'OmniVoice TTS'),
      verb: String(card.details?.powers ?? 'audio.dub'),
      readyActionLabel: 'Open Transcript tools',
      readyActionTitle: 'Open Transcript Tools to choose a source and create a dubbed track',
      setupPrompt: 'Help me connect OmniVoice TTS for ShellX Cut dubbing',
      setupSteps: [
        'Start the OmniVoice service for ShellX Cut.',
        'If it uses another address, set CUT_DUB_ENDPOINT before opening the app.',
        'Re-scan here, then use Transcript Tools on a transcribed clip.',
      ],
    }
  }
  if (card.id === 'diarize') {
    return {
      model: String(card.details?.model ?? 'Sortformer v2'),
      verb: String(card.details?.powers ?? 'media.diarize'),
      readyActionLabel: 'Open Transcript tools',
      readyActionTitle: 'Open Transcript Tools to choose a source and label its speakers',
      setupPrompt: 'Help me connect Sortformer v2 for ShellX Cut speaker labels',
      setupSteps: [
        'Start the Sortformer v2 service for ShellX Cut.',
        'If it uses another address, set CUT_DIARIZE_ENDPOINT before opening the app.',
        'Re-scan here, then use Transcript Tools on a transcribed clip.',
      ],
    }
  }
  return null
}

function openAgentTask(prompt: string) {
  document.dispatchEvent(new CustomEvent('cut:open-chat', { detail: { prompt } }))
}

function openTranscriptTools() {
  document.dispatchEvent(new CustomEvent('cut:open-ui-surface', { detail: { id: 'transcript' } }))
  // The Transcript panel may mount only after the surface change. Queue the
  // menu request so a ready service card always lands on its actual human
  // action instead of pre-filling Agent Chat with an unexecutable request.
  window.setTimeout(() => {
    document.dispatchEvent(new Event('cut:open-transcript-speech-actions'))
  }, 0)
}

export function ServiceRuntimeActions({
  card,
  busy,
  onOpenSetup,
}: {
  card: DoctorCard
  busy: boolean
  onOpenSetup: (id: string) => void
}) {
  const svc = serviceInfo(card)
  if (busy || !svc) return null
  if (card.status === 'ok') {
    return (
      <Button
        size="sm"
        data-cut-env-service-primary={card.id}
        data-cut-env-service-transcript={card.id}
        tooltip={svc.readyActionTitle}
        onClick={openTranscriptTools}
      >
        {svc.readyActionLabel}
      </Button>
    )
  }
  return (
    <div className="env-service-actions" data-cut-env-service-primary={card.id}>
      <Button
        size="sm"
        data-cut-env-service-connect={card.id}
        tooltip="Show the short connection steps for this optional service"
        onClick={() => onOpenSetup(card.id)}
      >
        Connect service
      </Button>
    </div>
  )
}

export function ServiceRuntimeDetail({
  card,
  open,
  onOpenChange,
  onChanged,
}: {
  card: DoctorCard
  open: boolean
  onOpenChange: (open: boolean) => void
  onChanged: () => void
}) {
  const svc = serviceInfo(card)
  if (!svc) return null
  const connectorReady = card.details?.runner_available === true
  const runtimeReady = card.details?.reachable === true
  return (
    <div className="env-row-detail env-service" data-cut-env-service={card.id}>
      {card.status !== 'ok' && (
        <Notice form="compact" tone="neutral" live="off">
          Editing and export work without this service.
        </Notice>
      )}
      <Disclosure
        variant="details"
        keepMounted title="Connection steps"
        className="env-service-setup"
        open={open}
        onOpenChange={onOpenChange}
        data-cut-env-service-setup-toggle={card.id}
        containerProps={{ 'data-cut-env-service-setup': card.id }}
      >
        <ol className="env-service-setup-list">
          {!connectorReady && <li data-cut-env-service-setup-step={card.id}>Install or repair the ShellX Cut speech connector, then Re-scan.</li>}
          {svc.setupSteps.map((step) => (
            <li key={step} data-cut-env-service-setup-step={card.id}>{step}</li>
          ))}
        </ol>
        <FactList
          className="env-advanced-list"
          items={[
            { label: 'Runtime', value: <span data-cut-env-service-model={card.id}>{svc.model}</span> },
            { label: 'Feature', value: <span data-cut-env-service-powered-by={card.id} data-cut-env-service-verb={svc.verb}>{card.id === 'dub' ? 'Dubbing' : 'Speaker labels'}</span> },
            {
              label: 'Requirement',
              value: (
                <span className="env-service-requirement" data-cut-env-service-requirement={card.id}>
                  <span>External runtime required.</span>
                  <span>{connectorReady ? 'Connector included' : 'Connector installation or repair required'}</span>
                </span>
              ),
            },
            {
              label: 'Connection',
              value: (
                <span className="env-service-metrics">
                  <Badge status={connectorReady ? 'success' : 'error'} data-cut-env-service-connector={card.id} data-cut-env-service-runner={card.id}>
                    Connector {connectorReady ? 'ready' : 'missing'}
                  </Badge>
                  <Badge status={runtimeReady ? 'success' : 'error'} data-cut-env-service-runtime={card.id}>
                    External service {runtimeReady ? 'ready' : 'not connected'}
                  </Badge>
                </span>
              ),
            },
          ]}
        />
        {card.status !== 'ok' && (
          <div className="env-service-actions">
            <Button
              size="sm"
              data-cut-env-service-chat={card.id}
              tooltip="Ask Agent Chat for connection help"
              onClick={() => openAgentTask(svc.setupPrompt)}
            >
              Ask Agent for help
            </Button>
            <Button
              size="sm"
              data-cut-env-service-rescan={card.id}
              tooltip="Check the connection again"
              onClick={onChanged}
            >
              Re-check connection
            </Button>
          </div>
        )}
      </Disclosure>
    </div>
  )
}
