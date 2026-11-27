import { useMemo, useRef, useState } from "react";
import { deleteRssFeed, discoverRssFromUrl, saveRssFeed, testRssFeed } from "../api/tauri";
import type { DiscoveredFeed, RssFeed } from "../types";
import { splitTerms } from "../types";

type Props = {
  feeds: RssFeed[];
  onChanged: () => void;
};

type Form = {
  id: number | null;
  name: string;
  url: string;
  tags: string;
  enabled: boolean;
};

const EMPTY_FORM: Form = { id: null, name: "", url: "", tags: "", enabled: true };

const MAIN_CATEGORIES = ["科技", "体育", "游戏", "政经", "娱乐"] as const;
type CategoryFilter = "全部" | (typeof MAIN_CATEGORIES)[number] | "其他";
type TestResult = { ok: boolean; text: string };

/** 将订阅源归入五大主类（科技/体育/游戏/政经/娱乐），未命中时归为「其他」 */
function classifyFeed(feed: RssFeed): (typeof MAIN_CATEGORIES)[number] | "其他" {
  const tags = feed.tags.map((t) => t.trim());
  for (const cat of MAIN_CATEGORIES) {
    if (tags.includes(cat)) return cat;
  }
  const joined = `${feed.name} ${tags.join(" ")}`.toLowerCase();
  if (/体育|足球|篮球|sport|athletic|nba|nfl|espn/.test(joined)) return "体育";
  if (/游戏|电竞|game|gaming|kotaku|polygon|ign|eurogamer|3dm/.test(joined)) return "游戏";
  if (/政经|政治|财经|金融|宏观|经济|politic|business|market|economist|见闻|第一财经/.test(joined)) {
    return "政经";
  }
  if (/娱乐|影视|综艺|电影|entertainment|hollywood|tmz|variety/.test(joined)) return "娱乐";
  if (
    /科技|ai|大模型|开源|工程|硬件|数码|半导体|学术|论文|arxiv|芯片|软件|极客|创投|tech|verge|wired|hacker|openai|nvidia|hugging/.test(
      joined
    )
  ) {
    return "科技";
  }
  return "其他";
}

