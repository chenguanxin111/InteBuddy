import type { PointerEvent as ReactPointerEvent, ReactNode, RefObject } from "react";
import { useEffect, useRef, useState } from "react";
import type {
  ChatContext,
  ChatMessage,
  ChatSessionRow,
  ChatStepView,
  CopilotProposal,
  Draft,
  PreviewItem,
  ProviderMeta,
} from "../types";
import { CONTEXT_LABEL } from "../types";
import DraftCard from "./DraftCard";
import WatchlistDraftCard from "./WatchlistDraftCard";
import ProposalCards, { type ProposalConfirmOverride } from "./ProposalCards";
import MarkdownText from "./MarkdownText";
import { prepareFile, type PreparedFile, validateFile } from "../api/fileReader";

const EXAMPLES = [
  "我关注 AI 大模型动向，每天早上 8 点提醒我，别推营销号",
  "帮我盯一下学校认证的竞赛，有截止时间提前提醒",
  "我想跟进大语言模型的科研论文，每天一篇简报",
];

const ICON_PATHS: Record<string, ReactNode> = {
  clip: <path d="M20 11.5 12 19a5 5 0 0 1-7-7l8.5-8.5a3.5 3.5 0 0 1 5 5L10 17a2 2 0 0 1-3-3l8-8" />,
  chat: <path d="M20 15a3 3 0 0 1-3 3H9l-5 3v-5a3 3 0 0 1-1-2V6a3 3 0 0 1 3-3h11a3 3 0 0 1 3 3Z" />,
  close: <path d="M6 6l12 12M18 6 6 18" />,
  check: <path d="m5 12 4 4L19 6" />,
  locate: (
    <>
      <circle cx="12" cy="12" r="3" />
      <path d="M12 2v3M12 19v3M2 12h3M19 12h3" />
    </>
  ),
  clock: (
    <>
      <circle cx="12" cy="12" r="8.5" />
      <path d="M12 7.5V12l3 2" />
    </>
  ),
  chevronDown: <path d="m6 9 6 6 6-6" />,
  plus: <path d="M12 5v14M5 12h14" />,
  collapse: (
    <>
      <rect x="3" y="4" width="18" height="16" rx="2.5" />
      <path d="M15 4v16" />
      <path d="m9 9 3 3-3 3" />
    </>
  ),
  arrowUp: <path d="M12 19V5M6 11l6-6 6 6" />,
  stop: <rect x="8" y="8" width="8" height="8" rx="1.5" />,
  eye: (
    <>
      <path d="M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12Z" />
      <circle cx="12" cy="12" r="2.6" />
    </>
  ),
  copy: (
    <>
      <rect x="9" y="9" width="11" height="11" rx="2" />
      <path d="M5 15V6a2 2 0 0 1 2-2h9" />
    </>
  ),
  refresh: (
    <>
      <path d="M20 12a8 8 0 1 1-2.3-5.7" />
      <path d="M20 4v5h-5" />
    </>
  ),
  trash: (
    <>
      <path d="M4 7h16M9 7V5h6v2M6 7l1 13h10l1-13" />
      <path d="M10 11v5M14 11v5" />
    </>
  ),
  search: (
    <>
      <circle cx="11" cy="11" r="6.5" />
      <path d="m16 16 4 4" />
    </>
  ),
  doc: (
    <>
      <path d="M7 3h7l4 4v14H7z" />
      <path d="M14 3v4h4M10 12h5M10 16h5" />
    </>
  ),
  bubble: (
    <>
      <path d="M20 15a3 3 0 0 1-3 3H9l-5 3v-5a3 3 0 0 1-1-2V6a3 3 0 0 1 3-3h11a3 3 0 0 1 3 3Z" />
      <path d="M9.6 8.4a2.2 2.2 0 1 1 3 2c-.7.4-1 .9-1 1.6" />
      <path d="M11.6 14.6h.01" />
    </>
  ),
  list: (
    <>
      <path d="M4 6h1M4 12h1M4 18h1" />
      <path d="M9 6h11M9 12h11M9 18h11" />
    </>
  ),
  checklist: (
    <>
      <path d="m3 6 1.5 1.5L7.5 4.5" />
      <path d="m3 12 1.5 1.5L7.5 10.5" />
      <path d="M11 6h10M11 12h10M11 18h10" />
    </>
  ),
};

function icon(name: keyof typeof ICON_PATHS, className = "icon"): ReactNode {
  return (
    <svg
      className={className}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.7"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {ICON_PATHS[name]}
    </svg>
  );
}

