import { useEffect, useState } from "react";
import type { RunProgressEvent, RunStep, RunStepStatus } from "../types";
import { SOURCE_LABEL } from "../types";

type Props = {
  steps: RunProgressEvent[];
  running: boolean;
  /** 历史简报回放模式：采用更轻量的外观，默认全部步骤收起明细 */
  historical?: boolean;
  /** 运行中支持手动中止 */
  onStop?: () => void;
  stopping?: boolean;
};

const STEP_LABELS: Record<RunStep, string> = {
  quota: "配额守门",
  plan: "策略规划",
  search: "首轮并发检索",
  dedupe: "去重聚类初筛",
  rerank: "语义审校诊断",
  reflect: "缺口反思补搜",
  rerank_final: "补搜定稿审校",
  fetch: "重点原文精读",
  brief: "深度简报综编",
  done: "执行完成",
};

const STEP_WEIGHT: Record<RunStep, number> = {
  quota: 6,
  plan: 15,
  search: 32,
  dedupe: 44,
  rerank: 62,
  reflect: 72,
  rerank_final: 80,
  fetch: 88,
  brief: 95,
  done: 100,
};

function formatDuration(ms?: number): string {
  if (ms === undefined || ms === null || Number.isNaN(ms)) return "";
  if (ms < 1000) return `${ms}ms`;
  const secs = ms / 1000;
  if (secs < 60) return `${secs.toFixed(1)}s`;
  const mins = Math.floor(secs / 60);
  const rem = Math.round(secs % 60);
  return `${mins}m ${rem}s`;
}

function formatTag(tag: string): string {
  return SOURCE_LABEL[tag] ?? tag;
}

function StatusIcon({ status }: { status: RunStepStatus }) {
  if (status === "running") {
    return (
      <svg className="rp-icon rp-spin" viewBox="0 0 16 16" aria-hidden="true">
        <circle
          cx="8"
          cy="8"
          r="6"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeDasharray="28 10"
          strokeLinecap="round"
        />
      </svg>
    );
  }
  if (status === "done") {
    return (
      <svg className="rp-icon" viewBox="0 0 16 16" aria-hidden="true">
        <circle cx="8" cy="8" r="7" fill="currentColor" />
        <path
          d="M4.5 8.2l2.2 2.2 4.8-4.9"
          fill="none"
          stroke="#fff"
          strokeWidth="1.8"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
      </svg>
    );
  }
  return (
    <svg className="rp-icon" viewBox="0 0 16 16" aria-hidden="true">
      <path d="M8 1.5l6.5 12H1.5L8 1.5z" fill="currentColor" />
      <path d="M8 6v4" stroke="#fff" strokeWidth="1.6" strokeLinecap="round" />
      <circle cx="8" cy="12" r="0.9" fill="#fff" />
    </svg>
  );
}

