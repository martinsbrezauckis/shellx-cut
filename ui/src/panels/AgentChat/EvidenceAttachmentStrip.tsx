import type { ChatEvidenceAttachment } from '../../lib/evidenceAttachments'
import { Icon } from '../../icons'
import { IconButton } from '../../ds/controls'
import { Hint } from '../../components/Hint'

interface EvidenceAttachmentStripProps {
  attachments: ChatEvidenceAttachment[]
  turn?: boolean
  onRemove?: (evidenceId: string) => void
}

export default function EvidenceAttachmentStrip({ attachments, turn = false, onRemove }: EvidenceAttachmentStripProps) {
  if (!attachments.length) return null
  if (turn) {
    return (
      <div className="chat__turn-attachments" data-cut-chat-turn-evidence-count={attachments.length}>
        {attachments.map((attachment) => (
          <Hint key={attachment.evidence_id} className="chat__turn-attachment" data-cut-chat-turn-evidence={attachment.evidence_id} tip={attachment.evidence_id}>
            <Icon name="marker" size={14} />
            {attachment.label}
          </Hint>
        ))}
      </div>
    )
  }
  return (
    <div className="chat__attachments" data-cut-chat-evidence-attachments={attachments.length}>
      {attachments.map((attachment) => (
        <Hint key={attachment.evidence_id} className="chat__attachment-chip" data-cut-chat-evidence={attachment.evidence_id} tip={`${attachment.evidence_id} · ${attachment.index_id}`}>
          <Icon name="marker" size={14} />
          <span>{attachment.label}</span>
          <IconButton size="xs" data-cut-chat-evidence-remove={attachment.evidence_id} label={`Remove cited moment ${attachment.label}`} icon={<Icon name="close" size={14} />} onClick={() => onRemove?.(attachment.evidence_id)} />
        </Hint>
      ))}
    </div>
  )
}
