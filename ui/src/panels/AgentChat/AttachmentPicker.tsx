import { useControl } from '../../lib/availability'
import { IconButton } from '../../ds/controls'
import { Menu } from '../../ds/overlays'
import { Icon } from '../../icons'
import { MAX_CHAT_ATTACHMENTS, type ChatAttachmentOption } from './attachmentModel'

interface AttachmentPickerProps {
  options: ChatAttachmentOption[]
  selected: string[]
  /** The conversation cannot take a message (an unreadable one): the picker greys with its reason. */
  unreadable?: boolean
  onToggle: (id: string) => void
}

/** Attach project assets to the next request. Greyed with its reason when there is
 * nothing to attach; past the limit the remaining options grey one by one. The
 * draft stays editable while a request runs, so this works then too. */
export default function AttachmentPicker({ options, selected, unreadable = false, onToggle }: AttachmentPickerProps) {
  const atLimit = selected.length >= MAX_CHAT_ATTACHMENTS
  // The options past the limit share one answer (the ones already chosen stay usable to be removed).
  const attachOption = useControl('chat-attachment', { 'transcript.chat-attach-limit': atLimit })
  const attach = useControl('chat-attach', {
    'transcript.chat-unreadable': unreadable,
    'transcript.chat-no-assets': options.length === 0,
  })
  return (
    <div className="chat__attachment-picker">
      <Menu
        label="Project assets"
        side="top"
        align="start"
        data-cut-chat-attachment-menu=""
        trigger={
          <IconButton
            variant="secondary"
            data-cut-action="chat-attach"
            data-cut-chat-attach
            label="Attach project asset"
            icon={<Icon name="attach" size={16} />}
            availability={attach}
          />
        }
        items={[
          { type: 'label', label: `Project assets ${selected.length}/${MAX_CHAT_ATTACHMENTS}` },
          ...options.map((option) => {
            const isSelected = selected.includes(option.id)
            return {
              label: option.label,
              checked: isSelected,
              keepOpen: true,
              title: option.label,
              'data-cut-action': 'chat-attachment',
              'data-cut-chat-attachment': option.id,
              availability: isSelected ? undefined : attachOption,
              onSelect: () => onToggle(option.id),
            }
          }),
        ]}
      />
    </div>
  )
}
