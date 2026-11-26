import { useEffect, useState } from "react";
import type { RunProgressEvent, RunStep, RunStepStatus } from "../types";

type Props = {
  steps: RunProgressEvent[];
  running: boolean;
};

const STEP_ORDER: RunStep[] = [
  "plan",
  "search",
  "dedupe",
  "rerank",
  "reflect",
  "fetch",
  "brief",
  "done",
];

const STEP_LABELS: Record<RunStep, string> = {
  plan: "规划多视角策略",
  search: "首轮并发检索",
  dedupe: "去重聚类与均衡初筛",
  rerank: "语义审校与缺口诊断",
  reflect: "缺口补搜与复核",
  fetch: "精读重点原文",
  brief: "深度简报综编",
  done: "执行完成",
};

type DisplayStatus = RunStepStatus | "pending" | "skipped";

function StatusIcon({ status }: { status: DisplayStatus }) {
  if (status === "running") {
    return (
      <svg className="rp-icon rp-spin" viewBox="0 0 16 16" aria-hidden="true">
        <circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" strokeWidth="2" strokeDasharray="28 10" strokeLinecap="round" />
      </svg>
    );
  }
  if (status === "done") {
    return (
      <svg className="rp-icon" viewBox="0 0 16 16" aria-hidden="true">
        <circle cx="8" cy="8" r="7" fill="currentColor" />
        <path d="M4.5 8.2l2.2 2.2 4.8-4.9" fill="none" stroke="#fff" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    );
  }
  if (status === "warn") {
    return (
      <svg className="rp-icon" viewBox="0 0 16 16" aria-hidden="true">
        <path d="M8 1.5l6.5 12H1.5L8 1.5z" fill="currentColor" />
        <path d="M8 6v4" stroke="#fff" strokeWidth="1.6" strokeLinecap="round" />
        <circle cx="8" cy="12" r="0.9" fill="#fff" />
      </svg>
    );
  }
  if (status === "skipped") {
    return (
      <svg className="rp-icon" viewBox="0 0 16 16" aria-hidden="true">
        <circle cx="8" cy="8" r="7" fill="none" stroke="currentColor" strokeWidth="1.6" />
        <path d="M5 8h6" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
      </svg>
    );
  }
  return (
    <svg className="rp-icon" viewBox="0 0 16 16" aria-hidden="true">
      <circle cx="8" cy="8" r="6.5" fill="none" stroke="currentColor" strokeWidth="1.6" />
    </svg>
  );
}

export default function RunProgressPanel({ steps, running }: Props) {
  const [collapsed, setCollapsed] = useState(false);

  // 新一轮执行（进度被清空）时自动展开
  useEffect(() => {
    if (steps.length === 0) setCollapsed(false);
  }, [steps.length]);

  if (steps.length === 0) return null;

  const byStep = new Map<RunStep, RunProgressEvent>();
  steps.forEach((item) => byStep.set(item.step, item));

  // 比当前步骤更靠后的步骤已到达、但本步骤没有事件时，视为跳过（如无原文可补抓）
  const lastArrivedIndex = Math.max(
    ...steps.map((item) => STEP_ORDER.indexOf(item.step)),
    0
  );
  const rows = STEP_ORDER.map((step, index): { step: RunStep; status: DisplayStatus; detail: string } => {
    const event = byStep.get(step);
    if (event) {
      // 任务中途报错中断、外层已停止运行时，仍停留在 running 的步骤标记为 warn，
      // 避免转圈动画在中断后一直空转。
      const status: DisplayStatus =
        !running && event.status === "running" ? "warn" : event.status;
      const detail =
        status === "warn" && event.status === "running"
          ? `${event.detail}（已中断）`
          : event.detail;
      return { step, status, detail };
    }
    const status: DisplayStatus = index < lastArrivedIndex ? "skipped" : "pending";
    return { step, status, detail: status === "skipped" ? "本轮无需此步骤" : "等待中" };
  });

  const completed = rows.filter((row) =>
    ["done", "warn", "skipped"].includes(row.status)
  ).length;
  const percent = Math.round((completed / STEP_ORDER.length) * 100);

  const latest = steps[steps.length - 1];
  const currentDetail = latest.detail;

  return (
    <div className={`run-progress ${running ? "is-running" : "is-finished"}`}>
      <button
        type="button"
        className="rp-head"
        onClick={() => setCollapsed((value) => !value)}
        aria-expanded={!collapsed}
      >
        <span className={`rp-head-dot ${running ? "pulse" : ""}`} />
        <span className="rp-head-title">本次执行进度</span>
        <span className="rp-head-detail">{currentDetail}</span>
        <svg
          className={`rp-chevron ${collapsed ? "collapsed" : ""}`}
          viewBox="0 0 16 16"
          aria-hidden="true"
        >
          <path d="M4 6l4 4 4-4" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      </button>
      <div className="rp-bar" title={`${percent}%`}>
        <div className="rp-bar-fill" style={{ width: `${percent}%` }} />
      </div>
      {!collapsed && (
        <ul className="rp-steps">
          {rows.map((row) => (
            <li key={row.step} className={`rp-step rp-${row.status}`}>
              <StatusIcon status={row.status} />
              <span className="rp-step-label">{STEP_LABELS[row.step]}</span>
              <span className="rp-step-detail" title={row.detail}>{row.detail}</span>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
