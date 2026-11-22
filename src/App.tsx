import { useEffect, useRef, useState } from "react";
import type { PointerEvent as ReactPointerEvent } from "react";
import { invoke } from "@tauri-apps/api/core";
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
};

type PlanResult = {
  action: "create" | "update";
  taskId: number | null;
  draft: Draft;
  reply: string;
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

  const [tab, setTab] = useState<"chat" | "brief" | "items">("chat");
  const [messages, setMessages] = useState<ChatMessage[]>([
    {
      id: 0,
      role: "assistant",
      text: "告诉我你关注什么，我会整理成监控任务。例如：我关注 AI 大模型动向，每天早上 8 点提醒我，别推营销号内容。",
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
  const [inkMode, setInkMode] = useState(false);
  const [inkHint, setInkHint] = useState("");
  const [pendingStroke, setPendingStroke] = useState<{
    itemId: number;
    x: number;
    y: number;
  } | null>(null);
  const [annotatedItem, setAnnotatedItem] = useState<BriefItem | null>(null);

  const briefViewRef = useRef<HTMLElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const drawingRef = useRef<{
    points: { x: number; y: number }[];
    hits: { clientX: number; clientY: number }[];
  } | null>(null);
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
  }, [messages, sending]);

  useEffect(() => {
    if (tab !== "brief") return;
    const frame = requestAnimationFrame(() => syncInkCanvas());
    const onResize = () => syncInkCanvas();
    window.addEventListener("resize", onResize);
    return () => {
      cancelAnimationFrame(frame);
      window.removeEventListener("resize", onResize);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tab, brief, inkMode, annotations]);

  async function send() {
    const text = input.trim();
    if (!text || sending) return;

    setInput("");
    setMessages((current) => [...current, { id: nextId(), role: "user", text }]);
    setSending(true);

    const pending = [...messages]
      .reverse()
      .find((m) => m.role === "assistant" && m.draft && !m.confirmed);

    try {
      if (pending && pending.draft) {
        const updated = await invoke<Draft>("refine_draft", {
          draft: pending.draft,
          instruction: text,
        });
        setMessages((current) =>
          current.map((m) =>
            m.id === pending.id ? { ...m, draft: updated, text: summarize(updated) } : m
          )
        );
      } else {
        const plan = await invoke<PlanResult>("plan_message", { text });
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
      setTab("brief");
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

  /** 让画布与简报滚动内容等高；同时清空临时笔迹（笔迹不落库） */
  function syncInkCanvas() {
    const view = briefViewRef.current;
    const canvas = canvasRef.current;
    if (!view || !canvas) return;

    const dpr = window.devicePixelRatio || 1;
    const width = Math.max(view.clientWidth, 1);
    const height = Math.max(view.scrollHeight, view.clientHeight, 1);

    canvas.style.width = `${width}px`;
    canvas.style.height = `${height}px`;
    canvas.width = Math.round(width * dpr);
    canvas.height = Math.round(height * dpr);

    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, width, height);
    ctx.lineWidth = 2.5;
    ctx.lineCap = "round";
    ctx.lineJoin = "round";
    ctx.strokeStyle = "#2d5c4d";
  }

  function drawInk() {
    const canvas = canvasRef.current;
    const drawing = drawingRef.current;
    if (!canvas || !drawing) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;

    ctx.save();
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    ctx.restore();

    ctx.beginPath();
    drawing.points.forEach((point, index) => {
      if (index === 0) ctx.moveTo(point.x, point.y);
      else ctx.lineTo(point.x, point.y);
    });
    ctx.stroke();
  }

  function inkDown(event: ReactPointerEvent<HTMLCanvasElement>) {
    if (!inkMode || pendingStroke) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    const rect = event.currentTarget.getBoundingClientRect();
    drawingRef.current = {
      points: [{ x: event.clientX - rect.left, y: event.clientY - rect.top }],
      hits: [{ clientX: event.clientX, clientY: event.clientY }],
    };
    setInkHint("");
    drawInk();
  }

  function inkMove(event: ReactPointerEvent<HTMLCanvasElement>) {
    const drawing = drawingRef.current;
    if (!drawing) return;
    const rect = event.currentTarget.getBoundingClientRect();
    const x = event.clientX - rect.left;
    const y = event.clientY - rect.top;
    const last = drawing.points[drawing.points.length - 1];
    if (Math.hypot(x - last.x, y - last.y) < 2) return;

    drawing.points.push({ x, y });
    if (drawing.hits.length < 160) {
      drawing.hits.push({ clientX: event.clientX, clientY: event.clientY });
    }
    drawInk();
  }

  function inkUp(event: ReactPointerEvent<HTMLCanvasElement>) {
    const drawing = drawingRef.current;
    drawingRef.current = null;
    if (!drawing) return;

    // 用笔迹采样点做命中统计，取落点最多的条目作为批注对象
    const counts = new Map<number, number>();
    for (const point of drawing.hits) {
      const stack = document.elementsFromPoint(point.clientX, point.clientY);
      let itemId = 0;
      for (const element of stack) {
        const host = element.closest?.("[data-item-id]") as HTMLElement | null;
        if (host?.dataset.itemId) {
          itemId = Number(host.dataset.itemId);
          break;
        }
      }
      if (itemId) counts.set(itemId, (counts.get(itemId) ?? 0) + 1);
    }

    const ranked = Array.from(counts.entries()).sort((a, b) => b[1] - a[1]);
    if (!ranked.length) {
      setInkHint("没认出圈的是哪一条，请在具体条目范围内再画一次");
      syncInkCanvas();
      return;
    }

    const [itemId] = ranked[0];
    const x = Math.max(12, Math.min(event.clientX, window.innerWidth - 320));
    const y = Math.max(12, Math.min(event.clientY, window.innerHeight - 180));
    setPendingStroke({ itemId, x, y });
  }

  function findBriefItem(itemId: number): BriefItem | null {
    if (!brief) return null;
    for (const section of brief.sections) {
      const hit = section.items.find((item) => item.id === itemId);
      if (hit) return hit;
    }
    return null;
  }

  async function saveAnnotation(item: BriefItem, action: string, note: string) {
    try {
      await invoke("save_annotation", {
        itemId: item.id,
        action,
        note: note.trim() ? note.trim() : null,
      });
      setAnnotations(await invoke<AnnotationRow[]>("list_annotations"));
    } catch (e) {
      setFeedbackMsg(String(e));
    }
  }

  async function decideStroke(action: "up" | "down" | "comment" | "to_chat") {
    const stroke = pendingStroke;
    if (!stroke) return;
    const item = findBriefItem(stroke.itemId);
    if (!item) {
      setPendingStroke(null);
      return;
    }

    if (action === "comment") {
      setCommentItem(item);
      setCommentText("");
      return;
    }

    setPendingStroke(null);

    if (action === "to_chat") {
      setTab("chat");
      setInkMode(false);
      setInput(`关于「${item.title}」这条情报：\n${item.summary}\n${item.url}\n\n我想说：`);
      void saveAnnotation(item, "to_chat", "");
      requestAnimationFrame(() => composerRef.current?.focus());
      return;
    }

    await sendFeedback(item, action);
    await saveAnnotation(item, action, "");
  }

  async function submitComment() {
    if (!commentItem) return;
    const item = commentItem;
    const text = commentText.trim();
    if (!text) return;

    setCommentItem(null);
    await sendFeedback(item, "comment", text);
    if (pendingStroke) {
      setPendingStroke(null);
      await saveAnnotation(item, "comment", text);
    }
    syncInkCanvas();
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
    setTab("chat");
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
    <div className="app">
      <aside className="sidebar">
        <div className="brand">InteBuddy</div>
        <div className="brand-sub">个人情报 Agent</div>

        <button className="primary" onClick={startNewConversation}>
          ＋ 新建对话
        </button>

        <div className="group-title">生效中的任务</div>
        {tasks.length === 0 ? (
          <p className="hint">还没有任务</p>
        ) : (
          tasks.map((task) => (
            <div className="task clickable" key={task.id} onClick={() => void openDetail(task)}>
              <div className="task-name">{task.name}</div>
              <div className="task-meta">
                {taskFreqText(task)} · {task.sources.map((s) => SOURCE_LABEL[s] ?? s).join(" / ")}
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

      <main className="main">
        <header className="main-head">
          <div className="tabs">
            <button
              className={tab === "chat" ? "tab active" : "tab"}
              onClick={() => setTab("chat")}
            >
              对话配置
            </button>
            <button
              className={tab === "brief" ? "tab active" : "tab"}
              onClick={() => setTab("brief")}
            >
              简报
            </button>
            <button
              className={tab === "items" ? "tab active" : "tab"}
              onClick={() => setTab("items")}
            >
              情报条目
            </button>
          </div>
        </header>

        {tab === "chat" ? (
          <section className="chat">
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

                  {message.draft ? (
                    <div className="taskcard">
                      <div className="taskcard-head">
                        <span className="badge">
                          {message.action === "update" ? "将修改已有任务" : "监控任务草稿"}
                        </span>
                        {message.confirmed ? <span className="badge ok">已生效</span> : null}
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

                      {!message.confirmed && message.draft.missing.length > 0 ? (
                        <p className="warn">还缺：{message.draft.missing.join("、")}</p>
                      ) : null}

                      {!message.confirmed ? (
                        <div className="row">
                          <button
                            className="primary"
                            onClick={() => void confirmMessage(message)}
                            disabled={message.draft.keywords.length === 0}
                          >
                            确认启用
                          </button>
                          <button className="ghost" onClick={() => discardMessage(message.id)}>
                            放弃
                          </button>
                        </div>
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
                placeholder="说说你关注什么，或者直接说怎么改…"
                rows={2}
              />
              <button onClick={() => void send()} disabled={sending || !input.trim()}>
                {sending ? "处理中…" : "发送"}
              </button>
            </div>
          </section>
        ) : tab === "brief" ? (
          <section className="brief-view" ref={briefViewRef}>
            <canvas
              ref={canvasRef}
              className={inkMode ? "ink active" : "ink"}
              onPointerDown={inkDown}
              onPointerMove={inkMove}
              onPointerUp={inkUp}
              onPointerCancel={inkUp}
            />

            {inkMode ? (
              <div className="ink-hint">
                批注模式：在条目上圈一笔，松手后选择动作
                {inkHint ? ` · ${inkHint}` : ""}
              </div>
            ) : null}

            {pendingStroke ? (
              <div
                className="ink-actions"
                style={{ left: pendingStroke.x, top: pendingStroke.y }}
              >
                <span className="ink-actions-title">这条情报怎么处理？</span>
                <button className="chip-btn" onClick={() => void decideStroke("up")}>
                  赞
                </button>
                <button className="chip-btn" onClick={() => void decideStroke("down")}>
                  踩
                </button>
                <button className="chip-btn" onClick={() => void decideStroke("comment")}>
                  短评
                </button>
                <button className="chip-btn" onClick={() => void decideStroke("to_chat")}>
                  加入对话
                </button>
                <button
                  className="link"
                  onClick={() => {
                    setPendingStroke(null);
                    syncInkCanvas();
                  }}
                >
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
                      className={inkMode ? "chip-btn on" : "chip-btn"}
                      onClick={() => {
                        setInkMode((current) => !current);
                        setPendingStroke(null);
                        setInkHint("");
                      }}
                    >
                      {inkMode ? "退出批注" : "批注"}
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
                  if (pendingStroke) {
                    setPendingStroke(null);
                    syncInkCanvas();
                  }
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
                          {mark.snippet ? ` · “${mark.snippet.slice(0, 40)}…”` : ""}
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
