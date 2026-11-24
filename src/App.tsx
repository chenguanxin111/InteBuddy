import { useEffect, useRef, useState } from "react";
import {
  chatTurn,
  createTask,
  deleteTask,
  getBrief,
  getLatestBrief,
  getTodayMergedBrief,
  listAnnotations,
  listBriefs,
  listFilteredItems,
  listItems,
  listProviders,
  listTasks,
  restoreFilteredItem,
  runTaskNow,
  saveAnnotation,
  submitFeedback,
  toggleTaskStatus,
  updateTask,
  countItems,
  listenBriefOpen,
  listenRunProgress,
  listenTasksChanged,
  refineDraft,
} from "./api/tauri";
import type {
  AnnotationRow,
  BriefItem,
  BriefSummary,
  BriefView,
  ChatContext,
  ChatMessage,
  Draft,
  FilteredItem,
  Item,
  ProviderMeta,
  RunProgressEvent,
  Selection,
  TaskRow,
  Workspace,
} from "./types";
import { SOURCE_LABEL } from "./types";
import Sidebar from "./components/Sidebar";
import ChatPanel from "./components/ChatPanel";
import DeepDiveDrawer from "./components/DeepDiveDrawer";
import CommentModal from "./components/CommentModal";
import TaskEditorModal from "./components/TaskEditorModal";
import BriefWorkspace from "./views/BriefView";
import ItemsView from "./views/ItemsView";
import MemoryView from "./views/MemoryView";
import SettingsView from "./views/SettingsView";
import "./App.css";

