import type { RefObject } from "react";
import { useRef as reactUseRef, useState } from "react";
import type { ChatContext, ChatMessage, Draft, PreviewItem, ProviderMeta } from "../types";
import { CONTEXT_LABEL } from "../types";
import DraftCard from "./DraftCard";
import WatchlistDraftCard from "./WatchlistDraftCard";
import { prepareFile, type PreparedFile, validateFile } from "../api/fileReader";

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
  /** 文件附件随发送一起解析；text 为伴随的用户输入（用作个人背景说明） */
  onFilesAttached: (files: PreparedFile[], text: string) => void;
  /** 追踪计划草稿卡操作 */
  onPatchWatchlistItem: (messageId: number, index: number, patch: Partial<PreviewItem>) => void;
  onRemoveWatchlistItem: (messageId: number, index: number) => void;
  onConfirmWatchlist: (message: ChatMessage) => void;
  onDiscardWatchlist: (message: ChatMessage) => void;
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
  onFilesAttached,
  onPatchWatchlistItem,
  onRemoveWatchlistItem,
  onConfirmWatchlist,
  onDiscardWatchlist,
}: Props) {
  const [attachments, setAttachments] = useState<PreparedFile[]>([]);
  const [fileError, setFileError] = useState("");
  const [dragOver, setDragOver] = useState(false);
  const fileInputRef = reactUseRef<HTMLInputElement>(null);

  async function addFiles(files: FileList | File[]) {
    setFileError("");
    const arr = Array.from(files);
    const prepared: PreparedFile[] = [];
    for (const file of arr) {
      const err = validateFile(file);
      if (err) {
        setFileError(err);
        continue;
      }
      try {
        prepared.push(await prepareFile(file));
      } catch (e) {
        setFileError(String(e));
      }
    }
    if (prepared.length > 0) {
      setAttachments((current) => [...current, ...prepared]);
    }
  }

  function sendWithAttachments() {
    if (attachments.length === 0) {
      onSend();
      return;
    }
    // 把文件与伴随文字一起交给上层解析，文字即个人背景说明
    onFilesAttached(attachments, input);
    setAttachments([]);
    onInputChange("");
  }

  if (!open) {
    return (
      <button className="chat-strip" onClick={onOpen} title="展开对话（Ctrl+J）">
        对话
      </button>
    );
  }

  // 对话里有未确认/未放弃的追踪计划草稿时，下一条消息默认就是在跟它探讨或微调
  const activeWatchlistDraft = messages.some(
    (message) =>
      message.watchlistDraft &&
      !message.watchlistDraft.confirmed &&
      !message.watchlistDraft.discarded
  );

  const cannotSend =
    sending || (!input.trim() && attachments.length === 0 && (refineTargetId != null || chatContext.length === 0));

  return (
    <aside
      className={`chat-panel ${dragOver ? "drag-over" : ""}`}
      onDragOver={(e) => { e.preventDefault(); setDragOver(true); }}
      onDragLeave={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node)) setDragOver(false);
      }}
      onDrop={(e) => {
        e.preventDefault();
        setDragOver(false);
        if (e.dataTransfer.files.length) void addFiles(e.dataTransfer.files);
      }}
    >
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

            {message.watchlistDraft ? (
              <WatchlistDraftCard
                message={message}
                expanded={expandedId === message.id}
                onToggle={() => onToggleExpand(message.id)}
                onPatchItem={(index, patch) => onPatchWatchlistItem(message.id, index, patch)}
                onRemoveItem={(index) => onRemoveWatchlistItem(message.id, index)}
                onConfirm={(m) => onConfirmWatchlist(m)}
                onDiscard={(m) => onDiscardWatchlist(m)}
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

      {fileError ? <p className="err chat-file-err">{fileError}</p> : null}

      {attachments.length > 0 ? (
        <div className="chat-context">
          {attachments.map((file, i) => (
            <span className="ctx-chip" key={`${file.fileName}-${i}`} title={file.fileName}>
              📎 {file.fileName}
              <button
                className="ctx-x"
                title="移除"
                onClick={() => setAttachments((current) => current.filter((_, idx) => idx !== i))}
              >
                ×
              </button>
            </span>
          ))}
        </div>
      ) : null}

      <div className="composer">
        <input
          ref={fileInputRef}
          type="file"
          multiple
          hidden
          accept=".xlsx,.xls,.csv,.md,.txt,.docx,.pdf,.jpg,.jpeg,.png"
          onChange={(e) => {
            if (e.target.files?.length) void addFiles(e.target.files);
            e.target.value = "";
          }}
        />
        <button
          className="composer-attach"
          title="附加文件（或拖拽到对话区）"
          onClick={() => fileInputRef.current?.click()}
        >
          📎
        </button>
        <textarea
          ref={composerRef}
          value={input}
          onChange={(e) => onInputChange(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              // 统一走带附件的发送路径：无附件时会回退到 onSend，附件不会丢
              sendWithAttachments();
            }
          }}
          placeholder={
            refineTargetId != null
              ? "描述要改什么，例如：把频率改成每周一 9 点…"
              : chatContext.length
                ? "就这些内容提问，或直接发送让我总结…"
                : activeWatchlistDraft
                  ? "直接问或下达调整，例如：把大创提到 P0，为什么标 P1…"
                  : "说说你关注什么，或直接拖文件进来…"
          }
          rows={2}
        />
        <button onClick={sendWithAttachments} disabled={cannotSend}>
          {sending ? "处理中…" : "发送"}
        </button>
      </div>
    </aside>
  );
}
