import { useEffect, useRef, useState } from "react";
import { deleteAnnotation, revealFile, saveExport } from "../api/tauri";
import { briefToMarkdown, briefToPng, exportFileStem } from "../export";
import type {
  AnnotationRow,
  BriefItem,
  BriefSummary,
  BriefView,
  FilteredItem,
  PreferenceRow,
  RunProgressEvent,
  TaskRow,
  WatchlistItem,
} from "../types";
import { ACTION_LABEL } from "../types";
import BriefArticle from "../components/BriefArticle";
import FilteredDrawer from "../components/FilteredDrawer";
import RunProgressPanel from "../components/RunProgressPanel";

type Props = {
  brief: BriefView | null;
  task: TaskRow | null;
  selectionKind: "today" | "task";
  history: BriefSummary[];
  filtered: FilteredItem[];
  annotations: AnnotationRow[];
  feedbackMap: Record<number, "up" | "down">;
  pendingBanner: PreferenceRow | null;
  onEnableBanner: (row: PreferenceRow) => void;
  onDismissBanner: (row: PreferenceRow) => void;
  onEditBanner: (row: PreferenceRow) => void;
  restoringId: number | null;
  running: boolean;
  anyRunning?: boolean;
  stoppingRun?: boolean;
  runProgress: RunProgressEvent[];
  deadlines: WatchlistItem[];
  error: string;
  message: string;
  onRun: () => void;
  onStopRun?: () => void;
  onEdit: () => void;
  onToggleStatus: () => void;
  onDelete: () => void;
  onSelectHistory: (briefId: number) => void;
  onAddBriefContext: () => void;
  onRestoreFiltered: (item: FilteredItem) => void;
  onFeedback: (item: BriefItem, kind: "up" | "down", fromSelection?: boolean) => void;
  onComment: (item: BriefItem, quote?: string) => void;
  onDive: (item: BriefItem) => void;
  onAddContext: (item: BriefItem, quote?: string) => void;
  onSaveAnnotation: (item: BriefItem, action: string, quote: string) => void;
  onAnnotationsChanged: () => void;
  onOpenWatchlist: (watchlistId: number) => void;
};

/** 距指定日期还有几天（按自然日） */
function daysLeft(dateStr: string): number {
  const target = new Date(`${dateStr.slice(0, 10)}T00:00:00`);
  const now = new Date();
  const today = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  return Math.round((target.getTime() - today.getTime()) / 86_400_000);
}

