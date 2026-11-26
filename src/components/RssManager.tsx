import { useState } from "react";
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

export default function RssManager({ feeds, onChanged }: Props) {
  const [form, setForm] = useState<Form>(EMPTY_FORM);
  const [saving, setSaving] = useState(false);
  const [detecting, setDetecting] = useState(false);
  const [candidates, setCandidates] = useState<DiscoveredFeed[]>([]);
  const [testingId, setTestingId] = useState<number | null>(null);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");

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
    try {
      const result = await testRssFeed(feed.url);
      const sample = result.firstTitle ? ` · ${result.firstTitle}` : "";
      setMessage(
        `「${feed.name}」连通正常 · ${result.latencyMs}ms · 样本 ${result.sampleCount} 条${sample}`
      );
    } catch (e) {
      setError(String(e));
    } finally {
      setTestingId(null);
    }
  }

  return (
    <div className="rss-manager">
      <div className="rss-list">
        {feeds.length === 0 ? (
          <p className="hint">还没有订阅源，可在下方新增。</p>
        ) : (
          feeds.map((feed) => (
            <div className="rss-row" key={feed.id}>
              <div className="rss-main">
                <div className="rss-name">
                  {feed.name}
                  {feed.enabled ? null : <span className="badge muted">已停用</span>}
                </div>
                <div className="rss-url">{feed.url}</div>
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
                <button className="link" onClick={() => void test(feed)} disabled={testingId === feed.id}>
                  {testingId === feed.id ? "测试中…" : "测试"}
                </button>
                <button className="link" onClick={() => void remove(feed)}>
                  删除
                </button>
              </div>
            </div>
          ))
        )}
      </div>

      <div className="rss-form">
        <div className="mem-grid-2">
          <label className="doc-field">
            <span>名称</span>
            <input
              value={form.name}
              onChange={(e) => setForm({ ...form, name: e.currentTarget.value })}
              placeholder="例如 机器之心"
            />
          </label>
          <label className="doc-field">
            <span>标签（可选）</span>
            <input
              value={form.tags}
              onChange={(e) => setForm({ ...form, tags: e.currentTarget.value })}
              placeholder="AI, 论文"
            />
          </label>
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

        <div className="settings-actions">
          <button type="button" className="nb-btn nb-btn-primary" onClick={() => void save()} disabled={saving}>
            {saving ? "保存中…" : form.id == null ? "添加订阅源" : "保存修改"}
          </button>
          {form.id != null ? (
            <button type="button" className="nb-btn nb-btn-ghost" onClick={() => setForm(EMPTY_FORM)}>
              取消
            </button>
          ) : null}
        </div>
      </div>
    </div>
  );
}
