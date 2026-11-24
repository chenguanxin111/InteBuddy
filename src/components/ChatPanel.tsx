import type { RefObject } from "react";
import type { ChatContext, ChatMessage, Draft, ProviderMeta } from "../types";
import { CONTEXT_LABEL } from "../types";
import DraftCard from "./DraftCard";

const EXAMPLES = [
  "我关注 AI 大模型动向，每天早上 8 点提醒我，别推营销号",
  "帮我盯一下学校认证的竞赛，有截止时间提前提醒",
  "我想跟进大语言模型的科研论文，每天一篇简报",
];

type Props = {
  open: boolean;
  messages: ChatMessage[];
  providers: ProviderMeta[];
  input: string;
  sending: boolean;
  chatContext: ChatContext[];
  refineTargetId: number | null;
  refineName: string;
  expandedId: number | null;
  scrollRef: RefObject<HTMLDivElement | null>;
  composerRef: RefObject<HTMLTextAreaElement | null>;
  onOpen: () => void;
  onClose: () => void;
  onInputChange: (value: string) => void;
  onSend: () => void;
  onNewConversation: () => void;
  onRemoveContext: (id: number) => void;
  onCancelRefine: () => void;
  onToggleExpand: (messageId: number) => void;
  onPatchDraft: (messageId: number, patch: Partial<Draft>) => void;
  onConfirmDraft: (message: ChatMessage) => void;
  onRefineDraft: (messageId: number) => void;
  onDiscardDraft: (messageId: number) => void;
};

export default function ChatPanel({
  open,
  messages,
  providers,
  input,
  sending,
  chatContext,
  refineTargetId,
  refineName,
  expandedId,
  scrollRef,
  composerRef,
  onOpen,
  onClose,
  onInputChange,
  onSend,
  onNewConversation,
  onRemoveContext,
  onCancelRefine,
  onToggleExpand,
  onPatchDraft,
  onConfirmDraft,
  onRefineDraft,
  onDiscardDraft,
}: Props) {
  if (!open) {
    return (
      <button className="chat-strip" onClick={onOpen} title="展开对话（Ctrl+J）">
        对话
      </button>
    );
  }

  const cannotSend =
    sending || (!input.trim() && (refineTargetId != null || chatContext.length === 0));

  return (
    <aside className="chat-panel">
      <div className="chat-panel-head">
        <span className="chat-panel-title">对话</span>
        <div className="chat-panel-tools">
          <button className="link" onClick={onNewConversation}>
            新建
          </button>
          <button className="link" onClick={onClose} title="收起对话（Ctrl+J）">
            ›
          </button>
        </div>
      </div>

      <div className="bubbles" ref={scrollRef}>
        {messages.map((message) => (
          <div key={message.id} className={message.role === "user" ? "msg-row user" : "msg-row"}>
            <div
              className={
                "bubble " +
                message.role +
                (message.failed ? " failed" : "") +
                (message.confirmed ? " confirmed" : "")
              }
            >
              {message.text}
            </div>

            {message.contexts?.length ? (
              <div className="msg-ctx">
                {message.contexts.map((label) => (
                  <span className="msg-ctx-chip" key={label}>
                    {label}
                  </span>
                ))}
              </div>
            ) : null}

            {message.draft ? (
              <DraftCard
                message={message}
                providers={providers}
                expanded={expandedId === message.id}
                onToggle={() => onToggleExpand(message.id)}
                onPatch={(patch) => onPatchDraft(message.id, patch)}
                onConfirm={() => onConfirmDraft(message)}
                onRefine={() => onRefineDraft(message.id)}
                onDiscard={() => onDiscardDraft(message.id)}
              />
            ) : null}
          </div>
        ))}

        {sending ? (
          <div className="msg-row">
            <div className="bubble assistant typing">正在理解你的需求…</div>
          </div>
        ) : null}
      </div>

      {messages.length === 1 ? (
        <div className="examples">
          {EXAMPLES.map((example) => (
            <button key={example} className="chip-btn" onClick={() => onInputChange(example)}>
              {example}
            </button>
          ))}
        </div>
      ) : null}

      {refineTargetId != null ? (
        <div className="chat-context">
          <span className="ctx-chip">
            正在微调：{refineName || "草稿"}
            <button className="ctx-x" title="取消微调" onClick={onCancelRefine}>
              ×
            </button>
          </span>
        </div>
      ) : null}

      {chatContext.length ? (
        <div className="chat-context">
          {chatContext.map((item) => (
            <span className="ctx-chip" key={item.id} title={item.content}>
              {CONTEXT_LABEL[item.kind] ?? "上下文"} · {item.title}
              <button className="ctx-x" title="移除" onClick={() => onRemoveContext(item.id)}>
                ×
              </button>
            </span>
          ))}
        </div>
      ) : null}

      <div className="composer">
        <textarea
          ref={composerRef}
          value={input}
          onChange={(e) => onInputChange(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              onSend();
            }
          }}
          placeholder={
            refineTargetId != null
              ? "描述要改什么，例如：把频率改成每周一 9 点…"
              : chatContext.length
                ? "就这些内容提问，或直接发送让我总结…"
                : "说说你关注什么，或者直接说怎么改…"
          }
          rows={2}
        />
        <button onClick={onSend} disabled={cannotSend}>
          {sending ? "处理中…" : "发送"}
        </button>
      </div>
    </aside>
  );
}
