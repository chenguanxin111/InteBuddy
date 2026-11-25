import { useState } from "react";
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
import { ACTION_LABEL, SOURCE_LABEL } from "../types";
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
  runProgress: RunProgressEvent[];
  deadlines: WatchlistItem[];
  error: string;
  message: string;
  onRun: () => void;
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
  runProgress,
  deadlines,
  error,
  message,
  onRun,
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

  return (
    <section className="brief-view">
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
                {pendingBanner.delta >= 0 ? "优先多推" : "尽量少推"}
              </span>
            </div>
            <div className="taste-banner-rule">{pendingBanner.ruleText}</div>
          </div>
          <div className="taste-banner-actions">
            <button className="taste-action primary" onClick={() => onEnableBanner(pendingBanner)}>
              启用
            </button>
            <button className="taste-action" onClick={() => onDismissBanner(pendingBanner)}>
              暂不
            </button>
            <button className="taste-action" onClick={() => onEditBanner(pendingBanner)}>
              去记忆页编辑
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
      <RunProgressPanel steps={runProgress} running={running} />
      {selectionKind === "today" && deadlines.length > 0 ? (
        <div className="wl-deadline-banner">
          <div className="wl-deadline-head">
            临近报名截止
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
        <>
          <div className="brief-head">
            <div>
              <h2>{task?.name ?? "情报简报"}</h2>
              <p className="count">
                {selectionKind === "task" ? "该任务还没有生成简报" : "今天还没有生成简报"}
              </p>
            </div>
            <div className="row">
              {selectionKind === "task" && task ? (
                <>
                  <button className="chip-btn" onClick={onRun} disabled={running}>
                    {running ? "执行中…" : "立即执行"}
                  </button>
                  <button className="chip-btn" onClick={onEdit}>
                    编辑任务
                  </button>
                  <button className="chip-btn" onClick={onToggleStatus}>
                    {task.status === "paused" ? "恢复" : "暂停"}
                  </button>
                  <button className="chip-btn" onClick={onDelete}>
                    删除
                  </button>
                </>
              ) : null}
            </div>
          </div>
          <p className="empty">
            还没有简报。点「立即执行」抓取一次，或等待定时任务触发。
          </p>

          {selectionKind === "today" && history.length > 0 ? (
            <div className="history-hints">
              <p className="hint">今天还没有新简报，可以看看最近的：</p>
              <div className="row">
                {history.slice(0, 5).map((entry) => (
                  <button
                    className="chip-btn"
                    key={entry.id}
                    onClick={() => onSelectHistory(entry.id)}
                  >
                    {entry.createdAt.slice(0, 16)} · {entry.taskName}
                  </button>
                ))}
              </div>
            </div>
          ) : null}
        </>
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
              {selectionKind === "task" && history.length > 0 ? (
                <select
                  className="history-select"
                  value={brief.id}
                  onChange={(e) => onSelectHistory(Number(e.currentTarget.value))}
                >
                  {history.map((entry) => (
                    <option value={entry.id} key={entry.id}>
                      {entry.createdAt.slice(0, 16)} · {entry.itemCount} 条
                    </option>
                  ))}
                </select>
              ) : null}

              {selectionKind === "task" && task ? (
                <>
                  <button className="chip-btn" onClick={onRun} disabled={running}>
                    {running ? "执行中…" : "立即执行"}
                  </button>
                  <button className="chip-btn" onClick={onEdit}>
                    编辑任务
                  </button>
                  <button className="chip-btn" onClick={onToggleStatus}>
                    {task.status === "paused" ? "恢复" : "暂停"}
                  </button>
                  <button className="chip-btn" onClick={onDelete}>
                    删除
                  </button>
                </>
              ) : null}

              <button className="chip-btn" onClick={onAddBriefContext}>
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

          <p className="select-hint">选中简报里的句子即可批注：赞、踩、短评或加入对话。</p>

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

          {brief.missingSources.length > 0 ? (
            <p className="warn">
              本期未覆盖：
              {brief.missingSources.map((source) => SOURCE_LABEL[source] ?? source).join("、")}
            </p>
          ) : null}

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
