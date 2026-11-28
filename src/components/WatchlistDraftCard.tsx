import { useState } from "react";
import type { ChatMessage, PreviewItem } from "../types";
import { isFocusPriority } from "../types";

type Props = {
  message: ChatMessage;
  expanded: boolean;
  refining: boolean;
  onToggle: () => void;
  onPatchItem: (index: number, patch: Partial<PreviewItem>) => void;
  onRemoveItem: (index: number) => void;
  onRename: (name: string) => void;
  onConfirm: (message: ChatMessage) => void;
  onDiscard: (message: ChatMessage) => void;
  onContinueRefine: () => void;
  onExitRefine: () => void;
};

function clipIcon() {
  return (
    <svg
      className="icon"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      <path d="M9 4h9a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V7Z" />
      <path d="M9 4v3H6M9 12h6M9 16h4" />
    </svg>
  );
}

export default function WatchlistDraftCard({
  message,
  expanded,
  refining,
  onToggle,
  onPatchItem,
  onRemoveItem,
  onRename,
  onConfirm,
  onDiscard,
  onContinueRefine,
  onExitRefine,
}: Props) {
  const draft = message.watchlistDraft;
  const [editingName, setEditingName] = useState(false);
  const [nameDraft, setNameDraft] = useState("");
  if (!draft) return null;
  const focusCount = draft.items.filter((i) => isFocusPriority(i.priority)).length;
  const normalCount = draft.items.length - focusCount;

  if (draft.confirmed) {
    return <div className="wl-draft-card done">✓ 已导入时刻表清单：{draft.name}</div>;
  }
  if (draft.discarded) {
    return <div className="wl-draft-card discarded">已放弃该时刻表草稿</div>;
  }

  function commitName() {
    if (nameDraft.trim()) onRename(nameDraft);
    setEditingName(false);
  }

  return (
    <div className="wl-draft-card" id={`wl-draft-${message.id}`}>
      <div className="wl-draft-head" onClick={onToggle} role="button" tabIndex={0}>
        <span className="wl-draft-title" onClick={(e) => e.stopPropagation()}>
          {clipIcon()}
          {editingName ? (
            <input
              className="wl-draft-name-input"
              value={nameDraft}
              autoFocus
              onChange={(e) => setNameDraft(e.target.value)}
              onBlur={commitName}
              onKeyDown={(e) => {
                if (e.key === "Enter") commitName();
                if (e.key === "Escape") setEditingName(false);
              }}
              title="点击清单名称可修改"
            />
          ) : (
            <button
              className="wl-draft-name-btn"
              title="点击修改清单名称"
              onClick={() => {
                setNameDraft(draft.name);
                setEditingName(true);
              }}
            >
              时刻表草稿 · {draft.name}
            </button>
          )}
        </span>
        <span className="wl-draft-toggle">{expanded ? "收起 ▴" : "展开预览 ▾"}</span>
      </div>
      <div className="wl-draft-summary">
        共 {draft.items.length} 项 · <b>重点关注 {focusCount}</b> / 普通追踪 {normalCount}
        <span className="wl-draft-note">（全部持续追踪，确认后自动摸底前两批）</span>
      </div>

      {expanded ? (
        <div className="wl-draft-table">
          {draft.items.map((item, index) => {
            const focused = isFocusPriority(item.priority);
            const meta = [item.category, item.level, item.estimatedWindow]
              .filter(Boolean)
              .join(" · ");
            return (
              <div className="wl-draft-row" key={`${item.name}-${index}`}>
                <span className="wl-draft-idx">{index + 1}</span>
                <div className="wl-draft-name-wrap" title={item.triageReason ?? item.name}>
                  <span className="wl-draft-name">{item.name}</span>
                  {meta ? <span className="wl-draft-meta">{meta}</span> : null}
                </div>
                <button
                  type="button"
                  className={`wl-focus-toggle${focused ? " on" : ""}`}
                  onClick={() =>
                    onPatchItem(index, { priority: focused ? "normal" : "focus" })
                  }
                  title={focused ? "点击取消重点关注" : "点击设为重点关注"}
                >
                  {focused ? "★ 重点" : "☆ 普通"}
                </button>
                <button
                  className="wl-remove"
                  title="删除该行"
                  onClick={() => onRemoveItem(index)}
                >
                  ×
                </button>
              </div>
            );
          })}
        </div>
      ) : null}

      <div className="wl-draft-hint">
        直接发消息即可探讨或调整这份草稿，例如「把前三个设为重点关注」「去掉已经结束的条目」
      </div>

      <div className="wl-draft-actions">
        <button className="primary" onClick={() => onConfirm(message)}>
          确认导入
        </button>
        {refining ? (
          <button className="ghost" onClick={onExitRefine}>
            退出探讨
          </button>
        ) : (
          <button className="ghost" onClick={onContinueRefine}>
            继续探讨
          </button>
        )}
        <button className="ghost" onClick={() => onDiscard(message)}>
          放弃
        </button>
      </div>
    </div>
  );
}
