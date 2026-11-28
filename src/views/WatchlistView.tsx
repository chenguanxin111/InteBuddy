import { useEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";
import type { ItemDraft, Priority, RssFeed, Watchlist, WatchlistItem } from "../types";
import { isFocusPriority } from "../types";
import {
  batchUpdatePriority,
  deleteWatchlistItem,
  listRssFeeds,
  listenWatchlistProgress,
  openExternal,
  probeWatchlistBatch,
  probeWatchlistItem,
  rolloverWatchlistItem,
  stopWatchlistProbe,
  toggleWatchlistStatus,
  updateWatchlistItem,
  updateWatchlistRssFeeds,
} from "../api/tauri";

type Props = {
  watchlist: Watchlist;
  items: WatchlistItem[];
  onChanged: () => void;
  onDeleted: () => void;
  onAddItem: (item: ItemDraft) => Promise<void>;
  onAddToChat: () => void;
};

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
    chat: (
      <path d="M20 15a3 3 0 0 1-3 3H9l-5 3v-5a3 3 0 0 1-1-2V6a3 3 0 0 1 3-3h11a3 3 0 0 1 3 3Z" />
    ),
    pause: <path d="M9 5v14M15 5v14" />,
    play: <path d="m8 5 11 7-11 7Z" />,
    trash: <path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13" />,
    plus: <path d="M12 5v14M5 12h14" />,
    external: (
      <>
        <path d="M14 4h6v6M20 4l-9 9" />
        <path d="M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5" />
      </>
    ),
    probe: (
      <>
        <circle cx="11" cy="11" r="7" />
        <path d="m16.5 16.5 4.5 4.5" />
      </>
    ),
    skip: (
      <>
        <path d="m4 6 7 6-7 6Z" />
        <path d="M14 6v12" />
      </>
    ),
  };
  return (
    <svg
      className="icon"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      {paths[name]}
    </svg>
  );
}

