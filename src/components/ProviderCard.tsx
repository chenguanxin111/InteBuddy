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

const METERED_PROVIDERS = new Set(["brightdata", "tavily", "exa"]);

function quotaToneClass(used: number, limit: number): string {
  if (limit <= 0) return "tag tag-quota";
  if (used >= limit) return "tag tag-quota tag-danger";
  if (used / limit >= 0.8) return "tag tag-quota tag-warn";
  return "tag tag-quota";
}

function parseNonNegInt(raw: string, fallback: number): number {
  const trimmed = raw.trim();
  if (!trimmed) return 0;
  const parsed = Number.parseInt(trimmed, 10);
  if (!Number.isFinite(parsed) || parsed < 0) return fallback;
  return parsed;
}

export default function ProviderCard({ meta, onChanged }: Props) {
  const [apiKey, setApiKey] = useState("");
  const [domains, setDomains] = useState(meta.domains);
  const [searchDb, setSearchDb] = useState(meta.searchDb || "realtime");
  const [searchDepth, setSearchDepth] = useState(meta.searchDepth || "basic");
  const [zone, setZone] = useState(meta.zone || "serp_api1");
  const [searchMode, setSearchMode] = useState(meta.searchMode || "news");
  const [monthlyQuota, setMonthlyQuota] = useState(String(meta.monthlyQuota ?? 0));
  const [dailyQuotaLimit, setDailyQuotaLimit] = useState(String(meta.dailyQuotaLimit ?? 0));
  const [perTaskLimit, setPerTaskLimit] = useState(String(meta.perTaskLimit ?? 0));
  const [saving, setSaving] = useState(false);
  const [testing, setTesting] = useState(false);
  const [message, setMessage] = useState("");
  const [messageOk, setMessageOk] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    setDomains(meta.domains);
    setSearchDb(meta.searchDb || "realtime");
    setSearchDepth(meta.searchDepth || "basic");
    setZone(meta.zone || "serp_api1");
    setSearchMode(meta.searchMode || "news");
    setMonthlyQuota(String(meta.monthlyQuota ?? 0));
    setDailyQuotaLimit(String(meta.dailyQuotaLimit ?? 0));
    setPerTaskLimit(String(meta.perTaskLimit ?? 0));
    setApiKey("");
  }, [
    meta.id,
    meta.domains,
    meta.searchDb,
    meta.searchDepth,
    meta.zone,
    meta.searchMode,
    meta.monthlyQuota,
    meta.dailyQuotaLimit,
    meta.perTaskLimit,
  ]);

  const status = meta.builtin ? "内置可用" : meta.configured ? "已配置" : "未配置";
  const statusClass = meta.builtin || meta.configured ? "badge ok" : "badge muted";
  const showKey = meta.requiresKey && meta.id !== "zhihu_global";
  const supportsDomains = meta.capabilities.supportsDomainFilter;
  const isBrightData = meta.id === "brightdata";
  const isMetered = METERED_PROVIDERS.has(meta.id);
  // arXiv / RSS / Google 新闻这类没有额外表单项的卡片只需要启用开关与测试按钮
  const needsSave =
    showKey ||
    supportsDomains ||
    meta.id === "zhihu_global" ||
    meta.id === "tavily" ||
    isBrightData ||
    isMetered;

  const parsedMonthly = parseNonNegInt(monthlyQuota, meta.monthlyQuota ?? 0);
  const parsedDaily = parseNonNegInt(dailyQuotaLimit, meta.dailyQuotaLimit ?? 0);
  const parsedPerTask = parseNonNegInt(perTaskLimit, meta.perTaskLimit ?? 0);

  async function toggleEnabled(next: boolean) {
    setSaving(true);
    setMessage("");
    setMessageOk(false);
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
        meta.id === "tavily" ? searchDepth : undefined,
        isBrightData || isMetered
          ? {
              zone: isBrightData ? zone.trim() || "serp_api1" : undefined,
              searchMode: isBrightData ? searchMode : undefined,
              monthlyQuota: isMetered ? parsedMonthly : undefined,
              dailyQuotaLimit: isMetered ? parsedDaily : undefined,
              perTaskLimit: isMetered ? parsedPerTask : undefined,
            }
          : undefined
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
    setMessageOk(false);
    if (await persist()) setMessage("已保存");
  }

  async function runTest() {
    setTesting(true);
    setMessage("");
    setMessageOk(false);
    setError("");
    try {
      const dirty =
        (showKey && apiKey.trim().length > 0) ||
        (supportsDomains && domains.trim() !== meta.domains.trim()) ||
        (meta.id === "zhihu_global" && searchDb !== (meta.searchDb || "realtime")) ||
        (meta.id === "tavily" && searchDepth !== (meta.searchDepth || "basic")) ||
        (isBrightData &&
          ((zone.trim() || "serp_api1") !== (meta.zone || "serp_api1") ||
            searchMode !== (meta.searchMode || "news"))) ||
        (isMetered &&
          (parsedMonthly !== (meta.monthlyQuota ?? 0) ||
            parsedDaily !== (meta.dailyQuotaLimit ?? 0) ||
            parsedPerTask !== (meta.perTaskLimit ?? 0)));

      // 用户刚填了密钥、改了域名/Zone/模式或配额就直接点测试时，先自动保存，避免测到旧配置
      if (dirty) {
        if (!(await persist())) return;
        setMessage("已先保存配置，正在测试…");
      }

      const result = await testProvider(meta.id);
      const sample = result.firstTitle ? ` · ${result.firstTitle}` : "";
      setMessageOk(true);
      setMessage(`连通正常 · ${result.latencyMs}ms · 样本 ${result.sampleCount} 条${sample}`);
      // 刷新卡片上的实时用量徽标
      if (isMetered) onChanged();
    } catch (e) {
      setMessageOk(false);
      setError(String(e));
    } finally {
      setTesting(false);
    }
  }

  const dailyUsed = meta.dailySearchUsed ?? 0;
  const monthlyUsed = meta.monthlySearchUsed ?? 0;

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
          <span className="tag tag-quota">
            直答深挖 {meta.dailyUsed ?? 0}/{meta.capabilities.dailyQuota}
          </span>
        ) : null}
        {isMetered ? (
          <>
            <span className={quotaToneClass(dailyUsed, meta.dailyQuotaLimit)}>
              {meta.dailyQuotaLimit > 0
                ? `今日 ${dailyUsed}/${meta.dailyQuotaLimit}`
                : `今日已用 ${dailyUsed}（不限）`}
            </span>
            <span className={quotaToneClass(monthlyUsed, meta.monthlyQuota)}>
              {meta.monthlyQuota > 0
                ? `本月 ${monthlyUsed}/${meta.monthlyQuota}`
                : `本月已用 ${monthlyUsed}（不限）`}
            </span>
          </>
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

      {isBrightData ? (
        <div className="provider-row-2">
          <label className="doc-field">
            <span>Zone 名称</span>
            <input
              value={zone}
              onChange={(e) => setZone(e.currentTarget.value)}
              placeholder="serp_api1"
            />
          </label>
          <label className="doc-field">
            <span>检索模式</span>
            <select value={searchMode} onChange={(e) => setSearchMode(e.currentTarget.value)}>
              <option value="news">Google 新闻优先</option>
              <option value="web">Google 网页搜索</option>
            </select>
          </label>
        </div>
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
            placeholder={
              isBrightData
                ? "例如 reuters.com, techcrunch.com"
                : "例如 zhihu.com, arxiv.org"
            }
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

      {isMetered ? (
        <div className="provider-quota-box">
          <div className="provider-quota-head">
            <span>配额保护</span>
            <span className="provider-quota-tip">0 为不限 · 超额自动切换</span>
          </div>
          <div className="provider-quota-grid">
            <label className="doc-field provider-quota-field">
              <span>月配额</span>
              <input
                type="number"
                min={0}
                step={1}
                value={monthlyQuota}
                onChange={(e) => setMonthlyQuota(e.currentTarget.value)}
              />
            </label>
            <label className="doc-field provider-quota-field">
              <span>日上限</span>
              <input
                type="number"
                min={0}
                step={1}
                value={dailyQuotaLimit}
                onChange={(e) => setDailyQuotaLimit(e.currentTarget.value)}
              />
            </label>
            <label className="doc-field provider-quota-field">
              <span>单任务上限</span>
              <input
                type="number"
                min={0}
                step={1}
                value={perTaskLimit}
                onChange={(e) => setPerTaskLimit(e.currentTarget.value)}
              />
            </label>
          </div>
        </div>
      ) : null}

      {error ? <p className="err">{error}</p> : null}
      {message ? <p className={messageOk ? "status ok" : "status"}>{message}</p> : null}

      <div className="provider-actions">
        {needsSave ? (
          <button
            type="button"
            className="nb-btn nb-btn-primary"
            onClick={() => void save()}
            disabled={saving}
          >
            {saving ? "保存中…" : "保存"}
          </button>
        ) : null}
        <button
          type="button"
          className="nb-btn nb-btn-outline"
          onClick={() => void runTest()}
          disabled={testing}
        >
          {testing ? "测试中…" : "测试连接"}
        </button>
      </div>
    </article>
  );
}
