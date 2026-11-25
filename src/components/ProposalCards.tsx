import type { ReactNode } from "react";
import { useState } from "react";
import type { CopilotProposal, CopilotProposalStatus, WatchlistTriagePriority } from "../types";

/** 确认前允许用户微调的内容 */
export type ProposalConfirmOverride =
  | { kind: "preference_update"; ruleText: string }
  | { kind: "profile_update"; updatedProfile: string }
  | { kind: "watchlist_triage"; itemIds: number[] };

type Props = {
  proposal: CopilotProposal;
  /** 提交中：禁用确认按钮，防止连点重复写库 */
  busy?: boolean;
  onConfirm: (proposal: CopilotProposal, override?: ProposalConfirmOverride) => void;
  onDiscard: (proposal: CopilotProposal) => void;
};

const STATUS_TEXT: Record<CopilotProposalStatus, string> = {
  pending: "待确认",
  confirmed: "已生效",
  discarded: "已放弃",
};

const PRIORITY_CLASS: Record<WatchlistTriagePriority, string> = {
  P0: "pri-P0",
  P1: "pri-P1",
  P2: "pri-P2",
};

function strokeIcon(paths: ReactNode): ReactNode {
  return (
    <svg
      className="prop-svg"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.7"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {paths}
    </svg>
  );
}

const ICON = {
  preference: strokeIcon(
    <>
      <path d="M6 4h12v16l-6-4-6 4Z" />
      <path d="M9 8h6" />
    </>
  ),
  profile: strokeIcon(
    <>
      <circle cx="12" cy="8" r="3.4" />
      <path d="M5 20c0-3.6 3.1-6 7-6s7 2.4 7 6" />
    </>
  ),
  triage: strokeIcon(
    <>
      <path d="M4 6h2M4 12h2M4 18h2" />
      <path d="M9 6h11M9 12h11M9 18h7" />
      <path d="m4 6 .8.8L6 5.5" />
    </>
  ),
  close: strokeIcon(<path d="M6 6l12 12M18 6 6 18" />),
};

function CardShell({
  status,
  icon,
  title,
  extra,
  children,
  footer,
}: {
  status: CopilotProposalStatus;
  icon: ReactNode;
  title: string;
  extra?: ReactNode;
  children: ReactNode;
  footer?: ReactNode;
}) {
  return (
    <section className={`prop-card ${status === "discarded" ? "is-discarded" : ""}`}>
      <header className="prop-head">
        <span className="prop-icon">{icon}</span>
        <span className="prop-title">{title}</span>
        {extra}
        <span className={`prop-status ${status}`}>{STATUS_TEXT[status]}</span>
      </header>
      <div className="prop-body">{children}</div>
      {status === "confirmed" ? <div className="prop-applied">已生效</div> : null}
      {status === "pending" && footer ? <footer className="prop-actions">{footer}</footer> : null}
    </section>
  );
}

function PreferenceProposalCard({
  proposal,
  busy,
  onConfirm,
  onDiscard,
}: {
  proposal: Extract<CopilotProposal, { kind: "preference_update" }>;
  busy?: boolean;
  onConfirm: (override: ProposalConfirmOverride) => void;
  onDiscard: () => void;
}) {
  const payload = proposal.payload;
  const [ruleText, setRuleText] = useState(payload.ruleText);
  const locked = proposal.status !== "pending";

  return (
    <CardShell
      status={proposal.status}
      icon={ICON.preference}
      title="品味记忆确认"
      footer={
        <>
          <button
            type="button"
            className="primary"
            onClick={() => onConfirm({ kind: "preference_update", ruleText: ruleText.trim() })}
            disabled={!ruleText.trim() || busy}
          >
            确认记住
          </button>
          <button type="button" className="ghost" onClick={onDiscard}>
            忽略
          </button>
        </>
      }
    >
      <div className="prop-tags">
        <span className={`prop-tag ${payload.scope === "task" ? "scope-task" : "scope-global"}`}>
          {payload.scope === "task"
            ? `仅作用于：${payload.taskName ?? "当前任务"}`
            : "全局偏好"}
        </span>
        <span className={`prop-tag dir-${payload.direction}`}>
          {payload.direction === "prefer" ? "优先多推" : "尽量少推"}
        </span>
      </div>
      {locked ? (
        <p className="prop-readonly">{ruleText}</p>
      ) : (
        <input
          className="prop-input"
          value={ruleText}
          onChange={(event) => setRuleText(event.target.value)}
          placeholder="确认前可微调措辞"
        />
      )}
      <p className="prop-reason">原因：{payload.reason || "未填写"}</p>
    </CardShell>
  );
}