/** 按步骤文案匹配 Agent 实际调用的工具图标 */
function stepToolIcon(label: string): ReactNode {
  if (/联网|检索|搜索/.test(label)) return icon("search");
  if (/抓取|网页/.test(label)) return icon("doc");
  if (/知乎/.test(label)) return icon("bubble");
  if (/确认卡|生成.*卡/.test(label)) return icon("checklist");
  if (/简报/.test(label)) return icon("doc");
  if (/暂停|恢复|启动|控制任务/.test(label)) return icon("refresh");
  if (/清单|追踪/.test(label)) return icon("list");
  return null;
}

/** 历史会话时间：刚刚 / N 分钟前 / N 小时前 / 昨天 / MM-DD */
function formatSessionTime(value: string): string {
  const iso = value.includes("T") ? value : `${value.replace(" ", "T")}Z`;
  const time = new Date(iso).getTime();
  if (Number.isNaN(time)) return value.slice(0, 10);
  const diff = Date.now() - time;
  if (diff < 60_000) return "刚刚";
  if (diff < 3_600_000) return `${Math.floor(diff / 60_000)} 分钟前`;
  if (diff < 86_400_000) return `${Math.floor(diff / 3_600_000)} 小时前`;
  if (diff < 172_800_000) return "昨天";
  const date = new Date(iso);
  return `${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;
}

/** 执行步骤条：流式中单行展示最新步骤，完成后折叠为“已完成 N 个步骤” */
function StepsBar({ steps, streaming }: { steps: ChatStepView[]; streaming?: boolean }) {
  const [open, setOpen] = useState(false);
  const latest = steps[steps.length - 1];
  const doneCount = steps.filter((step) => step.status !== "running").length;

  return (
    <div className={`steps ${open ? "open" : ""}`}>
      <button className="steps-head" onClick={() => setOpen((value) => !value)}>
        {streaming ? (
          <span className="steps-spinner" aria-hidden="true" />
        ) : (
          <span className="steps-check">{icon("check")}</span>
        )}
        {streaming && latest ? (
          <span className="steps-tool" aria-hidden="true">{stepToolIcon(latest.label)}</span>
        ) : null}
        <span className="steps-label">
          {streaming ? latest?.label ?? "正在准备…" : `已完成 ${doneCount} 个步骤`}
        </span>
        <span className="steps-chevron">{icon("chevronDown")}</span>
      </button>
      {open ? (
        <ul className="steps-list">
          {steps.map((step) => (
            <li key={step.stepId} className={`step-item ${step.status}`}>
              <span className={`step-mark ${step.status}`}>
                {step.status === "running" ? <span className="steps-spinner" /> : step.status === "warn" ? "!" : icon("check")}
              </span>
              <span className="step-tool" aria-hidden="true">{stepToolIcon(step.label)}</span>
              <span className="step-text">{step.label}</span>
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}

type AttachmentMode = "chat" | "watchlist";

type Props = {
  open: boolean;
  narrow: boolean;
  width: number;
  sessions: ChatSessionRow[];
  sessionId: number | null;
  sessionTitle: string;
  viewLabel: string | null;
  messages: ChatMessage[];
  providers: ProviderMeta[];
  input: string;
  sending: boolean;
  streaming: boolean;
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
  onWidthChange: (width: number) => void;
  onInputChange: (value: string) => void;
  onSend: () => void;
  onStop: () => void;
  onRegenerate: () => void;
  onNewConversation: () => void;
  onSelectSession: (sessionId: number) => void;
  onDeleteSession: (sessionId: number) => void;
  onRemoveContext: (id: number) => void;
  onCancelRefine: () => void;
  onToggleExpand: (messageId: number) => void;
  onPatchDraft: (messageId: number, patch: Partial<Draft>) => void;
  onConfirmDraft: (message: ChatMessage) => void;
  onRefineDraft: (messageId: number) => void;
  onDiscardDraft: (message: ChatMessage) => void;
  /** 多张 task_change 提案时，按提案维度独立编辑 / 确认 / 微调 */
  onPatchProposalDraft: (messageId: number, proposalId: string, patch: Partial<Draft>) => void;
  onConfirmTaskProposal: (message: ChatMessage, proposal: CopilotProposal) => void;
  onRefineTaskProposal: (message: ChatMessage, proposal: CopilotProposal) => void;
  /** 正在提交的卡片 id（proposal.id 或 msg-<messageId>），用于禁用确认按钮 */
  busyIds: string[];
  /** 2.2C 品味记忆 / 画像 / 清单分级确认卡 */
  onConfirmProposal: (
    message: ChatMessage,
    proposal: CopilotProposal,
    override?: ProposalConfirmOverride
  ) => void;
  onDiscardProposal: (message: ChatMessage, proposal: CopilotProposal) => void;
  /** 附件随发送一起处理；mode 决定走普通对话还是解析为追踪清单 */
  onFilesAttached: (files: PreparedFile[], text: string, mode: AttachmentMode) => void;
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
  open, narrow, width, sessions, sessionId, sessionTitle, viewLabel,
  messages, providers, input, sending, streaming, chatContext,
  refineTargetId, refineName, watchlistRefineId, watchlistRefineName,
  expandedId, scrollRef, composerRef,
  onOpen, onClose, onWidthChange, onInputChange, onSend, onStop, onRegenerate,
  onNewConversation, onSelectSession, onDeleteSession, onRemoveContext,
  onCancelRefine, onToggleExpand, onPatchDraft, onConfirmDraft, onRefineDraft, onDiscardDraft,
  onPatchProposalDraft, onConfirmTaskProposal, onRefineTaskProposal, busyIds,
  onConfirmProposal, onDiscardProposal,
  onFilesAttached, onPatchWatchlistItem, onRemoveWatchlistItem, onRenameWatchlistDraft,
  onConfirmWatchlist, onDiscardWatchlist, onStartWatchlistRefine, onExitWatchlistRefine, onLocateDraft,
}: Props) {
  const [attachments, setAttachments] = useState<PreparedFile[]>([]);
  const [attachmentMode, setAttachmentMode] = useState<AttachmentMode>("chat");
  const [fileError, setFileError] = useState("");
  const [dragOver, setDragOver] = useState(false);
  const [menuOpen, setMenuOpen] = useState(false);
  const [copiedId, setCopiedId] = useState<number | null>(null);
  const [showJump, setShowJump] = useState(false);
  /** 多张任务卡各自展开字段，按 proposal.id 记录 */
  const [expandedCards, setExpandedCards] = useState<string[]>([]);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const stickRef = useRef(true);
  const dragRef = useRef<{ startX: number; startWidth: number } | null>(null);

  // 文本域随内容自动撑高，最多约 5 行
  useEffect(() => {
    const el = composerRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(120, Math.max(52, el.scrollHeight))}px`;
  }, [input, composerRef]);

  // 智能贴底：仅在用户停留在底部附近时才跟随新内容
  useEffect(() => {
    const el = scrollRef.current;
    if (!el || !open) return;
    if (stickRef.current) el.scrollTop = el.scrollHeight;
  }, [messages, open, scrollRef]);

  useEffect(() => {
    if (!open) return;
    stickRef.current = true;
    setShowJump(false);
    const el = scrollRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [open, sessionId, scrollRef]);

  useEffect(() => {
    if (!menuOpen) return;
    function onDocDown(event: MouseEvent) {
      if (!menuRef.current?.contains(event.target as Node)) setMenuOpen(false);
    }
    document.addEventListener("mousedown", onDocDown);
    return () => document.removeEventListener("mousedown", onDocDown);
  }, [menuOpen]);

  useEffect(() => {
    if (copiedId == null) return;
    const timer = window.setTimeout(() => setCopiedId(null), 1600);
    return () => window.clearTimeout(timer);
  }, [copiedId]);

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
      // 默认普通对话；只有表格文件且没有普通提问词时，才推荐导入为追踪清单
      const spreadsheet = prepared.some((file) =>
        ["xlsx", "xls", "csv"].includes(file.ext)
      );
      const asking = /[?？]|吗|怎么|为什么|什么|多少|是否|总结|解释|分析|看看/.test(input.trim());
      setAttachmentMode(spreadsheet && !asking ? "watchlist" : "chat");
      setAttachments((current) => [...current, ...prepared]);
    }
  }

  function sendWithAttachments() {
    if (attachments.length === 0) {
      onSend();
      return;
    }
    // 文字里明确要求导入清单时，即使当前是普通对话也走清单解析
    const explicitImport =
      /(导入清单|导入为追踪清单|解析成追踪清单|提取赛事|做成时刻表|导入竞赛)/.test(input);
    onFilesAttached(attachments, input, explicitImport ? "watchlist" : attachmentMode);
    setAttachments([]);
    setAttachmentMode("chat");
    onInputChange("");
  }

  async function copyMessage(message: ChatMessage) {
    try {
      await navigator.clipboard.writeText(message.text);
      setCopiedId(message.id);
    } catch {
      // 剪贴板不可用时静默
    }
  }

  function onScroll() {
    const el = scrollRef.current;
    if (!el) return;
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    stickRef.current = distance < 60;
    setShowJump(distance >= 60);
  }

  function scrollToBottom() {
    const el = scrollRef.current;
    if (!el) return;
    stickRef.current = true;
    setShowJump(false);
    el.scrollTo({ top: el.scrollHeight, behavior: "smooth" });
  }

  function startResize(event: ReactPointerEvent<HTMLDivElement>) {
    if (narrow) return;
    event.preventDefault();
    dragRef.current = { startX: event.clientX, startWidth: width };
    document.body.classList.add("chat-resizing");
    event.currentTarget.setPointerCapture(event.pointerId);
  }

  function onResizeMove(event: ReactPointerEvent<HTMLDivElement>) {
    const drag = dragRef.current;
    if (!drag) return;
    const next = Math.min(640, Math.max(320, drag.startWidth + (drag.startX - event.clientX)));
    onWidthChange(next);
  }

  function endResize(event: ReactPointerEvent<HTMLDivElement>) {
    if (!dragRef.current) return;
    dragRef.current = null;
    document.body.classList.remove("chat-resizing");
    if (event.currentTarget.hasPointerCapture(event.pointerId)) {
      event.currentTarget.releasePointerCapture(event.pointerId);
    }
  }

  if (!open) {
    return (
      <button className="chat-strip" onClick={onOpen} title="展开对话（Ctrl+J）">
        {icon("chat")}
        <span className="chat-strip-label">对话</span>
      </button>
    );
  }

  const canSend =
    !sending && !streaming &&
    (input.trim() !== "" || attachments.length > 0 || chatContext.length > 0) &&
    !(refineTargetId != null && input.trim() === "");

  const isWelcome = messages.length === 1 && messages[0].id === 0;
  const lastAssistantId = [...messages]
    .reverse()
    .find((m) => m.role === "assistant" && m.id !== 0 && m.text && !m.failed)?.id;

  return (
    <aside
      className={`chat-panel ${dragOver ? "drag-over" : ""}`}
      style={narrow ? undefined : { width, flexBasis: width }}
      onDragOver={(e) => {
        if (!e.dataTransfer.types.includes("Files")) return;
        e.preventDefault();
        e.dataTransfer.dropEffect = "copy";
        setDragOver(true);
      }}
      onDragLeave={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node)) setDragOver(false);
      }}
      onDrop={(e) => {
        e.preventDefault();
        setDragOver(false);
        if (e.dataTransfer.files.length) void addFiles(e.dataTransfer.files);
      }}
    >
      {!narrow ? (
        <div
          className="chat-resizer"
          title="拖拽调整对话栏宽度"
          onPointerDown={startResize}
          onPointerMove={onResizeMove}
          onPointerUp={endResize}
          onPointerCancel={endResize}
        />
      ) : null}

      <header className="chat-head">
        <div className="chat-head-left" ref={menuRef}>
          <button
            className="session-switch"
            onClick={() => setMenuOpen((value) => !value)}
            title="切换历史会话"
          >
            {icon("clock", "icon session-clock")}
            <span className="session-switch-title">{sessionTitle}</span>
            <span className={`session-chevron ${menuOpen ? "up" : ""}`}>{icon("chevronDown")}</span>
          </button>

          {menuOpen ? (
            <div className="session-menu">
              <div className="session-menu-head">历史会话</div>
              {sessions.length === 0 ? (
                <p className="session-empty">还没有历史会话</p>
              ) : (
                <div className="session-list">
                  {sessions.map((session) => (
                    <div
                      key={session.id}
                      className={`session-item ${session.id === sessionId ? "active" : ""}`}
                      role="button"
                      tabIndex={0}
                      onClick={() => {
                        setMenuOpen(false);
                        onSelectSession(session.id);
                      }}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          setMenuOpen(false);
                          onSelectSession(session.id);
                        }
                      }}
                    >
                      <span className="session-dot" />
                      <span className="session-item-main">
                        <span className="session-item-title">{session.title}</span>
                        <span className="session-item-meta">
                          {formatSessionTime(session.updatedAt)} · {session.messageCount} 条
                        </span>
                      </span>
                      <button
                        className="session-delete"
                        title="删除会话"
                        onClick={(e) => {
                          e.stopPropagation();
                          onDeleteSession(session.id);
                        }}
                      >
                        {icon("trash")}
                      </button>
                    </div>
                  ))}
                </div>
              )}
            </div>
          ) : null}
        </div>

        <div className="chat-head-actions">
          <button className="icon-btn" title="新建对话" onClick={onNewConversation}>
            {icon("plus")}
          </button>
          <button className="icon-btn chat-collapse-btn" title="收起对话 Ctrl+J" onClick={onClose}>
            {icon("collapse")}
          </button>
        </div>
      </header>

      <div className="chat-scroll" ref={scrollRef} onScroll={onScroll}>
        {messages.map((message) =>
          message.role === "user" ? (
            <div className="msg-row user" key={message.id}>
              {message.contexts?.length ? (
                <div className="msg-ctx">
                  {message.contexts.map((label) => (
                    <span className="msg-ctx-chip" key={label}>{label}</span>
                  ))}
                </div>
              ) : null}
              <div className="user-bubble">{message.text}</div>
            </div>
          ) : (
            <div className={`msg-row assistant ${message.failed ? "failed" : ""}`} key={message.id}>
              <div className="ai-head">
                <span className="ai-dot" />
                <span className="ai-name">情报官</span>
              </div>

              {message.steps?.length ? (
                <StepsBar steps={message.steps} streaming={message.streaming} />
              ) : null}

              <div className={`ai-text ${message.streaming ? "streaming" : ""}`}>
                {message.text ? (
                  <MarkdownText text={message.text} />
                ) : message.streaming ? (
                  <span className="ai-thinking">
                    正在思考<span className="thinking-dots" />
                  </span>
                ) : null}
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

              {(message.proposals ?? []).some((proposal) => proposal.kind === "task_change") ? (
                message.proposals!
                  .filter(
                    (
                      proposal
                    ): proposal is Extract<CopilotProposal, { kind: "task_change" }> =>
                      proposal.kind === "task_change"
                  )
                  .map((proposal) => (
                    <div className="ai-card" key={proposal.id}>
                      <DraftCard
                        message={{
                          ...message,
                          draft: proposal.payload.draft,
                          action: proposal.payload.action,
                          taskId: proposal.payload.taskId,
                          confirmed: proposal.status === "confirmed",
                          discarded: proposal.status === "discarded",
                          superseded: false,
                        }}
                        providers={providers}
                        expanded={expandedCards.includes(proposal.id)}
                        busy={busyIds.includes(proposal.id)}
                        onToggle={() =>
                          setExpandedCards((current) =>
                            current.includes(proposal.id)
                              ? current.filter((id) => id !== proposal.id)
                              : [...current, proposal.id]
                          )
                        }
                        onPatch={(patch) => onPatchProposalDraft(message.id, proposal.id, patch)}
                        onConfirm={() => onConfirmTaskProposal(message, proposal)}
                        onRefine={() => onRefineTaskProposal(message, proposal)}
                        onDiscard={() => onDiscardProposal(message, proposal)}
                      />
                    </div>
                  ))
              ) : message.draft ? (
                <div className="ai-card">
                  <DraftCard
                    message={message}
                    providers={providers}
                    expanded={expandedId === message.id}
                    busy={busyIds.includes(`msg-${message.id}`)}
                    onToggle={() => onToggleExpand(message.id)}
                    onPatch={(patch) => onPatchDraft(message.id, patch)}
                    onConfirm={() => onConfirmDraft(message)}
                    onRefine={() => onRefineDraft(message.id)}
                    onDiscard={() => onDiscardDraft(message)}
                  />
                </div>
              ) : null}

              {message.proposals
                ?.filter((proposal) => proposal.kind !== "task_change")
                .map((proposal) => (
                  <div className="ai-card" key={proposal.id}>
                    <ProposalCards
                      proposal={proposal}
                      busy={busyIds.includes(proposal.id)}
                      onConfirm={(target, override) => onConfirmProposal(message, target, override)}
                      onDiscard={(target) => onDiscardProposal(message, target)}
                    />
                  </div>
                ))}

              {message.watchlistDraft ? (
                <div className="ai-card">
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
                </div>
              ) : null}

              {!message.streaming && message.text && message.id !== 0 ? (
                <div className="msg-actions">
                  <button onClick={() => void copyMessage(message)}>
                    {icon("copy")}
                    {copiedId === message.id ? "已复制" : "复制全文"}
                  </button>
                  {message.id === lastAssistantId && !sending ? (
                    <button onClick={onRegenerate}>
                      {icon("refresh")}
                      重新生成
                    </button>
                  ) : null}
                </div>
              ) : null}
            </div>
          )
        )}

        {isWelcome ? (
          <div className="chat-welcome">
            <p className="chat-welcome-title">从一个问题开始</p>
            <p className="chat-welcome-hint">可直接提问，或把简报、清单加入对话一起分析。</p>
            <div className="chat-welcome-cards">
              {EXAMPLES.map((example) => (
                <button key={example} className="example-card" onClick={() => onInputChange(example)}>
                  {example}
                </button>
              ))}
            </div>
          </div>
        ) : null}
      </div>

      <div className="composer-wrap">
        {showJump ? (
          <button className="jump-bottom" onClick={scrollToBottom} title="回到底部">
            {icon("chevronDown")}
            <span>回到底部</span>
          </button>
        ) : null}

        <div className="composer-card">
          {watchlistRefineId != null && watchlistRefineName ? (
            <div className="composer-chips">
              <span className="ctx-chip ctx-refine">
                {icon("chat")} 正在探讨追踪计划：{watchlistRefineName}
                <button className="ctx-x" title="退出探讨" onClick={onExitWatchlistRefine}>{icon("close")}</button>
              </span>
            </div>
          ) : null}

          {refineTargetId != null ? (
            <div className="composer-chips">
              <span className="ctx-chip">
                正在微调：{refineName || "草稿"}
                <button className="ctx-x" title="取消微调" onClick={onCancelRefine}>{icon("close")}</button>
              </span>
            </div>
          ) : null}

          {chatContext.length ? (
            <div className="composer-chips">
              {chatContext.map((item) => (
                <span className="ctx-chip" key={item.id} title={item.content}>
                  {CONTEXT_LABEL[item.kind] ?? "上下文"} · {item.title}
                  <button className="ctx-x" title="移除" onClick={() => onRemoveContext(item.id)}>{icon("close")}</button>
                </span>
              ))}
            </div>
          ) : null}

          {attachments.length > 0 ? (
            <>
              <div className="composer-chips">
                {attachments.map((file, i) => (
                  <span className="ctx-chip" key={`${file.fileName}-${i}`} title={file.fileName}>
                    {icon("clip")} {file.fileName}
                    <button
                      className="ctx-x"
                      title="移除"
                      onClick={() =>
                        setAttachments((current) => {
                          const next = current.filter((_, idx) => idx !== i);
                          if (next.length === 0) setAttachmentMode("chat");
                          return next;
                        })
                      }
                    >
                      {icon("close")}
                    </button>
                  </span>
                ))}
              </div>
              <div className="attachment-mode">
                <span className="attachment-mode-label">附件用途</span>
                <div className="mode-switch" role="group" aria-label="附件用途">
                  <button
                    type="button"
                    className={`mode-option ${attachmentMode === "chat" ? "active" : ""}`}
                    onClick={() => setAttachmentMode("chat")}
                  >
                    普通对话
                  </button>
                  <button
                    type="button"
                    className={`mode-option ${attachmentMode === "watchlist" ? "active" : ""}`}
                    onClick={() => setAttachmentMode("watchlist")}
                  >
                    导入为追踪清单
                  </button>
                </div>
              </div>
            </>
          ) : null}

          {fileError ? <p className="composer-error">{fileError}</p> : null}

          <textarea
            ref={composerRef}
            className="composer-input"
            value={input}
            onChange={(e) => onInputChange(e.currentTarget.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
                e.preventDefault();
                if (canSend) sendWithAttachments();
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

          <div className="composer-tools">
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
              className="tool-icon"
              title="附加文件（或拖拽到对话区）"
              onClick={() => fileInputRef.current?.click()}
            >
              {icon("clip")}
            </button>
            {viewLabel ? (
              <span className="view-chip" title="当前阅读视角会随对话一起提交">
                {icon("eye")}
                <span className="view-chip-text">当前视角：{viewLabel}</span>
              </span>
            ) : null}
            <span className="composer-tools-spacer" />
            {streaming ? (
              <button className="send-btn stop" title="停止生成" onClick={onStop}>
                {icon("stop")}
              </button>
            ) : (
              <button className="send-btn" title="发送（Enter）" disabled={!canSend} onClick={sendWithAttachments}>
                {icon("arrowUp")}
              </button>
            )}
          </div>
        </div>
      </div>
    </aside>
  );
}