export default function BriefView({
  brief,
  task,
  selectionKind,
  history,
  filtered,
  annotations,
  feedbackMap,
  pendingBanner,
  onEnableBanner,
  onDismissBanner,
  onEditBanner,
  restoringId,
  running,
  anyRunning = false,
  stoppingRun = false,
  runProgress,
  deadlines,
  error,
  message,
  onRun,
  onStopRun,
  onEdit,
  onToggleStatus,
  onDelete,
  onSelectHistory,
  onAddBriefContext,
  onRestoreFiltered,
  onFeedback,
  onComment,
  onDive,
  onAddContext,
  onSaveAnnotation,
  onAnnotationsChanged,
  onOpenWatchlist,
}: Props) {
  const [exporting, setExporting] = useState<"" | "md" | "png">("");
  const [exportMsg, setExportMsg] = useState("");
  const [exportPath, setExportPath] = useState("");
  const [exportError, setExportError] = useState("");
  const [annotatedItem, setAnnotatedItem] = useState<BriefItem | null>(null);
  const [exportMenuOpen, setExportMenuOpen] = useState(false);
  const [moreMenuOpen, setMoreMenuOpen] = useState(false);
  const [showSavedTrace, setShowSavedTrace] = useState(false);
  const exportMenuRef = useRef<HTMLDivElement>(null);
  const moreMenuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    setShowSavedTrace(false);
  }, [brief?.id]);

  useEffect(() => {
    if (!exportMenuOpen && !moreMenuOpen) return;
    function onDocDown(event: MouseEvent) {
      const target = event.target as Node;
      if (exportMenuOpen && !exportMenuRef.current?.contains(target)) {
        setExportMenuOpen(false);
      }
      if (moreMenuOpen && !moreMenuRef.current?.contains(target)) {
        setMoreMenuOpen(false);
      }
    }
    document.addEventListener("mousedown", onDocDown);
    return () => document.removeEventListener("mousedown", onDocDown);
  }, [exportMenuOpen, moreMenuOpen]);

  async function exportBrief(kind: "md" | "png") {
    if (!brief || exporting) return;
    setExporting(kind);
    setExportMsg("");
    setExportError("");
    setExportPath("");
    try {
      const data = kind === "md" ? briefToMarkdown(brief) : await briefToPng(brief);
      const path = await saveExport(exportFileStem(brief), kind, data);
      setExportPath(path);
      setExportMsg(kind === "md" ? "已导出 Markdown：" : "已导出长图：");
    } catch (e) {
      setExportError(String(e));
    } finally {
      setExporting("");
    }
  }

  async function removeAnnotation(id: number) {
    try {
      await deleteAnnotation(id);
      onAnnotationsChanged();
    } catch (e) {
      setExportError(String(e));
    }
  }

  const pageTitle =
    selectionKind === "task" ? task?.name ?? brief?.taskName ?? "情报简报" : "今日总览";
  const savedTrace =
    !running && runProgress.length === 0 && brief?.runTrace && brief.runTrace.length > 0
      ? brief.runTrace
      : [];

  return (
    <section className="brief-view">
      {/* 极简 44px Notion 风格顶栏：左侧完整标题，右侧统一图标工具栏 */}
      <header className="ws-topbar">
        <div className="ws-topbar-left">
          <div className="ws-crumb">
            <span className="ws-crumb-current">{pageTitle}</span>
            {selectionKind === "task" && task?.status === "paused" ? (
              <span className="nb-tag muted">已暂停</span>
            ) : null}
          </div>
        </div>

        <div className="ws-topbar-right ws-icon-toolbar">
          {selectionKind === "task" && task ? (
            <>
              {running ? (
                <button
                  type="button"
                  className="nb-icon-btn danger nb-tip"
                  data-tip={stoppingRun ? "正在中止…" : "中止执行"}
                  aria-label={stoppingRun ? "正在中止" : "中止执行"}
                  onClick={onStopRun}
                  disabled={stoppingRun}
                >
                  <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
                    <rect x="6" y="6" width="12" height="12" rx="2" />
                  </svg>
                </button>
              ) : (
                <button
                  type="button"
                  className="nb-icon-btn nb-tip"
                  data-tip={anyRunning ? "另一个任务正在执行中" : "立即执行"}
                  aria-label={anyRunning ? "另一个任务正在执行中" : "立即执行"}
                  onClick={onRun}
                  disabled={anyRunning}
                >
                  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
                    <polygon points="6 4 20 12 6 20 6 4" />
                  </svg>
                </button>
              )}

              <button
                type="button"
                className="nb-icon-btn nb-tip"
                data-tip="编辑任务"
                aria-label="编辑任务"
                onClick={onEdit}
              >
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round">
                  <path d="M12 20h9" />
                  <path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z" />
                </svg>
              </button>
            </>
          ) : null}

          {selectionKind === "task" && task && brief ? (
            <span className="ws-toolbar-sep" aria-hidden="true" />
          ) : null}

          {brief ? (
            <>
              <button
                type="button"
                className="nb-icon-btn nb-tip"
                data-tip="加入对话"
                aria-label="加入对话"
                onClick={onAddBriefContext}
              >
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round">
                  <path d="M20 15a3 3 0 0 1-3 3H9l-5 3v-5a3 3 0 0 1-1-2V6a3 3 0 0 1 3-3h11a3 3 0 0 1 3 3Z" />
                  <path d="M12 8v5M9.5 10.5h5" />
                </svg>
              </button>

              <div className="nb-menu-anchor" ref={exportMenuRef}>
                <button
                  type="button"
                  className={`nb-icon-btn nb-tip${exportMenuOpen ? " active" : ""}`}
                  data-tip={exporting ? "导出中…" : "导出"}
                  aria-label="导出"
                  disabled={!!exporting}
                  onClick={() => {
                    setMoreMenuOpen(false);
                    setExportMenuOpen((v) => !v);
                  }}
                >
                  <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round">
                    <path d="M12 3v12m0 0-4-4m4 4 4-4" />
                    <path d="M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2" />
                  </svg>
                </button>
                {exportMenuOpen ? (
                  <div className="nb-menu">
                    <button
                      type="button"
                      className="nb-menu-item"
                      onClick={() => {
                        setExportMenuOpen(false);
                        void exportBrief("md");
                      }}
                    >
                      导出 Markdown
                    </button>
                    <button
                      type="button"
                      className="nb-menu-item"
                      onClick={() => {
                        setExportMenuOpen(false);
                        void exportBrief("png");
                      }}
                    >
                      导出长图
                    </button>
                  </div>
                ) : null}
              </div>
            </>
          ) : null}

          {selectionKind === "task" && task ? (
            <div className="nb-menu-anchor" ref={moreMenuRef}>
              <button
                type="button"
                className={`nb-icon-btn nb-tip${moreMenuOpen ? " active" : ""}`}
                data-tip="更多"
                aria-label="更多操作"
                onClick={() => {
                  setExportMenuOpen(false);
                  setMoreMenuOpen((v) => !v);
                }}
              >
                <svg viewBox="0 0 16 16" fill="currentColor" width="14" height="14">
                  <circle cx="3.5" cy="8" r="1.2" />
                  <circle cx="8" cy="8" r="1.2" />
                  <circle cx="12.5" cy="8" r="1.2" />
                </svg>
              </button>
              {moreMenuOpen ? (
                <div className="nb-menu">
                  <button
                    type="button"
                    className="nb-menu-item"
                    onClick={() => {
                      setMoreMenuOpen(false);
                      onToggleStatus();
                    }}
                  >
                    {task.status === "paused" ? "恢复任务" : "暂停任务"}
                  </button>
                  <button
                    type="button"
                    className="nb-menu-item danger"
                    onClick={() => {
                      setMoreMenuOpen(false);
                      onDelete();
                    }}
                  >
                    删除任务
                  </button>
                </div>
              ) : null}
            </div>
          ) : null}
        </div>
      </header>

      {/* 居中限宽文档正文 */}
      <div className="brief-doc">
        {pendingBanner ? (
          <div className="taste-banner" role="status" aria-live="polite">
            <span className="taste-banner-icon" aria-hidden="true">
              <svg
                width="15"
                height="15"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.7"
                strokeLinecap="round"
                strokeLinejoin="round"
              >
                <path d="M12 3l1.8 5.2L19 10l-5.2 1.8L12 17l-1.8-5.2L5 10l5.2-1.8L12 3z" />
              </svg>
            </span>
            <div className="taste-banner-body">
              <div className="taste-banner-head">
                <span className="taste-banner-label">
                  {pendingBanner.taskId
                    ? `任务级品味建议 · ${pendingBanner.taskName ?? "当前任务"}`
                    : "全局品味建议"}
                </span>
                <span className={`taste-pill ${pendingBanner.delta >= 0 ? "prefer" : "avoid"}`}>
                  {pendingBanner.kind === "rule"
                    ? pendingBanner.delta >= 0
                      ? "偏好规则"
                      : "排除规则"
                    : pendingBanner.delta >= 0
                      ? "优先多推"
                      : "尽量少推"}
                </span>
              </div>
              <div className="taste-banner-rule">{pendingBanner.ruleText}</div>
            </div>
            <div className="taste-banner-actions">
              <button
                className="taste-action primary"
                onClick={() => onEnableBanner(pendingBanner)}
              >
                启用
              </button>
              <button className="taste-action" onClick={() => onDismissBanner(pendingBanner)}>
                暂不
              </button>
              <button className="taste-action" onClick={() => onEditBanner(pendingBanner)}>
                编辑
              </button>
              <button
                className="taste-close"
                title="关闭"
                onClick={() => onDismissBanner(pendingBanner)}
              >
                ×
              </button>
            </div>
          </div>
        ) : null}

        <RunProgressPanel
          steps={runProgress}
          running={running}
          onStop={running ? onStopRun : undefined}
          stopping={stoppingRun}
        />

        {selectionKind === "today" && deadlines.length > 0 ? (
          <div className="wl-deadline-banner">
            <div className="wl-deadline-head">
              临近截止节点
              <span className="wl-deadline-count">{deadlines.length} 项</span>
            </div>
            <div className="wl-deadline-list">
              {deadlines.slice(0, 5).map((d) => {
                const left = d.exactDeadline ? daysLeft(d.exactDeadline) : null;
                const urgent = left !== null && left <= 3;
                return (
                  <button
                    key={d.id}
                    className={`wl-deadline-chip ${urgent ? "urgent" : ""}`}
                    onClick={() => onOpenWatchlist(d.watchlistId)}
                    title={`打开「${d.name}」所在清单`}
                  >
                    <span className="wl-deadline-name">{d.name}</span>
                    <span className="wl-deadline-days">
                      {left === null ? "时间待定" : left <= 0 ? "今天截止" : `还剩 ${left} 天`}
                    </span>
                  </button>
                );
              })}
            </div>
          </div>
        ) : null}

        {error ? <p className="err">{error}</p> : null}
        {message ? <p className="status">{message}</p> : null}

        {!brief ? (
          <div className="brief-empty-wrap">
            <header className="brief-doc-head">
              <h1>{task?.name ?? "情报简报"}</h1>
              <p className="brief-doc-meta">
                {selectionKind === "task" ? "该任务还没有生成简报" : "今天还没有生成简报"}
              </p>
            </header>
            <p className="empty">还没有简报，点击右上角运行图标即可立即生成。</p>

            {selectionKind === "today" && history.length > 0 ? (
              <div className="history-hints">
                <p className="hint">最近生成的简报</p>
                <div className="history-hint-list">
                  {history.slice(0, 5).map((entry) => (
                    <button
                      type="button"
                      className="history-hint-row"
                      key={entry.id}
                      onClick={() => onSelectHistory(entry.id)}
                    >
                      <span className="history-hint-name">{entry.taskName}</span>
                      <span className="history-hint-time">{entry.createdAt.slice(0, 16)}</span>
                    </button>
                  ))}
                </div>
              </div>
            ) : null}
          </div>
        ) : (
          <>
            <header className="brief-doc-head">
              <h1>{brief.taskName}</h1>
              <div className="brief-doc-meta">
                {selectionKind === "task" && history.length > 1 ? (
                  <select
                    className="brief-edition-select"
                    value={brief.id}
                    onChange={(e) => onSelectHistory(Number(e.currentTarget.value))}
                    title="切换历史期数"
                  >
                    {history.map((entry) => (
                      <option value={entry.id} key={entry.id}>
                        {entry.createdAt.slice(0, 16)} · {entry.itemCount} 条
                      </option>
                    ))}
                  </select>
                ) : (
                  <span>{brief.createdAt}</span>
                )}
                {brief.degraded ? (
                  <>
                    <span className="meta-dot">·</span>
                    <span>原始列表</span>
                  </>
                ) : null}
                {savedTrace.length > 0 ? (
                  <>
                    <span className="meta-dot">·</span>
                    <button
                      type="button"
                      className={`brief-trace-toggle${showSavedTrace ? " open" : ""}`}
                      onClick={() => setShowSavedTrace((v) => !v)}
                      aria-expanded={showSavedTrace}
                    >
                      执行轨迹（{savedTrace.length} 步）{showSavedTrace ? "▴" : "▾"}
                    </button>
                  </>
                ) : null}
              </div>
            </header>

            {showSavedTrace && savedTrace.length > 0 ? (
              <RunProgressPanel steps={savedTrace} running={false} historical />
            ) : null}

            {exportMsg ? (
              <p className="status">
                {exportMsg}
                <span className="path">{exportPath}</span>
                <button className="link" onClick={() => void revealFile(exportPath)}>
                  打开所在文件夹
                </button>
              </p>
            ) : null}
            {exportError ? <p className="err">{exportError}</p> : null}

            <BriefArticle
              brief={brief}
              annotations={annotations}
              feedbackMap={feedbackMap}
              onFeedback={onFeedback}
              onComment={onComment}
              onDive={onDive}
              onAddContext={onAddContext}
              onSaveAnnotation={onSaveAnnotation}
              onShowAnnotations={setAnnotatedItem}
            />

            {brief.id > 0 ? (
              <FilteredDrawer
                items={filtered}
                restoringId={restoringId}
                onRestore={onRestoreFiltered}
              />
            ) : null}
          </>
        )}
      </div>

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
                          {mark.quote ? ` · “${mark.quote.slice(0, 40)}…”` : ""}
                        </div>
                      </div>
                      <button className="ghost" onClick={() => void removeAnnotation(mark.id)}>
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
    </section>
  );
}