function ProfileProposalCard({
  proposal,
  busy,
  onConfirm,
  onDiscard,
}: {
  proposal: Extract<CopilotProposal, { kind: "profile_update" }>;
  busy?: boolean;
  onConfirm: (override: ProposalConfirmOverride) => void;
  onDiscard: () => void;
}) {
  const payload = proposal.payload;
  const [updatedProfile, setUpdatedProfile] = useState(payload.updatedProfile);
  const locked = proposal.status !== "pending";
  const hasCurrent = payload.currentProfile.trim() && payload.currentProfile.trim() !== "暂无";

  return (
    <CardShell
      status={proposal.status}
      icon={ICON.profile}
      title="个人画像更新建议"
      footer={
        <>
          <button
            type="button"
            className="primary"
            onClick={() =>
              onConfirm({ kind: "profile_update", updatedProfile: updatedProfile.trim() })
            }
            disabled={!updatedProfile.trim() || busy}
          >
            确认更新
          </button>
          <button type="button" className="ghost" onClick={onDiscard}>
            放弃
          </button>
        </>
      }
    >
      {payload.patchSummary ? <p className="prop-summary">{payload.patchSummary}</p> : null}
      {hasCurrent ? (
        <div className="prop-current">
          <span className="prop-current-label">当前画像</span>
          <p>{payload.currentProfile}</p>
        </div>
      ) : null}
      {locked ? (
        <p className="prop-readonly prop-readonly-multi">{updatedProfile}</p>
      ) : (
        <textarea
          className="prop-textarea"
          value={updatedProfile}
          onChange={(event) => setUpdatedProfile(event.target.value)}
          rows={4}
          placeholder="建议更新后的完整画像"
        />
      )}
    </CardShell>
  );
}

function WatchlistTriageCard({
  proposal,
  busy,
  onConfirm,
  onDiscard,
}: {
  proposal: Extract<CopilotProposal, { kind: "watchlist_triage" }>;
  busy?: boolean;
  onConfirm: (override: ProposalConfirmOverride) => void;
  onDiscard: () => void;
}) {
  const payload = proposal.payload;
  const [removed, setRemoved] = useState<number[]>([]);
  const locked = proposal.status !== "pending";
  const visible = payload.updates.filter((item) => !removed.includes(item.itemId));

  return (
    <CardShell
      status={proposal.status}
      icon={ICON.triage}
      title="竞赛分级调整建议"
      extra={<span className="prop-count">共 {visible.length} 项</span>}
      footer={
        <>
          <button
            type="button"
            className="primary"
            onClick={() =>
              onConfirm({
                kind: "watchlist_triage",
                itemIds: visible.map((item) => item.itemId),
              })
            }
            disabled={visible.length === 0 || busy}
          >
            确认应用（{visible.length} 项）
          </button>
          <button type="button" className="ghost" onClick={onDiscard}>
            放弃
          </button>
        </>
      }
    >
      {payload.summary ? <p className="prop-summary">{payload.summary}</p> : null}
      <ul className="prop-triage-list">
        {visible.map((item) => (
          <li className="prop-triage-row" key={item.itemId}>
            <div className="prop-triage-main">
              <div className="prop-triage-name">
                <span>{item.itemName}</span>
                <span className="prop-triage-wl">{item.watchlistName}</span>
              </div>
              <div className="prop-pri-compare">
                <span className={`prop-pri ${PRIORITY_CLASS[item.oldPriority]}`}>
                  {item.oldPriority}
                </span>
                <span className="prop-pri-arrow">→</span>
                <span className={`prop-pri ${PRIORITY_CLASS[item.newPriority]}`}>
                  {item.newPriority}
                </span>
              </div>
              {item.reason ? <p className="prop-triage-reason">{item.reason}</p> : null}
            </div>
            {!locked ? (
              <button
                type="button"
                className="prop-remove"
                title="剔除这一项"
                onClick={() => setRemoved((current) => [...current, item.itemId])}
              >
                {ICON.close}
              </button>
            ) : null}
          </li>
        ))}
      </ul>
      {visible.length === 0 ? <p className="prop-empty">已剔除全部条目</p> : null}
    </CardShell>
  );
}

/** 统一渲染品味记忆 / 画像更新 / 清单分级三类确认卡；任务变更卡由 DraftCard 承载 */
export default function ProposalCards({ proposal, busy, onConfirm, onDiscard }: Props) {
  if (proposal.kind === "task_change") return null;

  if (proposal.kind === "preference_update") {
    return (
      <PreferenceProposalCard
        proposal={proposal}
        busy={busy}
        onConfirm={(override) => onConfirm(proposal, override)}
        onDiscard={() => onDiscard(proposal)}
      />
    );
  }

  if (proposal.kind === "profile_update") {
    return (
      <ProfileProposalCard
        proposal={proposal}
        busy={busy}
        onConfirm={(override) => onConfirm(proposal, override)}
        onDiscard={() => onDiscard(proposal)}
      />
    );
  }

  return (
    <WatchlistTriageCard
      proposal={proposal}
      busy={busy}
      onConfirm={(override) => onConfirm(proposal, override)}
      onDiscard={() => onDiscard(proposal)}
    />
  );
}
