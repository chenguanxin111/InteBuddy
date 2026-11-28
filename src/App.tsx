import { useEffect, useRef, useState } from "react";
import {
  createWatchlistWithItems,
  createTask,
  addWatchlistItem,
  deleteWatchlist,
  getWatchlistItems,
  listWatchlists,
  refineWatchlistDraft,
  deleteTask,
  getBrief,
  getLatestBrief,
  getTodayMergedBrief,
  listAnnotations,
  listBriefs,
  listFilteredItems,
  listBriefFeedbacks,
  listItems,
  listProviders,
  listTasks,
  restoreFilteredItem,
  runTaskNow,
  stopTaskRun,
  getActiveRunTraces,
  saveAnnotation,
  submitFeedback,
  toggleTaskStatus,
  toggleWatchlistStatus,
  updateTask,
  countItems,
  listenBriefOpen,
  listenRunProgress,
  listenTasksChanged,
  listenWatchlistOpen,
  listenPreferenceProposed,
  confirmPreference,
  listUpcomingDeadlines,
  refineDraft,
  listChatSessions,
  getChatMessages,
  deleteChatSession,
  deleteTrailingAssistant,
  clearChatMessageDraft,
  deleteChatMessage,
  streamChatTurn,
  stopChatStream,
  listenChatStep,
  listenChatDelta,
  listenChatDone,
  listenChatError,
  applyPreferenceProposal,
  applyProfileProposal,
  applyWatchlistTriageProposal,
  applyRssFeedsProposal,
  updateChatMessageProposals,
} from "./api/tauri";
import type {
  AnnotationRow,
  BriefItem,
  BriefSummary,
  BriefView,
  ChatAttachmentPayload,
  ChatContext,
  ChatMessage,
  ChatParentItem,
  ChatSessionRow,
  ChatStepView,
  CopilotProposal,
  CopilotProposalStatus,
  Draft,
  FilteredItem,
  Item,
  PlanResult,
  PreferenceRow,
  PreviewItem,
  ProviderMeta,
  RunProgressEvent,
  Selection,
  StoredChatMessage,
  StreamChatContext,
  TaskRow,
  Watchlist,
  WatchlistItem,
  Workspace,
} from "./types";
import { CONTEXT_LABEL, isFocusPriority, priorityLabel, SOURCE_LABEL } from "./types";
import Sidebar from "./components/Sidebar";
import ChatPanel from "./components/ChatPanel";
import type { ProposalConfirmOverride } from "./components/ProposalCards";
import CommentModal from "./components/CommentModal";
import TaskEditorModal from "./components/TaskEditorModal";
import TaskCreateModal from "./components/TaskCreateModal";
import BriefWorkspace from "./views/BriefView";
import ItemsView from "./views/ItemsView";
import MemoryView from "./views/MemoryView";
import ScheduleView from "./views/ScheduleView";
import SettingsView from "./views/SettingsView";
import WatchlistView from "./views/WatchlistView";
import WatchlistImportModal from "./components/WatchlistImportModal";
import "./App.css";
import "./styles/theme.css";

const WELCOME_TEXT =
  "告诉我你关注什么，我会整理成监控任务；也可以把简报条目或选中的句子加进来，直接问我就行。";

const welcomeMessage = (): ChatMessage => ({ id: 0, role: "assistant", text: WELCOME_TEXT });

function parseJson<T>(raw: string | null): T | null {
  if (!raw) return null;
  try {
    return JSON.parse(raw) as T;
  } catch {
    return null;
  }
}

/** 视角上下文只保留关键信息，避免把整份简报塞进提示词 */
function truncateText(text: string, max: number): string {
  return text.length <= max ? text : `${text.slice(0, max)}…（内容过长已截断）`;
}

/** 把后端持久化消息还原成界面消息 */
function messageFromRow(row: StoredChatMessage): ChatMessage {
  const contextsRaw = parseJson<StreamChatContext[]>(row.contextsJson);
  // 兼容旧数据：历史版本曾把“当前阅读视角”塞进显式上下文，重载后不应再显示成假胶囊
  const explicitContexts = contextsRaw?.filter((item) => item.kind !== "view");
  const plan = parseJson<PlanResult>(row.draftJson);
  const savedProposals = parseJson<CopilotProposal[]>(row.proposalsJson);
  const message: ChatMessage = {
    // 负数 id 避免与本轮临时自增 id 冲突
    id: -row.id,
    messageId: row.id,
    role: row.role,
    text: row.content,
    contexts: explicitContexts?.map(
      (item) => `${CONTEXT_LABEL[item.kind] ?? "上下文"} · ${item.title}`
    ),
    // 完整 StreamChatContext 一并还原，历史会话里点重新生成不会丢上下文
    contextPayload: explicitContexts?.length ? explicitContexts : undefined,
    steps: parseJson<ChatStepView[]>(row.stepsJson) ?? undefined,
  };
  if (row.role !== "assistant") return message;

  // 新会话优先用 proposalsJson 还原；老会话回落到 draftJson，保证已确认状态不复活
  if (savedProposals?.length) {
    // 任务变更卡按提案逐张渲染，不再折叠成一条 message.draft
    message.proposals = savedProposals;
  } else if (plan) {
    message.draft = plan.draft;
    message.action = plan.action;
    message.taskId = plan.taskId;
  }
  return message;
}

