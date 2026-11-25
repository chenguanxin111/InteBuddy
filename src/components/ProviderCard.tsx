import { useEffect, useState } from "react";
import { saveProviderConfig, testProvider } from "../api/tauri";
import type { ProviderMeta } from "../types";

type Props = {
  meta: ProviderMeta;
  onChanged: () => void;
};

const LANGUAGE_LABEL: Record<string, string> = {
  zh: "中文",
  en: "英文",
};

export default function ProviderCard({ meta, onChanged }: Props) {
  const [apiKey, setApiKey] = useState("");
  const [domains, setDomains] = useState(meta.domains);
  const [searchDb, setSearchDb] = useState(meta.searchDb || "realtime");
  const [searchDepth, setSearchDepth] = useState(meta.searchDepth || "basic");
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [message, setMessage] = useState("");
  const [error, setError] = useState("");

  useEffect(() => {
    setDomains(meta.domains);
    setSearchDb(meta.searchDb || "realtime");
    setSearchDepth(meta.searchDepth || "basic");
    setApiKey("");
  }, [meta.id, meta.domains, meta.searchDb, meta.searchDepth]);

  const status = meta.builtin ? "内置可用" : meta.configured ? "已配置" : "未配置";
  const statusClass = meta.builtin || meta.configured ? "badge ok" : "badge muted";
  const showKey = meta.requiresKey && meta.id !== "zhihu_global";
  const supportsDomains = meta.capabilities.supportsDomainFilter;
  // arXiv / RSS 这类没有额外表单项的卡片只需要启用开关与测试按钮
  const needsSave =
    showKey || supportsDomains || meta.id === "zhihu_global" || meta.id === "tavily";

  async function toggleEnabled(next: boolean) {
    setSaving(true);
    setMessage("");
    setError("");
    try {
      await saveProviderConfig(meta.id, next);
      setMessage(next ? "已启用" : "已停用");
      onChanged();
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  }

  async function persist(): Promise<boolean> {
    setSaving(true);
    setError("");
    try {
      await saveProviderConfig(
        meta.id,
        meta.enabled,
        showKey ? apiKey : undefined,
        supportsDomains ? domains : undefined,
        meta.id === "zhihu_global" ? searchDb : undefined,
        meta.id === "tavily" ? searchDepth : undefined
      );
      setApiKey("");
      onChanged();
      return true;
    } catch (e) {
      setError(String(e));
      return false;
    } finally {
      setSaving(false);
    }
  }

  async function save() {
    setMessage("");
    if (await persist()) setMessage("已保存");
  }

  async function runTest() {
    setTesting(true);
    setMessage("");
    setError("");
    try {
      const dirty =
        (showKey && apiKey.trim().length > 0) ||
        (supportsDomains && domains.trim() !== meta.domains.trim()) ||
        (meta.id === "zhihu_global" && searchDb !== (meta.searchDb || "realtime")) ||
        (meta.id === "tavily" && searchDepth !== (meta.searchDepth || "basic"));

      // 用户刚填了密钥或改了域名就直接点测试时，先自动保存，避免测到旧配置
      if (dirty) {
        if (!(await persist())) return;
        setMessage("已先保存配置，正在测试…");
      }

      const result = await testProvider(meta.id);
      const sample = result.firstTitle ? ` · ${result.firstTitle}` : "";
      setMessage(`连通正常 · ${result.latencyMs}ms · 样本 ${result.sampleCount} 条${sample}`);
    } catch (e) {
      setError(String(e));
    } finally {
      setTesting(false);
    }
  }

  return (
    <article className="provider-card">
      <div className="provider-head">
        <div>
          <h4>{meta.name}</h4>
          <p className="hint">{meta.description}</p>
        </div>
        <label className="check provider-switch">
          <input
            type="checkbox"
            checked={meta.enabled}
            disabled={saving}
            onChange={(e) => void toggleEnabled(e.currentTarget.checked)}
          />
          启用
        </label>
      </div>

      <div className="provider-tags">
        <span className={statusClass}>{status}</span>
        {meta.capabilities.supportsTimeFilter ? <span className="tag">时间过滤</span> : null}
        {meta.capabilities.supportsDomainFilter ? <span className="tag">域名白名单</span> : null}
        {meta.capabilities.languages.map((language) => (
          <span className="tag" key={language}>
            {LANGUAGE_LABEL[language] ?? language}
          </span>
        ))}
        {meta.capabilities.dailyQuota ? (
          <span className="tag">
            直答深挖 {meta.dailyUsed ?? 0}/{meta.capabilities.dailyQuota}
          </span>
        ) : null}
      </div>

      {showKey ? (
        <label className="doc-field">
          <span>API Key</span>
          <input
            type="password"
            value={apiKey}
            onChange={(e) => setApiKey(e.currentTarget.value)}
            placeholder={meta.keyHint ? `已保存 ${meta.keyHint}，留空保持不变` : "尚未配置"}
          />
        </label>
      ) : null}

      {meta.id === "zhihu_global" ? (
        <p className="hint">
          与「知乎站内」共用密钥{meta.keyHint ? `（${meta.keyHint}）` : "，请在知乎站内配置"}
        </p>
      ) : null}

      {supportsDomains ? (
        <label className="doc-field">
          <span>限定域名（可选，逗号分隔）</span>
          <input
            value={domains}
            onChange={(e) => setDomains(e.currentTarget.value)}
            placeholder="例如 zhihu.com, arxiv.org"
          />
        </label>
      ) : null}

      {meta.id === "zhihu_global" ? (
        <label className="doc-field">
          <span>检索范围</span>
          <select value={searchDb} onChange={(e) => setSearchDb(e.currentTarget.value)}>
            <option value="realtime">实时库</option>
            <option value="all">全库</option>
          </select>
        </label>
      ) : null}

      {meta.id === "tavily" ? (
        <label className="doc-field">
          <span>搜索深度</span>
          <select value={searchDepth} onChange={(e) => setSearchDepth(e.currentTarget.value)}>
            <option value="basic">标准</option>
            <option value="advanced">深度</option>
          </select>
        </label>
      ) : null}

      {error ? <p className="err">{error}</p> : null}
      {message ? <p className="status">{message}</p> : null}

      <div className="provider-actions">
        {needsSave ? (
          <button type="button" className="nb-btn nb-btn-primary" onClick={() => void save()} disabled={saving}>
            {saving ? "保存中…" : "保存"}
          </button>
        ) : null}
        <button type="button" className="nb-btn nb-btn-outline" onClick={() => void runTest()} disabled={testing}>
          {testing ? "测试中…" : "测试连接"}
        </button>
      </div>
    </article>
  );
}
