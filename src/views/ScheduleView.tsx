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

  // 运行中的任务状态会变化，轻量轮询保持日志与下次执行时间新鲜
  useEffect(() => {
    const timer = window.setInterval(() => void loadRuns(true), 20_000);
    return () => window.clearInterval(timer);
  }, []);

  const quiet = isQuietNow(scheduler);
  const quietLabel = useMemo(() => {
    if (!scheduler) return null;
    if (!scheduler.quietEnabled) return "静默时段已关闭";
    const range = `${formatHour(scheduler.quietStart)} 到 ${formatHour(scheduler.quietEnd)}`;
    return quiet ? `当前处于静默时段（${range}）` : `静默时段 ${range} 当前可通知`;
  }, [scheduler, quiet]);

  async function testInTwoMinutes(task: TaskRow) {
    setTestingId(task.id);
    setError("");
    try {
      const next = await scheduleTaskTestRun(task.id, 120);
      if (quiet) {
        setToast(
          `已安排 ${next} 自动执行（约 2 分钟后），当前处于静默时段将静默生成简报不弹通知，如需验收系统通知请先去设置关闭静默时段`
        );
      } else {
        setToast(`已安排 ${next} 自动执行（约 2 分钟后），届时会推送系统通知`);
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
    // runs 已按时间倒序，第一条即最近一次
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
    <section className="page-view sched-page">
      <header className="page-head sched-head">
        <div>
          <h2>调度与运行日志</h2>
          <p className="count">
            后台每 30 秒检查日报任务，每 15 分钟检查时刻表清单；这里可以手动验收定时执行。
          </p>
        </div>
        <div className="sched-head-side">
          {quietLabel ? (
            <span className={`sched-quiet-tag${quiet ? " on" : ""}`}>
              {quietLabel}
            </span>
          ) : null}
          <button
            type="button"
            className="sched-btn sched-refresh"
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

      {quiet ? (
        <div className="sched-quiet-bar">
          <span>当前处于静默时段：定时执行仍会运行，但不会弹出系统通知。</span>
          <button type="button" className="sched-link" onClick={onGoSettings}>
            去设置调整
          </button>
        </div>
      ) : null}

      {error ? <p className="err">{error}</p> : null}

      {/* ---------- 调度总览 ---------- */}
      <div className="sched-section">
        <div className="sched-section-head">
          <h3>日报监控任务</h3>
          <span className="sched-section-tip">到点自动抓取、生成简报并推送通知</span>
        </div>
        {tasks.length === 0 ? (
          <p className="hint">还没有日报任务。</p>
        ) : (
          tasks.map((task) => {
            const last = lastRunByTask.get(task.id);
            return (
              <div className="sched-row" key={task.id}>
                <div className="sched-row-main">
                  <div className="sched-row-title">
                    <span className="sched-name">{task.name}</span>
                    <span className={`sched-tag ${task.status === "active" ? "on" : "off"}`}>
                      {task.status === "active" ? "启用中" : "已暂停"}
                    </span>
                  </div>
                  <div className="sched-row-meta">
                    <span>{taskFreqText(task)}</span>
                    <span className="sched-last-run">
                      上次执行 {last ? last.startedAt.slice(0, 16) : "—"}
                      {last ? (
                        <span className={`sched-tag status inline ${statusClass(last.status)}`}>
                          {RUN_STATUS_LABEL[last.status] ?? last.status}
                        </span>
                      ) : null}
                    </span>
                    <span>下次预计 {task.nextRunAt ? task.nextRunAt.slice(0, 16) : "—"}</span>
                  </div>
                </div>
                <div className="sched-actions">
                  <button
                    className="sched-btn"
                    disabled={running}
                    onClick={() => onRunTask(task.id)}
                  >
                    {running ? "执行中…" : "立即执行"}
                  </button>
                  <button
                    className="sched-btn primary"
                    disabled={testingId === task.id}
                    onClick={() => void testInTwoMinutes(task)}
                  >
                    {testingId === task.id ? "安排中…" : "2 分钟后测试"}
                  </button>
                  <button
                    className="sched-btn"
                    onClick={() => void handleToggleTask(task.id)}
                  >
                    {task.status === "active" ? "暂停" : "恢复"}
                  </button>
                </div>
              </div>
            );
          })
        )}
      </div>

      <div className="sched-section">
        <div className="sched-section-head">
          <h3>时刻表追踪清单</h3>
          <span className="sched-section-tip">按截止时间提醒 P0 事项</span>
        </div>
        {watchlists.length === 0 ? (
          <p className="hint">还没有追踪清单。</p>
        ) : (
          watchlists.map((wl) => (
            <div className="sched-row" key={wl.id}>
              <div className="sched-row-main">
                <div className="sched-row-title">
                  <span className="sched-name">{wl.name}</span>
                  <span className={`sched-tag ${wl.status === "active" ? "on" : "off"}`}>
                    {wl.status === "active" ? "启用中" : "已暂停"}
                  </span>
                </div>
                <div className="sched-row-meta">
                  <span>P0 {wl.p0Count}</span>
                  <span>共 {wl.itemCount} 项</span>
                </div>
              </div>
              <div className="sched-actions">
                <button className="sched-btn" onClick={() => onOpenWatchlist(wl.id)}>
                  进入清单
                </button>
                <button
                  className="sched-btn"
                  onClick={() => void handleToggleWatchlist(wl.id)}
                >
                  {wl.status === "active" ? "暂停" : "恢复"}
                </button>
              </div>
            </div>
          ))
        )}
      </div>

      {/* ---------- 最近执行日志 ---------- */}
      <div className="sched-section">
        <div className="sched-section-head">
          <h3>最近执行日志</h3>
          <span className="sched-section-tip">最近 30 条</span>
        </div>

        <div className="sched-filters">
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
              className={`filter-pill${filter === key ? " on" : ""}`}
              onClick={() => setFilter(key)}
            >
              {label}
              <span className="pill-count">{filterCounts[key]}</span>
            </button>
          ))}
        </div>

        {loading && runs.length === 0 ? <p className="hint">读取中…</p> : null}
        {!loading && filteredRuns.length === 0 ? (
          <p className="hint">这个筛选下还没有执行记录。</p>
        ) : null}

        <div className="sched-logs">
          {filteredRuns.map((run) => (
            <div className="sched-log" key={run.id}>
              <div className="sched-log-head">
                <span className="sched-log-time">{run.startedAt.slice(5, 16)}</span>
                <span className="sched-log-task">{run.taskName}</span>
                <span className="sched-tag trigger">
                  {run.trigger === "scheduled" ? "定时" : "手动"}
                </span>
                <span className={`sched-tag status ${statusClass(run.status)}`}>
                  {RUN_STATUS_LABEL[run.status] ?? run.status}
                </span>
                {run.briefId != null ? (
                  <button className="sched-link" onClick={() => onOpenBrief(run.briefId!)}>
                    查看简报
                  </button>
                ) : null}
              </div>
              <div className="sched-log-meta">
                <span>抓取 {run.fetchedCount}</span>
                <span>入选 {run.includedCount}</span>
                <span>过滤 {run.filteredCount}</span>
                <span>
                  耗时 {run.durationSecs != null ? `${run.durationSecs}s` : "—"}
                </span>
              </div>
              {run.error ? (
                <div className="sched-log-line danger">错误：{run.error}</div>
              ) : null}
              {run.missingSources.length > 0 ? (
                <div className="sched-log-line">
                  缺失信源：
                  {run.missingSources
                    .map((source) => SOURCE_LABEL[source] ?? source)
                    .join("、")}
                </div>
              ) : null}
            </div>
          ))}
        </div>
      </div>

      {toast ? <div className="app-toast">{toast}</div> : null}
    </section>
  );
}
