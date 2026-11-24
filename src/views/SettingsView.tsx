import { useEffect, useState } from "react";
import {
  getBriefSettings,
  getLlmSettings,
  getSchedulerSettings,
  listProviders,
  listRssFeeds,
  saveBriefSettings,
  saveLlmSettings,
  saveSchedulerSettings,
  testLlm,
} from "../api/tauri";
import type { ProviderMeta, RssFeed } from "../types";
import ProviderCard from "../components/ProviderCard";
import RssManager from "../components/RssManager";

const HOURS = Array.from({ length: 24 }, (_, index) => index);

type SettingsTab = "model" | "providers" | "background";

const TABS: { id: SettingsTab; label: string }[] = [
  { id: "model", label: "模型服务" },
  { id: "providers", label: "情报源中心" },
  { id: "background", label: "后台与静默" },
];

type Props = {
  onProvidersChanged?: () => void;
};

export default function SettingsView({ onProvidersChanged }: Props) {
  const [baseUrl, setBaseUrl] = useState("");
  const [model, setModel] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [keyHint, setKeyHint] = useState("");
  const [supportsVision, setSupportsVision] = useState(false);
  const [savingLlm, setSavingLlm] = useState(false);
  const [testingLlm, setTestingLlm] = useState(false);
  const [llmMsg, setLlmMsg] = useState("");
  const [llmError, setLlmError] = useState("");

  const [quietEnabled, setQuietEnabled] = useState(true);
  const [quietStart, setQuietStart] = useState(22);
  const [quietEnd, setQuietEnd] = useState(8);
  const [savingScheduler, setSavingScheduler] = useState(false);
  const [schedulerMsg, setSchedulerMsg] = useState("");
  const [schedulerError, setSchedulerError] = useState("");
  const [explorationEnabled, setExplorationEnabled] = useState(true);

  const [providers, setProviders] = useState<ProviderMeta[]>([]);
  const [feeds, setFeeds] = useState<RssFeed[]>([]);
  const [providerError, setProviderError] = useState("");
  const [tab, setTab] = useState<SettingsTab>("model");

  async function loadProviders() {
    try {
      const [list, rssFeeds] = await Promise.all([listProviders(), listRssFeeds()]);
      setProviders(list);
      setFeeds(rssFeeds);
      setProviderError("");
    } catch (e) {
      setProviderError(String(e));
    }
  }

  function handleProvidersChanged() {
    void loadProviders();
    onProvidersChanged?.();
  }

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const [llm, scheduler, brief] = await Promise.all([
          getLlmSettings(),
          getSchedulerSettings(),
          getBriefSettings(),
        ]);
        if (cancelled) return;
        setBaseUrl(llm.baseUrl);
        setModel(llm.model);
        setKeyHint(llm.keyHint);
        setSupportsVision(llm.supportsVision);
        setQuietEnabled(scheduler.quietEnabled);
        setQuietStart(scheduler.quietStart);
        setQuietEnd(scheduler.quietEnd);
        setExplorationEnabled(brief.explorationEnabled);
      } catch (e) {
        if (!cancelled) setLlmError(String(e));
      }
    })();

    void loadProviders();

    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  async function saveLlm() {
    setSavingLlm(true);
    setLlmMsg("");
    setLlmError("");
    try {
      await saveLlmSettings(baseUrl, model, apiKey, supportsVision);
      const cfg = await getLlmSettings();
      setKeyHint(cfg.keyHint);
      setSupportsVision(cfg.supportsVision);
      setApiKey("");
      setLlmMsg("已保存");
    } catch (e) {
      setLlmError(String(e));
    } finally {
      setSavingLlm(false);
    }
  }

  async function runTestLlm() {
    setTestingLlm(true);
    setLlmMsg("");
    setLlmError("");
    try {
      const result = await testLlm();
      setLlmMsg(`连通正常 · ${result.model} · ${result.latencyMs}ms · ${result.reply}`);
    } catch (e) {
      setLlmError(String(e));
    } finally {
      setTestingLlm(false);
    }
  }

  async function saveScheduler() {
    setSavingScheduler(true);
    setSchedulerMsg("");
    setSchedulerError("");
    try {
      await Promise.all([
        saveSchedulerSettings(quietEnabled, quietStart, quietEnd),
        saveBriefSettings(explorationEnabled),
      ]);
      setSchedulerMsg("已保存");
    } catch (e) {
      setSchedulerError(String(e));
    } finally {
      setSavingScheduler(false);
    }
  }

  return (
    <section className="page-view settings-view">
      <header className="page-head">
        <h2>设置</h2>
        <p className="count">密钥只保存在本机数据库，界面只显示末 4 位。</p>
      </header>

      <nav className="settings-tabs">
        {TABS.map((item) => (
          <button
            key={item.id}
            className={tab === item.id ? "settings-tab on" : "settings-tab"}
            onClick={() => setTab(item.id)}
          >
            {item.label}
          </button>
        ))}
      </nav>

      {tab === "model" ? (
      <section className="settings-card">
        <h3>模型服务</h3>
        <label>
          Base URL
          <input value={baseUrl} onChange={(e) => setBaseUrl(e.currentTarget.value)} />
        </label>
        <label>
          模型名称
          <input value={model} onChange={(e) => setModel(e.currentTarget.value)} />
        </label>
        <label>
          API Key
          <input
            type="password"
            value={apiKey}
            onChange={(e) => setApiKey(e.currentTarget.value)}
            placeholder={keyHint ? `已保存 ${keyHint}，留空则不修改` : "尚未配置"}
          />
        </label>
        <label className="check">
          <input
            type="checkbox"
            checked={supportsVision}
            onChange={(e) => setSupportsVision(e.currentTarget.checked)}
          />
          该模型支持视觉输入（Vision，用于解析上传的图片）
        </label>

        {llmError ? <p className="err">{llmError}</p> : null}
        {llmMsg ? <p className="status">{llmMsg}</p> : null}

        <div className="row">
          <button className="primary" onClick={() => void saveLlm()} disabled={savingLlm}>
            {savingLlm ? "保存中…" : "保存"}
          </button>
          <button className="ghost" onClick={() => void runTestLlm()} disabled={testingLlm}>
            {testingLlm ? "测试中…" : "测试连通"}
          </button>
        </div>
      </section>
      ) : null}

      {tab === "providers" ? (
      <>
      <section className="settings-card">
        <h3>情报源中心</h3>
        <p className="hint">
          启用的情报源会出现在任务编辑器的信源勾选里；未配置密钥的源不会参与检索。
        </p>
        {providerError ? <p className="err">{providerError}</p> : null}

        <div className="provider-grid">
          {providers.map((meta) => (
            <ProviderCard key={meta.id} meta={meta} onChanged={handleProvidersChanged} />
          ))}
        </div>

        <div className="provider-slot">
          <strong>扩展槽：Custom CLI / MCP</strong>
          <p className="hint">
            已预留 custom_cli 类型，未来可接入 Grok CLI 等外部情报源；本阶段只保留接口与 UI 说明，不执行子进程。
          </p>
        </div>
      </section>

      <section className="settings-card">
        <h3>RSS 订阅源</h3>
        <p className="hint">
          支持标准 RSS 2.0 与 Atom；抓取时按任务关键词与时间窗做本地筛选。
        </p>
        <RssManager feeds={feeds} onChanged={handleProvidersChanged} />
      </section>
      </>
      ) : null}

      {tab === "background" ? (
      <section className="settings-card">
        <h3>后台与静默时段</h3>
        <label className="check">
          <input
            type="checkbox"
            checked={quietEnabled}
            onChange={(e) => setQuietEnabled(e.currentTarget.checked)}
          />
          启用静默时段（期间只记日志，不弹系统通知）
        </label>

        <div className="inline">
          <label>
            开始
            <select
              value={quietStart}
              disabled={!quietEnabled}
              onChange={(e) => setQuietStart(Number(e.currentTarget.value))}
            >
              {HOURS.map((hour) => (
                <option value={hour} key={hour}>
                  {String(hour).padStart(2, "0")}:00
                </option>
              ))}
            </select>
          </label>
          <label>
            结束
            <select
              value={quietEnd}
              disabled={!quietEnabled}
              onChange={(e) => setQuietEnd(Number(e.currentTarget.value))}
            >
              {HOURS.map((hour) => (
                <option value={hour} key={hour}>
                  {String(hour).padStart(2, "0")}:00
                </option>
              ))}
            </select>
          </label>
        </div>

        <label className="check">
          <input
            type="checkbox"
            checked={explorationEnabled}
            onChange={(e) => setExplorationEnabled(e.currentTarget.checked)}
          />
          在简报中保留 1 个探索位（展示不完全匹配关键词但质量较高的延伸内容）
        </label>

        {schedulerError ? <p className="err">{schedulerError}</p> : null}
        {schedulerMsg ? <p className="status">{schedulerMsg}</p> : null}

        <div className="row">
          <button
            className="primary"
            onClick={() => void saveScheduler()}
            disabled={savingScheduler}
          >
            {savingScheduler ? "保存中…" : "保存"}
          </button>
        </div>
      </section>
      ) : null}
    </section>
  );
}
