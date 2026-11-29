import { Icon } from '../../icons'
import { IconButton } from '../../ds/controls'
import { Hint } from '../../components/Hint'

interface AssetAttachment {
  id: string
  label: string
}

interface AssetAttachmentStripProps {
  attachments: AssetAttachment[]
  turn?: boolean
  onRemove?: (id: string) => void
}

export default function AssetAttachmentStrip({ attachments, turn = false, onRemove }: AssetAttachmentStripProps) {
  if (!attachments.length) return null
  if (turn) {
    return (
      <div className="chat__turn-attachments">
        {attachments.map((attachment) => (
          <Hint key={attachment.id} className="chat__turn-attachment" data-cut-chat-turn-attachment={attachment.id} tip={attachment.id}>
            <Icon name="attach" size={14} />
            {attachment.label}
          </Hint>
        ))}
      </div>
    )
  }
  return (
    <div className="chat__attachments" data-cut-chat-attachments={attachments.length}>
      {attachments.map((attachment) => (
        <Hint key={attachment.id} className="chat__attachment-chip" tip={attachment.id}>
          <span>{attachment.label}</span>
          <IconButton size="xs" data-cut-chat-attachment-remove={attachment.id} label={`Remove ${attachment.label}`} icon={<Icon name="close" size={14} />} onClick={() => onRemove?.(attachment.id)} />
        </Hint>
      ))}
    </div>
  )
}
