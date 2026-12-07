import { Bot, Loader2, Plus, AlertTriangle } from 'lucide-react'
import { useControl } from '../../lib/availability'
import { Button } from '../../ds/controls'
import type { ChatConversationSummary } from '../../lib/chatConversationModel'
import { formatOriginLabel } from './conversations'
import './conversation-list.css'

export function ConversationList({
  conversations,
  note,
  activeConversationId,
  busy,
  onSelect,
  onNewChat,
}: {
  conversations: ChatConversationSummary[]
  note?: string | null
  activeConversationId: string | null
  busy: boolean
  onSelect: (id: string) => void
  onNewChat: () => void
}) {
  const newChat = useControl('chat-new', { 'transcript.chat-busy': busy })
  return (
    <section
      className="chat-convos"
      aria-label="Project conversations"
      data-cut-chat-conversation-list
    >
      <div className="chat-convos__head">
        <span className="chat-convos__title">
          Conversations
          {conversations.length > 0 && (
            <span className="chat-convos__count">{conversations.length}</span>
          )}
        </span>
        <Button
          size="sm"
          className="chat-convos__new"
          data-cut-action="chat-new"
          data-cut-chat-new
          tooltip="Start a new conversation"
          icon={<Plus size={12} strokeWidth={2} />}
          availability={newChat}
          onClick={onNewChat}
        >
          New chat
        </Button>
      </div>
      {conversations.length === 0 ? (
        <div className="chat-convos__empty">No saved conversations yet</div>
      ) : (
        <div className="chat-convos__items" role="list">
          {conversations.map((conv) => {
            const selected = conv.id === activeConversationId
            const originLabel = formatOriginLabel(conv.origin)
            return (
              <div
                key={conv.id}
                role="listitem"
                style={{ display: 'flex', flexDirection: 'column' }}
              >
                <button
                  type="button"
                  className={`chat-convos__item ds-focusable ds-focusable--inset${selected ? ' is-selected' : ''}${!conv.readable ? ' is-unreadable' : ''}`}
                  aria-current={selected ? 'true' : undefined}
                  data-cut-chat-conversation={conv.id}
                  data-cut-chat-conversation-origin={conv.origin}
                  onClick={() => onSelect(conv.id)}
                >
                  <div className="chat-convos__row-top">
                    <span className="chat-convos__item-title">{conv.title}</span>
                    {conv.running && (
                      <span
                        className="chat-convos__badge chat-convos__badge--running"
                        data-cut-chat-conversation-running
                      >
                        <Loader2 size={10} className="chat__spin" aria-hidden="true" />
                        Running
                      </span>
                    )}
                  </div>
                  {(originLabel || !conv.readable) && (
                    <div className="chat-convos__row-meta">
                      {originLabel && (
                        <span className="chat-convos__badge chat-convos__badge--agent">
                          <Bot size={10} strokeWidth={1.75} aria-hidden="true" />
                          {originLabel}
                        </span>
                      )}
                      {!conv.readable && (
                        <span
                          className="chat-convos__reason"
                          data-cut-chat-conversation-unreadable
                        >
                          <AlertTriangle size={10} strokeWidth={1.75} aria-hidden="true" />
                          {conv.unreadable_reason || 'This conversation cannot be displayed.'}
                        </span>
                      )}
                    </div>
                  )}
                </button>
              </div>
            )
          })}
          {note && (
            <div className="chat-convos__note" data-cut-chat-conversation-more-note>
              {note}
            </div>
          )}
        </div>
      )}
    </section>
  )
}