export default function App() {
  const idRef = useRef(1);
  const nextId = () => idRef.current++;

  const [workspace, setWorkspace] = useState<Workspace>("brief");
  const [selection, setSelection] = useState<Selection>({ kind: "today" });
  /** 始终指向最新选中视图，避免异步任务/请求返回时用旧闭包覆写已切换的页面 */
  const selectionRef = useRef<Selection>(selection);
  selectionRef.current = selection;
  const briefReqSeq = useRef(0);
  const watchlistReqSeq = useRef(0);
  const [taskbarOpen, setTaskbarOpen] = useState(
    () => localStorage.getItem("ib.taskbar.v3") !== "0"
  );
  const [chatOpen, setChatOpen] = useState(() => {
    const stored = localStorage.getItem("ib.chatbar.v3");
    if (stored === "0") return false;
    if (stored === "1") return true;
    return window.innerWidth >= 1000;
  });
  const [viewportWidth, setViewportWidth] = useState(() => window.innerWidth);
  const [chatWidth, setChatWidth] = useState(() => {
    const stored = Number(localStorage.getItem("ib.chatwidth.v1"));
    return Number.isFinite(stored) && stored >= 320 && stored <= 640 ? stored : 380;
  });
  const [sessions, setSessions] = useState<ChatSessionRow[]>([]);
  const [sessionId, setSessionId] = useState<number | null>(null);
  const [streaming, setStreaming] = useState(false);
  const streamRef = useRef<{
    requestId: string;
    assistantId: number;
    stopped?: boolean;
  } | null>(null);

  const [tasks, setTasks] = useState<TaskRow[]>([]);
  const [watchlists, setWatchlists] = useState<Watchlist[]>([]);
  const [watchlistItems, setWatchlistItems] = useState<WatchlistItem[]>([]);
  const [deadlines, setDeadlines] = useState<WatchlistItem[]>([]);
  const [importOpen, setImportOpen] = useState(false);
  const [providers, setProviders] = useState<ProviderMeta[]>([]);
  const [items, setItems] = useState<Item[]>([]);
  const [total, setTotal] = useState(0);
  const [annotations, setAnnotations] = useState<AnnotationRow[]>([]);

  const [brief, setBrief] = useState<BriefView | null>(null);
  const [history, setHistory] = useState<BriefSummary[]>([]);
  const [filtered, setFiltered] = useState<FilteredItem[]>([]);
  const [briefError, setBriefError] = useState("");
  const [briefMessage, setBriefMessage] = useState("");
  /** 轻量提示（如“已记住偏好”），2.4 秒自动消失 */
  const [toast, setToast] = useState("");
  /** 当前简报条目的乐观反馈映射：itemId → up/down */
  const [feedbackMap, setFeedbackMap] = useState<Record<number, "up" | "down">>({});
  /** 后台提炼出的待确认品味建议，按到达顺序逐条展示 */
  const [pendingBanners, setPendingBanners] = useState<PreferenceRow[]>([]);
  /** 每个条目最新一次反馈请求序号，用于丢弃过期响应 */
  const feedbackSeq = useRef<Record<number, number>>({});
  /** 当前简报 id 的即时快照，避免异步响应时闭包拿到旧简报 */
  const briefIdRef = useRef(0);
  /** 记忆页刷新版本：确认偏好/画像后递增，强制重新拉取 */
  const [memoryVersion, setMemoryVersion] = useState(0);
  const [running, setRunning] = useState(false);
  const [stoppingRun, setStoppingRun] = useState(false);
  /** 按 taskId 追踪所有运行来源（手动/定时/托盘）的实时执行轨迹 */
  const [runProgressByTask, setRunProgressByTask] = useState<Record<number, RunProgressEvent[]>>(
    {}
  );
  /** 当前正在执行中的全部任务 id（包含定时调度与托盘触发） */
  const [runningTaskIds, setRunningTaskIds] = useState<number[]>([]);
  const activeRunTaskRef = useRef<number | null>(null);
  const [restoringId, setRestoringId] = useState<number | null>(null);
  const [settingsVersion, setSettingsVersion] = useState(0);

  const [messages, setMessages] = useState<ChatMessage[]>(() => [welcomeMessage()]);
  const [input, setInput] = useState("");
  const [sending, setSending] = useState(false);
  const [expandedId, setExpandedId] = useState<number | null>(null);
  const [chatContext, setChatContext] = useState<ChatContext[]>([]);
  const [refineTargetId, setRefineTargetId] = useState<number | null>(null);
  /** 微调目标若是一张 task_change 提案，记录 proposal.id 以支持多卡独立微调 */
  const [refineProposalId, setRefineProposalId] = useState<string | null>(null);
  /** 正在提交的卡片 id（proposal.id 或 msg-<messageId>），用于防连点 */
  const [busyIds, setBusyIds] = useState<string[]>([]);
  const busyRef = useRef<Set<string>>(new Set());
  /** 始终指向最新消息列表，避免多卡连续确认时用旧快照覆盖彼此状态 */
  const messagesRef = useRef<ChatMessage[]>([]);
  /** 显式追踪计划探讨态：指向当前正在探讨的追踪计划草稿卡消息 id */
  const [watchlistRefineId, setWatchlistRefineId] = useState<number | null>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const composerRef = useRef<HTMLTextAreaElement>(null);

  const [commentTarget, setCommentTarget] = useState<{
    item: BriefItem;
    quote: string;
  } | null>(null);
  const [editorTask, setEditorTask] = useState<TaskRow | null>(null);
  const [createTaskOpen, setCreateTaskOpen] = useState(false);
  // 从“关注任务 + → 在对话中展开”进入的新建任务视角：只服务本轮创建，不读取当前页面内容
  const [newTaskChatView, setNewTaskChatView] = useState(false);
  // 从“时刻表清单 + → 在对话中展开”进入的新建清单视角：同样只服务本轮创建
  const [newWatchlistChatView, setNewWatchlistChatView] = useState(false);

  const selectedTask =
    selection.kind === "task"
      ? tasks.find((task) => task.id === selection.taskId) ?? null
      : null;
  const selectedWatchlist =
    selection.kind === "watchlist"
      ? watchlists.find((w) => w.id === selection.watchlistId) ?? null
      : null;

  async function refreshDeadlines() {
    try {
      setDeadlines(await listUpcomingDeadlines(14));
    } catch {
      // 倒计时为增强信息，失败静默
    }
  }

  async function refreshWatchlists() {
    try {
      setWatchlists(await listWatchlists());
      void refreshDeadlines();
    } catch (e) {
      setBriefError(String(e));
    }
  }

  async function selectWatchlist(id: number) {
    const seq = ++watchlistReqSeq.current;
    const nextSel: Selection = { kind: "watchlist", watchlistId: id };
    selectionRef.current = nextSel;
    setNewTaskChatView(false);
    setNewWatchlistChatView(false);
    setWorkspace("watchlist");
    setSelection(nextSel);
    try {
      const rows = await getWatchlistItems(id);
      if (watchlistReqSeq.current !== seq) return;
      setWatchlistItems(rows);
    } catch (e) {
      if (watchlistReqSeq.current === seq) {
        setBriefError(String(e));
      }
    }
    if (watchlistReqSeq.current === seq) {
      await refreshWatchlists();
    }
  }

  async function refreshAll() {
    try {
      const [taskList, providerList, list, count, marks] = await Promise.all([
        listTasks(),
        listProviders(),
        listItems(100),
        countItems(),
        listAnnotations(),
      ]);
      setTasks(taskList);
      setWatchlists(await listWatchlists());
      void refreshDeadlines();
      setProviders(providerList);
      setItems(list);
      setTotal(count);
      setAnnotations(marks);
    } catch (e) {
      setBriefError(String(e));
    }
  }

  async function refreshProviders() {
    try {
      setProviders(await listProviders());
    } catch (e) {
      setBriefError(String(e));
    }
  }

  async function refreshSessions() {
    try {
      setSessions(await listChatSessions());
    } catch {
      // 会话列表失败不打扰主流程
    }
  }

  /** 切会话/新建前中止旧流，避免旧流事件串写进新会话 */
  function abortActiveStream() {
    const active = streamRef.current;
    if (!active) return;
    console.info(`[chat] 中止旧流 request=${active.requestId}`);
    void stopChatStream(active.requestId);
    streamRef.current = null;
    setStreaming(false);
    setSending(false);
  }

  async function loadSession(id: number) {
    abortActiveStream();
    setNewTaskChatView(false);
    setNewWatchlistChatView(false);
    try {
      const rows = await getChatMessages(id);
      const restored = rows.map(messageFromRow);
      setMessages(restored.length > 0 ? restored : [welcomeMessage()]);
      setSessionId(id);
      setExpandedId(null);
      setRefineTargetId(null);
      setRefineProposalId(null);
      setWatchlistRefineId(null);
      setChatContext([]);
    } catch (e) {
      setBriefError(String(e));
    }
  }

  async function removeSession(id: number) {
    try {
      await deleteChatSession(id);
      setSessions(await listChatSessions());
      if (id === sessionId) {
        startNewConversation();
      }
    } catch (e) {
      setBriefError(String(e));
    }
  }

  async function loadBrief(target: Selection) {
    const seq = ++briefReqSeq.current;
    setBriefError("");
    setBriefMessage("");
    try {
      if (target.kind === "today") {
        const [merged, summaries] = await Promise.all([
          getTodayMergedBrief(),
          listBriefs(null, 30),
        ]);
        if (briefReqSeq.current !== seq) return;
        setBrief(merged);
        setHistory(summaries);
        setFiltered([]);
      } else if (target.kind === "task") {
        const summaries = await listBriefs(target.taskId, 30);
        if (briefReqSeq.current !== seq) return;
        setHistory(summaries);
        const first = summaries[0]?.id;
        const view = first != null ? await getBrief(first) : null;
        if (briefReqSeq.current !== seq) return;
        setBrief(view);
        const filteredRows = view && view.id > 0 ? await listFilteredItems(view.id) : [];
        if (briefReqSeq.current !== seq) return;
        setFiltered(filteredRows);
      }
    } catch (e) {
      if (briefReqSeq.current === seq) {
        setBriefError(String(e));
      }
    }
  }

  function selectToday() {
    const nextSel: Selection = { kind: "today" };
    selectionRef.current = nextSel;
    setNewTaskChatView(false);
    setNewWatchlistChatView(false);
    setWorkspace("brief");
    setSelection(nextSel);
    void loadBrief(nextSel);
    void refreshDeadlines();
  }

  function selectTask(task: TaskRow) {
    const nextSel: Selection = { kind: "task", taskId: task.id };
    selectionRef.current = nextSel;
    setNewTaskChatView(false);
    setNewWatchlistChatView(false);
    setWorkspace("brief");
    setSelection(nextSel);
    void loadBrief(nextSel);
  }

  async function openBriefById(id: number | null) {
    const seq = ++briefReqSeq.current;
    setNewTaskChatView(false);
    setNewWatchlistChatView(false);
    setWorkspace("brief");
    setBriefError("");
    setBriefMessage("");
    try {
      const view = id != null ? await getBrief(id) : await getLatestBrief();
      if (briefReqSeq.current !== seq || !view) return;
      if (view.taskId != null) {
        const nextSel: Selection = { kind: "task", taskId: view.taskId };
        selectionRef.current = nextSel;
        setSelection(nextSel);
        const summaries = await listBriefs(view.taskId, 30);
        if (briefReqSeq.current !== seq) return;
        setHistory(summaries);
      } else {
        const nextSel: Selection = { kind: "today" };
        selectionRef.current = nextSel;
        setSelection(nextSel);
      }
      setBrief(view);
      const filteredRows = view.id > 0 ? await listFilteredItems(view.id) : [];
      if (briefReqSeq.current !== seq) return;
      setFiltered(filteredRows);
    } catch (e) {
      if (briefReqSeq.current === seq) {
        setBriefError(String(e));
      }
    }
  }

  useEffect(() => {
    void refreshAll();
    void loadBrief({ kind: "today" });

    let disposed = false;
    let unlistenBrief: (() => void) | undefined;
    let unlistenTasks: (() => void) | undefined;
    let unlistenProgress: (() => void) | undefined;
    let unlistenWatchlist: (() => void) | undefined;
    let unlistenPreference: (() => void) | undefined;

    void listenBriefOpen((id) => void openBriefById(id)).then((fn) => {
      if (disposed) fn();
      else unlistenBrief = fn;
    });
    void listenTasksChanged(() => {
      void refreshAll();
      setSettingsVersion((value) => value + 1);
    }).then((fn) => {
      if (disposed) fn();
      else unlistenTasks = fn;
    });
    void getActiveRunTraces()
      .then((snapshot) => {
        if (disposed) return;
        const ids: number[] = [];
        const byTask: Record<number, RunProgressEvent[]> = {};
        for (const [rawId, steps] of Object.entries(snapshot)) {
          const taskId = Number(rawId);
          if (!Number.isFinite(taskId)) continue;
          ids.push(taskId);
          byTask[taskId] = steps;
        }
        if (ids.length > 0) {
          setRunningTaskIds((prev) => Array.from(new Set([...prev, ...ids])));
          setRunProgressByTask((prev) => ({ ...byTask, ...prev }));
        }
      })
      .catch(() => {
        // 读取活跃轨迹失败不阻塞主流程
      });

    void listenRunProgress((event) => {
      const taskId = event.taskId;
      setRunProgressByTask((prev) => {
        const current = prev[taskId] ?? [];
        const prevFinished = current.some((item) => item.step === "done");
        // 上一轮已结束且收到非 done 新事件，说明新一轮执行开始，重置该任务轨迹
        const base = prevFinished && event.step !== "done" ? [] : current;
        const index = base.findIndex((item) => item.step === event.step);
        const nextSteps =
          index < 0
            ? [...base, event]
            : base.map((item, i) => (i === index ? event : item));
        return { ...prev, [taskId]: nextSteps };
      });

      if (event.step === "done") {
        setRunningTaskIds((prev) => prev.filter((id) => id !== taskId));
        // 定时调度 / 托盘触发的任务完成后自动刷新简报与列表，不再遗漏进度和结果
        if (activeRunTaskRef.current !== taskId) {
          void refreshAll();
          const current = selectionRef.current;
          if (current.kind === "task" && current.taskId === taskId) {
            void loadBrief({ kind: "task", taskId });
          } else if (current.kind === "today") {
            void loadBrief({ kind: "today" });
          }
          if (event.detail.includes("任务已手动中止")) {
            setToast("已中止任务执行");
          }
        }
      } else {
        setRunningTaskIds((prev) => (prev.includes(taskId) ? prev : [...prev, taskId]));
      }
    }).then((fn) => {
      if (disposed) fn();
      else unlistenProgress = fn;
    });
    void listenWatchlistOpen((id) => {
      if (id == null) {
        setWorkspace("watchlist");
        return;
      }
      void selectWatchlist(id);
    }).then((fn) => {
      if (disposed) fn();
      else unlistenWatchlist = fn;
    });
    void listenPreferenceProposed((row) => {
      // 后台提炼完成：把待确认建议排进轻量确认条，不弹窗、不抢焦点
      setPendingBanners((prev) =>
        prev.some((item) => item.id === row.id) ? prev : [...prev, row]
      );
      // 记忆页若正在展示，也能立刻看到新生成的待确认建议
      setMemoryVersion((version) => version + 1);
    }).then((fn) => {
      if (disposed) fn();
      else unlistenPreference = fn;
    });

    return () => {
      disposed = true;
      unlistenBrief?.();
      unlistenTasks?.();
      unlistenProgress?.();
      unlistenWatchlist?.();
      unlistenPreference?.();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const onResize = () => setViewportWidth(window.innerWidth);
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  // 加载或切换简报时拉取每个条目已选的反馈，恢复按钮高亮态。
  // 今日总览是 id=0 的虚拟简报，也要拉取（后端会汇总今天所有真实简报）。
  useEffect(() => {
    const currentBriefId = brief?.id;
    briefIdRef.current = currentBriefId ?? 0;
    if (currentBriefId === undefined) {
      setFeedbackMap({});
      return;
    }
    let disposed = false;
    void listBriefFeedbacks(currentBriefId)
      .then((rows) => {
        if (disposed) return;
        const next: Record<number, "up" | "down"> = {};
        for (const row of rows) next[row.itemId] = row.kind;
        setFeedbackMap(next);
      })
      .catch(() => {
        if (!disposed) setFeedbackMap({});
      });
    return () => {
      disposed = true;
    };
  }, [brief?.id]);

  useEffect(() => {
    localStorage.setItem("ib.taskbar.v3", taskbarOpen ? "1" : "0");
  }, [taskbarOpen]);

  useEffect(() => {
    localStorage.setItem("ib.chatbar.v3", chatOpen ? "1" : "0");
  }, [chatOpen]);

  // 启动时加载历史会话，默认打开最近一次
  useEffect(() => {
    void listChatSessions()
      .then((list) => {
        setSessions(list);
        if (list.length > 0) void loadSession(list[0].id);
      })
      .catch(() => {
        // 会话列表加载失败时保持欢迎页
      });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // 流式事件：step / delta / done / error
  useEffect(() => {
    let disposed = false;
    const unlisteners: Array<() => void> = [];
    const keep = (promise: Promise<() => void>) =>
      void promise.then((fn) => (disposed ? fn() : unlisteners.push(fn)));

    keep(
      listenChatStep((event) => {
        const active = streamRef.current;
        if (!active || event.requestId !== active.requestId) return;
        if (event.sessionId) setSessionId(event.sessionId);
        setMessages((current) =>
          current.map((message) => {
            if (message.id !== active.assistantId) return message;
            const steps = message.steps ? [...message.steps] : [];
            const index = steps.findIndex((step) => step.stepId === event.stepId);
            const step: ChatStepView = {
              stepId: event.stepId,
              label: event.label,
              status: event.status,
            };
            if (index >= 0) steps[index] = step;
            else steps.push(step);
            return { ...message, steps };
          })
        );
      })
    );

    keep(
      listenChatDelta((event) => {
        const active = streamRef.current;
        if (!active || event.requestId !== active.requestId) return;
        if (event.sessionId) setSessionId(event.sessionId);
        setMessages((current) =>
          current.map((message) =>
            message.id === active.assistantId
              ? { ...message, text: message.text + event.content }
              : message
          )
        );
      })
    );

    keep(
      listenChatDone((event) => {
        const active = streamRef.current;
        if (!active || event.requestId !== active.requestId) return;
        // 任务变更卡按 proposals 逐张渲染；plan 仅用于兼容旧后端
        const plan = event.plan ?? null;
        setMessages((current) => {
          let next = current.map((message) =>
            message.id === active.assistantId
              ? {
                  ...message,
                  text: event.fullText || message.text,
                  streaming: false,
                  messageId: event.messageId,
                  ...(event.proposals?.length ? { proposals: event.proposals } : {}),
                  ...(plan && !event.proposals?.length
                    ? {
                        draft: plan.draft,
                        action: plan.action,
                        taskId: plan.taskId,
                      }
                    : {}),
                }
              : message
          );
          // 停止时还没产出任何内容（也没有确认卡）：删掉空占位，避免留下空回复
          if (!event.fullText.trim() && !plan && !event.proposals?.length) {
            next = next.filter((message) => message.id !== active.assistantId);
          }
          return next;
        });
        if (event.sessionId) setSessionId(event.sessionId);
        void refreshSessions();
      })
    );

    keep(
      listenChatError((event) => {
        const active = streamRef.current;
        if (!active || event.requestId !== active.requestId) return;
        setMessages((current) =>
          current.map((message) =>
            message.id === active.assistantId
              ? { ...message, streaming: false, failed: true, text: message.text || event.message }
              : message
          )
        );
      })
    );

    return () => {
      disposed = true;
      unlisteners.forEach((fn) => fn());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    localStorage.setItem("ib.chatwidth.v1", String(chatWidth));
  }, [chatWidth]);

  useEffect(() => {
    if (!toast) return;
    const timer = window.setTimeout(() => setToast(""), 2400);
    return () => window.clearTimeout(timer);
  }, [toast]);

  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (!event.ctrlKey || event.altKey || event.metaKey) return;
      const key = event.key.toLowerCase();
      if (key === "j") {
        event.preventDefault();
        setChatOpen((current) => !current);
      }
      if (key === "b") {
        event.preventDefault();
        setTaskbarOpen((current) => !current);
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  function addContext(
    kind: ChatContext["kind"],
    title: string,
    content: string,
    extra?: { parentItem?: ChatParentItem; selectedQuote?: string }
  ) {
    setChatOpen(true);
    console.info(`[chat] 挂载上下文 kind=${kind} title=${title} 长度=${content.length}字`);
    setChatContext((current) => {
      const duplicated = current.some(
        (item) =>
          item.kind === kind &&
          item.title === title &&
          (item.selectedQuote ?? "") === (extra?.selectedQuote ?? "")
      );
      if (duplicated) return current;
      return [...current, { id: nextId(), kind, title, content, ...extra }].slice(-6);
    });
    // 自动展开后聚焦右侧输入框，用户可直接接着提问
    window.setTimeout(() => composerRef.current?.focus(), 80);
  }

  /** 条目所属的完整情报背景，供划词与深挖共用 */
  function itemParentContext(item: BriefItem): ChatParentItem {
    return {
      itemId: item.id,
      title: item.title,
      summary: item.summary,
      source: SOURCE_LABEL[item.source] ?? item.source,
      publishedAt: item.publishedAt,
      url: item.url,
      taskName: brief?.taskName || selectedTask?.name || "",
    };
  }

  function addTaskContext(task: TaskRow) {
    const sources = task.sources.map((source) => SOURCE_LABEL[source] ?? source).join(" / ");
    addContext(
      "task",
      task.name,
      `${task.status === "paused" ? "已暂停 · " : ""}${task.freqType} ${task.freqTime}${
        sources ? ` · 来源：${sources}` : ""
      }`
    );
  }

  function addItemContext(item: BriefItem, quote?: string) {
    const parentItem = itemParentContext(item);
    if (quote) {
      addContext("quote", item.title, quote, { parentItem, selectedQuote: quote });
      return;
    }
    addContext("item", item.title, `${item.summary}\n原文：${item.url}`, { parentItem });
  }

  /** 深挖：不再打开独立抽屉，直接把完整条目挂进右侧对话并发起流式解读 */
  async function diveItemIntoChat(item: BriefItem) {
    if (sending || streaming) return;
    setChatOpen(true);
    const context: StreamChatContext = {
      kind: "item",
      title: item.title,
      content:
        "请从核心结论、潜在影响、关键细节、后续值得追踪的线索四个角度，深度拆解这条情报。",
      parentItem: itemParentContext(item),
    };
    await runStreamTurn(`深度解读：《${item.title}》`, [context], {
      labels: [`深挖 · ${item.title}`],
    });
  }

  function addBriefContext() {
    if (!brief) return;
    const content = [
      `生成时间：${brief.createdAt}`,
      ...brief.keyPoints.map((point) => `· ${point}`),
      ...brief.sections
        .flatMap((section) => section.items)
        .slice(0, 3)
        .map((item) => `· ${item.title} ${item.url}`),
    ].join("\n");
    addContext("task", brief.taskName, content);
  }

  /**
   * 当前阅读视角：只作为 activeViewContext 专用参数提交，绝不混入显式挂载的 context。
   * 没有可读内容时返回 null，底部也不再显示视角标签。
   */
  function buildActiveViewContext(): { label: string; content: string } | null {
    // 新建任务专用视角：不携带当前简报/清单内容，避免污染创建上下文
    if (newTaskChatView) {
      return {
        label: "创建新的监控任务",
        content:
          "用户正在新建一个监控任务。请通过 1-2 轮澄清提问帮助其明确：核心监控目标与想过滤的噪音、2-4 个关注维度、推送频率与信源倾向。不要引用或假设当前页面其他任务的内容。",
      };
    }
    // 新建清单专用视角：不携带当前简报/清单内容，避免污染创建上下文
    if (newWatchlistChatView) {
      return {
        label: "新建时刻表清单",
        content:
          "用户正在新建一个时刻表清单。优先调用 propose_watchlist_create：若用户已提供清单文件/文本或说明分级依据，直接调用工具生成草稿确认卡；仅在信息不足时做 1-2 轮简洁追问。用户要求全收时不得擅自删减条目。不要引用或假设当前页面其他清单的内容。",
      };
    }
    if (workspace === "brief" && brief) {
      const items = brief.sections.flatMap((section) => section.items);
      const lines = [
        `简报：${brief.taskName || "今日简报"}`,
        // 当前正开着某个任务简报时明确任务 ID，便于 Agent 直接生成 update 草稿
        ...(selection.kind === "task" && brief.taskId != null
          ? [`任务 ID：${brief.taskId}`]
          : []),
        `生成时间：${brief.createdAt}`,
        ...(brief.keyPoints.length
          ? ["要点：", ...brief.keyPoints.map((point) => `· ${point}`)]
          : []),
        ...(items.length
          ? [
              "条目：",
              // 最多 15 条，摘要前 120 字，控制 token 同时保证能对上“第 N 条”
              ...items.slice(0, 15).map((item, index) => {
                const summary = truncateText(item.summary.replace(/\s+/g, " ").trim(), 120);
                return `${index + 1}. ${item.title}｜来源：${
                  SOURCE_LABEL[item.source] ?? item.source
                }${summary ? `｜${summary}` : ""}`;
              }),
            ]
          : []),
      ];
      const taskName = selectedTask?.name ?? brief.taskName ?? "任务";
      return {
        label:
          selection.kind === "task"
            ? taskName.endsWith("简报")
              ? taskName
              : `${taskName}简报`
            : `今日总览 · ${items.length} 条情报`,
        content: truncateText(lines.join("\n"), 4000),
      };
    }
    if (workspace === "watchlist" && selectedWatchlist) {
      const focusCount = watchlistItems.filter((item) => isFocusPriority(item.priority)).length;
      const normalCount = watchlistItems.length - focusCount;
      const top = [...watchlistItems]
        .sort((a, b) => Number(isFocusPriority(b.priority)) - Number(isFocusPriority(a.priority)))
        .slice(0, 20);
      const lines = [
        `时刻表清单：${selectedWatchlist.name}`,
        `共 ${watchlistItems.length} 项（重点关注 ${focusCount} / 普通追踪 ${normalCount}，全量持续追踪）`,
        ...top.map((item, index) => {
          const eta =
            item.exactDeadline ??
            item.estimatedWindow ??
            (item.estimatedMonth ? `预计 ${item.estimatedMonth} 月` : "待定");
          const update = item.latestUpdate
            ? `｜最新：${truncateText(item.latestUpdate.replace(/\s+/g, " ").trim(), 80)}`
            : "";
          return `${index + 1}. ${item.name}｜${priorityLabel(item.priority)}｜${item.state || "待核验"}｜${eta}${update}`;
        }),
      ];
      return {
        label: selectedWatchlist.name,
        content: truncateText(lines.join("\n"), 3600),
      };
    }
    return null;
  }

  /** 把当前时刻表清单带进对话继续问 AI */
  function addWatchlistContext() {
    if (!selectedWatchlist) return;
    const focused = watchlistItems.filter((item) => isFocusPriority(item.priority));
    const sample = (focused.length > 0 ? focused : watchlistItems).slice(0, 20);
    const content = [
      `清单：${selectedWatchlist.name}`,
      `共 ${watchlistItems.length} 项，重点关注 ${focused.length} 项`,
      ...sample.map(
        (item) =>
          `· [${priorityLabel(item.priority)}] ${item.name}${
            item.category || item.level
              ? `（${[item.category, item.level].filter(Boolean).join(" · ")}）`
              : ""
          }${item.estimatedWindow ? ` · ${item.estimatedWindow}` : ""}`
      ),
    ].join("\n");
    addContext("task", `时刻表清单 · ${selectedWatchlist.name}`, content);
  }

  /** 对话栏：附件统一交给 Agent；是否整理成清单由 Agent 根据用户意图决定 */
  async function handleFilesAttached(
    files: import("./api/fileReader").PreparedFile[],
    text: string
  ) {
    if (sending) return;
    setChatOpen(true);
    await runStreamTurn(text.trim() || "请看看我上传的附件，并结合提问回答。", [], {
      labels: files.map((file) => `📎 ${file.fileName}`),
      attachments: files.map((file) => ({
        fileName: file.fileName,
        ext: file.ext,
        isImage: file.isImage,
        imageDataUrl: file.imageDataUrl,
        text: file.text,
      })),
    });
  }

  function patchWatchlistItem(messageId: number, index: number, patch: Partial<PreviewItem>) {
    setMessages((current) =>
      current.map((message) =>
        message.id === messageId && message.watchlistDraft
          ? {
              ...message,
              watchlistDraft: {
                ...message.watchlistDraft,
                items: message.watchlistDraft.items.map((item, i) =>
                  i === index ? { ...item, ...patch } : item
                ),
              },
            }
          : message
      )
    );
  }

  function removeWatchlistItem(messageId: number, index: number) {
    setMessages((current) =>
      current.map((message) =>
        message.id === messageId && message.watchlistDraft
          ? {
              ...message,
              watchlistDraft: {
                ...message.watchlistDraft,
                items: message.watchlistDraft.items.filter((_, i) => i !== index),
              },
            }
          : message
      )
    );
  }

  /** 草稿卡标题处直接改清单名称 */
  function renameWatchlistDraft(messageId: number, name: string) {
    const trimmed = name.trim();
    if (!trimmed) return;
    setMessages((current) =>
      current.map((message) =>
        message.id === messageId && message.watchlistDraft
          ? { ...message, watchlistDraft: { ...message.watchlistDraft, name: trimmed } }
          : message
      )
    );
  }

  /** 进入 / 退出探讨态：退出后消息走普通对话流程 */
  function startWatchlistRefine(messageId: number) {
    setWatchlistRefineId(messageId);
    setChatOpen(true);
    requestAnimationFrame(() => composerRef.current?.focus());
  }
  function exitWatchlistRefine() {
    setWatchlistRefineId(null);
  }

  /** 组装最近若干轮纯文本对话历史（去掉草稿体），供微调时带上下文 */
  function watchlistChatHistory(): import("./types").ChatTurn[] {
    return messages
      .filter((m) => m.text.trim() && !m.superseded && !m.failed)
      .slice(-8)
      .map((m) => ({
        role: m.role === "user" ? "user" : "assistant",
        text: m.text.trim().slice(0, 400),
      }));
  }

  async function confirmWatchlist(message: ChatMessage) {
    const draft = message.watchlistDraft;
    if (!draft || draft.items.length === 0) return;
    try {
      const id = await createWatchlistWithItems({
        name: draft.name,
        sourceFile: draft.sourceFile,
        items: draft.items.map((item) => ({
          name: item.name,
          category: item.category,
          level: item.level,
          organizer: item.organizer,
          notes: item.notes,
          priority: item.priority,
          recurring: item.recurring ?? true,
          triageReason: item.triageReason,
          estimatedWindow: item.estimatedWindow,
          estimatedMonth: item.estimatedMonth,
        })),
      });
      setMessages((current) =>
        current.map((m) =>
          m.id === message.id && m.watchlistDraft
            ? { ...m, watchlistDraft: { ...m.watchlistDraft, confirmed: true } }
            : m
        )
      );
      if (watchlistRefineId === message.id) setWatchlistRefineId(null);
      await refreshWatchlists();
      await selectWatchlist(id);
    } catch (e) {
      setBriefError(String(e));
    }
  }

  function discardWatchlist(message: ChatMessage) {
    setMessages((current) =>
      current.map((m) =>
        m.id === message.id && m.watchlistDraft
          ? { ...m, watchlistDraft: { ...m.watchlistDraft, discarded: true } }
          : m
      )
    );
    if (refineTargetId === message.id) {
      setRefineTargetId(null);
      setRefineProposalId(null);
    }
    if (watchlistRefineId === message.id) setWatchlistRefineId(null);
  }

  /** 多轮聊天后一键滚回草稿卡 */
  function locateDraft(draftId: number) {
    setExpandedId(draftId);
    const el = document.getElementById(`wl-draft-${draftId}`);
    el?.scrollIntoView({ behavior: "smooth", block: "center" });
  }

  /** 普通对话：走后端 SSE 流式接口，逐字追加 */
  async function runStreamTurn(
    text: string,
    context: StreamChatContext[],
    options?: {
      addUser?: boolean;
      labels?: string[];
      skipSaveUser?: boolean;
      attachments?: ChatAttachmentPayload[];
    }
  ) {
    if (sending || streaming) return;
    const requestId = `req-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
    const assistantId = nextId();
    const activeView = buildActiveViewContext();
    if (options?.addUser !== false) {
      setMessages((current) => [
        ...current,
        { id: nextId(), role: "user", text, contexts: options?.labels, contextPayload: context },
      ]);
    }
    setMessages((current) => [
      ...current,
      { id: assistantId, role: "assistant", text: "", streaming: true, steps: [] },
    ]);
    streamRef.current = { requestId, assistantId };
    setStreaming(true);
    setSending(true);
    console.info(
      `[chat] 流式开始 request=${requestId} session=${sessionId ?? "新会话"} 上下文=${
        context.length
      } 视角=${activeView?.label ?? "无"} 跳过写用户消息=${options?.skipSaveUser === true}`,
      context.map((item) => `${item.kind}/${item.title}/${item.content.length}字`)
    );
    try {
      const receipt = await streamChatTurn({
        sessionId,
        requestId,
        text,
        context,
        activeViewContext: activeView?.content ?? null,
        skipSaveUser: options?.skipSaveUser ?? false,
        attachments: options?.attachments,
      });
      // 只认回执里的 sessionId，绝不能把 messageId 当成会话 id
      if (receipt?.sessionId != null) setSessionId(receipt.sessionId);
    } catch (e) {
      console.error(`[chat] 流式失败 request=${requestId}`, e);
      setMessages((current) =>
        current.map((message) =>
          message.id === assistantId
            ? { ...message, streaming: false, failed: true, text: message.text || String(e) }
            : message
        )
      );
    } finally {
      setMessages((current) =>
        current.map((message) =>
          message.id === assistantId ? { ...message, streaming: false } : message
        )
      );
      // 只有仍是当前流时才复位全局状态，避免旧流收尾把新流的状态清掉
      if (streamRef.current?.requestId === requestId) {
        streamRef.current = null;
        setStreaming(false);
        setSending(false);
      }
      void refreshSessions();
    }
  }

  /** 停止生成：立即恢复输入，保留 streamRef 等后端收尾事件回来 */
  function stopGenerating() {
    const active = streamRef.current;
    if (!active || active.stopped) return;
    streamRef.current = { ...active, stopped: true };
    void stopChatStream(active.requestId);
    setMessages((current) => {
      const target = current.find((message) => message.id === active.assistantId);
      if (!target) return current;
      // 停止时还没产出任何内容：立刻删掉空占位，避免留下空白“情报官”行
      if (!target.text.trim()) {
        return current.filter((message) => message.id !== active.assistantId);
      }
      return current.map((message) =>
        message.id === active.assistantId ? { ...message, streaming: false } : message
      );
    });
    setStreaming(false);
    setSending(false);
  }

  async function regenerate() {
    if (sending || streaming) return;
    const lastUser = [...messages].reverse().find((m) => m.role === "user" && m.text.trim());
    if (!lastUser) return;

    // 先清掉库里上一轮失败或旧的 assistant 回复，避免界面与库中出现重复
    if (sessionId != null) {
      try {
        await deleteTrailingAssistant(sessionId);
      } catch (e) {
        console.warn("[chat] 清理旧回复失败", e);
      }
    }
    setMessages((current) => {
      const index = current.findIndex((m) => m.id === lastUser.id);
      return index >= 0 ? current.slice(0, index + 1) : current;
    });
    // 用户气泡已在界面上保留，库里也不再重复写用户消息
    await runStreamTurn(lastUser.text, lastUser.contextPayload ?? [], {
      addUser: false,
      labels: lastUser.contexts,
      skipSaveUser: true,
    });
  }

  async function send() {
    const raw = input.trim();
    const text =
      raw || (chatContext.length ? "请总结我加入的这些内容，并指出值得继续关注的线索。" : "");
    if (!text || sending || streaming) return;

    const contextLabels = chatContext.map(
      (item) => `${item.kind === "task" ? "任务" : item.kind === "item" ? "情报" : "原句"} · ${item.title}`
    );
    const contextPayload: StreamChatContext[] = chatContext.map(
      ({ id, kind, title, content, parentItem, selectedQuote }) => ({
        id,
        kind,
        title,
        content,
        parentItem,
        selectedQuote,
      })
    );

    // 显式挂载只包含用户主动加入的条目；当前阅读视角走 activeViewContext 专用通道
    console.info(
      `[chat] 发送 session=${sessionId ?? "新会话"} 文本=${text.length}字 显式上下文=${contextPayload.length}`,
      contextPayload.map((item) => `${item.kind}/${item.title}/${item.content.length}字`)
    );

    // 微调目标：支持老的单草稿消息，也支持多张 task_change 里的某一张
    const refineTarget =
      refineTargetId != null
        ? messages.find((message) => message.id === refineTargetId)
        : undefined;
    const refineProposal =
      refineTarget && refineProposalId
        ? refineTarget.proposals?.find(
            (item): item is Extract<CopilotProposal, { kind: "task_change" }> =>
              item.id === refineProposalId && item.kind === "task_change"
          )
        : undefined;
    const refineDraftValue = refineProposal ? refineProposal.payload.draft : refineTarget?.draft;
    // 显式探讨态：只有点过「继续探讨」/刚解析生成草稿，消息才送去微调追踪计划。
    // 退出探讨后消息走普通对话；任务草稿微调（refineTargetId）优先。
    const activeWatchlist =
      refineTarget != null || chatContext.length > 0 || watchlistRefineId == null
        ? undefined
        : messages.find(
            (message) =>
              message.id === watchlistRefineId &&
              message.watchlistDraft &&
              !message.watchlistDraft.confirmed &&
              !message.watchlistDraft.discarded
          );

    setInput("");

    if (activeWatchlist && activeWatchlist.watchlistDraft) {
      setMessages((current) => [
        ...current,
        { id: nextId(), role: "user", text, contexts: contextLabels },
      ]);
      setSending(true);
      try {
        const draft = activeWatchlist.watchlistDraft;
        // 带上最近对话历史 + 上传时背景，后端再拼 profile.hint，模型能接上多轮指代
        const result = await refineWatchlistDraft(draft.items, text, watchlistChatHistory(), draft.summary);
        // 按局部补丁就地更新原草稿卡：先应用 updates，再按索引移除。
        // priority 缺省表示保留原值；可选字段 notes / estimatedWindow 按需覆盖。
        const patched = draft.items.map((item, index) => {
          const update = result.updates.find((u) => u.index === index);
          if (!update) return item;
          return {
            ...item,
            priority: update.priority ?? item.priority,
            triageReason: update.triageReason ?? item.triageReason,
            notes: update.notes ?? item.notes,
            estimatedWindow: update.estimatedWindow ?? item.estimatedWindow,
          };
        });
        const updatedItems = patched.filter((_, index) => !result.removeIndices.includes(index));
        const changed = result.updates.length > 0 || result.removeIndices.length > 0;
        setMessages((current) => [
          ...current.map((message) =>
            message.id === activeWatchlist.id && message.watchlistDraft
              ? { ...message, watchlistDraft: { ...message.watchlistDraft, items: updatedItems } }
              : message
          ),
          // 助手回复单独成一条；有改动才挂变更小标签，纯探讨不打断草稿卡阅读状态
          {
            id: nextId(),
            role: "assistant",
            text: result.reply || (changed ? "已按你的要求更新追踪计划草稿。" : "已记录你的问题。"),
            ...(changed
              ? {
                  watchlistChange: {
                    updated: result.updates.length,
                    removed: result.removeIndices.length,
                    draftId: activeWatchlist.id,
                  },
                }
              : {}),
          },
        ]);
        setChatContext([]);
      } catch (e) {
        setMessages((current) => [
          ...current,
          { id: nextId(), role: "assistant", text: String(e), failed: true },
        ]);
      } finally {
        setSending(false);
      }
      return;
    }

    if (refineTarget && refineDraftValue) {
      setMessages((current) => [
        ...current,
        { id: nextId(), role: "user", text, contexts: contextLabels },
      ]);
      setSending(true);
      try {
        const updated = await refineDraft(refineDraftValue, text);
        if (refineProposal && refineProposalId) {
          // 多卡独立微调：就地替换该提案的草稿，原卡继续待确认
          const proposals = markProposal(refineTarget, refineProposalId, "pending", {
            draft: updated,
          });
          await persistProposals(refineTarget.messageId, proposals);
          setMessages((current) => [
            ...current,
            {
              id: nextId(),
              role: "assistant",
              text: "已按你的要求调整这张任务草稿，确认无误后可启用（原草稿内容已被替换）。",
            },
          ]);
        } else {
          setMessages((current) => [
            ...current.map((message) =>
              message.id === refineTarget.id ? { ...message, superseded: true } : message
            ),
            {
              id: nextId(),
              role: "assistant",
              text: "已按你的要求调整草稿（原草稿保留为历史）。",
              draft: updated,
              action: refineTarget.action,
              taskId: refineTarget.taskId,
            },
          ]);
          setExpandedId(null);
        }
        setRefineTargetId(null);
        setRefineProposalId(null);
        setChatContext([]);
      } catch (e) {
        setMessages((current) => [
          ...current,
          { id: nextId(), role: "assistant", text: String(e), failed: true },
        ]);
      } finally {
        setSending(false);
      }
      return;
    }

    // 普通问答：统一走 SSE 流式
    setChatContext([]);
    await runStreamTurn(text, contextPayload, { labels: contextLabels });
  }

  function patchDraft(messageId: number, patch: Partial<Draft>) {
    setMessages((current) =>
      current.map((message) =>
        message.id === messageId && message.draft
          ? { ...message, draft: { ...message.draft, ...patch } }
          : message
      )
    );
  }

  useEffect(() => {
    messagesRef.current = messages;
  }, [messages]);

  /** 防连点：同一张卡提交中直接忽略后续点击，finally 释放 */
  async function runBusy(key: string, task: () => Promise<void>) {
    if (busyRef.current.has(key)) return;
    busyRef.current.add(key);
    setBusyIds([...busyRef.current]);
    try {
      await task();
    } finally {
      busyRef.current.delete(key);
      setBusyIds([...busyRef.current]);
    }
  }

  /** 提案里的任务草稿：按 proposal.id 独立编辑字段 */
  function patchProposalDraft(messageId: number, proposalId: string, patch: Partial<Draft>) {
    setMessages((current) =>
      current.map((message) => {
        if (message.id !== messageId || !message.proposals) return message;
        return {
          ...message,
          proposals: message.proposals.map((item) =>
            item.id === proposalId && item.kind === "task_change"
              ? {
                  ...item,
                  payload: { ...item.payload, draft: { ...item.payload.draft, ...patch } },
                }
              : item
          ),
        };
      })
    );
  }

  /** 老会话（只有 draftJson、没有 proposals）的任务草稿确认 */
  async function confirmDraft(message: ChatMessage) {
    if (!message.draft) return;
    if (refineTargetId === message.id) {
      setRefineTargetId(null);
      setRefineProposalId(null);
    }
    await runBusy(`msg-${message.id}`, async () => {
      try {
        if (message.action === "update" && message.taskId != null) {
          await updateTask(message.taskId, message.draft!);
          // 保留 Copilot 原有说明正文，只弹出轻量提示
          setMessages((current) =>
            current.map((item) => (item.id === message.id ? { ...item, confirmed: true } : item))
          );
          setToast("任务已更新");
          // 任务条件变了，当前简报视图一并重载
          void loadBrief(selection);
        } else {
          const task = await createTask(message.draft!);
          setMessages((current) =>
            current.map((item) => (item.id === message.id ? { ...item, confirmed: true } : item))
          );
          setToast("任务已启用");
          setSelection({ kind: "task", taskId: task.id });
          setWorkspace("brief");
          void loadBrief({ kind: "task", taskId: task.id });
        }
        // 已确认的草稿同步落库，避免重开软件或切换会话后草稿卡复活成待确认
        if (message.messageId != null) {
          await clearChatMessageDraft(message.messageId).catch((e) =>
            console.warn("[chat] 清理已确认草稿失败", e)
          );
        }
        await refreshAll();
      } catch (e) {
        setMessages((current) => [
          ...current,
          { id: nextId(), role: "assistant", text: String(e), failed: true },
        ]);
      }
    });
  }

  /** 提案流里的单张任务变更卡确认：多张卡可各自独立提交 */
  async function confirmTaskProposal(message: ChatMessage, proposal: CopilotProposal) {
    if (proposal.kind !== "task_change") return;
    const payload = proposal.payload;
    await runBusy(proposal.id, async () => {
      try {
        if (payload.action === "update" && payload.taskId != null) {
          await updateTask(payload.taskId, payload.draft);
          setToast("任务已更新");
          void loadBrief(selection);
        } else {
          const task = await createTask(payload.draft);
          setToast("任务已启用");
          setSelection({ kind: "task", taskId: task.id });
          setWorkspace("brief");
          void loadBrief({ kind: "task", taskId: task.id });
        }
        const proposals = markProposal(message, proposal.id, "confirmed", {
          draft: payload.draft,
        });
        await persistProposals(message.messageId, proposals);
        if (message.messageId != null) {
          await clearChatMessageDraft(message.messageId).catch((e) =>
            console.warn("[chat] 清理已确认草稿失败", e)
          );
        }
        await refreshAll();
      } catch (e) {
        setMessages((current) => [
          ...current,
          { id: nextId(), role: "assistant", text: String(e), failed: true },
        ]);
      }
    });
  }

  /** 老会话的草稿放弃：删除消息，避免重载后复活 */
  function discardDraft(message: ChatMessage) {
    if (refineTargetId === message.id) {
      setRefineTargetId(null);
      setRefineProposalId(null);
    }
    setMessages((current) => current.filter((item) => item.id !== message.id));
    if (message.messageId != null) {
      void deleteChatMessage(message.messageId).catch((e) =>
        console.warn("[chat] 删除已放弃草稿失败", e)
      );
    }
  }

  /**
   * 把某条提案状态（及用户微调后的 payload）写回消息。
   * payloadPatch 用于持久化确认前修改过的 ruleText / updatedProfile / 剩余 updates。
   */
  function markProposal(
    message: ChatMessage,
    proposalId: string,
    status: CopilotProposalStatus,
    payloadPatch?: Record<string, unknown>
  ): CopilotProposal[] {
    // 以最新消息里的 proposals 为基准，多张卡连续确认时不会互相覆盖状态
    const latest = messagesRef.current.find((item) => item.id === message.id);
    const proposals = (latest?.proposals ?? message.proposals ?? []).map((item) =>
      item.id === proposalId
        ? {
            ...item,
            status,
            ...(payloadPatch ? { payload: { ...item.payload, ...payloadPatch } } : {}),
          }
        : item
    ) as CopilotProposal[];
    setMessages((current) =>
      current.map((item) => (item.id === message.id ? { ...item, proposals } : item))
    );
    return proposals;
  }

  async function persistProposals(
    messageId: number | null | undefined,
    proposals: CopilotProposal[]
  ) {
    if (messageId == null) return;
    try {
      await updateChatMessageProposals(messageId, JSON.stringify(proposals));
    } catch (e) {
      console.warn("[chat] 提案状态持久化失败", e);
    }
  }

  /** 2.2C 品味记忆 / 画像 / 清单分级确认卡：确认后落库 + 全应用刷新 */
  async function confirmProposal(
    message: ChatMessage,
    proposal: CopilotProposal,
    override?: ProposalConfirmOverride
  ) {
    await runBusy(proposal.id, async () => {
      try {
        let payloadPatch: Record<string, unknown> | undefined;
        if (proposal.kind === "preference_update") {
          const ruleText =
            override?.kind === "preference_update"
              ? override.ruleText.trim()
              : proposal.payload.ruleText.trim();
          if (!ruleText) return;
          await applyPreferenceProposal({
            ruleText,
            direction: proposal.payload.direction,
            scope: proposal.payload.scope,
            taskId: proposal.payload.taskId ?? undefined,
            reason: proposal.payload.reason || null,
          });
          // 用户微调后的措辞写回提案，重载后卡片显示修改后的内容
          payloadPatch = { ruleText };
          setToast("已记住这条偏好");
          // 正在记忆页时立即刷新，切回时也能看到最新偏好
          setMemoryVersion((value) => value + 1);
        } else if (proposal.kind === "profile_update") {
          const updatedProfile =
            override?.kind === "profile_update"
              ? override.updatedProfile.trim()
              : proposal.payload.updatedProfile.trim();
          if (!updatedProfile) return;
          await applyProfileProposal(updatedProfile);
          payloadPatch = { updatedProfile };
          setToast("个人画像已更新");
          setMemoryVersion((value) => value + 1);
        } else if (proposal.kind === "watchlist_create") {
          const name =
            override?.kind === "watchlist_create"
              ? override.name.trim()
              : proposal.payload.name.trim();
          const indexes =
            override?.kind === "watchlist_create"
              ? override.itemIndexes
              : proposal.payload.items.map((_, index) => index);
          const keptItems = proposal.payload.items.filter((_, index) =>
            indexes.includes(index)
          );
          if (!name || keptItems.length === 0) return;
          const id = await createWatchlistWithItems({
            name,
            sourceFile: proposal.payload.sourceFile,
            rssFeedIds:
              override?.kind === "watchlist_create"
                ? (override.rssFeedIds ?? proposal.payload.rssFeedIds ?? [])
                : (proposal.payload.rssFeedIds ?? []),
            items: keptItems.map((item) => ({
              name: item.name,
              category: item.category,
              level: item.level,
              organizer: item.organizer,
              notes: item.notes,
              priority: item.priority,
              recurring: item.recurring ?? true,
              triageReason: item.triageReason,
              estimatedWindow: item.estimatedWindow,
              estimatedMonth: item.estimatedMonth,
            })),
          });
          payloadPatch = { name, items: keptItems };
          setToast(`已创建清单「${name}」，正在后台自动摸底前两批`);
          await refreshWatchlists();
          await selectWatchlist(id);
        } else if (proposal.kind === "watchlist_triage") {
          const itemIds =
            override?.kind === "watchlist_triage"
              ? override.itemIds
              : proposal.payload.updates.map((item) => item.itemId);
          const keptUpdates = proposal.payload.updates.filter((item) =>
            itemIds.includes(item.itemId)
          );
          const updates = keptUpdates.map((item) => ({
            itemId: item.itemId,
            priority: item.newPriority,
            reason: item.reason || undefined,
          }));
          if (updates.length === 0) return;
          const applied = await applyWatchlistTriageProposal(updates);
          // 被剔除的条目从提案 payload 移除，重载后不再显示
          payloadPatch = { updates: keptUpdates };
          setToast(`已调整 ${applied} 项关注度`);
          await refreshWatchlists();
          await refreshDeadlines();
          // 正在看追踪清单时直接重拉当前清单，避免改名/重名导致漏刷
          if (selection.kind === "watchlist") {
            setWatchlistItems(await getWatchlistItems(selection.watchlistId));
          }
        } else if (proposal.kind === "rss_feeds") {
          const urls =
            override?.kind === "rss_feeds"
              ? override.urls
              : proposal.payload.feeds.map((item) => item.url);
          const attachToTask =
            override?.kind === "rss_feeds"
              ? override.attachToTask
              : proposal.payload.taskId != null;
          const keptFeeds = proposal.payload.feeds.filter((item) => urls.includes(item.url));
          if (keptFeeds.length === 0) return;
          const result = await applyRssFeedsProposal({
            feeds: keptFeeds.map((item) => ({
              name: item.name,
              url: item.url,
              tags: item.tags,
            })),
            taskId: attachToTask ? proposal.payload.taskId : null,
          });
          payloadPatch = { feeds: keptFeeds };
          const parts: string[] = [];
          if (result.added > 0) parts.push(`已新增 ${result.added} 个 RSS 订阅源`);
          if (result.skipped > 0) parts.push(`跳过 ${result.skipped} 个重复源`);
          if (result.attachedTaskName) {
            parts.push(`已为「${result.attachedTaskName}」启用 RSS`);
          }
          setToast(parts.length > 0 ? parts.join("，") : "订阅列表已是最新");
          await refreshAll();
          setSettingsVersion((value) => value + 1);
        }
        const proposals = markProposal(message, proposal.id, "confirmed", payloadPatch);
        await persistProposals(message.messageId, proposals);
      } catch (e) {
        setMessages((current) => [
          ...current,
          { id: nextId(), role: "assistant", text: String(e), failed: true },
        ]);
      }
    });
  }

  async function discardProposal(message: ChatMessage, proposal: CopilotProposal) {
    const proposals = markProposal(message, proposal.id, "discarded");
    await persistProposals(message.messageId, proposals);
  }

  function startNewConversation() {
    abortActiveStream();
    setNewTaskChatView(false);
    setNewWatchlistChatView(false);
    setMessages([welcomeMessage()]);
    setSessionId(null);
    setExpandedId(null);
    setRefineTargetId(null);
    setRefineProposalId(null);
    setWatchlistRefineId(null);
    setChatContext([]);
    setChatOpen(true);
    requestAnimationFrame(() => composerRef.current?.focus());
  }

  /** 关注任务 + → 在对话中展开：开启新对话并切到“创建新的监控任务”视角 */
  function startNewTaskChat() {
    startNewConversation();
    setNewTaskChatView(true);
  }

  /** 时刻表清单 + → 在对话中展开：开启新对话并切到“新建时刻表清单”视角 */
  function startNewWatchlistChat() {
    startNewConversation();
    setNewWatchlistChatView(true);
  }

  async function executeTaskRun(taskId: number) {
    // 每次执行同一任务前清空上一次的进度记录
    activeRunTaskRef.current = taskId;
    setRunProgressByTask((prev) => ({ ...prev, [taskId]: [] }));
    setRunningTaskIds((prev) => (prev.includes(taskId) ? prev : [...prev, taskId]));
    setRunning(true);
    setStoppingRun(false);
    setBriefError("");
    setBriefMessage("");
    try {
      const summary = await runTaskNow(taskId);
      const current = selectionRef.current;
      const stillViewing = current.kind === "task" && current.taskId === taskId;
      if (stillViewing) {
        const seq = ++briefReqSeq.current;
        const [summaries, filteredRows] = await Promise.all([
          listBriefs(taskId, 30),
          summary.brief.id > 0 ? listFilteredItems(summary.brief.id) : Promise.resolve([]),
        ]);
        if (briefReqSeq.current === seq) {
          setBrief(summary.brief);
          setBriefMessage(
            `抓取 ${summary.fetched} 条，入选 ${summary.included} 条，过滤 ${summary.filtered} 条`
          );
          setHistory(summaries);
          setFiltered(filteredRows);
        }
      } else {
        setToast(`任务「${summary.brief.taskName}」已生成简报（入选 ${summary.included} 条）`);
        if (current.kind === "today") {
          void loadBrief({ kind: "today" });
        }
      }
      await refreshAll();
    } catch (e) {
      const msg = String(e);
      const current = selectionRef.current;
      const stillViewing = current.kind === "task" && current.taskId === taskId;
      if (msg.includes("任务已手动中止")) {
        setToast("已中止任务执行");
        if (stillViewing) {
          setBriefMessage("已手动中止本次执行");
        }
      } else if (stillViewing) {
        setBriefError(msg);
      } else {
        setToast(`后台任务执行失败：${msg}`);
      }
    } finally {
      activeRunTaskRef.current = null;
      setRunningTaskIds((prev) => prev.filter((id) => id !== taskId));
      setRunning(false);
      setStoppingRun(false);
    }
  }

  async function runCurrentTask() {
    if (selection.kind !== "task" || running || runningTaskIds.includes(selection.taskId)) return;
    await executeTaskRun(selection.taskId);
  }

  async function stopCurrentTask() {
    const current = selectionRef.current;
    const targetTaskId =
      current.kind === "task" && runningTaskIds.includes(current.taskId)
        ? current.taskId
        : activeRunTaskRef.current;
    if (targetTaskId === null || stoppingRun) return;
    setStoppingRun(true);
    try {
      const hit = await stopTaskRun(targetTaskId);
      if (hit) {
        setToast("正在中止当前任务…");
      }
    } catch (e) {
      setToast(`中止任务失败：${String(e)}`);
    } finally {
      setStoppingRun(false);
    }
  }

  async function toggleStatus() {
    if (!selectedTask) return;
    try {
      const updated = await toggleTaskStatus(selectedTask.id);
      if (updated) {
        setTasks((current) =>
          current.map((task) => (task.id === updated.id ? updated : task))
        );
      }
    } catch (e) {
      setBriefError(String(e));
    }
  }

  async function runTaskFromSchedule(taskId: number) {
    if (running) return;
    const nextSel: Selection = { kind: "task", taskId };
    selectionRef.current = nextSel;
    setNewTaskChatView(false);
    setNewWatchlistChatView(false);
    setSelection(nextSel);
    setWorkspace("brief");
    await executeTaskRun(taskId);
  }

  async function toggleTaskStatusFromSchedule(taskId: number): Promise<string | null> {
    try {
      const updated = await toggleTaskStatus(taskId);
      if (updated) {
        setTasks((current) =>
          current.map((task) => (task.id === updated.id ? updated : task))
        );
      }
      return null;
    } catch (e) {
      const msg = String(e);
      setToast(`切换任务状态失败：${msg}`);
      return msg;
    }
  }

  async function toggleWatchlistStatusFromSchedule(watchlistId: number): Promise<string | null> {
    try {
      await toggleWatchlistStatus(watchlistId);
      setWatchlists(await listWatchlists());
      void refreshDeadlines();
      return null;
    } catch (e) {
      const msg = String(e);
      setToast(`切换清单状态失败：${msg}`);
      return msg;
    }
  }

  async function removeCurrentTask() {
    if (!selectedTask) return;
    if (!confirm(`确定删除任务「${selectedTask.name}」？历史简报会一并删除。`)) return;
    try {
      await deleteTask(selectedTask.id);
      await refreshAll();
      selectToday();
    } catch (e) {
      setBriefError(String(e));
    }
  }

  async function selectHistory(briefId: number) {
    const seq = ++briefReqSeq.current;
    setBriefError("");
    setBriefMessage("");
    try {
      const view = await getBrief(briefId);
      if (briefReqSeq.current !== seq) return;
      setBrief(view);
      const filteredRows = view && view.id > 0 ? await listFilteredItems(view.id) : [];
      if (briefReqSeq.current !== seq) return;
      setFiltered(filteredRows);
    } catch (e) {
      if (briefReqSeq.current === seq) {
        setBriefError(String(e));
      }
    }
  }

  async function restoreFiltered(item: FilteredItem) {
    if (!brief || brief.id <= 0) return;
    setRestoringId(item.id);
    setBriefError("");
    try {
      const updated = await restoreFilteredItem(brief.id, item.id);
      if (updated) setBrief(updated);
      setFiltered(await listFilteredItems(brief.id));
      setBriefMessage("已恢复到本期简报，并置顶展示。");
    } catch (e) {
      setBriefError(String(e));
    } finally {
      setRestoringId(null);
    }
  }

  async function feedback(item: BriefItem, kind: "up" | "down", fromSelection = false) {
    const previous = feedbackMap[item.id];
    // 底部按钮同向再点=取消；划词浮条的赞/踩是显式打标，绝不反手取消
    const nextKind: "up" | "down" | "cancel" = fromSelection
      ? kind
      : previous === kind
        ? "cancel"
        : kind;
    const seq = (feedbackSeq.current[item.id] ?? 0) + 1;
    feedbackSeq.current[item.id] = seq;
    const briefIdAtClick = brief?.id ?? 0;

    // 乐观高亮：点击瞬间先更新，接口失败再按序号回滚
    setFeedbackMap((current) => {
      const next = { ...current };
      if (nextKind === "cancel") delete next[item.id];
      else next[item.id] = nextKind;
      return next;
    });

    try {
      const briefIdParam = briefIdAtClick > 0 ? briefIdAtClick : null;
      const message = await submitFeedback(item.id, briefIdParam, nextKind);
      // 只有仍是最新一次操作、且简报没切换时才提示
      if (feedbackSeq.current[item.id] === seq && briefIdRef.current === briefIdAtClick) {
        setToast(message);
      }
    } catch (e) {
      if (feedbackSeq.current[item.id] === seq && briefIdRef.current === briefIdAtClick) {
        setFeedbackMap((current) => {
          const next = { ...current };
          if (previous) next[item.id] = previous;
          else delete next[item.id];
          return next;
        });
        setBriefMessage(String(e));
      }
    }
  }

  async function enablePendingBanner(row: PreferenceRow) {
    try {
      await confirmPreference(row.id);
      setToast("已启用该品味规则");
      setMemoryVersion((version) => version + 1);
    } catch (e) {
      setToast(String(e));
    } finally {
      setPendingBanners((prev) => prev.filter((item) => item.id !== row.id));
    }
  }

  /** 暂不：只关闭横条，提案仍保留在记忆页，可随时启用 */
  function dismissPendingBanner(row: PreferenceRow) {
    setPendingBanners((prev) => prev.filter((item) => item.id !== row.id));
    setToast("已收起，可在记忆页随时启用或撤销");
  }

  function editPendingBannerInMemory(row: PreferenceRow) {
    dismissPendingBanner(row);
    setWorkspace("memory");
  }

  async function saveMark(item: BriefItem, action: string, quote: string, note = "") {
    try {
      await saveAnnotation(item.id, action, note, quote);
      setAnnotations(await listAnnotations());
    } catch (e) {
      setBriefMessage(String(e));
    }
  }

  async function submitComment(text: string) {
    if (!commentTarget) return;
    const { item, quote } = commentTarget;
    try {
      const briefIdParam = (brief?.id ?? 0) > 0 ? (brief?.id ?? null) : null;
      const message = await submitFeedback(item.id, briefIdParam, "comment", text);
      setToast(message);
    } catch (e) {
      setBriefMessage(String(e));
    }
    if (quote) {
      await saveMark(item, "comment", quote, text);
    }
    setCommentTarget(null);
  }

  async function onEditorSaved(task: TaskRow) {
    setEditorTask(null);
    await refreshAll();
    setSelection({ kind: "task", taskId: task.id });
    void loadBrief({ kind: "task", taskId: task.id });
  }

  const refineName = (() => {
    const target = messages.find((message) => message.id === refineTargetId);
    if (!target) return "";
    if (refineProposalId) {
      const proposal = target.proposals?.find((item) => item.id === refineProposalId);
      if (proposal?.kind === "task_change") return proposal.payload.draft.name;
    }
    return target.draft?.name ?? "";
  })();
  const watchlistRefineName =
    messages.find((message) => message.id === watchlistRefineId)?.watchlistDraft?.name ?? "";

  const narrow = viewportWidth < 1000;
  const effectiveChatWidth = narrow
    ? Math.min(420, Math.round(viewportWidth * 0.92))
    : chatWidth;
  const sessionTitle = sessions.find((session) => session.id === sessionId)?.title ?? "新对话";
  // 没有可提交的阅读视角（无简报、情报库、记忆、设置页）时传 null，底部隐藏视角标签
  const viewLabel = buildActiveViewContext()?.label ?? null;

  return (
    <div
      className={`app${viewportWidth < 1000 ? " narrow" : ""}${
        !taskbarOpen ? " sidebar-collapsed" : ""
      }`}
    >
      <Sidebar
        workspace={workspace}
        selectionKind={selection.kind}
        selectedTaskId={selection.kind === "task" ? selection.taskId : null}
        selectedWatchlistId={selection.kind === "watchlist" ? selection.watchlistId : null}
        tasks={tasks}
        runningTaskIds={runningTaskIds}
        watchlists={watchlists}
        taskbarOpen={taskbarOpen}
        onWorkspaceChange={(next) => {
          setNewTaskChatView(false);
          setNewWatchlistChatView(false);
          setWorkspace(next);
        }}
        onToggleTaskbar={() => setTaskbarOpen((current) => !current)}
        onSelectToday={selectToday}
        onSelectTask={selectTask}
        onAddTaskContext={addTaskContext}
        onSelectWatchlist={(id) => void selectWatchlist(id)}
        onOpenWatchlistImport={() => setImportOpen(true)}
        onNewWatchlistInChat={startNewWatchlistChat}
        onNewTaskInChat={startNewTaskChat}
        onManualCreateTask={() => setCreateTaskOpen(true)}
      />

      <main className="main">
        {workspace === "brief" ? (
          <BriefWorkspace
            brief={brief}
            task={selectedTask}
            selectionKind={selection.kind === "watchlist" ? "today" : selection.kind}
            history={history}
            filtered={filtered}
            annotations={annotations}
            feedbackMap={feedbackMap}
            pendingBanner={pendingBanners[0] ?? null}
            onEnableBanner={(row) => void enablePendingBanner(row)}
            onDismissBanner={dismissPendingBanner}
            onEditBanner={editPendingBannerInMemory}
            restoringId={restoringId}
            running={
              selection.kind === "task" && runningTaskIds.includes(selection.taskId)
            }
            anyRunning={running}
            stoppingRun={stoppingRun}
            runProgress={
              selection.kind === "task" ? (runProgressByTask[selection.taskId] ?? []) : []
            }
            error={briefError}
            message={briefMessage}
            deadlines={deadlines}
            onOpenWatchlist={(id) => void selectWatchlist(id)}
            onRun={() => void runCurrentTask()}
            onStopRun={() => void stopCurrentTask()}
            onEdit={() => selectedTask && setEditorTask(selectedTask)}
            onToggleStatus={() => void toggleStatus()}
            onDelete={() => void removeCurrentTask()}
            onSelectHistory={(id) => void selectHistory(id)}
            onAddBriefContext={addBriefContext}
            onRestoreFiltered={(item) => void restoreFiltered(item)}
            onFeedback={(item, kind) => void feedback(item, kind)}
            onComment={(item, quote) => setCommentTarget({ item, quote: quote ?? "" })}
            onDive={(item) => void diveItemIntoChat(item)}
            onAddContext={(item, quote) => addItemContext(item, quote)}
            onSaveAnnotation={(item, action, quote) => void saveMark(item, action, quote)}
            onAnnotationsChanged={() => void refreshAll()}
          />
        ) : null}

        {workspace === "items" ? (
          <ItemsView items={items} total={total} onRefreshed={() => void refreshAll()} />
        ) : null}

        {workspace === "memory" ? <MemoryView refreshSignal={memoryVersion} /> : null}
        {workspace === "schedule" ? (
          <ScheduleView
            tasks={tasks}
            watchlists={watchlists}
            running={running}
            onRunTask={(taskId) => void runTaskFromSchedule(taskId)}
            onToggleTaskStatus={(taskId) => toggleTaskStatusFromSchedule(taskId)}
            onToggleWatchlistStatus={(watchlistId) =>
              toggleWatchlistStatusFromSchedule(watchlistId)
            }
            onOpenWatchlist={(watchlistId) => void selectWatchlist(watchlistId)}
            onOpenBrief={(briefId) => void openBriefById(briefId)}
            onGoSettings={() => setWorkspace("settings")}
            onRefresh={() => void refreshAll()}
          />
        ) : null}
        {workspace === "settings" ? (
          <SettingsView
            refreshSignal={settingsVersion}
            onProvidersChanged={() => void refreshProviders()}
          />
        ) : null}

        {workspace === "watchlist" && selectedWatchlist ? (
          <WatchlistView
            watchlist={selectedWatchlist}
            items={watchlistItems}
            onChanged={() => void selectWatchlist(selectedWatchlist.id)}
            onDeleted={() => {
              if (!window.confirm(`删除清单「${selectedWatchlist.name}」及其所有条目？`)) return;
              void deleteWatchlist(selectedWatchlist.id)
                .then(() => {
                  setSelection({ kind: "today" });
                  setWorkspace("brief");
                  return refreshWatchlists();
                })
                .catch((e) => setBriefError(String(e)));
            }}
            onAddItem={(item) =>
              addWatchlistItem(selectedWatchlist.id, item).then(() =>
                selectWatchlist(selectedWatchlist.id)
              )
            }
            onAddToChat={addWatchlistContext}
          />
        ) : null}

        <ChatPanel
          open={chatOpen}
          narrow={narrow}
          width={effectiveChatWidth}
          sessions={sessions}
          sessionId={sessionId}
          sessionTitle={sessionTitle}
          viewLabel={viewLabel}
          messages={messages}
          providers={providers}
          input={input}
          sending={sending}
          streaming={streaming}
          chatContext={chatContext}
          refineTargetId={refineTargetId}
          refineName={refineName}
          expandedId={expandedId}
          scrollRef={scrollRef}
          composerRef={composerRef}
          onOpen={() => setChatOpen(true)}
          onClose={() => setChatOpen(false)}
          onWidthChange={setChatWidth}
          onInputChange={setInput}
          onSend={() => void send()}
          onStop={stopGenerating}
          onRegenerate={regenerate}
          onNewConversation={startNewConversation}
          onSelectSession={(id) => void loadSession(id)}
          onDeleteSession={(id) => void removeSession(id)}
          onRemoveContext={(id) =>
            setChatContext((current) => current.filter((item) => item.id !== id))
          }
          onCancelRefine={() => {
            setRefineTargetId(null);
            setRefineProposalId(null);
          }}
          onToggleExpand={(messageId) =>
            setExpandedId((current) => (current === messageId ? null : messageId))
          }
          onPatchDraft={patchDraft}
          onConfirmDraft={(message) => void confirmDraft(message)}
          onRefineDraft={(messageId) => {
            setRefineTargetId(messageId);
            setChatContext([]);
            setChatOpen(true);
            requestAnimationFrame(() => composerRef.current?.focus());
          }}
          onDiscardDraft={discardDraft}
          onPatchProposalDraft={patchProposalDraft}
          onConfirmTaskProposal={(message, proposal) =>
            void confirmTaskProposal(message, proposal)
          }
          onRefineTaskProposal={(message, proposal) => {
            setRefineTargetId(message.id);
            setRefineProposalId(proposal.id);
            setChatContext([]);
            setChatOpen(true);
            requestAnimationFrame(() => composerRef.current?.focus());
          }}
          busyIds={busyIds}
          onConfirmProposal={(message, proposal, override) =>
            void confirmProposal(message, proposal, override)
          }
          onDiscardProposal={(message, proposal) => void discardProposal(message, proposal)}
          onFilesAttached={(files, text) => void handleFilesAttached(files, text)}
          onPatchWatchlistItem={patchWatchlistItem}
          onRemoveWatchlistItem={removeWatchlistItem}
          onRenameWatchlistDraft={renameWatchlistDraft}
          onConfirmWatchlist={(message) => void confirmWatchlist(message)}
          onDiscardWatchlist={discardWatchlist}
          watchlistRefineId={watchlistRefineId}
          watchlistRefineName={watchlistRefineName}
          onStartWatchlistRefine={startWatchlistRefine}
          onExitWatchlistRefine={exitWatchlistRefine}
          onLocateDraft={locateDraft}
        />
      </main>

      {commentTarget ? (
        <CommentModal
          item={commentTarget.item}
          onClose={() => setCommentTarget(null)}
          onSubmit={(text) => void submitComment(text)}
        />
      ) : null}

      {editorTask ? (
        <TaskEditorModal
          task={editorTask}
          providers={providers}
          onClose={() => setEditorTask(null)}
          onSaved={(task) => void onEditorSaved(task)}
        />
      ) : null}

      {createTaskOpen ? (
        <TaskCreateModal
          providers={providers}
          onClose={() => setCreateTaskOpen(false)}
          onCreated={(task) => {
            setCreateTaskOpen(false);
            setNewTaskChatView(false);
            setNewWatchlistChatView(false);
            setToast("任务已创建");
            setSelection({ kind: "task", taskId: task.id });
            setWorkspace("brief");
            void loadBrief({ kind: "task", taskId: task.id });
            void refreshAll();
          }}
        />
      ) : null}

      {importOpen ? (
        <WatchlistImportModal
          onClose={() => setImportOpen(false)}
          onImported={(id) => {
            setImportOpen(false);
            setToast("清单已导入，正在后台自动摸底前两批（共 10 项）");
            void refreshWatchlists();
            void selectWatchlist(id);
          }}
          onConfirm={(args) =>
            createWatchlistWithItems({
              name: args.name,
              sourceFile: args.sourceFile,
              rssFeedIds: args.rssFeedIds,
              items: args.items.map((item) => ({
                name: item.name,
                category: item.category,
                level: item.level,
                organizer: item.organizer,
                notes: item.notes,
                priority: item.priority,
                recurring: item.recurring ?? true,
                triageReason: item.triageReason,
                estimatedWindow: item.estimatedWindow,
                estimatedMonth: item.estimatedMonth,
              })),
            })
          }
        />
      ) : null}

      {toast ? <div className="app-toast">{toast}</div> : null}
    </div>
  );
}
