import { useState } from "react";
import { fetchArxiv, openExternal } from "../api/tauri";
import type { Item } from "../types";
import { SOURCE_LABEL } from "../types";

type Props = {
  items: Item[];
  total: number;
  onRefreshed: () => void;
};

export default function ItemsView({ items, total, onRefreshed }: Props) {
  const [query, setQuery] = useState("large language model");
  const [loading, setLoading] = useState(false);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");

  async function runFetch() {
    setLoading(true);
    setStatus("");
    setError("");
    try {
      const result = await fetchArxiv(query, 20);
      setStatus(
        `抓取 ${result.fetched} 条，新增 ${result.inserted} 条，去重跳过 ${result.skipped} 条`
      );
      onRefreshed();
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }

  return (
    <section className="items-view">
      <section className="search">
        <input
          value={query}
          onChange={(e) => setQuery(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !loading) void runFetch();
          }}
          placeholder="输入英文检索词，例如 large language model"
        />
        <button onClick={() => void runFetch()} disabled={loading}>
          {loading ? "抓取中…" : "抓取"}
        </button>
      </section>

      {status ? <p className="status">{status}</p> : null}
      {error ? <p className="err">{error}</p> : null}
      <p className="count">
        库中共 {total} 条，当前显示最近 {items.length} 条
      </p>

      <ul className="list">
        {items.map((item) => (
          <li key={item.id} className="item">
            <button className="title" onClick={() => void openExternal(item.url)}>
              {item.title}
            </button>
            <div className="meta">
              <span className="badge">{SOURCE_LABEL[item.source] ?? item.source}</span>
              <span>{item.author || "未知作者"}</span>
              <span>{item.publishedAt.slice(0, 10)}</span>
            </div>
            <p className="snippet">{item.snippet}</p>
          </li>
        ))}
      </ul>

      {items.length === 0 ? <p className="empty">还没有条目，点上方“抓取”试试。</p> : null}
    </section>
  );
}
