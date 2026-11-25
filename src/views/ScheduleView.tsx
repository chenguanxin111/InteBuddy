import { useEffect, useMemo, useRef, useState } from "react";
import {
  getSchedulerSettings,
  listRecentRuns,
  scheduleTaskTestRun,
} from "../api/tauri";
import type { RunLogRow, SchedulerSettings, TaskRow, Watchlist } from "../types";
import { SOURCE_LABEL, taskFreqText } from "../types";

type Props = {
  tasks: TaskRow[];
  watchlists: Watchlist[];
  running: boolean;
  onRunTask: (taskId: number) => void;
  onToggleTaskStatus: (taskId: number) => Promise<string | null>;
  onToggleWatchlistStatus: (watchlistId: number) => Promise<string | null>;
  onOpenWatchlist: (watchlistId: number) => void;
  onOpenBrief: (briefId: number) => void;
  onGoSettings: () => void;
  onRefresh: () => void;
};

type LogFilter = "all" | "scheduled" | "manual" | "failed";

const RUN_STATUS_LABEL: Record<string, string> = {
  success: "成功",
  partial: "部分成功",
  failed: "失败",
  running: "运行中",
};

function formatHour(hour: number): string {
  return `${String(hour).padStart(2, "0")}:00`;
}

function isQuietNow(settings: SchedulerSettings | null): boolean {
  if (!settings || !settings.quietEnabled) return false;
  const hour = new Date().getHours();
  const { quietStart, quietEnd } = settings;
  if (quietStart === quietEnd) return false;
  if (quietStart < quietEnd) return hour >= quietStart && hour < quietEnd;
  return hour >= quietStart || hour < quietEnd;
}

function statusClass(status: string): string {
  if (status === "success") return "success";
  if (status === "partial") return "partial";
  if (status === "failed") return "failed";
  return "running";
}

function runSignature(rows: RunLogRow[]): string {
  return rows
    .map((run) => `${run.id}:${run.status}:${run.finishedAt ?? ""}`)
    .join("|");
}

