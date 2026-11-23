import { useEffect, useRef, useState } from "react";
import type { MouseEvent as ReactMouseEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
import { briefToMarkdown, briefToPng, exportFileStem } from "./export";
import "./App.css";

type Item = {
  id: number;
  source: string;
  title: string;
  url: string;
  author: string;
  publishedAt: string;
  snippet: string;
};

type FetchResult = {
  fetched: number;
  inserted: number;
  skipped: number;
};

type TaskRow = {
  id: number;
  name: string;
  status: string;
  freqType: string;
  freqTime: string;
  sources: string[];
  nextRunAt: string | null;
  createdAt: string;
};

type Draft = {
  name: string;
  topics: string[];
  keywords: string[];
  blocks: string[];
  sources: string[];
  freq: { type: string; time: string };
  missing: string[];
  question: string;
};

type ChatMessage = {
  id: number;
  role: "user" | "assistant";
  text: string;
  draft?: Draft;
  action?: "create" | "update";
  taskId?: number | null;
  confirmed?: boolean;
  failed?: boolean;
  superseded?: boolean;
  contexts?: string[];
};

type PlanResult = {
  action: "create" | "update";
  taskId: number | null;
  draft: Draft;
  reply: string;
};

type ChatContext = {
  id: number;
  kind: "task" | "item" | "quote" | "text";
  title: string;
  content: string;
};

type ChatResult = {
  mode: "plan" | "answer";
  plan: PlanResult | null;
  answer: string;
};

const CONTEXT_LABEL: Record<string, string> = {
  task: "任务",
  item: "情报",
  quote: "原句",
  text: "文本",
};

type BriefItem = {
  id: number;
  title: string;
  url: string;
  source: string;
  publishedAt: string;
  summary: string;
  relation: string;
};

type BriefSection = {
  topic: string;
  items: BriefItem[];
};

type BriefView = {
  id: number;
  taskId: number | null;
  taskName: string;
  status: string;
  createdAt: string;
  keyPoints: string[];
  sections: BriefSection[];
  missingSources: string[];
  degraded: boolean;
};

type RunSummary = {
  brief: BriefView;
  fetched: number;
  included: number;
  filtered: number;
};

type PreferenceRow = {
  id: number;
  kind: string;
  target: string;
  delta: number;
  status: string;
  evidenceCount: number;
  createdAt: string;
};

type FeedbackOutcome = {
  proposal: PreferenceRow | null;
  message: string;
};

type LlmSettings = {
  baseUrl: string;
  model: string;
  keyHint: string;
};

type DeepDive = {
  content: string;
  model: string;
  cached: boolean;
  createdAt: string;
};

type AnnotationRow = {
  id: number;
  itemId: number;
  action: string;
  note: string;
  quote: string;
  snippet: string;
  createdAt: string;
};

const ACTION_LABEL: Record<string, string> = {
  up: "赞",
  down: "踩",
  comment: "短评",
  to_chat: "加入对话",
};

const SOURCE_LABEL: Record<string, string> = {
  arxiv: "arXiv",
  zhihu_site: "知乎站内",
  zhihu_global: "知乎全网",
};

const ALL_SOURCES = ["zhihu_site", "zhihu_global", "arxiv"];

function splitTerms(value: string): string[] {
  return value
    .split(/[,，、;；\s]+/)
    .map((s) => s.trim())
    .filter(Boolean);
}

function freqText(freq: Draft["freq"]): string {
  if (freq.type === "manual") return "手动执行";
  if (freq.type === "weekly") return `每周一 ${freq.time}`;
  return `每天 ${freq.time}`;
}

function taskFreqText(task: TaskRow): string {
  if (task.freqType === "manual") return "手动执行";
  if (task.freqType === "weekly") return `每周一 ${task.freqTime}`;
  return `每天 ${task.freqTime}`;
}

/** 把结构化草稿翻译成人话，先给结论再挂细节，避免直接铺表单 */
function summarize(draft: Draft): string {
  const parts: string[] = [];
  const topic = draft.topics.length ? draft.topics.join("、") : draft.name;
  parts.push(`我理解你要关注「${topic}」。`);
  if (draft.keywords.length) parts.push(`检索词：${draft.keywords.join("、")}。`);
  if (draft.blocks.length) parts.push(`会排除：${draft.blocks.join("、")}。`);
  const sources = draft.sources.map((s) => SOURCE_LABEL[s] ?? s).join("、");
  parts.push(`频率：${freqText(draft.freq)}${sources ? `；来源：${sources}` : ""}。`);
  if (draft.question) parts.push(draft.question);
  return parts.join("");
}

function DraftEditor({
  draft,
  onChange,
}: {
  draft: Draft;
  onChange: (patch: Partial<Draft>) => void;
}) {
  function toggleSource(source: string) {
    const next = draft.sources.includes(source)
      ? draft.sources.filter((s) => s !== source)
      : [...draft.sources, source];
    onChange({ sources: next });
  }

  return (
    <>
      <label>
        任务名称
        <input value={draft.name} onChange={(e) => onChange({ name: e.currentTarget.value })} />
      </label>

      <div className="field">
        <span className="label">主题</span>
        <div>
          {draft.topics.map((topic) => (
            <span className="chip" key={topic}>
              {topic}
            </span>
          ))}
        </div>
      </div>

      <label>
        检索词（逗号分隔）
        <input
          value={draft.keywords.join("、")}
          onChange={(e) => onChange({ keywords: splitTerms(e.currentTarget.value) })}
        />
      </label>

      <label>
        屏蔽词（逗号分隔，可留空）
        <input
          value={draft.blocks.join("、")}
          onChange={(e) => onChange({ blocks: splitTerms(e.currentTarget.value) })}
        />
      </label>

      <div className="field">
        <span className="label">频率</span>
        <div className="inline">
          <select
            value={draft.freq.type}
            onChange={(e) => onChange({ freq: { ...draft.freq, type: e.currentTarget.value } })}
          >
            <option value="manual">手动</option>
            <option value="daily">每日</option>
            <option value="weekly">每周</option>
          </select>
          <input
            type="time"
            value={draft.freq.time}
            disabled={draft.freq.type === "manual"}
            onChange={(e) => onChange({ freq: { ...draft.freq, time: e.currentTarget.value } })}
          />
        </div>
      </div>

      <div className="field">
        <span className="label">信源</span>
        <div>
          {ALL_SOURCES.map((source) => (
            <label className="check" key={source}>
              <input
                type="checkbox"
                checked={draft.sources.includes(source)}
                onChange={() => toggleSource(source)}
              />
              {SOURCE_LABEL[source]}
            </label>
          ))}
        </div>
      </div>
    </>
  );
}

export default function App() {
  const idRef = useRef(1);
  const nextId = () => idRef.current++;

  const [workspace, setWorkspace] = useState<"brief" | "items">("brief");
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
  const [chatContext, setChatContext] = useState<ChatContext[]>([]);
  const [refineTargetId, setRefineTargetId] = useState<number | null>(null);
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
  const scrollRef = useRef<HTMLDivElement>(null);

  const [tasks, setTasks] = useState<TaskRow[]>([]);
  const [items, setItems] = useState<Item[]>([]);
  const [total, setTotal] = useState(0);
  const [query, setQuery] = useState("large language model");
  const [loading, setLoading] = useState(false);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");

  const [brief, setBrief] = useState<BriefView | null>(null);
  const [briefError, setBriefError] = useState("");
  const [runMsg, setRunMsg] = useState("");
  const [running, setRunning] = useState(false);

  const [exporting, setExporting] = useState<"" | "md" | "png">("");
  const [exportMsg, setExportMsg] = useState("");
  const [exportedPath, setExportedPath] = useState("");
  const [exportError, setExportError] = useState("");

  const [diveItem, setDiveItem] = useState<BriefItem | null>(null);
  const [dive, setDive] = useState<DeepDive | null>(null);
  const [diveLoading, setDiveLoading] = useState(false);
  const [diveError, setDiveError] = useState("");
  const [diveQuestion, setDiveQuestion] = useState("");
  const [diveAsked, setDiveAsked] = useState("");

  const [annotations, setAnnotations] = useState<AnnotationRow[]>([]);
  const [selectionMark, setSelectionMark] = useState<{
    itemId: number;
    text: string;
    x: number;
    y: number;
  } | null>(null);
  const [annotatedItem, setAnnotatedItem] = useState<BriefItem | null>(null);

  const composerRef = useRef<HTMLTextAreaElement | null>(null);

  const [feedbackMsg, setFeedbackMsg] = useState("");
  const [proposal, setProposal] = useState<PreferenceRow | null>(null);
  const [commentItem, setCommentItem] = useState<BriefItem | null>(null);
  const [commentText, setCommentText] = useState("");
  const [memoryOpen, setMemoryOpen] = useState(false);
  const [preferences, setPreferences] = useState<PreferenceRow[]>([]);
  const [memoryError, setMemoryError] = useState("");

  const [detailTask, setDetailTask] = useState<TaskRow | null>(null);
  const [detailDraft, setDetailDraft] = useState<Draft | null>(null);
  const [detailError, setDetailError] = useState("");

  const [settingsOpen, setSettingsOpen] = useState(false);
  const [baseUrl, setBaseUrl] = useState("");
  const [model, setModel] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [keyHint, setKeyHint] = useState("");
  const [testing, setTesting] = useState(false);
  const [testMsg, setTestMsg] = useState("");
  const [settingsError, setSettingsError] = useState("");
  const [savingSettings, setSavingSettings] = useState(false);

  async function refresh() {
    try {
      const [taskList, list, count, latest, marks] = await Promise.all([
        invoke<TaskRow[]>("list_tasks"),
        invoke<Item[]>("list_items", { limit: 100 }),
        invoke<number>("count_items"),
        invoke<BriefView | null>("get_latest_brief"),
        invoke<AnnotationRow[]>("list_annotations"),
      ]);
      setTasks(taskList);
      setItems(list);
      setTotal(count);
      setBrief(latest);
      setAnnotations(marks);
    } catch (e) {
      setError(String(e));
    }
  }

  useEffect(() => {
    void refresh();
  }, []);

  useEffect(() => {
    const el = scrollRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [messages, sending, chatOpen]);

  // 系统通知点击后跳转到对应简报
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;

    void listen<number | null>("brief://open", (event) => {
      setWorkspace("brief");
      setBriefError("");
      void (async () => {
        try {
          if (event.payload != null) {
            const view = await invoke<BriefView | null>("get_brief", { id: event.payload });
            if (view) setBrief(view);
          } else {
            const view = await invoke<BriefView | null>("get_latest_brief");
            if (view) setBrief(view);
          }
        } catch (e) {
          setBriefError(String(e));
        }
      })();
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    localStorage.setItem("ib.taskbar.v3", taskbarOpen ? "1" : "0");
  }, [taskbarOpen]);

  useEffect(() => {
    localStorage.setItem("ib.chatbar.v3", chatOpen ? "1" : "0");
  }, [chatOpen]);

  useEffect(() => {
    const onResize = () => setViewportWidth(window.innerWidth);
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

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

  async function send() {
    const raw = input.trim();
    const text =
      raw ||
      (chatContext.length ? "请总结我加入的这些内容，并指出值得继续关注的线索。" : "");
    if (!text || sending) return;

    const attached = chatContext.map((item) => ({
      kind: item.kind,
      title: item.title,
      content: item.content,
    }));
    const contextLabels = chatContext.map(
      (item) => `${CONTEXT_LABEL[item.kind] ?? "上下文"} · ${item.title}`
    );

    setInput("");
    setMessages((current) => [
      ...current,
      { id: nextId(), role: "user", text, contexts: contextLabels },
    ]);
    setSending(true);

    // 只有用户显式点了「微调此草稿」才走 refine；其余消息一律交给 chat_turn
    const refineTarget =
      refineTargetId != null
        ? messages.find((message) => message.id === refineTargetId && message.draft)
        : undefined;

    try {
      if (refineTarget && refineTarget.draft) {
        const updated = await invoke<Draft>("refine_draft", {
          draft: refineTarget.draft,
          instruction: text,
        });
        setMessages((current) => [
          ...current.map((message) =>
            message.id === refineTarget.id ? { ...message, superseded: true } : message
          ),
          {
            id: nextId(),
            role: "assistant",
            text: `已按你的要求调整草稿：${summarize(updated)}`,
            draft: updated,
            action: refineTarget.action,
            taskId: refineTarget.taskId,
          },
        ]);
        setRefineTargetId(null);
        setExpandedId(null);
        setChatContext([]);
      } else {
        const result = await invoke<ChatResult>("chat_turn", {
          text,
          context: attached,
        });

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
          const reply = plan.reply.trim() || summarize(plan.draft);
          setMessages((current) => [
            ...current,
            {
              id: nextId(),
              role: "assistant",
              text: reply,
              draft: plan.draft,
              action: plan.action,
              taskId: plan.taskId,
            },
          ]);
          setExpandedId(null);
        }
        setChatContext([]);
      }
    } catch (e) {
      setMessages((current) => [
        ...current,
        { id: nextId(), role: "assistant", text: String(e), failed: true },
      ]);
    } finally {
      setSending(false);
    }
  }

  function patchMessageDraft(id: number, patch: Partial<Draft>) {
    setMessages((current) =>
      current.map((m) => (m.id === id && m.draft ? { ...m, draft: { ...m.draft, ...patch } } : m))
    );
  }

  async function confirmMessage(message: ChatMessage) {
    if (!message.draft) return;
    if (refineTargetId === message.id) setRefineTargetId(null);
    try {
      if (message.action === "update" && message.taskId != null) {
        await invoke("update_task", { id: message.taskId, draft: message.draft });
        setMessages((current) =>
          current.map((m) =>
            m.id === message.id
              ? { ...m, confirmed: true, text: `已更新任务：${summarize(message.draft!)}` }
              : m
          )
        );
      } else {
        await invoke("create_task", { draft: message.draft });
        setMessages((current) =>
          current.map((m) =>
            m.id === message.id
              ? { ...m, confirmed: true, text: `${summarize(message.draft!)} 已启用。` }
              : m
          )
        );
      }
      await refresh();
    } catch (e) {
      setMessages((current) => [
        ...current,
        { id: nextId(), role: "assistant", text: String(e), failed: true },
      ]);
    }
  }

  function discardMessage(id: number) {
    if (refineTargetId === id) setRefineTargetId(null);
    setMessages((current) => current.filter((m) => m.id !== id));
  }

  async function runFetch() {
    setLoading(true);
    setError("");
    setStatus("");
    try {
      const result = await invoke<FetchResult>("fetch_arxiv", { query, limit: 20 });
      setStatus(
        `抓取 ${result.fetched} 条，新增 ${result.inserted} 条，去重跳过 ${result.skipped} 条`
      );
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }

  async function runTaskNow(task: TaskRow) {
    setRunning(true);
    setBriefError("");
    setRunMsg("");
    try {
      const summary = await invoke<RunSummary>("run_task_now", { id: task.id });
      setBrief(summary.brief);
      setDetailTask(null);
      setWorkspace("brief");
      setRunMsg(
        `抓取 ${summary.fetched} 条，入选 ${summary.included} 条，过滤 ${summary.filtered} 条`
      );
      await refresh();
    } catch (e) {
      setBriefError(String(e));
    } finally {
      setRunning(false);
    }
  }

  async function exportBrief(kind: "md" | "png") {
    if (!brief || exporting) return;
    setExporting(kind);
    setExportMsg("");
    setExportError("");
    setExportedPath("");
    try {
      const data = kind === "md" ? briefToMarkdown(brief) : await briefToPng(brief);
      const path = await invoke<string>("save_export", {
        fileStem: exportFileStem(brief),
        kind,
        data,
      });
      setExportedPath(path);
      setExportMsg(kind === "md" ? "已导出 Markdown：" : "已导出长图：");
    } catch (e) {
      setExportError(String(e));
    } finally {
      setExporting("");
    }
  }

  async function runDive(item: BriefItem, question: string) {
    setDiveLoading(true);
    setDiveError("");
    try {
      const result = await invoke<DeepDive>("deep_dive_item", {
        itemId: item.id,
        question: question.trim() ? question.trim() : null,
      });
      setDive(result);
      setDiveAsked(question.trim());
    } catch (e) {
      setDiveError(String(e));
    } finally {
      setDiveLoading(false);
    }
  }

  function openDive(item: BriefItem) {
    setDiveItem(item);
    setDive(null);
    setDiveError("");
    setDiveQuestion("");
    setDiveAsked("");
    void runDive(item, "");
  }

  /** 鼠标选中简报里的句子后，在选区旁弹出批注动作 */
  function handleTextSelection(event: ReactMouseEvent<HTMLElement>) {
    const target = event.target as HTMLElement;
    if (target.closest(".selection-actions")) return;

    const selection = window.getSelection();
    if (!selection || selection.isCollapsed || selection.rangeCount === 0) {
      setSelectionMark(null);
      return;
    }

    const text = selection.toString().replace(/\s+/g, " ").trim();
    if (!text) {
      setSelectionMark(null);
      return;
    }

    const range = selection.getRangeAt(0);
    const node = range.commonAncestorContainer;
    const element =
      node.nodeType === Node.ELEMENT_NODE ? (node as Element) : node.parentElement;
    const host = element?.closest("[data-item-id]") as HTMLElement | null;
    if (!host?.dataset.itemId) {
      setSelectionMark(null);
      return;
    }

    const rect = range.getBoundingClientRect();
    const x = Math.max(12, Math.min(rect.left + rect.width / 2 - 150, window.innerWidth - 316));
    const y = rect.top > 190 ? rect.top - 54 : Math.min(rect.bottom + 10, window.innerHeight - 70);
    setSelectionMark({
      itemId: Number(host.dataset.itemId),
      text: text.slice(0, 300),
      x,
      y,
    });
  }

  function findBriefItem(itemId: number): BriefItem | null {
    if (!brief) return null;
    for (const section of brief.sections) {
      const hit = section.items.find((item) => item.id === itemId);
      if (hit) return hit;
    }
    return null;
  }

  function clearSelectionMark() {
    window.getSelection()?.removeAllRanges();
    setSelectionMark(null);
  }

  async function saveAnnotation(
    item: BriefItem,
    action: string,
    note: string,
    quote: string
  ) {
    try {
      await invoke("save_annotation", {
        itemId: item.id,
        action,
        note: note.trim() ? note.trim() : null,
        quote: quote.trim() ? quote.trim() : null,
      });
      setAnnotations(await invoke<AnnotationRow[]>("list_annotations"));
    } catch (e) {
      setFeedbackMsg(String(e));
    }
  }

  /** 把任务、条目或选中句子挂到对话上下文，而不是直接替换输入框 */
  function addContext(kind: ChatContext["kind"], title: string, content: string) {
    setChatOpen(true);
    setChatContext((current) => {
      if (current.some((item) => item.kind === kind && item.title === title)) {
        return current;
      }
      const next = [...current, { id: nextId(), kind, title, content }];
      return next.slice(-6);
    });
  }

  function removeContext(id: number) {
    setChatContext((current) => current.filter((item) => item.id !== id));
  }

  function addTaskContext(task: TaskRow) {
    const sources = task.sources.map((s) => SOURCE_LABEL[s] ?? s).join(" / ");
    addContext(
      "task",
      task.name,
      `${taskFreqText(task)}${sources ? ` · 来源：${sources}` : ""}`
    );
  }

  async function decideSelection(action: "up" | "down" | "comment" | "to_chat") {
    const mark = selectionMark;
    if (!mark) return;
    const item = findBriefItem(mark.itemId);
    if (!item) {
      clearSelectionMark();
      return;
    }

    if (action === "comment") {
      setCommentItem(item);
      setCommentText("");
      window.getSelection()?.removeAllRanges();
      return;
    }

    if (action === "to_chat") {
      clearSelectionMark();
      addContext("quote", item.title, `${mark.text}\n${item.url}`);
      void saveAnnotation(item, "to_chat", "", mark.text);
      requestAnimationFrame(() => composerRef.current?.focus());
      return;
    }

    clearSelectionMark();
    await sendFeedback(item, action);
    await saveAnnotation(item, action, "", mark.text);
  }

  async function submitComment() {
    if (!commentItem) return;
    const item = commentItem;
    const text = commentText.trim();
    if (!text) return;

    setCommentItem(null);
    await sendFeedback(item, "comment", text);
    if (selectionMark) {
      await saveAnnotation(item, "comment", text, selectionMark.text);
      setSelectionMark(null);
    }
  }

  async function removeAnnotation(id: number) {
    try {
      await invoke("delete_annotation", { id });
      setAnnotations(await invoke<AnnotationRow[]>("list_annotations"));
    } catch (e) {
      setFeedbackMsg(String(e));
    }
  }

  async function sendFeedback(item: BriefItem, kind: string, comment?: string) {
    setFeedbackMsg("");
    try {
      const outcome = await invoke<FeedbackOutcome>("submit_feedback", {
        itemId: item.id,
        briefId: brief?.id ?? null,
        kind,
        comment: comment ?? null,
      });
      setFeedbackMsg(outcome.message);
      if (outcome.proposal) setProposal(outcome.proposal);
    } catch (e) {
      setFeedbackMsg(String(e));
    }
  }

  async function openMemory() {
    setMemoryOpen(true);
    setMemoryError("");
    try {
      setPreferences(await invoke<PreferenceRow[]>("list_preferences"));
    } catch (e) {
      setMemoryError(String(e));
    }
  }

  async function decidePreference(id: number, action: "confirm" | "revoke") {
    try {
      const command = action === "confirm" ? "confirm_preference" : "revoke_preference";
      await invoke(command, { id });
      setPreferences(await invoke<PreferenceRow[]>("list_preferences"));
      if (proposal?.id === id) setProposal(null);
    } catch (e) {
      setMemoryError(String(e));
    }
  }

  async function openDetail(task: TaskRow) {
    setDetailTask(task);
    setDetailDraft(null);
    setDetailError("");
    try {
      const draft = await invoke<Draft>("get_task_draft", { id: task.id });
      setDetailDraft(draft);
    } catch (e) {
      setDetailError(String(e));
    }
  }

  async function removeTask(task: TaskRow) {
    if (!confirm(`确定删除任务「${task.name}」？历史简报会一并删除。`)) return;
    try {
      await invoke("delete_task", { id: task.id });
      setDetailTask(null);
      await refresh();
    } catch (e) {
      setDetailError(String(e));
    }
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
    setChatOpen(true);
  }

  async function openSettings() {
    setSettingsOpen(true);
    setTestMsg("");
    setSettingsError("");
    setApiKey("");
    try {
      const cfg = await invoke<LlmSettings>("get_llm_settings");
      setBaseUrl(cfg.baseUrl);
      setModel(cfg.model);
      setKeyHint(cfg.keyHint);
    } catch (e) {
      setSettingsError(String(e));
    }
  }

  async function saveSettings() {
    setSavingSettings(true);
    setSettingsError("");
    try {
      await invoke("save_llm_settings", { baseUrl, model, apiKey });
      const cfg = await invoke<LlmSettings>("get_llm_settings");
      setKeyHint(cfg.keyHint);
      setApiKey("");
      setTestMsg("已保存");
    } catch (e) {
      setSettingsError(String(e));
    } finally {
      setSavingSettings(false);
    }
  }

  async function testLlm() {
    setTesting(true);
    setTestMsg("");
    setSettingsError("");
    try {
      const result = await invoke<{ model: string; latencyMs: number; reply: string }>("test_llm");
      setTestMsg(`连通正常 · ${result.model} · ${result.latencyMs}ms · ${result.reply}`);
    } catch (e) {
      setSettingsError(String(e));
    } finally {
      setTesting(false);
    }
  }

  const showExamples = messages.length === 1;

  return (
    <div
      className={"app" + (viewportWidth < 1000 ? " narrow" : "")}
    >
      <nav className="rail">
        <div className="rail-logo">IB</div>
        <button
          className={workspace === "brief" ? "rail-btn on" : "rail-btn"}
          title="情报简报"
          aria-label="情报简报"
          onClick={() => setWorkspace("brief")}
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
            <path d="M6 3h9l4 4v14H6z" />
            <path d="M15 3v4h4" />
            <path d="M9 12h6M9 16h5" />
          </svg>
        </button>
        <button
          className={workspace === "items" ? "rail-btn on" : "rail-btn"}
          title="情报库"
          aria-label="情报库"
          onClick={() => setWorkspace("items")}
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
            <path d="M12 3 3 8l9 5 9-5-9-5Z" />
            <path d="m3 12 9 5 9-5" />
            <path d="m3 16 9 5 9-5" />
          </svg>
        </button>
        <div className="rail-spacer" />
        <button className="rail-btn" title="记忆" aria-label="记忆" onClick={openMemory}>
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
            <circle cx="12" cy="12" r="8" />
            <path d="M12 8v4l3 2" />
          </svg>
        </button>
        <button className="rail-btn" title="模型设置" aria-label="模型设置" onClick={openSettings}>
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
            <circle cx="12" cy="12" r="3" />
            <path d="M19 12a7 7 0 0 0-.1-1l2-1.5-2-3.5-2.4 1a7 7 0 0 0-1.7-1L14.5 3h-4l-.4 2.6a7 7 0 0 0-1.7 1L6 5.6l-2 3.5L6.1 11a7 7 0 0 0 0 2L4 14.5l2 3.5 2.4-1a7 7 0 0 0 1.7 1l.4 2.6h4l.4-2.6a7 7 0 0 0 1.7-1l2.4 1 2-3.5-2-1.5c.1-.3.1-.7.1-1Z" />
          </svg>
        </button>
        <button
          className="rail-btn"
          title="收起 / 展开任务栏（Ctrl+B）"
          aria-label="收起或展开任务栏"
          onClick={() => setTaskbarOpen((current) => !current)}
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
            {taskbarOpen ? <path d="m14 6-6 6 6 6" /> : <path d="m10 6 6 6-6 6" />}
          </svg>
        </button>
      </nav>

      {taskbarOpen ? (
        <aside className="sidebar">
          <div className="brand">InteBuddy</div>
          <div className="brand-sub">个人情报 Agent</div>

          <div className="group-title">关注任务</div>
          {tasks.length === 0 ? (
            <p className="hint">还没有任务</p>
          ) : (
            tasks.map((task) => (
              <div className="task clickable" key={task.id} onClick={() => void openDetail(task)}>
                <div className="task-row">
                  <span className="task-name">{task.name}</span>
                  <button
                    className="task-add"
                    title="把任务加入对话"
                    onClick={(event) => {
                      event.stopPropagation();
                      addTaskContext(task);
                    }}
                  >
                    ＋对话
                  </button>
                </div>
                <div className="task-meta">
                  {taskFreqText(task)} ·{" "}
                  {task.sources.map((s) => SOURCE_LABEL[s] ?? s).join(" / ")}
                  {task.nextRunAt ? ` · 下次 ${task.nextRunAt.slice(0, 16)}` : ""}
                </div>
              </div>
            ))
          )}

          <div className="sidebar-footer">
            <button className="ghost" onClick={openMemory}>
              记忆
            </button>
            <button className="ghost" onClick={openSettings}>
              模型设置
            </button>
          </div>
        </aside>
      ) : null}

      <main className="main">

        {chatOpen ? (
          <aside className="chat-panel">
            <div className="chat-panel-head">
              <span className="chat-panel-title">对话</span>
              <div className="chat-panel-tools">
                <button className="link" onClick={startNewConversation}>
                  新建
                </button>
                <button
                  className="link"
                  onClick={() => setChatOpen(false)}
                  title="收起对话（Ctrl+J）"
                >
                  ›
                </button>
              </div>
            </div>
            <div className="bubbles" ref={scrollRef}>
              {messages.map((message) => (
                <div
                  key={message.id}
                  className={message.role === "user" ? "msg-row user" : "msg-row"}
                >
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
                    <div className="taskcard">
                      <div className="taskcard-head">
                        <span className="badge">
                          {message.action === "update" ? "将修改已有任务" : "监控任务草稿"}
                        </span>
                        {message.confirmed ? <span className="badge ok">已生效</span> : null}
                        {message.superseded ? (
                          <span className="badge muted">已被后续草稿替代</span>
                        ) : null}
                      </div>
                      <div className="taskcard-title">{message.draft.name}</div>
                      <div className="taskcard-meta">
                        {freqText(message.draft.freq)}
                        {message.draft.sources.length
                          ? ` · ${message.draft.sources
                              .map((s) => SOURCE_LABEL[s] ?? s)
                              .join(" / ")}`
                          : ""}
                      </div>

                      <button
                        className="link"
                        onClick={() =>
                          setExpandedId((current) =>
                            current === message.id ? null : message.id
                          )
                        }
                      >
                        {expandedId === message.id ? "收起字段" : "查看 / 编辑字段"}
                      </button>

                      {expandedId === message.id ? (
                        <div className="taskcard-body">
                          <DraftEditor
                            draft={message.draft}
                            onChange={(patch) => patchMessageDraft(message.id, patch)}
                          />
                        </div>
                      ) : null}

                      {!message.confirmed && !message.superseded ? (
                        <>
                          {message.draft.missing.length > 0 ? (
                            <p className="warn">还缺：{message.draft.missing.join("、")}</p>
                          ) : null}

                          <div className="row">
                            <button
                              className="primary"
                              onClick={() => void confirmMessage(message)}
                              disabled={message.draft.keywords.length === 0}
                            >
                              确认启用
                            </button>
                            <button
                              className="ghost"
                              onClick={() => {
                                setRefineTargetId(message.id);
                                setChatContext([]);
                                setChatOpen(true);
                                requestAnimationFrame(() => composerRef.current?.focus());
                              }}
                            >
                              微调此草稿
                            </button>
                            <button className="ghost" onClick={() => discardMessage(message.id)}>
                              放弃
                            </button>
                          </div>
                        </>
                      ) : null}
                    </div>
                  ) : null}
                </div>
              ))}

              {sending ? (
                <div className="msg-row">
                  <div className="bubble assistant typing">正在理解你的需求…</div>
                </div>
              ) : null}
            </div>

            {showExamples ? (
              <div className="examples">
                {[
                  "我关注 AI 大模型动向，每天早上 8 点提醒我，别推营销号",
                  "帮我盯一下学校认证的竞赛，有截止时间提前提醒",
                  "我想跟进大语言模型的科研论文，每天一篇简报",
                ].map((example) => (
                  <button key={example} className="chip-btn" onClick={() => setInput(example)}>
                    {example}
                  </button>
                ))}
              </div>
            ) : null}

            {refineTargetId != null ? (
              <div className="chat-context">
                <span className="ctx-chip">
                  正在微调：
                  {messages.find((message) => message.id === refineTargetId)?.draft?.name ?? "草稿"}
                  <button
                    className="ctx-x"
                    title="取消微调"
                    onClick={() => setRefineTargetId(null)}
                  >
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
                    <button
                      className="ctx-x"
                      title="移除"
                      onClick={() => removeContext(item.id)}
                    >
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
                onChange={(e) => setInput(e.currentTarget.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.shiftKey) {
                    e.preventDefault();
                    void send();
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
              <button
                onClick={() => void send()}
                disabled={
                  sending ||
                  (!input.trim() && (refineTargetId != null || chatContext.length === 0))
                }
              >
                {sending ? "处理中…" : "发送"}
              </button>
            </div>
          </aside>
        ) : (
          <button
            className="chat-strip"
            onClick={() => setChatOpen(true)}
            title="展开对话（Ctrl+J）"
          >
            对话
          </button>
        )}

        {workspace === "brief" ? (
          <section
            className="brief-view"
            onMouseUp={handleTextSelection}
            onScroll={() => setSelectionMark(null)}
          >
            {selectionMark ? (
              <div
                className="selection-actions"
                style={{ left: selectionMark.x, top: selectionMark.y }}
              >
                <span className="selection-actions-title">这段怎么处理？</span>
                <button className="chip-btn" onClick={() => void decideSelection("up")}>
                  赞
                </button>
                <button className="chip-btn" onClick={() => void decideSelection("down")}>
                  踩
                </button>
                <button className="chip-btn" onClick={() => void decideSelection("comment")}>
                  短评
                </button>
                <button className="chip-btn" onClick={() => void decideSelection("to_chat")}>
                  加入对话
                </button>
                <button className="link" onClick={clearSelectionMark}>
                  取消
                </button>
              </div>
            ) : null}
            {briefError ? <p className="err">{briefError}</p> : null}
            {runMsg ? <p className="status">{runMsg}</p> : null}
            {feedbackMsg ? <p className="status">{feedbackMsg}</p> : null}

            {proposal ? (
              <div className="proposal">
                <span>
                  建议：{proposal.delta > 0 ? "多推" : "少推"}「{proposal.target}」
                </span>
                <button
                  className="primary"
                  onClick={() => void decidePreference(proposal.id, "confirm")}
                >
                  生效
                </button>
                <button className="ghost" onClick={() => setProposal(null)}>
                  忽略
                </button>
              </div>
            ) : null}

            {!brief ? (
              <p className="empty">
                还没有简报。点左侧任务，在详情里选择“立即执行”，就会抓取、过滤并生成一份简报。
              </p>
            ) : (
              <>
                <div className="brief-head">
                  <div>
                    <h2>{brief.taskName}</h2>
                    <p className="count">
                      {brief.createdAt} · {brief.degraded ? "降级输出（模型摘要不可用）" : "已生成"}
                    </p>
                  </div>
                  <div className="row">
                    <button
                      className="chip-btn"
                      onClick={() =>
                        addContext(
                          "task",
                          brief.taskName,
                          [
                            `生成时间：${brief.createdAt}`,
                            ...brief.keyPoints.map((point) => `· ${point}`),
                            ...brief.sections
                              .flatMap((section) => section.items)
                              .slice(0, 3)
                              .map((item) => `· ${item.title} ${item.url}`),
                          ].join("\n")
                        )
                      }
                    >
                      加入对话
                    </button>
                    <button
                      className="chip-btn"
                      onClick={() => void exportBrief("md")}
                      disabled={!!exporting}
                    >
                      {exporting === "md" ? "导出中…" : "导出 Markdown"}
                    </button>
                    <button
                      className="chip-btn"
                      onClick={() => void exportBrief("png")}
                      disabled={!!exporting}
                    >
                      {exporting === "png" ? "导出中…" : "导出长图"}
                    </button>
                  </div>
                </div>

                <p className="select-hint">
                  选中简报里的句子即可批注：赞、踩、短评或加入对话。
                </p>

                {exportMsg ? (
                  <p className="status">
                    {exportMsg}
                    <span className="path">{exportedPath}</span>
                    <button
                      className="link"
                      onClick={() => void revealItemInDir(exportedPath)}
                    >
                      打开所在文件夹
                    </button>
                  </p>
                ) : null}
                {exportError ? <p className="err">{exportError}</p> : null}

                {brief.missingSources.length > 0 ? (
                  <p className="warn">
                    本期未覆盖：{brief.missingSources.map((s) => SOURCE_LABEL[s] ?? s).join("、")}
                  </p>
                ) : null}

                {brief.keyPoints.length > 0 ? (
                  <div className="keypoints">
                    <h3>本期要点</h3>
                    <ul>
                      {brief.keyPoints.map((point, index) => (
                        <li key={index}>{point}</li>
                      ))}
                    </ul>
                  </div>
                ) : null}

                {brief.sections.map((section) => (
                  <div className="brief-section" key={section.topic}>
                    <h3>{section.topic}</h3>
                    {section.items.map((item) => (
                      <article className="brief-item" key={item.id} data-item-id={item.id}>
                        <button className="title" onClick={() => void openUrl(item.url)}>
                          {item.title}
                        </button>
                        <div className="meta">
                          <span className="badge">{SOURCE_LABEL[item.source] ?? item.source}</span>
                          <span>{item.publishedAt.slice(0, 10)}</span>
                        </div>
                        {item.summary ? <p className="snippet">{item.summary}</p> : null}
                        {item.relation ? (
                          <p className="relation">与你关注点的关系：{item.relation}</p>
                        ) : null}
                        <div className="brief-actions">
                          <button className="chip-btn" onClick={() => void sendFeedback(item, "up")}>
                            有用
                          </button>
                          <button
                            className="chip-btn"
                            onClick={() => void sendFeedback(item, "down")}
                          >
                            不感兴趣
                          </button>
                          <button
                            className="chip-btn"
                            onClick={() => {
                              setCommentItem(item);
                              setCommentText("");
                            }}
                          >
                            短评
                          </button>
                          <button className="chip-btn" onClick={() => openDive(item)}>
                            深挖
                          </button>
                          <button
                            className="chip-btn"
                            onClick={() =>
                              addContext(
                                "item",
                                item.title,
                                [item.summary, item.relation ? `关系：${item.relation}` : "", item.url]
                                  .filter(Boolean)
                                  .join("\n")
                              )
                            }
                          >
                            加入对话
                          </button>
                          {annotations.filter((mark) => mark.itemId === item.id).length > 0 ? (
                            <button
                              className="chip-btn annot"
                              onClick={() => setAnnotatedItem(item)}
                            >
                              批注 {annotations.filter((mark) => mark.itemId === item.id).length}
                            </button>
                          ) : null}
                        </div>
                      </article>
                    ))}
                  </div>
                ))}

                {brief.sections.length === 0 ? (
                  <p className="empty">本期没有通过筛选的条目，可以放宽检索词或屏蔽词再试。</p>
                ) : null}
              </>
            )}
          </section>
        ) : (
          <section className="items-view">
            <section className="search">
              <input
                value={query}
                onChange={(e) => setQuery(e.currentTarget.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !loading) void runFetch();
                }}
                placeholder="输入英文检索词，例如 large language model"
              />
              <button onClick={runFetch} disabled={loading}>
                {loading ? "抓取中…" : "抓取"}
              </button>
            </section>

            {status ? <p className="status">{status}</p> : null}
            {error ? <p className="err">{error}</p> : null}
            <p className="count">
              库中共 {total} 条，当前显示最近 {items.length} 条
            </p>

            <ul className="list">
              {items.map((item) => (
                <li key={item.id} className="item">
                  <button className="title" onClick={() => void openUrl(item.url)}>
                    {item.title}
                  </button>
                  <div className="meta">
                    <span className="badge">{SOURCE_LABEL[item.source] ?? item.source}</span>
                    <span>{item.author || "未知作者"}</span>
                    <span>{item.publishedAt.slice(0, 10)}</span>
                  </div>
                  <p className="snippet">{item.snippet}</p>
                </li>
              ))}
            </ul>

            {items.length === 0 ? <p className="empty">还没有条目，点上方“抓取”试试。</p> : null}
          </section>
        )}
      </main>

      {detailTask ? (
        <div className="overlay" onClick={() => setDetailTask(null)}>
          <div className="modal" onClick={(e) => e.stopPropagation()}>
            <h2>{detailTask.name}</h2>
            <p className="modal-sub">
              {taskFreqText(detailTask)} ·{" "}
              {detailTask.sources.map((s) => SOURCE_LABEL[s] ?? s).join(" / ")}
            </p>

            {detailError ? <p className="err">{detailError}</p> : null}

            {detailDraft ? (
              <div className="detail">
                <p>
                  <span className="label">主题</span>
                  {detailDraft.topics.join("、")}
                </p>
                <p>
                  <span className="label">检索词</span>
                  {detailDraft.keywords.join("、")}
                </p>
                <p>
                  <span className="label">屏蔽词</span>
                  {detailDraft.blocks.length ? detailDraft.blocks.join("、") : "无"}
                </p>
                <p className="hint">要修改任务，请新建对话并描述新的关注点。</p>
              </div>
            ) : (
              <p className="hint">读取中…</p>
            )}

            <div className="row">
              <button
                className="primary"
                onClick={() => void runTaskNow(detailTask)}
                disabled={running}
              >
                {running ? "执行中…" : "立即执行"}
              </button>
              <button
                className="ghost"
                onClick={() => {
                  addTaskContext(detailTask);
                  setDetailTask(null);
                }}
              >
                加入对话
              </button>
              <button className="danger" onClick={() => void removeTask(detailTask)}>
                删除任务
              </button>
              <button className="ghost" onClick={() => setDetailTask(null)}>
                关闭
              </button>
            </div>
          </div>
        </div>
      ) : null}

      {commentItem ? (
        <div className="overlay" onClick={() => setCommentItem(null)}>
          <div className="modal" onClick={(e) => e.stopPropagation()}>
            <h2>给这条内容写句短评</h2>
            <p className="modal-sub">{commentItem.title}</p>
            <textarea
              value={commentText}
              onChange={(e) => setCommentText(e.currentTarget.value)}
              placeholder="例如：这种课程广告以后少推一点"
            />
            <div className="row">
              <button
                className="primary"
                disabled={!commentText.trim()}
                onClick={() => void submitComment()}
              >
                提交
              </button>
              <button
                className="ghost"
                onClick={() => {
                  setCommentItem(null);
                  clearSelectionMark();
                }}
              >
                取消
              </button>
            </div>
          </div>
        </div>
      ) : null}

      {annotatedItem ? (
        <div className="overlay" onClick={() => setAnnotatedItem(null)}>
          <div className="modal" onClick={(e) => e.stopPropagation()}>
            <h2>批注记录</h2>
            <p className="modal-sub">{annotatedItem.title}</p>

            {annotations.filter((mark) => mark.itemId === annotatedItem.id).length === 0 ? (
              <p className="hint">这条内容还没有批注。</p>
            ) : (
              <div className="pref-list">
                {annotations
                  .filter((mark) => mark.itemId === annotatedItem.id)
                  .map((mark) => (
                    <div className="pref-row" key={mark.id}>
                      <div>
                        <div className="pref-title">
                          {ACTION_LABEL[mark.action] ?? mark.action}
                          {mark.note ? ` · ${mark.note}` : ""}
                        </div>
                        <div className="pref-meta">
                          {mark.createdAt}
                          {mark.quote
                            ? ` · “${mark.quote.slice(0, 40)}${mark.quote.length > 40 ? "…" : ""}”`
                            : mark.snippet
                              ? ` · “${mark.snippet.slice(0, 40)}…”`
                              : ""}
                        </div>
                      </div>
                      <button
                        className="ghost"
                        onClick={() => void removeAnnotation(mark.id)}
                      >
                        删除
                      </button>
                    </div>
                  ))}
              </div>
            )}

            <div className="row">
              <button className="ghost" onClick={() => setAnnotatedItem(null)}>
                关闭
              </button>
            </div>
          </div>
        </div>
      ) : null}

      {memoryOpen ? (
        <div className="overlay" onClick={() => setMemoryOpen(false)}>
          <div className="modal" onClick={(e) => e.stopPropagation()}>
            <h2>记忆</h2>
            <p className="modal-sub">
              这些偏好会影响下一轮检索与排序。撤销只影响后续，不会改写已生成的简报。
            </p>

            {memoryError ? <p className="err">{memoryError}</p> : null}
            {preferences.length === 0 ? (
              <p className="hint">
                还没有偏好。对同类内容累计两次“有用 / 不感兴趣”后会生成建议。
              </p>
            ) : null}

            <div className="pref-list">
              {preferences.map((pref) => (
                <div className="pref-row" key={pref.id}>
                  <div>
                    <div className="pref-title">
                      {pref.kind === "keyword" ? "关键词" : "信源"} · {pref.target}
                    </div>
                    <div className="pref-meta">
                      {pref.delta > 0 ? "多推" : "少推"} · 依据 {pref.evidenceCount} 次反馈 ·{" "}
                      {pref.status === "active"
                        ? "生效中"
                        : pref.status === "proposed"
                          ? "待确认"
                          : "已撤销"}
                    </div>
                  </div>
                  <div className="pref-actions">
                    {pref.status === "proposed" ? (
                      <button
                        className="primary"
                        onClick={() => void decidePreference(pref.id, "confirm")}
                      >
                        启用
                      </button>
                    ) : null}
                    {pref.status !== "revoked" ? (
                      <button className="ghost" onClick={() => void decidePreference(pref.id, "revoke")}>
                        撤销
                      </button>
                    ) : null}
                  </div>
                </div>
              ))}
            </div>

            <div className="row">
              <button className="ghost" onClick={() => setMemoryOpen(false)}>
                关闭
              </button>
            </div>
          </div>
        </div>
      ) : null}

      {settingsOpen ? (
        <div className="overlay" onClick={() => setSettingsOpen(false)}>
          <div className="modal" onClick={(e) => e.stopPropagation()}>
            <h2>模型设置</h2>
            <p className="modal-sub">
              兼容 OpenAI 协议的服务都可以，默认是 DeepSeek。密钥只保存在本机。
            </p>

            <label>
              Base URL
              <input value={baseUrl} onChange={(e) => setBaseUrl(e.currentTarget.value)} />
            </label>
            <label>
              模型名称
              <input value={model} onChange={(e) => setModel(e.currentTarget.value)} />
            </label>
            <label>
              API Key
              <input
                type="password"
                value={apiKey}
                onChange={(e) => setApiKey(e.currentTarget.value)}
                placeholder={keyHint ? `已保存 ${keyHint}，留空则不修改` : "尚未配置"}
              />
            </label>

            {settingsError ? <p className="err">{settingsError}</p> : null}
            {testMsg ? <p className="status">{testMsg}</p> : null}

            <div className="row">
              <button className="primary" onClick={saveSettings} disabled={savingSettings}>
                {savingSettings ? "保存中…" : "保存"}
              </button>
              <button className="ghost" onClick={testLlm} disabled={testing}>
                {testing ? "测试中…" : "测试连通"}
              </button>
              <button className="ghost" onClick={() => setSettingsOpen(false)}>
                关闭
              </button>
            </div>
          </div>
        </div>
      ) : null}
      {diveItem ? (
        <div className="drawer-mask" onClick={() => setDiveItem(null)}>
          <aside className="drawer" onClick={(e) => e.stopPropagation()}>
            <div className="drawer-head">
              <div>
                <h2>深度挖掘</h2>
                <p className="modal-sub">{diveItem.title}</p>
              </div>
              <button className="ghost" onClick={() => setDiveItem(null)}>
                关闭
              </button>
            </div>

            <div className="drawer-body">
              <p className="dive-note">由知乎直答生成，仅供参考；事实请以原文为准。</p>

              {diveLoading ? <p className="hint">正在请知乎直答展开…</p> : null}
              {diveError ? <p className="err">{diveError}</p> : null}

              {dive ? (
                <div className="dive-content">
                  {diveAsked ? <p className="dive-question">追问：{diveAsked}</p> : null}
                  <p className="dive-text">{dive.content}</p>
                  <p className="dive-meta">
                    {dive.model} · {dive.cached ? "缓存结果" : "本次生成"} · {dive.createdAt}
                  </p>
                </div>
              ) : null}

              <div className="dive-ask">
                <textarea
                  value={diveQuestion}
                  onChange={(e) => setDiveQuestion(e.currentTarget.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && !e.shiftKey) {
                      e.preventDefault();
                      if (diveQuestion.trim() && !diveLoading) {
                        void runDive(diveItem, diveQuestion);
                      }
                    }
                  }}
                  placeholder="继续追问，例如：这对国内大模型公司意味着什么？"
                  rows={2}
                />
                <button
                  className="primary"
                  disabled={diveLoading || !diveQuestion.trim()}
                  onClick={() => void runDive(diveItem, diveQuestion)}
                >
                  {diveLoading ? "生成中…" : "追问"}
                </button>
              </div>

              <button className="link" onClick={() => void openUrl(diveItem.url)}>
                打开原文
              </button>
            </div>
          </aside>
        </div>
      ) : null}
    </div>
  );
}
