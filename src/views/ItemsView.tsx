import { useMemo, useState } from "react";
import { fetchArxiv, openExternal } from "../api/tauri";
import type { Item } from "../types";
import { SOURCE_LABEL } from "../types";

type Props = {
  items: Item[];
  total: number;
  onRefreshed: () => void;
};

export default function ItemsView({ items, total, onRefreshed }: Props) {
  const [keyword, setKeyword] = useState("");
  const [sourceFilter, setSourceFilter] = useState("ALL");
  const [fetchOpen, setFetchOpen] = useState(false);
  const [query, setQuery] = useState("large language model");
  const [loading, setLoading] = useState(false);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");

  const sources = useMemo(() => {
    const set = new Set<string>();
    items.forEach((item) => set.add(item.source));
    return Array.from(set);
  }, [items]);

  const filtered = useMemo(() => {
    const q = keyword.trim().toLowerCase();
    return items.filter((item) => {
      if (sourceFilter !== "ALL" && item.source !== sourceFilter) return false;
      if (!q) return true;
      return `${item.title} ${item.snippet} ${item.author}`.toLowerCase().includes(q);
    });
  }, [items, keyword, sourceFilter]);

  async function runFetch() {
    if (!query.trim()) return;
    setLoading(true);
    setStatus("");
    setError("");
    try {
      const result = await fetchArxiv(query, 20);
      setStatus(`抓取 ${result.fetched} 篇，新增 ${result.inserted} 篇`);
      onRefreshed();
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }

  return (
    <section className="items-view">
      <header className="ws-topbar">
        <div className="ws-topbar-left">
          <div className="ws-crumb">
            <span className="ws-crumb-current">情报库</span>
          </div>
          <span className="items-count-meta">
            共 {total} 条{total > items.length ? ` · 最近 ${items.length} 条` : ""}
          </span>
        </div>

        <div className="ws-topbar-right">
          <button
            type="button"
            className={`nb-btn nb-btn-ghost${fetchOpen ? " on" : ""}`}
            onClick={() => setFetchOpen((v) => !v)}
          >
            抓取 arXiv
          </button>
        </div>
      </header>

      <div className="page-doc">
        <header className="doc-head">
          <h1>情报库</h1>
        </header>

        {fetchOpen ? (
          <div className="items-fetch-bar">
            <input
              value={query}
              onChange={(e) => setQuery(e.currentTarget.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !loading) void runFetch();
              }}
              placeholder="输入英文检索词抓取 arXiv 论文，例如 large language model"
            />
            <button
              type="button"
              className="nb-btn nb-btn-primary"
              onClick={() => void runFetch()}
              disabled={loading || !query.trim()}
            >
              {loading ? "抓取中…" : "开始抓取"}
            </button>
          </div>
        ) : null}

        {status ? <p className="status">{status}</p> : null}
        {error ? <p className="err">{error}</p> : null}

        <div className="wl-toolbar items-toolbar">
          <div className="wl-tabs" role="tablist" aria-label="按来源筛选">
            <button
              type="button"
              role="tab"
              aria-selected={sourceFilter === "ALL"}
              className={`wl-tab-btn${sourceFilter === "ALL" ? " active" : ""}`}
              onClick={() => setSourceFilter("ALL")}
            >
              全部 <span className="wl-tab-num">{items.length}</span>
            </button>
            {sources.map((src) => (
              <button
                key={src}
                type="button"
                role="tab"
                aria-selected={sourceFilter === src}
                className={`wl-tab-btn${sourceFilter === src ? " active" : ""}`}
                onClick={() => setSourceFilter(src)}
              >
                {SOURCE_LABEL[src] ?? src}
              </button>
            ))}
          </div>

          <div className="wl-toolbar-right">
            <div className="wl-search-box">
              <svg
                className="icon"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.75"
                strokeLinecap="round"
                strokeLinejoin="round"
              >
                <circle cx="11" cy="11" r="7" />
                <path d="m16.5 16.5 4.5 4.5" />
              </svg>
              <input
                value={keyword}
                onChange={(e) => setKeyword(e.currentTarget.value)}
                placeholder="筛选标题、作者或摘要…"
              />
            </div>
          </div>
        </div>

        <ul className="items-flat-list">
          {filtered.map((item) => (
            <li key={item.id} className="items-flat-row">
              <button
                type="button"
                className="items-flat-title"
                onClick={() => void openExternal(item.url)}
              >
                {item.title}
              </button>
              <div className="items-flat-meta">
                <span className="brief-source-tag">
                  {SOURCE_LABEL[item.source] ?? item.source}
                </span>
                {item.author ? <span>{item.author}</span> : null}
                <span className="brief-date">{item.publishedAt.slice(0, 10)}</span>
              </div>
              {item.snippet ? <p className="items-flat-snippet">{item.snippet}</p> : null}
            </li>
          ))}
        </ul>

        {filtered.length === 0 ? (
          <p className="hint doc-empty">
            {items.length === 0 ? "情报库还是空的，运行一次任务或抓取 arXiv 试试。" : "没有匹配的内容。"}
          </p>
        ) : null}
      </div>
    </section>
  );
}