export default function ScheduleView({
  tasks,
  watchlists,
  running,
  onRunTask,
  onToggleTaskStatus,
  onToggleWatchlistStatus,
  onOpenWatchlist,
  onOpenBrief,
  onGoSettings,
  onRefresh,
}: Props) {
  const [runs, setRuns] = useState<RunLogRow[]>([]);
  const [scheduler, setScheduler] = useState<SchedulerSettings | null>(null);
  const [filter, setFilter] = useState<LogFilter>("all");
  const [loading, setLoading] = useState(false);
  const [testingId, setTestingId] = useState<number | null>(null);
  const [error, setError] = useState("");
  const [toast, setToast] = useState("");

  const onRefreshRef = useRef(onRefresh);
  onRefreshRef.current = onRefresh;
  const runsSigRef = useRef<string | null>(null);

  useEffect(() => {
    if (!toast) return;
    const ms = toast.length > 35 ? 5000 : 2600;
    const timer = window.setTimeout(() => setToast(""), ms);
    return () => window.clearTimeout(timer);
  }, [toast]);

  async function loadRuns(syncTasksIfChanged = false) {
    try {
      const latest = await listRecentRuns(30);
      const nextSig = runSignature(latest);
      const changed = runsSigRef.current !== null && nextSig !== runsSigRef.current;
      runsSigRef.current = nextSig;
      setRuns(latest);
      if (
        syncTasksIfChanged &&
        (changed || latest.some((run) => run.status === "running"))
      ) {
        onRefreshRef.current();
      }
    } catch (e) {
      setError(String(e));
    }
  }

  async function loadAll() {
    setLoading(true);
    setError("");
    try {
      const [logRows, settings] = await Promise.all([
        listRecentRuns(30),
        getSchedulerSettings(),
      ]);
      runsSigRef.current = runSignature(logRows);
      setRuns(logRows);
      setScheduler(settings);
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    void loadAll();
  }, []);

  useEffect(() => {
    const timer = window.setInterval(() => void loadRuns(true), 20_000);
    return () => window.clearInterval(timer);
  }, []);

  const quiet = isQuietNow(scheduler);
  const quietLabel = useMemo(() => {
    if (!scheduler) return null;
    if (!scheduler.quietEnabled) return "静默时段已关闭";
    const range = `${formatHour(scheduler.quietStart)}–${formatHour(scheduler.quietEnd)}`;
    return quiet ? `静默中 ${range}` : `静默 ${range} · 可通知`;
  }, [scheduler, quiet]);

  async function testInTwoMinutes(task: TaskRow) {
    setTestingId(task.id);
    setError("");
    try {
      const next = await scheduleTaskTestRun(task.id, 120);
      if (quiet) {
        setToast(
          `已安排 ${next.slice(11, 16)} 自动执行。当前处于静默时段，将静默生成简报；如需通知请前往设置关闭静默`
        );
      } else {
        setToast(`已安排 ${next.slice(11, 16)} 自动执行，完成后将推送系统通知`);
      }
      onRefresh();
      await loadRuns();
    } catch (e) {
      setError(String(e));
    } finally {
      setTestingId(null);
    }
  }

  async function handleToggleTask(taskId: number) {
    setError("");
    const err = await onToggleTaskStatus(taskId);
    if (err) setError(err);
  }

  async function handleToggleWatchlist(watchlistId: number) {
    setError("");
    const err = await onToggleWatchlistStatus(watchlistId);
    if (err) setError(err);
  }

  const lastRunByTask = useMemo(() => {
    const map = new Map<number, RunLogRow>();
    for (const run of runs) {
      if (run.taskId != null && !map.has(run.taskId)) map.set(run.taskId, run);
    }
    return map;
  }, [runs]);

  const filteredRuns = useMemo(() => {
    if (filter === "all") return runs;
    if (filter === "failed") return runs.filter((run) => run.status === "failed");
    return runs.filter((run) => run.trigger === filter);
  }, [runs, filter]);

  const filterCounts = useMemo(
    () => ({
      all: runs.length,
      scheduled: runs.filter((run) => run.trigger === "scheduled").length,
      manual: runs.filter((run) => run.trigger === "manual").length,
      failed: runs.filter((run) => run.status === "failed").length,
    }),
    [runs]
  );

  return (
    <section className="page-view sched-view">
      <header className="ws-topbar">
        <div className="ws-topbar-left">
          <div className="ws-crumb">
            <span className="ws-crumb-current">调度与日志</span>
          </div>
        </div>
        <div className="ws-topbar-right">
          {quietLabel ? (
            <button
              type="button"
              className={`sched-quiet-chip${quiet ? " on" : ""}`}
              onClick={onGoSettings}
              title="点击前往设置调整静默时段"
            >
              <i className="sched-quiet-dot" aria-hidden="true" />
              {quietLabel}
            </button>
          ) : null}
          <button
            type="button"
            className="nb-btn nb-btn-ghost"
            disabled={loading}
            onClick={() => {
              onRefresh();
              void loadAll();
            }}
          >
            {loading ? "刷新中…" : "刷新"}
          </button>
        </div>
      </header>

      <div className="page-doc">
        <header className="doc-head">
          <h1>调度与日志</h1>
          <p className="doc-sub">管理定时计划并查看近期运行记录。</p>
        </header>

        {quiet ? (
          <div className="sched-quiet-notice">
            <span>当前处于静默时段，任务照常执行，但暂不推送系统通知。</span>
            <button type="button" className="mem-inline-link strong" onClick={onGoSettings}>
              调整设置
            </button>
          </div>
        ) : null}

        {error ? <p className="err">{error}</p> : null}

        {/* ---------- 日报任务 ---------- */}
        <section className="doc-section">
          <div className="doc-section-head">
            <h2>日报任务</h2>
          </div>

          {tasks.length === 0 ? (
            <p className="hint doc-empty">还没有日报任务。</p>
          ) : (
            <div className="flat-table">
              {tasks.map((task) => {
                const last = lastRunByTask.get(task.id);
                const active = task.status === "active";
                return (
                  <div className="sched-flat-row" key={task.id}>
                    <div className="sched-flat-main">
                      <div className="sched-flat-title">
                        <span className={`ns-dot${active ? " on" : ""}`} aria-hidden="true" />
                        <span className="sched-flat-name">{task.name}</span>
                        {!active ? <span className="nb-tag muted">已暂停</span> : null}
                      </div>
                      <div className="sched-flat-meta">
                        <span>{taskFreqText(task)}</span>
                        <span className="meta-dot">·</span>
                        <span className="sched-last-run">
                          上次 {last ? last.startedAt.slice(5, 16) : "—"}
                          {last ? (
                            <span className={`nb-tag status-${statusClass(last.status)}`}>
                              {RUN_STATUS_LABEL[last.status] ?? last.status}
                            </span>
                          ) : null}
                        </span>
                        <span className="meta-dot">·</span>
                        <span>下次 {task.nextRunAt ? task.nextRunAt.slice(5, 16) : "—"}</span>
                      </div>
                    </div>

                    <div className="sched-flat-actions">
                      <button
                        type="button"
                        className="nb-btn nb-btn-ghost"
                        disabled={running}
                        onClick={() => onRunTask(task.id)}
                      >
                        {running ? "执行中…" : "立即执行"}
                      </button>
                      <button
                        type="button"
                        className="nb-btn nb-btn-outline"
                        disabled={testingId === task.id}
                        onClick={() => void testInTwoMinutes(task)}
                      >
                        {testingId === task.id ? "安排中…" : "2 分钟后测试"}
                      </button>
                      <button
                        type="button"
                        className="nb-btn nb-btn-ghost"
                        onClick={() => void handleToggleTask(task.id)}
                      >
                        {active ? "暂停" : "恢复"}
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </section>

        {/* ---------- 追踪清单 ---------- */}
        <section className="doc-section">
          <div className="doc-section-head">
            <h2>追踪清单</h2>
          </div>

          {watchlists.length === 0 ? (
            <p className="hint doc-empty">还没有追踪清单。</p>
          ) : (
            <div className="flat-table">
              {watchlists.map((wl) => {
                const active = wl.status === "active";
                return (
                  <div className="sched-flat-row" key={wl.id}>
                    <div className="sched-flat-main">
                      <div className="sched-flat-title">
                        <span className={`ns-dot${active ? " on" : ""}`} aria-hidden="true" />
                        <span className="sched-flat-name">{wl.name}</span>
                        {!active ? <span className="nb-tag muted">已暂停</span> : null}
                      </div>
                      <div className="sched-flat-meta">
                        <span>P0 {wl.p0Count}</span>
                        <span className="meta-dot">·</span>
                        <span>共 {wl.itemCount} 项</span>
                      </div>
                    </div>

                    <div className="sched-flat-actions">
                      <button
                        type="button"
                        className="nb-btn nb-btn-ghost"
                        onClick={() => onOpenWatchlist(wl.id)}
                      >
                        打开
                      </button>
                      <button
                        type="button"
                        className="nb-btn nb-btn-ghost"
                        onClick={() => void handleToggleWatchlist(wl.id)}
                      >
                        {active ? "暂停" : "恢复"}
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </section>

        {/* ---------- 运行记录 ---------- */}
        <section className="doc-section">
          <div className="doc-section-head">
            <h2>运行记录</h2>
          </div>

          <div className="wl-toolbar sched-log-toolbar">
            <div className="wl-tabs" role="tablist" aria-label="按触发类型筛选日志">
              {(
                [
                  ["all", "全部"],
                  ["scheduled", "定时"],
                  ["manual", "手动"],
                  ["failed", "失败"],
                ] as [LogFilter, string][]
              ).map(([key, label]) => (
                <button
                  key={key}
                  type="button"
                  role="tab"
                  aria-selected={filter === key}
                  className={`wl-tab-btn${filter === key ? " active" : ""}`}
                  onClick={() => setFilter(key)}
                >
                  {label} <span className="wl-tab-num">{filterCounts[key]}</span>
                </button>
              ))}
            </div>
          </div>

          {loading && runs.length === 0 ? <p className="hint doc-empty">读取中…</p> : null}
          {!loading && filteredRuns.length === 0 ? (
            <p className="hint doc-empty">暂无运行记录。</p>
          ) : null}

          <div className="flat-table">
            {filteredRuns.map((run) => (
              <div className="sched-log-row" key={run.id}>
                <div className="sched-log-top">
                  <span className="sched-log-time">{run.startedAt.slice(5, 16)}</span>
                  <span className="sched-log-task">{run.taskName}</span>
                  <span className="nb-tag muted">
                    {run.trigger === "scheduled" ? "定时" : "手动"}
                  </span>
                  <span className={`nb-tag status-${statusClass(run.status)}`}>
                    {RUN_STATUS_LABEL[run.status] ?? run.status}
                  </span>
                  {run.briefId != null ? (
                    <button
                      type="button"
                      className="mem-inline-link sched-log-open"
                      onClick={() => onOpenBrief(run.briefId!)}
                    >
                      查看简报
                    </button>
                  ) : null}
                </div>

                <div className="sched-log-sub">
                  <span>抓取 {run.fetchedCount}</span>
                  <span>入选 {run.includedCount}</span>
                  <span>过滤 {run.filteredCount}</span>
                  <span>耗时 {run.durationSecs != null ? `${run.durationSecs}s` : "—"}</span>
                  {run.missingSources.length > 0 ? (
                    <span className="sched-log-missing">
                      未覆盖：
                      {run.missingSources
                        .map((source) => SOURCE_LABEL[source] ?? source)
                        .join("、")}
                    </span>
                  ) : null}
                </div>

                {run.error ? <div className="sched-log-err">{run.error}</div> : null}
              </div>
            ))}
          </div>
        </section>
      </div>

      {toast ? <div className="app-toast">{toast}</div> : null}
    </section>
  );
}
