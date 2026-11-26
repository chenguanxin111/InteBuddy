import type { ChatMessage, Draft, ProviderMeta } from "../types";
import { freqText, SOURCE_LABEL } from "../types";
import DraftEditor from "./DraftEditor";

type Props = {
  message: ChatMessage;
  providers: ProviderMeta[];
  expanded: boolean;
  /** 提交中：禁用确认按钮，防止连点重复建任务 */
  busy?: boolean;
  onToggle: () => void;
  onPatch: (patch: Partial<Draft>) => void;
  onConfirm: () => void;
  onRefine: () => void;
  onDiscard: () => void;
};

export default function DraftCard({
  message,
  providers,
  expanded,
  busy,
  onToggle,
  onPatch,
  onConfirm,
  onRefine,
  onDiscard,
}: Props) {
  const draft = message.draft;
  if (!draft) return null;
  const locked = message.confirmed || message.discarded || message.superseded;

  return (
    <div className={`taskcard ${message.discarded ? "is-discarded" : ""}`}>
      <div className="taskcard-head">
        <span className="badge">
          {message.action === "update" ? "将修改已有任务" : "监控任务草稿"}
        </span>
        {message.confirmed ? <span className="badge ok">已生效</span> : null}
        {message.discarded ? <span className="badge muted">已放弃</span> : null}
        {message.superseded ? <span className="badge muted">已被后续草稿替代</span> : null}
      </div>

      <div className="taskcard-title">{draft.name}</div>
      <div className="taskcard-meta">
        {freqText(draft.freq, draft.freqDays)}
        {draft.sources.length
          ? ` · ${draft.sources.map((s) => SOURCE_LABEL[s] ?? s).join(" / ")}`
          : ""}
        {` · 时间窗 ${draft.timeWindowDays} 天 · 每源 ${draft.maxPerSource} 条`}
      </div>

      {draft.goal?.trim() ? (
        <p className="taskcard-goal">{draft.goal.trim()}</p>
      ) : null}
      {draft.angles && draft.angles.length ? (
        <div className="taskcard-angles">
          {draft.angles.map((angle) => (
            <span className="badge soft" key={angle}>
              {angle}
            </span>
          ))}
        </div>
      ) : null}

      {!locked ? (
        <button className="link" onClick={onToggle}>
          {expanded ? "收起字段" : "查看 / 编辑字段"}
        </button>
      ) : null}

      {!locked && expanded ? (
        <div className="taskcard-body">
          <DraftEditor draft={draft} onChange={onPatch} providers={providers} />
        </div>
      ) : null}

      {!locked ? (
        <>
          {draft.missing.length > 0 ? (
            <p className="warn">还缺：{draft.missing.join("、")}</p>
          ) : null}
          <div className="row">
            <button
              className="primary"
              onClick={onConfirm}
              disabled={draft.keywords.length === 0 || busy}
            >
              确认启用
            </button>
            <button className="ghost" onClick={onRefine}>
              微调此草稿
            </button>
            <button className="ghost" onClick={onDiscard}>
              放弃
            </button>
          </div>
        </>
      ) : null}
    </div>
  );
}
