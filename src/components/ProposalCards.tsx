import type { ReactNode } from "react";
import { useState } from "react";
import type { CopilotProposal, CopilotProposalStatus } from "../types";
import { isFocusPriority, priorityLabel } from "../types";

/** 确认前允许用户微调的内容 */
export type ProposalConfirmOverride =
  | { kind: "preference_update"; ruleText: string }
  | { kind: "profile_update"; updatedProfile: string }
  | { kind: "watchlist_create"; name: string; itemIndexes: number[]; rssFeedIds?: number[] }
  | { kind: "watchlist_triage"; itemIds: number[] }
  | { kind: "rss_feeds"; urls: string[]; attachToTask: boolean };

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

function priorityClass(priority?: string | null): string {
  return isFocusPriority(priority) ? "pri-focus" : "pri-normal";
}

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
  rss: strokeIcon(
    <>
      <circle cx="6" cy="18" r="1.2" fill="currentColor" stroke="none" />
      <path d="M5 11.5a7.5 7.5 0 0 1 7.5 7.5" />
      <path d="M5 5a14 14 0 0 1 14 14" />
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

function WatchlistCreateCard({
  proposal,
  busy,
  onConfirm,
  onDiscard,
}: {
  proposal: Extract<CopilotProposal, { kind: "watchlist_create" }>;
  busy?: boolean;
  onConfirm: (override: ProposalConfirmOverride) => void;
  onDiscard: () => void;
}) {
  const payload = proposal.payload;
  const [name, setName] = useState(payload.name);
  const [removed, setRemoved] = useState<number[]>([]);
  const locked = proposal.status !== "pending";
  const visible = payload.items
    .map((item, index) => ({ item, index }))
    .filter(({ index }) => !removed.includes(index));
  const focusCount = visible.filter(({ item }) => isFocusPriority(item.priority)).length;
  const normalCount = visible.length - focusCount;
  const rssNames = payload.rssFeedNames ?? [];

  return (
    <CardShell
      status={proposal.status}
      icon={ICON.triage}
      title="新建时刻表清单"
      extra={<span className="prop-count">共 {visible.length} 项</span>}
      footer={
        <>
          <button
            type="button"
            className="primary"
            onClick={() =>
              onConfirm({
                kind: "watchlist_create",
                name: name.trim(),
                itemIndexes: visible.map(({ index }) => index),
                rssFeedIds: payload.rssFeedIds ?? [],
              })
            }
            disabled={!name.trim() || visible.length === 0 || busy}
          >
            确认创建（{visible.length} 项）
          </button>
          <button type="button" className="ghost" onClick={onDiscard}>
            放弃
          </button>
        </>
      }
    >
      {payload.summary ? <p className="prop-summary">{payload.summary}</p> : null}
      {locked ? (
        <p className="prop-readonly">{name}</p>
      ) : (
        <input
          className="prop-input"
          value={name}
          onChange={(event) => setName(event.target.value)}
          placeholder="清单名称"
        />
      )}
      <p className="prop-summary">
        共 {visible.length} 项 · <b>重点关注 {focusCount}</b> / 普通追踪 {normalCount}
        （全量追踪，确认后自动后台摸底前 2 批共 10 项）
      </p>
      {rssNames.length > 0 ? (
        <p className="prop-summary">绑定 RSS 源：{rssNames.join("、")}</p>
      ) : null}
      <ul className="prop-triage-list">
        {visible.map(({ item, index }) => (
          <li className="prop-triage-row" key={`${item.name}-${index}`}>
            <div className="prop-triage-main">
              <div className="prop-triage-name">
                <span>{item.name}</span>
                {item.category || item.level ? (
                  <span className="prop-triage-wl">
                    {[item.category, item.level].filter(Boolean).join(" · ")}
                  </span>
                ) : null}
              </div>
              <div className="prop-pri-compare">
                <span className={`prop-pri ${priorityClass(item.priority)}`}>
                  {isFocusPriority(item.priority) ? "★ 重点关注" : "普通追踪"}
                </span>
              </div>
              {item.triageReason ? (
                <p className="prop-triage-reason">{item.triageReason}</p>
              ) : null}
            </div>
            {!locked ? (
              <button
                type="button"
                className="prop-remove"
                title="移除这一项"
                onClick={() => setRemoved((current) => [...current, index])}
              >
                {ICON.close}
              </button>
            ) : null}
          </li>
        ))}
      </ul>
      {visible.length === 0 ? <p className="prop-empty">已移除全部条目</p> : null}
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
      title="时刻表关注度调整建议"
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
                <span className={`prop-pri ${priorityClass(item.oldPriority)}`}>
                  {priorityLabel(item.oldPriority)}
                </span>
                <span className="prop-pri-arrow">→</span>
                <span className={`prop-pri ${priorityClass(item.newPriority)}`}>
                  {priorityLabel(item.newPriority)}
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

function RssFeedsProposalCard({
  proposal,
  busy,
  onConfirm,
  onDiscard,
}: {
  proposal: Extract<CopilotProposal, { kind: "rss_feeds" }>;
  busy?: boolean;
  onConfirm: (override: ProposalConfirmOverride) => void;
  onDiscard: () => void;
}) {
  const payload = proposal.payload;
  const [removedUrls, setRemovedUrls] = useState<string[]>([]);
  const [attachToTask, setAttachToTask] = useState(payload.taskId != null);
  const locked = proposal.status !== "pending";
  const visible = payload.feeds.filter((item) => !removedUrls.includes(item.url));

  return (
    <CardShell
      status={proposal.status}
      icon={ICON.rss}
      title="RSS 订阅源建议"
      extra={<span className="prop-count">已验证 {visible.length} 个</span>}
      footer={
        <>
          <button
            type="button"
            className="primary"
            onClick={() =>
              onConfirm({
                kind: "rss_feeds",
                urls: visible.map((item) => item.url),
                attachToTask: payload.taskId != null && attachToTask,
              })
            }
            disabled={visible.length === 0 || busy}
          >
            确认订阅（{visible.length} 个）
          </button>
          <button type="button" className="ghost" onClick={onDiscard}>
            放弃
          </button>
        </>
      }
    >
      {payload.summary ? <p className="prop-summary">{payload.summary}</p> : null}
      <ul className="prop-rss-list">
        {visible.map((feed) => (
          <li className="prop-rss-row" key={feed.url}>
            <div className="prop-rss-main">
              <div className="prop-rss-head">
                <span className="prop-rss-name">{feed.name}</span>
                {feed.tags.length > 0 ? (
                  <div className="prop-rss-tags">
                    {feed.tags.slice(0, 3).map((tag) => (
                      <span className="prop-rss-tag" key={tag}>
                        {tag}
                      </span>
                    ))}
                  </div>
                ) : null}
              </div>
              <div className="prop-rss-url" title={feed.url}>
                {feed.url}
              </div>
              {feed.latestTitle ? (
                <div className="prop-rss-latest">
                  <span className="prop-rss-latest-title" title={feed.latestTitle}>
                    最新：{feed.latestTitle}
                  </span>
                  {feed.latestPublishedAt ? (
                    <span className="prop-rss-latest-time">{feed.latestPublishedAt}</span>
                  ) : null}
                </div>
              ) : null}
              {feed.reason ? <p className="prop-rss-reason">{feed.reason}</p> : null}
            </div>
            {!locked ? (
              <button
                type="button"
                className="prop-remove"
                title="剔除这个订阅源"
                onClick={() => setRemovedUrls((current) => [...current, feed.url])}
              >
                {ICON.close}
              </button>
            ) : null}
          </li>
        ))}
      </ul>
      {visible.length === 0 ? <p className="prop-empty">已剔除全部订阅源</p> : null}
      {payload.taskId != null ? (
        <label className="prop-rss-attach">
          <input
            type="checkbox"
            checked={attachToTask}
            disabled={locked}
            onChange={(event) => setAttachToTask(event.currentTarget.checked)}
          />
          <span>
            同时为任务「{payload.taskName ?? `#${payload.taskId}`}」启用 RSS 信源
          </span>
        </label>
      ) : null}
    </CardShell>
  );
}

/** 统一渲染品味记忆 / 画像更新 / 清单分级 / RSS 订阅四类确认卡；任务变更卡由 DraftCard 承载 */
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

  if (proposal.kind === "watchlist_create") {
    return (
      <WatchlistCreateCard
        proposal={proposal}
        busy={busy}
        onConfirm={(override) => onConfirm(proposal, override)}
        onDiscard={() => onDiscard(proposal)}
      />
    );
  }

  if (proposal.kind === "rss_feeds") {
    return (
      <RssFeedsProposalCard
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
