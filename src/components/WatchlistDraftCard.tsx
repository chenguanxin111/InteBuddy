import type { ChatMessage, PreviewItem, Priority } from "../types";

type Props = {
  message: ChatMessage;
  expanded: boolean;
  onToggle: () => void;
  onPatchItem: (index: number, patch: Partial<PreviewItem>) => void;
  onRemoveItem: (index: number) => void;
  onConfirm: (message: ChatMessage) => void;
  onDiscard: (message: ChatMessage) => void;
};

export default function WatchlistDraftCard({
  message, expanded, onToggle, onPatchItem, onRemoveItem, onConfirm, onDiscard,
}: Props) {
  const draft = message.watchlistDraft;
  if (!draft) return null;
  const counts = {
    P0: draft.items.filter((i) => i.priority === "P0").length,
    P1: draft.items.filter((i) => i.priority === "P1").length,
    P2: draft.items.filter((i) => i.priority === "P2").length,
  };

  if (draft.confirmed) {
    return <div className="wl-draft-card done">✓ 已导入追踪清单：{draft.name}</div>;
  }
  if (draft.discarded) {
    return <div className="wl-draft-card discarded">已放弃该追踪计划草稿</div>;
  }

  return (
    <div className="wl-draft-card">
      <div className="wl-draft-head" onClick={onToggle} role="button" tabIndex={0}>
        <span className="wl-draft-title">📋 追踪计划草稿 · {draft.name}</span>
        <span className="wl-draft-toggle">{expanded ? "收起 ▴" : "展开预览 ▾"}</span>
      </div>
      <div className="wl-draft-summary">
        共 {draft.items.length} 项 · P0 {counts.P0} / P1 {counts.P1} / P2 {counts.P2}
      </div>
      {draft.summary ? <div className="wl-draft-note">{draft.summary}</div> : null}

      {expanded ? (
        <div className="wl-draft-table">
          {draft.items.map((item, index) => (
            <div className="wl-draft-row" key={`${item.name}-${index}`}>
              <span className="wl-draft-idx">{index + 1}</span>
              <span className="wl-draft-name" title={item.name}>{item.name}</span>
              <select
                className={`wl-pri-select pri-${item.priority}`}
                value={item.priority}
                onChange={(e) => onPatchItem(index, { priority: e.target.value as Priority })}
                title="点击调整分级"
              >
                <option value="P0">P0</option>
                <option value="P1">P1</option>
                <option value="P2">P2</option>
              </select>
              <button className="wl-remove" title="删除该行" onClick={() => onRemoveItem(index)}>×</button>
            </div>
          ))}
        </div>
      ) : null}

      <div className="wl-draft-hint">直接发消息即可探讨或调整这份草稿，例如「为什么标 P1」「把大创提到 P0」</div>

      <div className="wl-draft-actions">
        <button className="primary" onClick={() => onConfirm(message)}>确认导入</button>
        <button onClick={() => onDiscard(message)}>放弃</button>
      </div>
    </div>
  );
}