export default function RunProgressPanel({
  steps,
  running,
  historical = false,
  onStop,
  stopping = false,
}: Props) {
  const [collapsed, setCollapsed] = useState(false);
  // 记录用户手动点击过展开/收起的步骤，覆盖运行态的默认自动展开
  const [manualOpen, setManualOpen] = useState<Record<string, boolean>>({});

  // 新一轮执行或切换历史轨迹时重置折叠状态
  useEffect(() => {
    if (steps.length === 0) {
      setCollapsed(false);
      setManualOpen({});
    }
  }, [steps.length]);

  if (steps.length === 0) return null;

  const hasDone = steps.some((item) => item.step === "done");
  const latest = steps[steps.length - 1];
  const maxWeight = Math.max(
    ...steps.map((item) => STEP_WEIGHT[item.step] ?? 50),
    10
  );
  const percent =
    !running && hasDone
      ? 100
      : running && latest.status === "running"
        ? Math.max(8, maxWeight - 6)
        : maxWeight;

  const totalElapsed =
    latest.elapsedSecs !== undefined && latest.elapsedSecs !== null
      ? `${latest.elapsedSecs.toFixed(1)}s`
      : "";

  const headerTitle = historical
    ? "本期执行轨迹"
    : running
      ? "Agent 正在执行"
      : "本次执行轨迹";

  function toggleStep(stepKey: string, currentlyOpen: boolean) {
    setManualOpen((prev) => ({ ...prev, [stepKey]: !currentlyOpen }));
  }

  return (
    <div
      className={`run-progress ${running ? "is-running" : "is-finished"}${
        historical ? " is-historical" : ""
      }`}
    >
      <div className="rp-head-row">
        <button
          type="button"
          className="rp-head"
          onClick={() => setCollapsed((value) => !value)}
          aria-expanded={!collapsed}
        >
          <span className={`rp-head-dot ${running ? "pulse" : ""}`} />
          <span className="rp-head-title">{headerTitle}</span>
          <span className="rp-head-detail">{latest.detail}</span>
          {totalElapsed ? (
            <span className="rp-head-elapsed" title="本轮累计耗时">
              {totalElapsed}
            </span>
          ) : null}
          <svg
            className={`rp-chevron ${collapsed ? "collapsed" : ""}`}
            viewBox="0 0 16 16"
            aria-hidden="true"
          >
            <path
              d="M4 6l4 4 4-4"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.8"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          </svg>
        </button>
        {running && onStop ? (
          <button
            type="button"
            className="rp-stop-btn"
            onClick={onStop}
            disabled={stopping}
            title="中止本次任务执行"
          >
            <svg viewBox="0 0 12 12" fill="currentColor" aria-hidden="true">
              <rect x="2.5" y="2.5" width="7" height="7" rx="1.2" />
            </svg>
            <span>{stopping ? "中止中…" : "中止"}</span>
          </button>
        ) : null}
      </div>

      {!historical ? (
        <div className="rp-bar" title={`${percent}%`}>
          <div className="rp-bar-fill" style={{ width: `${percent}%` }} />
        </div>
      ) : null}

      {!collapsed && (
        <ul className="rp-steps">
          {steps.map((event) => {
            // 中途中断后外层已停止运行，仍停留在 running 的步骤标为 warn 避免转圈空转
            const displayStatus: RunStepStatus =
              !running && event.status === "running" ? "warn" : event.status;
            const detail =
              displayStatus === "warn" && event.status === "running"
                ? `${event.detail}（已中断）`
                : event.detail;
            const items = event.items ?? [];
            const hasDetails = Boolean(event.summary?.trim()) || items.length > 0;
            const autoExpand = !historical && running && displayStatus === "running" && hasDetails;
            const isOpen =
              manualOpen[event.step] !== undefined ? manualOpen[event.step] : autoExpand;
            const durationText = formatDuration(event.durationMs);
            const label = STEP_LABELS[event.step] ?? event.step;

            return (
              <li key={event.step} className={`rp-step rp-${displayStatus}`}>
                {hasDetails ? (
                  <button
                    type="button"
                    className="rp-step-row clickable"
                    onClick={() => toggleStep(event.step, isOpen)}
                    aria-expanded={isOpen}
                  >
                    <StatusIcon status={displayStatus} />
                    <span className="rp-step-label">{label}</span>
                    <span className="rp-step-detail" title={detail}>
                      {detail}
                    </span>
                    {durationText ? <span className="rp-step-dur">{durationText}</span> : null}
                    <span className="rp-step-caret" aria-hidden="true">
                      {isOpen ? "▾" : "▸"}
                    </span>
                  </button>
                ) : (
                  <div className="rp-step-row">
                    <StatusIcon status={displayStatus} />
                    <span className="rp-step-label">{label}</span>
                    <span className="rp-step-detail" title={detail}>
                      {detail}
                    </span>
                    {durationText ? <span className="rp-step-dur">{durationText}</span> : null}
                  </div>
                )}

                {hasDetails && isOpen ? (
                  <div className="rp-step-body">
                    {event.summary ? (
                      <div className="rp-step-summary">{event.summary}</div>
                    ) : null}
                    {items.length > 0 ? (
                      <ul className="rp-trace-list">
                        {items.map((item, idx) => (
                          <li
                            key={`${event.step}-${idx}`}
                            className={`rp-trace-item${item.tone ? ` tone-${item.tone}` : ""}`}
                          >
                            {item.tag ? (
                              <span className="rp-trace-tag">{formatTag(item.tag)}</span>
                            ) : null}
                            <span className="rp-trace-text" title={item.text}>
                              {item.text}
                            </span>
                            {item.sub ? (
                              <span className="rp-trace-sub" title={item.sub}>
                                {item.sub}
                              </span>
                            ) : null}
                          </li>
                        ))}
                      </ul>
                    ) : null}
                  </div>
                ) : null}
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}
