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
  { id: "providers", label: "情报源" },
  { id: "background", label: "通知与后台" },
];

type Props = {
  refreshSignal?: number;
  onProvidersChanged?: () => void;
};

export default function SettingsView({ refreshSignal = 0, onProvidersChanged }: Props) {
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

  useEffect(() => {
    if (refreshSignal > 0) {
      void loadProviders();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [refreshSignal]);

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
      setLlmMsg(`连接成功 · ${result.model} · ${result.latencyMs}ms`);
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
    <section className="page-view settings-view-wrap">
      <header className="ws-topbar">
        <div className="ws-topbar-left">
          <div className="ws-crumb">
            <span className="ws-crumb-current">设置</span>
          </div>
        </div>
      </header>

      <div className="page-doc settings-doc">
        <header className="doc-head">
          <h1>设置</h1>
          <p className="doc-sub">所有配置与密钥仅保存在本机。</p>
        </header>

        <div className="wl-toolbar settings-tabbar">
          <div className="wl-tabs" role="tablist" aria-label="设置分类">
            {TABS.map((item) => (
              <button
                key={item.id}
                type="button"
                role="tab"
                aria-selected={tab === item.id}
                className={`wl-tab-btn${tab === item.id ? " active" : ""}`}
                onClick={() => setTab(item.id)}
              >
                {item.label}
              </button>
            ))}
          </div>
        </div>

        {tab === "model" ? (
          <section className="doc-section">
            <div className="settings-form">
              <label className="doc-field">
                <span>接口地址（Base URL）</span>
                <input
                  value={baseUrl}
                  onChange={(e) => setBaseUrl(e.currentTarget.value)}
                  placeholder="https://api.openai.com/v1"
                />
              </label>

              <label className="doc-field">
                <span>模型名称</span>
                <input
                  value={model}
                  onChange={(e) => setModel(e.currentTarget.value)}
                  placeholder="例如 gpt-4o / deepseek-chat"
                />
              </label>

              <label className="doc-field">
                <span>API Key</span>
                <input
                  type="password"
                  value={apiKey}
                  onChange={(e) => setApiKey(e.currentTarget.value)}
                  placeholder={keyHint ? `已保存 ${keyHint}，留空保持不变` : "输入 API Key"}
                />
              </label>

              <label className="settings-check-row">
                <input
                  type="checkbox"
                  checked={supportsVision}
                  onChange={(e) => setSupportsVision(e.currentTarget.checked)}
                />
                <span>支持图片识别（用于解析上传的图片）</span>
              </label>

              {llmError ? <p className="err">{llmError}</p> : null}
              {llmMsg ? <p className="status">{llmMsg}</p> : null}

              <div className="settings-actions">
                <button
                  type="button"
                  className="nb-btn nb-btn-primary"
                  onClick={() => void saveLlm()}
                  disabled={savingLlm}
                >
                  {savingLlm ? "保存中…" : "保存"}
                </button>
                <button
                  type="button"
                  className="nb-btn nb-btn-outline"
                  onClick={() => void runTestLlm()}
                  disabled={testingLlm}
                >
                  {testingLlm ? "测试中…" : "测试连接"}
                </button>
              </div>
            </div>
          </section>
        ) : null}

        {tab === "providers" ? (
          <>
            <section className="doc-section">
              <div className="doc-section-head">
                <h2>检索信源</h2>
                <span className="doc-section-sub">启用并配置后可在监控任务中使用</span>
              </div>
              {providerError ? <p className="err">{providerError}</p> : null}

              <div className="provider-grid">
                {providers.map((meta) => (
                  <ProviderCard key={meta.id} meta={meta} onChanged={handleProvidersChanged} />
                ))}
              </div>
            </section>

            <section className="doc-section">
              <div className="doc-section-head">
                <h2>RSS 订阅源</h2>
                <span className="doc-section-sub">支持 RSS 与 Atom 订阅链接</span>
              </div>
              <RssManager feeds={feeds} onChanged={handleProvidersChanged} />
            </section>
          </>
        ) : null}

        {tab === "background" ? (
          <section className="doc-section">
            <div className="doc-settings-list">
              <div className="doc-setting-row">
                <div className="doc-setting-info">
                  <div className="doc-setting-title">静默时段</div>
                  <div className="doc-setting-desc">
                    期间定时任务照常运行，但不推送系统通知。
                  </div>
                </div>
                <button
                  type="button"
                  className="nb-switch"
                  aria-pressed={quietEnabled}
                  onClick={() => setQuietEnabled((v) => !v)}
                >
                  <span className={`nb-switch-track${quietEnabled ? " on" : ""}`}>
                    <span className="nb-switch-dot" />
                  </span>
                  <span className="nb-switch-text">{quietEnabled ? "已开启" : "已关闭"}</span>
                </button>
              </div>

              {quietEnabled ? (
                <div className="doc-setting-row">
                  <div className="doc-setting-info">
                    <div className="doc-setting-title">静默时间段</div>
                  </div>
                  <div className="settings-time-range">
                    <select
                      className="wl-state-select"
                      value={quietStart}
                      onChange={(e) => setQuietStart(Number(e.currentTarget.value))}
                      aria-label="静默开始时间"
                    >
                      {HOURS.map((hour) => (
                        <option value={hour} key={hour}>
                          {String(hour).padStart(2, "0")}:00
                        </option>
                      ))}
                    </select>
                    <span className="meta-dot">至</span>
                    <select
                      className="wl-state-select"
                      value={quietEnd}
                      onChange={(e) => setQuietEnd(Number(e.currentTarget.value))}
                      aria-label="静默结束时间"
                    >
                      {HOURS.map((hour) => (
                        <option value={hour} key={hour}>
                          {String(hour).padStart(2, "0")}:00
                        </option>
                      ))}
                    </select>
                  </div>
                </div>
              ) : null}

              <div className="doc-setting-row">
                <div className="doc-setting-info">
                  <div className="doc-setting-title">延伸推荐</div>
                  <div className="doc-setting-desc">
                    每期简报保留 1 条高质量跨领域内容，拓宽视野。
                  </div>
                </div>
                <button
                  type="button"
                  className="nb-switch"
                  aria-pressed={explorationEnabled}
                  onClick={() => setExplorationEnabled((v) => !v)}
                >
                  <span className={`nb-switch-track${explorationEnabled ? " on" : ""}`}>
                    <span className="nb-switch-dot" />
                  </span>
                  <span className="nb-switch-text">
                    {explorationEnabled ? "已开启" : "已关闭"}
                  </span>
                </button>
              </div>
            </div>

            {schedulerError ? <p className="err">{schedulerError}</p> : null}
            {schedulerMsg ? <p className="status">{schedulerMsg}</p> : null}

            <div className="settings-actions">
              <button
                type="button"
                className="nb-btn nb-btn-primary"
                onClick={() => void saveScheduler()}
                disabled={savingScheduler}
              >
                {savingScheduler ? "保存中…" : "保存"}
              </button>
            </div>
          </section>
        ) : null}
      </div>
    </section>
  );
}
