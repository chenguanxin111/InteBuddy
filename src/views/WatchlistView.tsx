import { useMemo, useState } from "react";
import type { Priority, Watchlist, WatchlistItem } from "../types";
import {
  batchUpdatePriority,
  deleteWatchlistItem,
  toggleWatchlistStatus,
  updateWatchlistItem,
} from "../api/tauri";

type Props = {
  watchlist: Watchlist;
  items: WatchlistItem[];
  onChanged: () => void;
  onDeleted: () => void;
  onAddItem: () => void;
};

const PRIORITIES: Priority[] = ["P0", "P1", "P2"];
const STATE_LABELS: Record<string, string> = {
  UNLOCATED: "待摸底",
  DORMANT: "远期休眠",
  APPROACHING: "临近窗口",
  CONFIRMED: "已锁定",
  URGENT: "即将截止",
  EXPIRED: "已截止",
};

export default function WatchlistView({ watchlist, items, onChanged, onDeleted, onAddItem }: Props) {
  const [priorityFilter, setPriorityFilter] = useState<Priority | "ALL">("ALL");
  const [stateFilter, setStateFilter] = useState<string>("ALL");
  const [keyword, setKeyword] = useState("");
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [error, setError] = useState("");

  const filtered = useMemo(() => {
    return items.filter((item) => {
      if (priorityFilter !== "ALL" && item.priority !== priorityFilter) return false;
      if (stateFilter !== "ALL" && item.state !== stateFilter) return false;
      if (keyword.trim()) {
        const hay = `${item.name} ${item.category ?? ""} ${item.organizer ?? ""} ${item.notes ?? ""}`.toLowerCase();
        if (!hay.includes(keyword.trim().toLowerCase())) return false;
      }
      return true;
    });
  }, [items, priorityFilter, stateFilter, keyword]);

  function toggleSelect(id: number) {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }

  async function applyBatch(priority: Priority) {
    if (selected.size === 0) return;
    setError("");
    try {
      await batchUpdatePriority(Array.from(selected), priority);
      setSelected(new Set());
      onChanged();
    } catch (e) {
      setError(String(e));
    }
  }

  async function changePriority(item: WatchlistItem, priority: Priority) {
    try {
      await updateWatchlistItem({ itemId: item.id, priority });
      onChanged();
    } catch (e) {
      setError(String(e));
    }
  }

  async function removeItem(item: WatchlistItem) {
    if (!window.confirm(`删除「${item.name}」？`)) return;
    try {
      await deleteWatchlistItem(item.id);
      onChanged();
    } catch (e) {
      setError(String(e));
    }
  }

  async function toggleStatus() {
    try {
      await toggleWatchlistStatus(watchlist.id);
      onChanged();
    } catch (e) {
      setError(String(e));
    }
  }

  return (
    <div className="watchlist-view">
      <header className="wl-header">
        <div>
          <h1>{watchlist.name}</h1>
          <p className="wl-sub">
            共 {watchlist.itemCount} 项 · P0 {watchlist.p0Count} 项
            {watchlist.sourceFile ? ` · 来源：${watchlist.sourceFile}` : ""}
          </p>
        </div>
        <div className="wl-header-actions">
          <button onClick={() => void toggleStatus()}>
            {watchlist.status === "active" ? "暂停追踪" : "恢复追踪"}
          </button>
          <button onClick={onAddItem}>＋ 新增条目</button>
          <button className="danger" onClick={onDeleted}>删除清单</button>
        </div>
      </header>

      {error ? <p className="err">{error}</p> : null}

      <div className="wl-filters">
        <div className="chip-row">
          <span className="filter-label">分级</span>
          <button className={`chip ${priorityFilter === "ALL" ? "on" : ""}`} onClick={() => setPriorityFilter("ALL")}>全部</button>
          {PRIORITIES.map((p) => (
            <button key={p} className={`chip ${priorityFilter === p ? "on" : ""}`} onClick={() => setPriorityFilter(p)}>
              {p} {p === "P0" ? "重点盯防" : p === "P1" ? "一般关注" : "暂不关注"}
            </button>
          ))}
        </div>
        <div className="chip-row">
          <span className="filter-label">状态</span>
          <button className={`chip ${stateFilter === "ALL" ? "on" : ""}`} onClick={() => setStateFilter("ALL")}>全部</button>
          {Object.entries(STATE_LABELS).map(([key, label]) => (
            <button key={key} className={`chip ${stateFilter === key ? "on" : ""}`} onClick={() => setStateFilter(key)}>
              {label}
            </button>
          ))}
        </div>
        <div className="chip-row">
          <input
            className="wl-search"
            value={keyword}
            onChange={(e) => setKeyword(e.target.value)}
            placeholder="搜索名称 / 类别 / 主办方 / 备注…"
          />
        </div>
      </div>

      {selected.size > 0 ? (
        <div className="wl-batch">
          已选 {selected.size} 项 ·
          {PRIORITIES.map((p) => (
            <button key={p} onClick={() => void applyBatch(p)}>设为 {p}</button>
          ))}
          <button onClick={() => setSelected(new Set())}>取消选择</button>
        </div>
      ) : null}

      <div className="wl-list">
        {filtered.length === 0 ? (
          <p className="hint">没有匹配的条目</p>
        ) : (
          filtered.map((item) => (
            <div className={`wl-card ${selected.has(item.id) ? "selected" : ""}`} key={item.id}>
              <input
                type="checkbox"
                checked={selected.has(item.id)}
                onChange={() => toggleSelect(item.id)}
                title="选择该条目"
              />
              <div className="wl-card-main">
                <div className="wl-card-title">{item.name}</div>
                <div className="wl-card-meta">
                  <span className="badge">{item.level ?? "未标注级别"}</span>
                  {item.category ? <span className="tag">{item.category}</span> : null}
                  {item.organizer ? <span>{item.organizer}</span> : null}
                  <span className={`wl-state state-${item.state.toLowerCase()}`}>
                    {STATE_LABELS[item.state] ?? item.state}
                  </span>
                  <span>
                    {item.exactDeadline
                      ? `截止 ${item.exactDeadline}`
                      : item.estimatedWindow
                        ? `预计 ${item.estimatedWindow}`
                        : "时间待摸底"}
                  </span>
                </div>
                {item.triageReason ? <div className="wl-reason">AI 理由：{item.triageReason}</div> : null}
                {item.verifiedUrl ? (
                  <a className="wl-link" href={item.verifiedUrl} target="_blank" rel="noreferrer">官网链接 ↗</a>
                ) : null}
              </div>
              <div className="wl-card-actions">
                <select
                  value={item.priority}
                  onChange={(e) => void changePriority(item, e.target.value as Priority)}
                  title="调整分级"
                >
                  {PRIORITIES.map((p) => <option key={p} value={p}>{p}</option>)}
                </select>
                <button className="wl-remove" title="删除条目" onClick={() => void removeItem(item)}>×</button>
              </div>
            </div>
          ))
        )}
      </div>
    </div>
  );
}