export default function App() {
  const idRef = useRef(1);
  const nextId = () => idRef.current++;

  const [workspace, setWorkspace] = useState<Workspace>("brief");
  const [selection, setSelection] = useState<Selection>({ kind: "today" });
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

  const [tasks, setTasks] = useState<TaskRow[]>([]);
  const [providers, setProviders] = useState<ProviderMeta[]>([]);
  const [items, setItems] = useState<Item[]>([]);
  const [total, setTotal] = useState(0);
  const [annotations, setAnnotations] = useState<AnnotationRow[]>([]);

  const [brief, setBrief] = useState<BriefView | null>(null);
  const [history, setHistory] = useState<BriefSummary[]>([]);
  const [filtered, setFiltered] = useState<FilteredItem[]>([]);
  const [briefError, setBriefError] = useState("");
  const [briefMessage, setBriefMessage] = useState("");
  const [running, setRunning] = useState(false);
  const [runProgress, setRunProgress] = useState<RunProgressEvent[]>([]);
  const [progressTaskId, setProgressTaskId] = useState<number | null>(null);
  const activeRunTaskRef = useRef<number | null>(null);
  const [restoringId, setRestoringId] = useState<number | null>(null);

  const [messages, setMessages] = useState<ChatMessage[]>([
    {
      id: 0,
      role: "assistant",
      text: "告诉我你关注什么，我会整理成监控任务；也可以把简报条目或选中的句子加进来，直接问我就行。",
    },
  ]);
  const [input, setInput] = useState("");
  const [sending, setSending] = useState(false);
  const [expandedId, setExpandedId] = useState<number | null>(null);
  const [chatContext, setChatContext] = useState<ChatContext[]>([]);
  const [refineTargetId, setRefineTargetId] = useState<number | null>(null);
  const scrollRef = useRef<HTMLDivElement>(null);
  const composerRef = useRef<HTMLTextAreaElement>(null);

  const [diveItem, setDiveItem] = useState<BriefItem | null>(null);
  const [commentTarget, setCommentTarget] = useState<{
    item: BriefItem;
    quote: string;
  } | null>(null);
  const [editorTask, setEditorTask] = useState<TaskRow | null>(null);

  const selectedTask =
    selection.kind === "task"
      ? tasks.find((task) => task.id === selection.taskId) ?? null
      : null;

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

  async function loadBrief(target: Selection) {
    setBriefError("");
    try {
      if (target.kind === "today") {
        const [merged, summaries] = await Promise.all([
          getTodayMergedBrief(),
          listBriefs(null, 30),
        ]);
        setBrief(merged);
        setHistory(summaries);
        setFiltered([]);
      } else {
        const summaries = await listBriefs(target.taskId, 30);
        setHistory(summaries);
        const first = summaries[0]?.id;
        const view = first != null ? await getBrief(first) : null;
        setBrief(view);
        setFiltered(view && view.id > 0 ? await listFilteredItems(view.id) : []);
      }
    } catch (e) {
      setBriefError(String(e));
    }
  }

  function selectToday() {
    setWorkspace("brief");
    setSelection({ kind: "today" });
    void loadBrief({ kind: "today" });
  }

  function selectTask(task: TaskRow) {
    setWorkspace("brief");
    setSelection({ kind: "task", taskId: task.id });
    void loadBrief({ kind: "task", taskId: task.id });
  }

  async function openBriefById(id: number | null) {
    setWorkspace("brief");
    try {
      const view = id != null ? await getBrief(id) : await getLatestBrief();
      if (!view) return;
      if (view.taskId != null) {
        setSelection({ kind: "task", taskId: view.taskId });
        setHistory(await listBriefs(view.taskId, 30));
      } else {
        setSelection({ kind: "today" });
      }
      setBrief(view);
      setFiltered(view.id > 0 ? await listFilteredItems(view.id) : []);
    } catch (e) {
      setBriefError(String(e));
    }
  }

  useEffect(() => {
    void refreshAll();
    void loadBrief({ kind: "today" });

    let disposed = false;
    let unlistenBrief: (() => void) | undefined;
    let unlistenTasks: (() => void) | undefined;
    let unlistenProgress: (() => void) | undefined;

    void listenBriefOpen((id) => void openBriefById(id)).then((fn) => {
      if (disposed) fn();
      else unlistenBrief = fn;
    });
    void listenTasksChanged(() => void refreshAll()).then((fn) => {
      if (disposed) fn();
      else unlistenTasks = fn;
    });
    void listenRunProgress((event) => {
      // 只记录当前窗口手动执行的任务进度，忽略调度器/托盘触发的其他任务
      if (activeRunTaskRef.current !== event.taskId) return;
      setRunProgress((prev) => {
        const index = prev.findIndex((item) => item.step === event.step);
        if (index < 0) return [...prev, event];
        const next = prev.slice();
        next[index] = event;
        return next;
      });
    }).then((fn) => {
      if (disposed) fn();
      else unlistenProgress = fn;
    });

    return () => {
      disposed = true;
      unlistenBrief?.();
      unlistenTasks?.();
      unlistenProgress?.();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const onResize = () => setViewportWidth(window.innerWidth);
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  useEffect(() => {
    localStorage.setItem("ib.taskbar.v3", taskbarOpen ? "1" : "0");
  }, [taskbarOpen]);

  useEffect(() => {
    localStorage.setItem("ib.chatbar.v3", chatOpen ? "1" : "0");
  }, [chatOpen]);

  useEffect(() => {
    const el = scrollRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [messages, sending, chatOpen]);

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

  function addContext(kind: ChatContext["kind"], title: string, content: string) {
    setChatOpen(true);
    setChatContext((current) => {
      if (current.some((item) => item.kind === kind && item.title === title)) return current;
      return [...current, { id: nextId(), kind, title, content }].slice(-6);
    });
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
    const content = [quote ?? "", item.summary, item.url].filter(Boolean).join("\n");
    addContext(quote ? "quote" : "item", item.title, content);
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

  async function send() {
    const raw = input.trim();
    const text =
      raw || (chatContext.length ? "请总结我加入的这些内容，并指出值得继续关注的线索。" : "");
    if (!text || sending) return;

    const contextLabels = chatContext.map(
      (item) => `${item.kind === "task" ? "任务" : item.kind === "item" ? "情报" : "原句"} · ${item.title}`
    );

    setInput("");
    setMessages((current) => [
      ...current,
      { id: nextId(), role: "user", text, contexts: contextLabels },
    ]);
    setSending(true);

    const refineTarget =
      refineTargetId != null
        ? messages.find((message) => message.id === refineTargetId && message.draft)
        : undefined;

    try {
      if (refineTarget && refineTarget.draft) {
        const updated = await refineDraft(refineTarget.draft, text);
        setMessages((current) => [
          ...current.map((message) =>
            message.id === refineTarget.id ? { ...message, superseded: true } : message
          ),
          {
            id: nextId(),
            role: "assistant",
            text: `已按你的要求调整草稿（原草稿保留为历史）。`,
            draft: updated,
            action: refineTarget.action,
            taskId: refineTarget.taskId,
          },
        ]);
        setRefineTargetId(null);
        setExpandedId(null);
      } else {
        const result = await chatTurn(text, chatContext);
        if (result.mode === "answer" || !result.plan) {
          setMessages((current) => [
            ...current,
            {
              id: nextId(),
              role: "assistant",
              text: result.answer || "这次没有拿到有效回答，可以换个问法再试。",
            },
          ]);
        } else {
          const plan = result.plan;
          setMessages((current) => [
            ...current,
            {
              id: nextId(),
              role: "assistant",
              text: plan.reply || "已生成新的任务草稿，确认后会生效。",
              draft: plan.draft,
              action: plan.action,
              taskId: plan.taskId,
            },
          ]);
          setExpandedId(null);
        }
      }
      setChatContext([]);
    } catch (e) {
      setMessages((current) => [
        ...current,
        { id: nextId(), role: "assistant", text: String(e), failed: true },
      ]);
    } finally {
      setSending(false);
    }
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

  async function confirmDraft(message: ChatMessage) {
    if (!message.draft) return;
    if (refineTargetId === message.id) setRefineTargetId(null);
    try {
      if (message.action === "update" && message.taskId != null) {
        await updateTask(message.taskId, message.draft);
        setMessages((current) =>
          current.map((item) =>
            item.id === message.id ? { ...item, confirmed: true, text: "任务已更新。" } : item
          )
        );
      } else {
        const task = await createTask(message.draft);
        setMessages((current) =>
          current.map((item) =>
            item.id === message.id ? { ...item, confirmed: true, text: "任务已启用。" } : item
          )
        );
        setSelection({ kind: "task", taskId: task.id });
        setWorkspace("brief");
        void loadBrief({ kind: "task", taskId: task.id });
      }
      await refreshAll();
    } catch (e) {
      setMessages((current) => [
        ...current,
        { id: nextId(), role: "assistant", text: String(e), failed: true },
      ]);
    }
  }

  function discardDraft(messageId: number) {
    if (refineTargetId === messageId) setRefineTargetId(null);
    setMessages((current) => current.filter((message) => message.id !== messageId));
  }

  function startNewConversation() {
    setMessages([
      {
        id: nextId(),
        role: "assistant",
        text: "好的，说说你接下来想关注什么。可以直接说主题、频率和不想看的内容。",
      },
    ]);
    setExpandedId(null);
    setRefineTargetId(null);
    setChatContext([]);
    setChatOpen(true);
  }

  async function runCurrentTask() {
    if (selection.kind !== "task" || running) return;
    // 每次执行同一任务前清空上一次的进度记录
    activeRunTaskRef.current = selection.taskId;
    setProgressTaskId(selection.taskId);
    setRunProgress([]);
    setRunning(true);
    setBriefError("");
    setBriefMessage("");
    try {
      const summary = await runTaskNow(selection.taskId);
      setBrief(summary.brief);
      setBriefMessage(
        `抓取 ${summary.fetched} 条，入选 ${summary.included} 条，过滤 ${summary.filtered} 条`
      );
      setHistory(await listBriefs(selection.taskId, 30));
      setFiltered(
        summary.brief.id > 0 ? await listFilteredItems(summary.brief.id) : []
      );
      await refreshAll();
    } catch (e) {
      setBriefError(String(e));
    } finally {
      setRunning(false);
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
    setBriefError("");
    try {
      const view = await getBrief(briefId);
      setBrief(view);
      setFiltered(view && view.id > 0 ? await listFilteredItems(view.id) : []);
    } catch (e) {
      setBriefError(String(e));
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

  async function feedback(item: BriefItem, kind: "up" | "down") {
    setBriefMessage("");
    try {
      const outcome = await submitFeedback(item.id, brief?.id ?? null, kind);
      setBriefMessage(
        outcome.proposal
          ? `${outcome.message}（已生成偏好建议，可到「记忆」确认）`
          : outcome.message
      );
    } catch (e) {
      setBriefMessage(String(e));
    }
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
      const outcome = await submitFeedback(item.id, brief?.id ?? null, "comment", text);
      setBriefMessage(outcome.message);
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

  const refineName =
    messages.find((message) => message.id === refineTargetId)?.draft?.name ?? "";

  return (
    <div className={`app${viewportWidth < 1000 ? " narrow" : ""}`}>
      <Sidebar
        workspace={workspace}
        selectionKind={selection.kind}
        selectedTaskId={selection.kind === "task" ? selection.taskId : null}
        tasks={tasks}
        taskbarOpen={taskbarOpen}
        onWorkspaceChange={setWorkspace}
        onToggleTaskbar={() => setTaskbarOpen((current) => !current)}
        onSelectToday={selectToday}
        onSelectTask={selectTask}
        onAddTaskContext={addTaskContext}
      />

      <main className="main">
        {workspace === "brief" ? (
          <BriefWorkspace
            brief={brief}
            task={selectedTask}
            selectionKind={selection.kind}
            history={history}
            filtered={filtered}
            annotations={annotations}
            restoringId={restoringId}
            running={running}
            runProgress={
              progressTaskId !== null &&
              selection.kind === "task" &&
              progressTaskId === selection.taskId
                ? runProgress
                : []
            }
            error={briefError}
            message={briefMessage}
            onRun={() => void runCurrentTask()}
            onEdit={() => selectedTask && setEditorTask(selectedTask)}
            onToggleStatus={() => void toggleStatus()}
            onDelete={() => void removeCurrentTask()}
            onSelectHistory={(id) => void selectHistory(id)}
            onAddBriefContext={addBriefContext}
            onRestoreFiltered={(item) => void restoreFiltered(item)}
            onFeedback={(item, kind) => void feedback(item, kind)}
            onComment={(item, quote) => setCommentTarget({ item, quote: quote ?? "" })}
            onDive={setDiveItem}
            onAddContext={(item, quote) => addItemContext(item, quote)}
            onSaveAnnotation={(item, action, quote) => void saveMark(item, action, quote)}
            onAnnotationsChanged={() => void refreshAll()}
          />
        ) : null}

        {workspace === "items" ? (
          <ItemsView items={items} total={total} onRefreshed={() => void refreshAll()} />
        ) : null}

        {workspace === "memory" ? <MemoryView /> : null}
        {workspace === "settings" ? (
          <SettingsView onProvidersChanged={() => void refreshProviders()} />
        ) : null}

        <ChatPanel
          open={chatOpen}
          messages={messages}
          providers={providers}
          input={input}
          sending={sending}
          chatContext={chatContext}
          refineTargetId={refineTargetId}
          refineName={refineName}
          expandedId={expandedId}
          scrollRef={scrollRef}
          composerRef={composerRef}
          onOpen={() => setChatOpen(true)}
          onClose={() => setChatOpen(false)}
          onInputChange={setInput}
          onSend={() => void send()}
          onNewConversation={startNewConversation}
          onRemoveContext={(id) =>
            setChatContext((current) => current.filter((item) => item.id !== id))
          }
          onCancelRefine={() => setRefineTargetId(null)}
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
        />
      </main>

      {diveItem ? <DeepDiveDrawer item={diveItem} onClose={() => setDiveItem(null)} /> : null}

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
    </div>
  );
}
