import type { ReactNode, RefObject } from "react";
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

function icon(name: "clip" | "chat" | "close" | "check" | "locate"): ReactNode {
  const paths: Record<string, ReactNode> = {
    clip: <><path d="M20 11.5 12 19a5 5 0 0 1-7-7l8.5-8.5a3.5 3.5 0 0 1 5 5L10 17a2 2 0 0 1-3-3l8-8" /></>,
    chat: <path d="M20 15a3 3 0 0 1-3 3H9l-5 3v-5a3 3 0 0 1-1-2V6a3 3 0 0 1 3-3h11a3 3 0 0 1 3 3Z" />,
    close: <path d="M6 6l12 12M18 6 6 18" />,
    check: <path d="m5 12 4 4L19 6" />,
    locate: <><circle cx="12" cy="12" r="3" /><path d="M12 2v3M12 19v3M2 12h3M19 12h3" /></>,
  };
  return (
    <svg className="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
      {paths[name]}
    </svg>
  );
}

type Props = {
  open: boolean;
  messages: ChatMessage[];
  providers: ProviderMeta[];
  input: string;
  sending: boolean;
  chatContext: ChatContext[];
  refineTargetId: number | null;
  refineName: string;
  watchlistRefineId: number | null;
  watchlistRefineName: string;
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
  onRenameWatchlistDraft: (messageId: number, name: string) => void;
  onConfirmWatchlist: (message: ChatMessage) => void;
  onDiscardWatchlist: (message: ChatMessage) => void;
  onStartWatchlistRefine: (messageId: number) => void;
  onExitWatchlistRefine: () => void;
  onLocateDraft: (draftId: number) => void;
};

export default function ChatPanel({
  open, messages, providers, input, sending, chatContext,
  refineTargetId, refineName, watchlistRefineId, watchlistRefineName,
  expandedId, scrollRef, composerRef,
  onOpen, onClose, onInputChange, onSend, onNewConversation, onRemoveContext,
  onCancelRefine, onToggleExpand, onPatchDraft, onConfirmDraft, onRefineDraft, onDiscardDraft,
  onFilesAttached, onPatchWatchlistItem, onRemoveWatchlistItem, onRenameWatchlistDraft,
  onConfirmWatchlist, onDiscardWatchlist, onStartWatchlistRefine, onExitWatchlistRefine, onLocateDraft,
}: Props) {
  const [attachments, setAttachments] = useState<PreparedFile[]>([]);
  const [fileError, setFileError] = useState("");
  const [dragOver, setDragOver] = useState(false);
  const fileInputRef = reactUseRef<HTMLInputElement>(null);

  async function addFiles(files: FileList | File[]) {
    setFileError("");
    const arr = Array.from(files);
    if (arr.length > 1) {
      setFileError(`每次只支持解析一个清单文件，已选用第一个「${arr[0].name}」；请逐个上传其它文件。`);
    }
    const prepared: PreparedFile[] = [];
    for (const file of arr.slice(0, 1)) {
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
          <button className="link" onClick={onNewConversation}>新建</button>
          <button className="link" onClick={onClose} title="收起对话（Ctrl+J）">›</button>
        </div>
      </div>

      <div className="bubbles" ref={scrollRef}>
        {messages.map((message) => (
          <div key={message.id} className={message.role === "user" ? "msg-row user" : "msg-row"}>
            <div
              className={
                "bubble " + message.role +
                (message.failed ? " failed" : "") +
                (message.confirmed ? " confirmed" : "")
              }
            >
              {message.text}
            </div>

            {message.watchlistChange ? (
              <div className="wl-change-tag">
                {icon("check")}
                <span>
                  {message.watchlistChange.updated > 0 ? `已调整 ${message.watchlistChange.updated} 项` : ""}
                  {message.watchlistChange.updated > 0 && message.watchlistChange.removed > 0 ? "，" : ""}
                  {message.watchlistChange.removed > 0 ? `移除 ${message.watchlistChange.removed} 项` : ""}
                </span>
                <button className="wl-locate" onClick={() => onLocateDraft(message.watchlistChange!.draftId)} title="滚回草稿卡">
                  {icon("locate")} 定位草稿卡
                </button>
              </div>
            ) : null}

            {message.contexts?.length ? (
              <div className="msg-ctx">
                {message.contexts.map((label) => (
                  <span className="msg-ctx-chip" key={label}>{label}</span>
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
                refining={watchlistRefineId === message.id}
                onToggle={() => onToggleExpand(message.id)}
                onPatchItem={(index, patch) => onPatchWatchlistItem(message.id, index, patch)}
                onRemoveItem={(index) => onRemoveWatchlistItem(message.id, index)}
                onRename={(name) => onRenameWatchlistDraft(message.id, name)}
                onConfirm={(m) => onConfirmWatchlist(m)}
                onDiscard={(m) => onDiscardWatchlist(m)}
                onContinueRefine={() => onStartWatchlistRefine(message.id)}
                onExitRefine={onExitWatchlistRefine}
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
            <button key={example} className="chip-btn" onClick={() => onInputChange(example)}>{example}</button>
          ))}
        </div>
      ) : null}

      {watchlistRefineId != null && watchlistRefineName ? (
        <div className="chat-context">
          <span className="ctx-chip ctx-refine">
            {icon("chat")} 正在探讨追踪计划：{watchlistRefineName}
            <button className="ctx-x" title="退出探讨" onClick={onExitWatchlistRefine}>{icon("close")}</button>
          </span>
        </div>
      ) : null}

      {refineTargetId != null ? (
        <div className="chat-context">
          <span className="ctx-chip">
            正在微调：{refineName || "草稿"}
            <button className="ctx-x" title="取消微调" onClick={onCancelRefine}>{icon("close")}</button>
          </span>
        </div>
      ) : null}

      {chatContext.length ? (
        <div className="chat-context">
          {chatContext.map((item) => (
            <span className="ctx-chip" key={item.id} title={item.content}>
              {CONTEXT_LABEL[item.kind] ?? "上下文"} · {item.title}
              <button className="ctx-x" title="移除" onClick={() => onRemoveContext(item.id)}>{icon("close")}</button>
            </span>
          ))}
        </div>
      ) : null}

      {fileError ? <p className="err chat-file-err">{fileError}</p> : null}

      {attachments.length > 0 ? (
        <div className="chat-context">
          {attachments.map((file, i) => (
            <span className="ctx-chip" key={`${file.fileName}-${i}`} title={file.fileName}>
              {icon("clip")} {file.fileName}
              <button
                className="ctx-x"
                title="移除"
                onClick={() => setAttachments((current) => current.filter((_, idx) => idx !== i))}
              >
                {icon("close")}
              </button>
            </span>
          ))}
        </div>
      ) : null}

      <div className="composer">
        <input
          ref={fileInputRef}
          type="file"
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
          {icon("clip")}
        </button>
        <textarea
          ref={composerRef}
          value={input}
          onChange={(e) => onInputChange(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              sendWithAttachments();
            }
          }}
          placeholder={
            refineTargetId != null
              ? "描述要改什么，例如：把频率改成每周一 9 点…"
              : watchlistRefineId != null
                ? "直接问或下达调整，例如：把大创提到 P0，为什么标 P1…"
                : chatContext.length
                  ? "就这些内容提问，或直接发送让我总结…"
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