export default function RssManager({ feeds, onChanged }: Props) {
  const [form, setForm] = useState<Form>(EMPTY_FORM);
  const [category, setCategory] = useState<CategoryFilter>("全部");
  const [keyword, setKeyword] = useState("");
  const [saving, setSaving] = useState(false);
  const [batching, setBatching] = useState(false);
  const [detecting, setDetecting] = useState(false);
  const [candidates, setCandidates] = useState<DiscoveredFeed[]>([]);
  const [testingId, setTestingId] = useState<number | null>(null);
  const [testResults, setTestResults] = useState<Record<number, TestResult>>({});
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");
  const formRef = useRef<HTMLDivElement | null>(null);

  const grouped = useMemo(() => {
    const map = new Map<string, RssFeed[]>();
    for (const cat of [...MAIN_CATEGORIES, "其他"]) {
      map.set(cat, []);
    }
    for (const feed of feeds) {
      const cat = classifyFeed(feed);
      map.get(cat)?.push(feed);
    }
    return map;
  }, [feeds]);

  const categoryTabs = useMemo(() => {
    const items: { id: CategoryFilter; label: string; count: number }[] = [
      { id: "全部", label: "全部", count: feeds.length },
      ...MAIN_CATEGORIES.map((cat) => ({
        id: cat as CategoryFilter,
        label: cat,
        count: grouped.get(cat)?.length ?? 0,
      })),
    ];
    const otherCount = grouped.get("其他")?.length ?? 0;
    if (otherCount > 0) {
      items.push({ id: "其他", label: "其他", count: otherCount });
    }
    return items;
  }, [feeds.length, grouped]);

  const visibleFeeds = useMemo(() => {
    const base =
      category === "全部" ? feeds : (grouped.get(category) ?? []);
    const q = keyword.trim().toLowerCase();
    if (!q) return base;
    return base.filter((feed) => {
      const hay = `${feed.name} ${feed.url} ${feed.tags.join(" ")}`.toLowerCase();
      return hay.includes(q);
    });
  }, [category, feeds, grouped, keyword]);

  const visibleSections = useMemo(() => {
    if (category !== "全部") {
      return [{ cat: category, list: visibleFeeds }];
    }
    const q = keyword.trim();
    if (q) {
      return [{ cat: `匹配结果`, list: visibleFeeds }];
    }
    const sections: { cat: string; list: RssFeed[] }[] = [];
    for (const cat of [...MAIN_CATEGORIES, "其他"]) {
      const list = grouped.get(cat) ?? [];
      if (list.length > 0) sections.push({ cat, list });
    }
    return sections;
  }, [category, grouped, keyword, visibleFeeds]);

  function edit(feed: RssFeed) {
    setForm({
      id: feed.id,
      name: feed.name,
      url: feed.url,
      tags: feed.tags.join(", "),
      enabled: feed.enabled,
    });
    setCandidates([]);
    setMessage("");
    setError("");
    formRef.current?.scrollIntoView({ behavior: "smooth", block: "nearest" });
  }

  function toggleQuickCategoryTag(cat: string) {
    const terms = splitTerms(form.tags);
    const exists = terms.includes(cat);
    const next = exists ? terms.filter((t) => t !== cat) : [cat, ...terms];
    setForm((current) => ({ ...current, tags: next.join(", ") }));
  }

  function applyCandidate(feed: DiscoveredFeed) {
    setForm((current) => ({
      ...current,
      url: feed.url,
      name: current.name.trim() ? current.name : feed.name,
      tags: current.tags.trim() ? current.tags : feed.tags.join(", "),
    }));
    setCandidates([]);
    setError("");
    const latest = feed.latestTitle ? ` · 最新：${feed.latestTitle}` : "";
    const subscribed = feed.alreadySubscribed ? "（已在订阅列表中）" : "";
    setMessage(`已探测到「${feed.name}」· 实测 ${feed.itemCount} 篇${latest}${subscribed}`);
  }

  async function detect() {
    const raw = form.url.trim();
    if (!raw) {
      setError("请先输入订阅地址或网站主页");
      return;
    }
    setDetecting(true);
    setCandidates([]);
    setMessage("");
    setError("");
    try {
      const found = await discoverRssFromUrl(raw);
      if (found.length === 1) {
        applyCandidate(found[0]);
      } else {
        setCandidates(found);
        setMessage(`探测到 ${found.length} 个可用订阅源，点击下方候选即可填入`);
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setDetecting(false);
    }
  }

  async function save() {
    if (!form.name.trim() || !form.url.trim()) {
      setError("名称与订阅地址不能为空");
      return;
    }
    setSaving(true);
    setMessage("");
    setError("");
    try {
      await saveRssFeed({
        id: form.id,
        name: form.name,
        url: form.url,
        tags: splitTerms(form.tags),
        enabled: form.enabled,
      });
      setForm(EMPTY_FORM);
      setCandidates([]);
      setTestResults({});
      setMessage("订阅源已保存");
      onChanged();
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  }

  async function toggle(feed: RssFeed, enabled: boolean) {
    setMessage("");
    setError("");
    try {
      await saveRssFeed({
        id: feed.id,
        name: feed.name,
        url: feed.url,
        tags: feed.tags,
        enabled,
      });
      onChanged();
    } catch (e) {
      setError(String(e));
    }
  }

  async function batchToggle(list: RssFeed[], enabled: boolean) {
    const targets = list.filter((feed) => feed.enabled !== enabled);
    if (targets.length === 0) return;
    setBatching(true);
    setMessage("");
    setError("");
    try {
      await Promise.all(
        targets.map((feed) =>
          saveRssFeed({
            id: feed.id,
            name: feed.name,
            url: feed.url,
            tags: feed.tags,
            enabled,
          })
        )
      );
      setMessage(`已${enabled ? "启用" : "停用"} ${targets.length} 个订阅源`);
      onChanged();
    } catch (e) {
      setError(String(e));
    } finally {
      setBatching(false);
    }
  }

  async function remove(feed: RssFeed) {
    if (!window.confirm(`确定删除订阅源「${feed.name}」？`)) return;
    setMessage("");
    setError("");
    try {
      await deleteRssFeed(feed.id);
      if (form.id === feed.id) setForm(EMPTY_FORM);
      setMessage("已删除");
      onChanged();
    } catch (e) {
      setError(String(e));
    }
  }

  async function test(feed: RssFeed) {
    setTestingId(feed.id);
    setMessage("");
    setError("");
    setTestResults((prev) => {
      const next = { ...prev };
      delete next[feed.id];
      return next;
    });
    try {
      const result = await testRssFeed(feed.url);
      const sample = result.firstTitle ? ` · ${result.firstTitle}` : "";
      setTestResults((prev) => ({
        ...prev,
        [feed.id]: {
          ok: true,
          text: `连通正常 · ${result.latencyMs}ms · 样本 ${result.sampleCount} 条${sample}`,
        },
      }));
    } catch (e) {
      setTestResults((prev) => ({
        ...prev,
        [feed.id]: { ok: false, text: String(e) },
      }));
    } finally {
      setTestingId(null);
    }
  }

  const formTags = splitTerms(form.tags);

  return (
    <div className="rss-manager">
      <div className="rss-form" ref={formRef}>
        <div className="rss-form-head">
          <span>{form.id == null ? "添加订阅源" : `编辑订阅源 · ${form.name || `#${form.id}`}`}</span>
          <div className="rss-quick-cats" aria-label="快捷分类标签">
            {MAIN_CATEGORIES.map((cat) => (
              <button
                key={cat}
                type="button"
                className={`rss-quick-cat${formTags.includes(cat) ? " on" : ""}`}
                onClick={() => toggleQuickCategoryTag(cat)}
              >
                {cat}
              </button>
            ))}
          </div>
        </div>

        <label className="doc-field">
          <span>订阅地址或网站主页</span>
          <div className="rss-url-row">
            <input
              value={form.url}
              onChange={(e) => {
                setForm({ ...form, url: e.currentTarget.value });
                if (candidates.length > 0) setCandidates([]);
              }}
              placeholder="粘贴 RSS/Atom 链接，或输入网站主页后点击自动探测"
            />
            <button
              type="button"
              className="nb-btn nb-btn-outline"
              onClick={() => void detect()}
              disabled={detecting || !form.url.trim()}
            >
              {detecting ? "探测中…" : "自动探测 RSS"}
            </button>
          </div>
        </label>

        <div className="mem-grid-2">
          <label className="doc-field">
            <span>名称</span>
            <input
              value={form.name}
              onChange={(e) => setForm({ ...form, name: e.currentTarget.value })}
              placeholder="例如 量子位 / The Verge"
            />
          </label>
          <label className="doc-field">
            <span>分类与标签（逗号分隔）</span>
            <input
              value={form.tags}
              onChange={(e) => setForm({ ...form, tags: e.currentTarget.value })}
              placeholder="例如 科技, 中国大陆, AI"
            />
          </label>
        </div>

        {candidates.length > 0 ? (
          <div className="rss-candidates">
            <div className="rss-candidates-head">
              <span>选择要填入的订阅源</span>
              <button
                type="button"
                className="link"
                onClick={() => setCandidates([])}
              >
                收起
              </button>
            </div>
            <ul className="rss-candidates-list">
              {candidates.map((item) => (
                <li key={item.url}>
                  <button
                    type="button"
                    className="rss-candidate-btn"
                    onClick={() => applyCandidate(item)}
                  >
                    <div className="rss-candidate-top">
                      <span className="rss-candidate-name">{item.name}</span>
                      <span className="rss-candidate-meta">
                        {item.itemCount} 篇
                        {item.alreadySubscribed ? " · 已订阅" : ""}
                      </span>
                    </div>
                    <div className="rss-candidate-url">{item.url}</div>
                    {item.latestTitle ? (
                      <div className="rss-candidate-latest">最新：{item.latestTitle}</div>
                    ) : null}
                  </button>
                </li>
              ))}
            </ul>
          </div>
        ) : null}

        {error ? <p className="err">{error}</p> : null}
        {message ? <p className="status">{message}</p> : null}

        <div className="settings-actions rss-form-actions">
          <button
            type="button"
            className="nb-btn nb-btn-primary"
            onClick={() => void save()}
            disabled={saving}
          >
            {saving ? "保存中…" : form.id == null ? "添加订阅源" : "保存修改"}
          </button>
          {form.id != null ? (
            <button
              type="button"
              className="nb-btn nb-btn-ghost"
              onClick={() => setForm(EMPTY_FORM)}
            >
              取消
            </button>
          ) : null}
        </div>
      </div>

      <div className="rss-toolbar">
        <div className="rss-cat-pills" role="tablist" aria-label="RSS 分类筛选">
          {categoryTabs.map((item) => (
            <button
              key={item.id}
              type="button"
              role="tab"
              aria-selected={category === item.id}
              className={`rss-cat-pill${category === item.id ? " on" : ""}`}
              onClick={() => setCategory(item.id)}
            >
              <span>{item.label}</span>
              <span className="rss-cat-count">{item.count}</span>
            </button>
          ))}
        </div>

        <div className="rss-toolbar-right">
          <input
            className="rss-filter-input"
            value={keyword}
            onChange={(e) => setKeyword(e.currentTarget.value)}
            placeholder="筛选名称或链接…"
          />
          {visibleFeeds.length > 0 ? (
            <div className="rss-batch-ops">
              <button
                type="button"
                className="mem-inline-link"
                disabled={batching}
                onClick={() => void batchToggle(visibleFeeds, true)}
              >
                全启
              </button>
              <button
                type="button"
                className="mem-inline-link"
                disabled={batching}
                onClick={() => void batchToggle(visibleFeeds, false)}
              >
                全停
              </button>
            </div>
          ) : null}
        </div>
      </div>

      <div className="rss-list">
        {visibleFeeds.length === 0 ? (
          <p className="hint">
            {feeds.length === 0 ? "还没有订阅源，可在上方新增。" : "当前分类或筛选条件下没有订阅源。"}
          </p>
        ) : (
          visibleSections.map((section) => {
            const enabledCount = section.list.filter((f) => f.enabled).length;
            return (
              <div className="rss-group" key={section.cat}>
                <div className="rss-group-head">
                  <span className="rss-group-title">{section.cat}</span>
                  <span className="rss-group-meta">
                    {enabledCount}/{section.list.length} 已启用
                  </span>
                </div>
                {section.list.map((feed) => (
                  <div className="rss-row" key={feed.id}>
                    <div className="rss-main">
                      <div className="rss-name">
                        {feed.name}
                        {feed.enabled ? null : <span className="badge muted">已停用</span>}
                      </div>
                      <div className="rss-url">{feed.url}</div>
                      {testResults[feed.id] ? (
                        testResults[feed.id].ok ? (
                          <div className="rss-test-result ok">{testResults[feed.id].text}</div>
                        ) : (
                          <details className="rss-test-result bad">
                            <summary>测试失败，点击查看详情</summary>
                            <div className="rss-test-detail">{testResults[feed.id].text}</div>
                          </details>
                        )
                      ) : null}
                      {feed.tags.length ? (
                        <div className="provider-tags">
                          {feed.tags.map((tag) => (
                            <span className="tag" key={tag}>
                              {tag}
                            </span>
                          ))}
                        </div>
                      ) : null}
                    </div>
                    <div className="rss-actions">
                      <label className="check">
                        <input
                          type="checkbox"
                          checked={feed.enabled}
                          onChange={(e) => void toggle(feed, e.currentTarget.checked)}
                        />
                        启用
                      </label>
                      <button className="link" onClick={() => edit(feed)}>
                        编辑
                      </button>
                      <button
                        className="link"
                        onClick={() => void test(feed)}
                        disabled={testingId === feed.id}
                      >
                        {testingId === feed.id ? "测试中…" : "测试"}
                      </button>
                      <button className="link" onClick={() => void remove(feed)}>
                        删除
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            );
          })
        )}
      </div>
    </div>
  );
}