export default function WatchlistView({
  watchlist,
  items,
  onChanged,
  onDeleted,
  onAddItem,
  onAddToChat,
}: Props) {
  const [focusFilter, setFocusFilter] = useState<"ALL" | Priority>("ALL");
  const [stateFilter, setStateFilter] = useState<string>("ALL");
  const [keyword, setKeyword] = useState("");
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const [adding, setAdding] = useState(false);
  const [addForm, setAddForm] = useState({
    name: "",
    category: "",
    priority: "normal" as Priority,
    recurring: true,
    estimatedWindow: "",
  });
  const [savingAdd, setSavingAdd] = useState(false);
  const [probing, setProbing] = useState(false);
  const [probeItemId, setProbeItemId] = useState<number | null>(null);
  const [moreMenuOpen, setMoreMenuOpen] = useState(false);
  const moreMenuRef = useRef<HTMLDivElement>(null);

  const [allRss, setAllRss] = useState<RssFeed[]>([]);
  const [rssOpen, setRssOpen] = useState(false);
  const [savingRss, setSavingRss] = useState(false);

  const [progress, setProgress] = useState<{
    current: number;
    total: number;
    name: string;
    detail: string;
    done: boolean;
  } | null>(null);
  const [continuePrompt, setContinuePrompt] = useState<{
    remainingDue: number;
    detail: string;
  } | null>(null);

  useEffect(() => {
    setContinuePrompt(null);
    setProgress(null);
    setRssOpen(false);
    setSelected(new Set());
  }, [watchlist.id]);

  useEffect(() => {
    void listRssFeeds()
      .then((feeds) => setAllRss(feeds.filter((f) => f.enabled)))
      .catch(() => setAllRss([]));
  }, [watchlist.id]);

  useEffect(() => {
    if (!moreMenuOpen) return;
    function onDocDown(event: MouseEvent) {
      if (!moreMenuRef.current?.contains(event.target as Node)) {
        setMoreMenuOpen(false);
      }
    }
    document.addEventListener("mousedown", onDocDown);
    return () => document.removeEventListener("mousedown", onDocDown);
  }, [moreMenuOpen]);

  useEffect(() => {
    const un = listenWatchlistProgress((p) => {
      if (p.watchlistId !== watchlist.id) return;
      setProgress({
        current: p.current,
        total: p.total,
        name: p.itemName,
        detail: p.detail,
        done: p.done,
      });
      if (!p.done) {
        setProbing(true);
        setContinuePrompt(null);
        // 每核验完一条立刻刷新列表，实时看到状态跳变
        if (p.current > 0) onChanged();
      } else {
        setProbing(false);
        onChanged();
        if (p.autoPaused && (p.remainingDue ?? 0) > 0) {
          setContinuePrompt({
            remainingDue: p.remainingDue ?? 0,
            detail: p.detail,
          });
        } else {
          setContinuePrompt(null);
        }
        window.setTimeout(() => {
          setProgress((cur) => (cur?.done ? null : cur));
        }, 2600);
      }
    });
    return () => {
      void un.then((fn) => fn());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [watchlist.id]);

  const counts = useMemo(() => {
    const focus = items.filter((i) => isFocusPriority(i.priority)).length;
    return {
      focus,
      normal: items.length - focus,
    };
  }, [items]);

  const boundRssIds = watchlist.rssFeedIds ?? [];
  const boundRssNames = useMemo(
    () => allRss.filter((f) => boundRssIds.includes(f.id)).map((f) => f.name),
    [allRss, boundRssIds]
  );

  const filtered = useMemo(() => {
    return items.filter((item) => {
      const focused = isFocusPriority(item.priority);
      if (focusFilter === "focus" && !focused) return false;
      if (focusFilter === "normal" && focused) return false;
      if (stateFilter !== "ALL" && item.state !== stateFilter) return false;
      if (keyword.trim()) {
        const hay = `${item.name} ${item.category ?? ""} ${item.level ?? ""} ${
          item.organizer ?? ""
        } ${item.notes ?? ""}`.toLowerCase();
        if (!hay.includes(keyword.trim().toLowerCase())) return false;
      }
      return true;
    });
  }, [items, focusFilter, stateFilter, keyword]);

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

  async function toggleFocus(item: WatchlistItem) {
    const next: Priority = isFocusPriority(item.priority) ? "normal" : "focus";
    try {
      await updateWatchlistItem({ itemId: item.id, priority: next });
      onChanged();
    } catch (e) {
      setError(String(e));
    }
  }

  async function toggleBoundRss(feedId: number) {
    if (savingRss) return;
    const next = boundRssIds.includes(feedId)
      ? boundRssIds.filter((id) => id !== feedId)
      : [...boundRssIds, feedId];
    setSavingRss(true);
    setError("");
    try {
      await updateWatchlistRssFeeds(watchlist.id, next);
      onChanged();
    } catch (e) {
      setError(String(e));
    } finally {
      setSavingRss(false);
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
    setContinuePrompt(null);
    setError("");
    setNotice("");
    try {
      const result = await probeWatchlistBatch(watchlist.id, 5);
      if (result.total === 0) {
        setNotice("当前没有到期需要摸底的条目");
      } else if (result.remainingDue > 0) {
        setNotice(
          `本批已完成 ${result.succeeded} 项${
            result.failed > 0 ? `，失败 ${result.failed} 项` : ""
          }；还有 ${result.remainingDue} 项待摸底`
        );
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

  async function handleStopProbe() {
    try {
      await stopWatchlistProbe();
      setNotice("正在停止当前摸底批次…");
    } catch (e) {
      setError(String(e));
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
    if (!window.confirm(`把「${item.name}」滚动到下一周期？`)) return;
    try {
      await rolloverWatchlistItem(item.id);
      onChanged();
    } catch (e) {
      setError(String(e));
    }
  }

  async function submitAdd() {
    if (!addForm.name.trim()) {
      setError("请填写事件名称");
      return;
    }
    setSavingAdd(true);
    setError("");
    try {
      await onAddItem({
        name: addForm.name.trim(),
        category: addForm.category.trim() || null,
        priority: addForm.priority,
        recurring: addForm.recurring,
        estimatedWindow: addForm.estimatedWindow.trim() || null,
      });
      setAddForm({
        name: "",
        category: "",
        priority: "normal",
        recurring: true,
        estimatedWindow: "",
      });
      setAdding(false);
    } catch (e) {
      setError(String(e));
    } finally {
      setSavingAdd(false);
    }
  }

  return (
    <div className="watchlist-view">
      {/* 极简 44px Notion 风格顶栏：左侧完整清单名，右侧统一图标工具栏 */}
      <header className="ws-topbar">
        <div className="ws-topbar-left">
          <div className="ws-crumb">
            <span className="ws-crumb-current">{watchlist.name}</span>
            {watchlist.status === "paused" ? (
              <span className="nb-tag muted">已暂停</span>
            ) : null}
          </div>
        </div>

        <div className="ws-topbar-right ws-icon-toolbar">
          <button
            type="button"
            className={`nb-icon-btn nb-tip${probing ? " spinning" : ""}`}
            data-tip={probing ? "摸底中…" : "分批摸底（5 项）"}
            aria-label={probing ? "摸底中" : "分批摸底"}
            disabled={probing}
            onClick={() => void runBatch()}
          >
            {probing ? (
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9">
                <path d="M21 12a9 9 0 1 1-3.2-6.9" strokeLinecap="round" />
              </svg>
            ) : (
              icon("probe")
            )}
          </button>

          <button
            type="button"
            className={`nb-icon-btn nb-tip${adding ? " active" : ""}`}
            data-tip="添加事件"
            aria-label="添加事件"
            onClick={() => setAdding((v) => !v)}
          >
            {icon("plus")}
          </button>

          <span className="ws-toolbar-sep" aria-hidden="true" />

          <button
            type="button"
            className="nb-icon-btn nb-tip"
            data-tip="加入对话"
            aria-label="加入对话"
            onClick={onAddToChat}
          >
            <svg
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.75"
              strokeLinecap="round"
              strokeLinejoin="round"
            >
              <path d="M20 15a3 3 0 0 1-3 3H9l-5 3v-5a3 3 0 0 1-1-2V6a3 3 0 0 1 3-3h11a3 3 0 0 1 3 3Z" />
              <path d="M12 8v5M9.5 10.5h5" />
            </svg>
          </button>

          <div className="nb-menu-anchor" ref={moreMenuRef}>
            <button
              type="button"
              className={`nb-icon-btn nb-tip${moreMenuOpen ? " active" : ""}`}
              data-tip="更多"
              aria-label="更多操作"
              onClick={() => setMoreMenuOpen((v) => !v)}
            >
              <svg viewBox="0 0 16 16" fill="currentColor" width="14" height="14">
                <circle cx="3.5" cy="8" r="1.2" />
                <circle cx="8" cy="8" r="1.2" />
                <circle cx="12.5" cy="8" r="1.2" />
              </svg>
            </button>
            {moreMenuOpen ? (
              <div className="nb-menu">
                <button
                  type="button"
                  className="nb-menu-item"
                  onClick={() => {
                    setMoreMenuOpen(false);
                    void toggleStatus();
                  }}
                >
                  {watchlist.status === "active" ? "暂停追踪" : "恢复追踪"}
                </button>
                <button
                  type="button"
                  className="nb-menu-item danger"
                  onClick={() => {
                    setMoreMenuOpen(false);
                    onDeleted();
                  }}
                >
                  删除清单
                </button>
              </div>
            ) : null}
          </div>
        </div>
      </header>

      <div className="wl-body">
        <div className="wl-page-head">
          <h1>{watchlist.name}</h1>
          <div className="wl-meta-strip">
            <span>
              {watchlist.sourceFile ? `来源：${watchlist.sourceFile}` : "手动创建的清单"}
            </span>
            <span className="meta-dot">·</span>
            <span>共 {watchlist.itemCount} 项（全量追踪）</span>
            <span className="meta-dot">·</span>
            <span className="wl-stat-inline">★ 重点关注 {counts.focus}</span>
            {allRss.length > 0 ? (
              <>
                <span className="meta-dot">·</span>
                <button
                  type="button"
                  className={`brief-trace-toggle${rssOpen ? " open" : ""}`}
                  onClick={() => setRssOpen((v) => !v)}
                  aria-expanded={rssOpen}
                >
                  RSS 源（{boundRssNames.length}）{rssOpen ? "▴" : "▾"}
                </button>
              </>
            ) : null}
          </div>

          {rssOpen && allRss.length > 0 ? (
            <div className="wl-rss-bind-box">
              <div className="wl-rss-bind-head">
                <span className="wl-rss-bind-label">
                  本清单专属 RSS 追踪源（{boundRssNames.length} 个）：
                </span>
                <span className="wl-rss-bind-names">
                  {boundRssNames.length > 0
                    ? boundRssNames.join("、")
                    : "未绑定（将直接使用联网检索与官网直抓）"}
                </span>
              </div>
              <div className="wl-rss-chip-grid">
                {allRss.map((feed) => {
                  const active = boundRssIds.includes(feed.id);
                  return (
                    <button
                      key={feed.id}
                      type="button"
                      disabled={savingRss}
                      className={`wl-rss-chip${active ? " on" : ""}`}
                      onClick={() => void toggleBoundRss(feed.id)}
                      title={feed.tags.join(" · ") || feed.url}
                    >
                      {feed.name}
                    </button>
                  );
                })}
              </div>
            </div>
          ) : null}
        </div>

        {notice ? <p className="status">{notice}</p> : null}
        {error ? <p className="err">{error}</p> : null}

        {progress ? (
          <div className="wl-probe-bar">
            <div className="wl-probe-head">
              <div className="wl-probe-text">
                {progress.detail}
                {progress.total > 0 ? ` · ${progress.current}/${progress.total}` : ""}
                {progress.name ? ` · ${progress.name}` : ""}
              </div>
              {!progress.done ? (
                <button
                  type="button"
                  className="wl-probe-stop"
                  onClick={() => void handleStopProbe()}
                >
                  停止摸底
                </button>
              ) : null}
            </div>
            <div className="wl-probe-track">
              <div
                style={{
                  width: `${
                    progress.total ? Math.min(100, (progress.current / progress.total) * 100) : 0
                  }%`,
                }}
              />
            </div>
          </div>
        ) : null}

        {continuePrompt && !probing ? (
          <div className="wl-continue-banner">
            <div className="wl-continue-text">{continuePrompt.detail}</div>
            <div className="wl-continue-actions">
              <button
                type="button"
                className="nb-btn nb-btn-primary"
                onClick={() => void runBatch()}
              >
                继续摸底（下一批 5 项）
              </button>
              <button
                type="button"
                className="nb-btn nb-btn-ghost"
                onClick={() => setContinuePrompt(null)}
              >
                稍后由后台巡检
              </button>
            </div>
          </div>
        ) : null}

        {adding ? (
          <div className="wl-inline-add">
            <label className="field">
              <span>事件名称</span>
              <input
                value={addForm.name}
                onChange={(e) => setAddForm({ ...addForm, name: e.target.value })}
                placeholder="如：NeurIPS 论文截稿 / WWDC 2026"
              />
            </label>
            <label className="field">
              <span>事件类型</span>
              <input
                value={addForm.category}
                onChange={(e) => setAddForm({ ...addForm, category: e.target.value })}
                placeholder="如：学术会议 / 发布会 / 考试"
              />
            </label>
            <label className="field">
              <span>关注度</span>
              <select
                value={addForm.priority}
                onChange={(e) =>
                  setAddForm({ ...addForm, priority: e.target.value as Priority })
                }
              >
                <option value="focus">★ 重点关注</option>
                <option value="normal">普通追踪</option>
              </select>
            </label>
            <label className="field">
              <span>周期</span>
              <select
                value={addForm.recurring ? "recurring" : "once"}
                onChange={(e) =>
                  setAddForm({ ...addForm, recurring: e.target.value === "recurring" })
                }
              >
                <option value="recurring">年度循环</option>
                <option value="once">一次性节点</option>
              </select>
            </label>
            <label className="field">
              <span>预计时间</span>
              <input
                value={addForm.estimatedWindow}
                onChange={(e) => setAddForm({ ...addForm, estimatedWindow: e.target.value })}
                placeholder="如：每年5月 / 2026年Q3"
              />
            </label>
            <div className="wl-inline-actions">
              <button
                type="button"
                className="nb-btn nb-btn-primary"
                disabled={savingAdd}
                onClick={() => void submitAdd()}
              >
                {savingAdd ? "添加中…" : "确认"}
              </button>
              <button
                type="button"
                className="nb-btn nb-btn-ghost"
                onClick={() => setAdding(false)}
              >
                取消
              </button>
            </div>
          </div>
        ) : null}

        {/* 单行 Notion Database 过滤工具栏 */}
        <div className="wl-toolbar">
          <div className="wl-tabs" role="tablist" aria-label="按关注度筛选">
            <button
              type="button"
              role="tab"
              aria-selected={focusFilter === "ALL"}
              className={`wl-tab-btn${focusFilter === "ALL" ? " active" : ""}`}
              onClick={() => setFocusFilter("ALL")}
            >
              全部 <span className="wl-tab-num">{items.length}</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={focusFilter === "focus"}
              className={`wl-tab-btn${focusFilter === "focus" ? " active" : ""}`}
              onClick={() => setFocusFilter("focus")}
            >
              ★ 重点关注 <span className="wl-tab-num">{counts.focus}</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={focusFilter === "normal"}
              className={`wl-tab-btn${focusFilter === "normal" ? " active" : ""}`}
              onClick={() => setFocusFilter("normal")}
            >
              普通追踪 <span className="wl-tab-num">{counts.normal}</span>
            </button>
          </div>

          <div className="wl-toolbar-right">
            <select
              className="wl-state-select"
              value={stateFilter}
              onChange={(e) => setStateFilter(e.target.value)}
              aria-label="按状态筛选"
            >
              <option value="ALL">全部状态</option>
              {Object.entries(STATE_LABELS).map(([key, label]) => (
                <option key={key} value={key}>
                  {label}
                </option>
              ))}
            </select>

            <div className="wl-search-box">
              {icon("probe")}
              <input
                value={keyword}
                onChange={(e) => setKeyword(e.target.value)}
                placeholder="筛选名称、类型、主办方…"
              />
            </div>
          </div>
        </div>

        {selected.size > 0 ? (
          <div className="wl-batch">
            <span>已选 {selected.size} 项</span>
            <div className="wl-batch-actions">
              <button
                type="button"
                className="nb-btn nb-btn-outline"
                onClick={() => void applyBatch("focus")}
              >
                设为重点关注
              </button>
              <button
                type="button"
                className="nb-btn nb-btn-outline"
                onClick={() => void applyBatch("normal")}
              >
                设为普通追踪
              </button>
              <button
                type="button"
                className="nb-btn nb-btn-ghost"
                onClick={() => setSelected(new Set())}
              >
                取消
              </button>
            </div>
          </div>
        ) : null}

        {/* 紧凑无框数据库行列表 */}
        <div className="wl-rows">
          {filtered.length === 0 ? (
            <p className="hint wl-empty-hint">没有匹配的条目。</p>
          ) : (
            filtered.map((item) => {
              const focused = isFocusPriority(item.priority);
              const subtitleParts = [
                item.category,
                item.level,
                item.organizer,
                item.recurring ? null : "一次性",
              ].filter(Boolean);
              const dateText = item.exactDeadline
                ? `截止 ${item.exactDeadline}`
                : item.estimatedWindow
                  ? `预计 ${item.estimatedWindow}`
                  : "时间待摸底";
              return (
                <div
                  className={`wl-row${selected.has(item.id) ? " selected" : ""}${
                    focused ? " is-focused" : ""
                  }`}
                  key={item.id}
                >
                  <div className="wl-row-left">
                    <input
                      type="checkbox"
                      checked={selected.has(item.id)}
                      onChange={() => toggleSelect(item.id)}
                      title="选择该条目"
                    />
                    <button
                      type="button"
                      className={`wl-star-btn${focused ? " on" : ""}`}
                      onClick={() => void toggleFocus(item)}
                      title={focused ? "重点关注（点击取消）" : "普通追踪（点击设为重点关注）"}
                      aria-label={focused ? "取消重点关注" : "设为重点关注"}
                    >
                      {focused ? "★" : "☆"}
                    </button>
                  </div>

                  <div className="wl-row-main">
                    <div className="wl-row-head">
                      <span className="wl-row-title">{item.name}</span>
                      {focused ? <span className="wl-focus-pill">重点关注</span> : null}
                      <span className={`wl-state-dot state-${item.state.toLowerCase()}`}>
                        {STATE_LABELS[item.state] ?? item.state}
                      </span>
                    </div>

                    <div className="wl-row-meta-line">
                      {subtitleParts.length > 0 ? (
                        <span>{subtitleParts.join(" · ")}</span>
                      ) : null}
                      {subtitleParts.length > 0 ? <span className="meta-dot">·</span> : null}
                      <span className="wl-row-date">{dateText}</span>
                      {item.verifiedUrl ? (
                        <>
                          <span className="meta-dot">·</span>
                          <button
                            type="button"
                            className="wl-row-ext"
                            onClick={() => void openExternal(item.verifiedUrl!)}
                            title="在新浏览器打开官网"
                          >
                            官网 {icon("external")}
                          </button>
                        </>
                      ) : null}
                    </div>

                    {item.latestUpdate ? (
                      <div className="wl-row-desc">{item.latestUpdate}</div>
                    ) : item.triageReason ? (
                      <div className="wl-row-desc muted">{item.triageReason}</div>
                    ) : null}

                    <div className="wl-row-audit">
                      {item.triageReason && item.latestUpdate ? (
                        <span className="wl-row-reason-inline" title={item.triageReason}>
                          AI：{item.triageReason}
                        </span>
                      ) : null}
                      {item.lastCheckedAt ? (
                        <span>上次核验 {item.lastCheckedAt.slice(5, 16)}</span>
                      ) : null}
                      {item.nextCheckAt ? (
                        <span>下次巡检 {item.nextCheckAt.slice(0, 10)}</span>
                      ) : null}
                      {!item.lastCheckedAt && !item.nextCheckAt ? (
                        <span>尚未核验</span>
                      ) : null}
                    </div>
                  </div>

                  {/* 悬停浮出操作胶囊 */}
                  <div className="wl-row-hover-actions">
                    <button
                      type="button"
                      className="nb-icon-btn nb-tip"
                      data-tip="立即核验"
                      aria-label="立即核验"
                      disabled={probeItemId === item.id}
                      onClick={() => void runProbe(item)}
                    >
                      {icon("probe")}
                    </button>
                    {item.state === "EXPIRED" && item.recurring ? (
                      <button
                        type="button"
                        className="nb-icon-btn nb-tip"
                        data-tip="滚动至下一周期"
                        aria-label="滚动至下一周期"
                        onClick={() => void rollover(item)}
                      >
                        {icon("skip")}
                      </button>
                    ) : null}
                    <button
                      type="button"
                      className="nb-icon-btn nb-tip danger"
                      data-tip="删除"
                      aria-label="删除条目"
                      onClick={() => void removeItem(item)}
                    >
                      ×
                    </button>
                  </div>
                </div>
              );
            })
          )}
        </div>
      </div>
    </div>
  );
}
