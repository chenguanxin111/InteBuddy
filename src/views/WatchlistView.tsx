import { useEffect, useMemo, useState } from "react";
import type { ReactNode } from "react";
import type { ItemDraft, Priority, Watchlist, WatchlistItem } from "../types";
import {
  batchUpdatePriority,
  deleteWatchlistItem,
  listenWatchlistProgress,
  openExternal,
  probeWatchlistBatch,
  probeWatchlistItem,
  rolloverWatchlistItem,
  toggleWatchlistStatus,
  updateWatchlistItem,
} from "../api/tauri";

type Props = {
  watchlist: Watchlist;
  items: WatchlistItem[];
  onChanged: () => void;
  onDeleted: () => void;
  onAddItem: (item: ItemDraft) => Promise<void>;
  onAddToChat: () => void;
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

function icon(name: "chat" | "pause" | "play" | "trash" | "plus" | "external" | "probe" | "skip") {
  const paths: Record<string, ReactNode> = {
    chat: <path d="M20 15a3 3 0 0 1-3 3H9l-5 3v-5a3 3 0 0 1-1-2V6a3 3 0 0 1 3-3h11a3 3 0 0 1 3 3Z" />,
    pause: <><path d="M9 5v14M15 5v14" /></>,
    play: <path d="m8 5 11 7-11 7Z" />,
    trash: <><path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13" /></>,
    plus: <path d="M12 5v14M5 12h14" />,
    external: <><path d="M14 4h6v6M20 4l-9 9" /><path d="M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5" /></>,
    probe: <><circle cx="11" cy="11" r="7" /><path d="m16.5 16.5 4.5 4.5" /></>,
    skip: <><path d="m4 6 7 6-7 6Z" /><path d="M14 6v12" /></>,
  };
  return (
    <svg className="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
      {paths[name]}
    </svg>
  );
}

export default function WatchlistView({
  watchlist, items, onChanged, onDeleted, onAddItem, onAddToChat,
}: Props) {
  const [priorityFilter, setPriorityFilter] = useState<Priority | "ALL">("ALL");
  const [stateFilter, setStateFilter] = useState<string>("ALL");
  const [keyword, setKeyword] = useState("");
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [adding, setAdding] = useState(false);
  const [addForm, setAddForm] = useState({ name: "", level: "", priority: "P1" as Priority, estimatedWindow: "" });
  const [savingAdd, setSavingAdd] = useState(false);
  const [probing, setProbing] = useState(false);
  const [probeItemId, setProbeItemId] = useState<number | null>(null);
  const [progress, setProgress] = useState<{ current: number; total: number; name: string; detail: string } | null>(null);

  useEffect(() => {
    const un = listenWatchlistProgress((p) => {
      if (p.watchlistId !== watchlist.id) return;
      setProgress({ current: p.current, total: p.total, name: p.itemName, detail: p.detail });
      if (p.done) {
        onChanged();
        window.setTimeout(() => setProgress(null), 2500);
      }
    });
    return () => {
      void un.then((fn) => fn());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [watchlist.id]);

  const counts = useMemo(() => ({
    P0: items.filter((i) => i.priority === "P0").length,
    P1: items.filter((i) => i.priority === "P1").length,
    P2: items.filter((i) => i.priority === "P2").length,
  }), [items]);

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

  async function runBatch() {
    setProbing(true);
    setError("");
    setNotice("");
    try {
      const result = await probeWatchlistBatch(watchlist.id);
      if (result.total === 0) {
        setNotice("当前没有到期需要摸底的条目");
      } else {
        setNotice(`已完成 ${result.succeeded} 项，失败 ${result.failed} 项`);
      }
      onChanged();
    } catch (e) {
      setError(String(e));
    } finally {
      setProbing(false);
    }
  }

  async function runProbe(item: WatchlistItem) {
    setProbeItemId(item.id);
    setError("");
    try {
      await probeWatchlistItem(item.id);
      onChanged();
    } catch (e) {
      setError(String(e));
    } finally {
      setProbeItemId(null);
    }
  }

  async function rollover(item: WatchlistItem) {
    if (!window.confirm(`把「${item.name}」滚动到下一届？`)) return;
    try {
      await rolloverWatchlistItem(item.id);
      onChanged();
    } catch (e) {
      setError(String(e));
    }
  }

  async function submitAdd() {
    if (!addForm.name.trim()) {
      setError("请填写竞赛名称");
      return;
    }
    setSavingAdd(true);
    setError("");
    try {
      await onAddItem({
        name: addForm.name.trim(),
        level: addForm.level.trim() || null,
        priority: addForm.priority,
        estimatedWindow: addForm.estimatedWindow.trim() || null,
      });
      setAddForm({ name: "", level: "", priority: "P1", estimatedWindow: "" });
      setAdding(false);
    } catch (e) {
      setError(String(e));
    } finally {
      setSavingAdd(false);
    }
  }

  return (
    <div className="watchlist-view">
      <header className="wl-header">
        <div>
          <h1>{watchlist.name}</h1>
          <p className="wl-sub">
            {watchlist.sourceFile ? `来源：${watchlist.sourceFile}` : "手动创建的清单"}
          </p>
        </div>
        <div className="wl-header-actions">
          <div className="wl-stats">
            <span className="wl-stat">总计 <b>{watchlist.itemCount}</b></span>
            <span className="wl-stat stat-p0">P0 重点 <b>{counts.P0}</b></span>
            <span className="wl-stat stat-p1">P1 关注 <b>{counts.P1}</b></span>
            <span className="wl-stat stat-p2">P2 备选 <b>{counts.P2}</b></span>
          </div>
          <button className="primary wl-addtochat" disabled={probing} onClick={() => void runBatch()} title="对到期条目分批联网摸底（最多 5 条）">
            {icon("probe")} {probing ? "摸底中…" : "分批摸底"}
          </button>
          <button className="ghost wl-addtochat" onClick={onAddToChat} title="把清单带进对话">
            {icon("chat")} 加入对话
          </button>
          <button className="ghost" onClick={() => void toggleStatus()} title={watchlist.status === "active" ? "暂停追踪" : "恢复追踪"}>
            {icon(watchlist.status === "active" ? "pause" : "play")}
            {watchlist.status === "active" ? "暂停追踪" : "恢复追踪"}
          </button>
          <button className="ghost" onClick={() => setAdding((v) => !v)} title="手动添加单条竞赛">
            {icon("plus")} 手动添加
          </button>
          <button className="danger" onClick={onDeleted} title="删除清单">
            {icon("trash")} 删除清单
          </button>
        </div>
      </header>

      {notice ? <p className="status">{notice}</p> : null}
      {error ? <p className="err">{error}</p> : null}

      {progress ? (
        <div className="wl-probe-bar">
          <div className="wl-probe-text">
            {progress.detail} · {progress.current}/{progress.total} · {progress.name}
          </div>
          <div className="wl-probe-track">
            <div style={{ width: `${progress.total ? Math.min(100, (progress.current / progress.total) * 100) : 0}%` }} />
          </div>
        </div>
      ) : null}

      {adding ? (
        <div className="wl-inline-add">
          <label className="field"><span>名称</span><input value={addForm.name} onChange={(e) => setAddForm({ ...addForm, name: e.target.value })} placeholder="竞赛名称" /></label>
          <label className="field"><span>级别</span><input value={addForm.level} onChange={(e) => setAddForm({ ...addForm, level: e.target.value })} placeholder="如：国家级" /></label>
          <label className="field"><span>分级</span>
            <select className={`wl-pri-select pri-${addForm.priority}`} value={addForm.priority} onChange={(e) => setAddForm({ ...addForm, priority: e.target.value as Priority })}>
              {PRIORITIES.map((p) => <option key={p} value={p}>{p}</option>)}
            </select>
          </label>
          <label className="field"><span>预计时间</span><input value={addForm.estimatedWindow} onChange={(e) => setAddForm({ ...addForm, estimatedWindow: e.target.value })} placeholder="如：每年3-4月" /></label>
          <div className="wl-inline-actions">
            <button className="primary" disabled={savingAdd} onClick={() => void submitAdd()}>{savingAdd ? "添加中…" : "确认"}</button>
            <button className="ghost" onClick={() => setAdding(false)}>取消</button>
          </div>
        </div>
      ) : null}

      <div className="wl-filters">
        <div className="chip-row">
          <span className="filter-label">分级</span>
          <button className={`filter-pill ${priorityFilter === "ALL" ? "on" : ""}`} onClick={() => setPriorityFilter("ALL")}>全部 <span className="pill-count">{items.length}</span></button>
          {PRIORITIES.map((p) => (
            <button key={p} className={`filter-pill pill-${p} ${priorityFilter === p ? "on" : ""}`} onClick={() => setPriorityFilter(p)}>
              {p} <span className="pill-count">{counts[p]}</span>
            </button>
          ))}
        </div>
        <div className="chip-row">
          <span className="filter-label">状态</span>
          <button className={`filter-pill ${stateFilter === "ALL" ? "on" : ""}`} onClick={() => setStateFilter("ALL")}>全部</button>
          {Object.entries(STATE_LABELS).map(([key, label]) => (
            <button key={key} className={`filter-pill ${stateFilter === key ? "on" : ""}`} onClick={() => setStateFilter(key)}>{label}</button>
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
            <button key={p} className="chip-btn" onClick={() => void applyBatch(p)}>设为 {p}</button>
          ))}
          <button className="ghost" onClick={() => setSelected(new Set())}>取消选择</button>
        </div>
      ) : null}

      <div className="wl-list">
        {filtered.length === 0 ? (
          <p className="hint">没有匹配的条目</p>
        ) : (
          filtered.map((item) => (
            <div className={`wl-card pri-${item.priority} ${selected.has(item.id) ? "selected" : ""}`} key={item.id}>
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
                {item.latestUpdate ? <div className="wl-update">进展：{item.latestUpdate}</div> : null}
                <div className="wl-card-sub">
                  {item.lastCheckedAt ? <span>上次核验 {item.lastCheckedAt.slice(5, 16)}</span> : null}
                  {item.nextCheckAt ? <span>下次巡检 {item.nextCheckAt.slice(0, 10)}</span> : null}
                  {!item.lastCheckedAt && !item.nextCheckAt ? <span>尚未核验，待摸底</span> : null}
                </div>
                {item.verifiedUrl ? (
                  <button className="wl-link" onClick={() => void openExternal(item.verifiedUrl!)} title="在新浏览器打开官网">
                    官网链接 {icon("external")}
                  </button>
                ) : null}
              </div>
              <div className="wl-card-actions">
                <button
                  className="wl-icon-btn"
                  title="立即核验"
                  disabled={probeItemId === item.id}
                  onClick={() => void runProbe(item)}
                >
                  {icon("probe")}
                </button>
                {item.state === "EXPIRED" ? (
                  <button className="wl-icon-btn" title="滚动至下一年" onClick={() => void rollover(item)}>
                    {icon("skip")}
                  </button>
                ) : null}
                <select
                  className={`wl-pri-select pri-${item.priority}`}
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
