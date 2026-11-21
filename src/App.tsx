import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import "./App.css";

type Item = {
  id: number;
  source: string;
  title: string;
  url: string;
  author: string;
  publishedAt: string;
  snippet: string;
};

type FetchResult = {
  fetched: number;
  inserted: number;
  skipped: number;
};

const SOURCE_LABEL: Record<string, string> = {
  arxiv: "arXiv",
  zhihu_site: "知乎站内",
  zhihu_global: "知乎全网",
};

export default function App() {
  const [query, setQuery] = useState("large language model");
  const [items, setItems] = useState<Item[]>([]);
  const [total, setTotal] = useState(0);
  const [loading, setLoading] = useState(false);
  const [status, setStatus] = useState("");
  const [error, setError] = useState("");

  async function refresh() {
    try {
      const list = await invoke<Item[]>("list_items", { limit: 100 });
      const count = await invoke<number>("count_items");
      setItems(list);
      setTotal(count);
    } catch (e) {
      setError(String(e));
    }
  }

  useEffect(() => {
    void refresh();
  }, []);

  async function runFetch() {
    setLoading(true);
    setError("");
    setStatus("");
    try {
      const result = await invoke<FetchResult>("fetch_arxiv", { query, limit: 20 });
      setStatus(
        `抓取 ${result.fetched} 条，新增 ${result.inserted} 条，去重跳过 ${result.skipped} 条`
      );
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }

  return (
    <main className="shell">
      <header>
        <h1>InteBuddy</h1>
        <p className="sub">M1 数据管道：arXiv 抓取 · 入库 · 去重</p>
      </header>

      <section className="search">
        <input
          value={query}
          onChange={(e) => setQuery(e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !loading) void runFetch();
          }}
          placeholder="输入英文检索词，例如 large language model"
        />
        <button onClick={runFetch} disabled={loading}>
          {loading ? "抓取中…" : "抓取"}
        </button>
      </section>

      {status ? <p className="status">{status}</p> : null}
      {error ? <p className="err">{error}</p> : null}
      <p className="count">库中共 {total} 条，当前显示最近 {items.length} 条</p>

      <ul className="list">
        {items.map((item) => (
          <li key={item.id} className="item">
            <button className="title" onClick={() => void openUrl(item.url)}>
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

      {items.length === 0 ? (
        <p className="empty">还没有条目，点上方“抓取”试试。</p>
      ) : null}
    </main>
  );
}
