import { useEffect, useState } from "react";
import {
  getAutostartSettings,
  getBriefSettings,
  getSchedulerSettings,
  listLlmProviders,
  listProviders,
  listRssFeeds,
  saveAutostartSettings,
  saveBriefSettings,
  saveLlmProviders,
  saveSchedulerSettings,
  testLlmProvider,
} from "../api/tauri";
import type { ProviderMeta, RssFeed } from "../types";
import ProviderCard from "../components/ProviderCard";
import RssManager from "../components/RssManager";

const HOURS = Array.from({ length: 24 }, (_, index) => index);

type SettingsTab = "model" | "providers" | "rss" | "background";

const TABS: { id: SettingsTab; label: string }[] = [
  { id: "model", label: "模型服务" },
  { id: "providers", label: "情报源" },
  { id: "rss", label: "RSS 订阅" },
  { id: "background", label: "通知与后台" },
];

/** 供应商编辑卡片：keyHint 只用于占位提示，apiKey 留空表示保持原密钥 */
type ProviderForm = {
  id: string;
  name: string;
  baseUrl: string;
  model: string;
  apiKey: string;
  keyHint: string;
  supportsVision: boolean;
};

function emptyProviderForm(): ProviderForm {
  return {
    id: "",
    name: "",
    baseUrl: "",
    model: "",
    apiKey: "",
    keyHint: "",
    supportsVision: false,
  };
}

type Props = {
  refreshSignal?: number;
  onProvidersChanged?: () => void;
};

export default function SettingsView({ refreshSignal = 0, onProvidersChanged }: Props) {
  const [providerForms, setProviderForms] = useState<ProviderForm[]>([]);
  const [savingLlm, setSavingLlm] = useState(false);
  const [testingIndex, setTestingIndex] = useState<number | null>(null);
  const [llmMsg, setLlmMsg] = useState("");
  const [llmMsgOk, setLlmMsgOk] = useState(false);
  const [llmError, setLlmError] = useState("");
  const [dragIndex, setDragIndex] = useState<number | null>(null);

  const [quietEnabled, setQuietEnabled] = useState(true);
  const [quietStart, setQuietStart] = useState(22);
  const [quietEnd, setQuietEnd] = useState(8);
  const [savingScheduler, setSavingScheduler] = useState(false);
  const [schedulerMsg, setSchedulerMsg] = useState("");
  const [schedulerError, setSchedulerError] = useState("");
  const [explorationEnabled, setExplorationEnabled] = useState(true);
  const [autoStartEnabled, setAutoStartEnabled] = useState(true);
  const [autoStartDevMode, setAutoStartDevMode] = useState(false);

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

  async function reloadLlmProviders() {
    const list = await listLlmProviders();
    setProviderForms(
      list.map((item) => ({
        id: item.id,
        name: item.name,
        baseUrl: item.baseUrl,
        model: item.model,
        apiKey: "",
        keyHint: item.keyHint,
        supportsVision: item.supportsVision,
      }))
    );
  }

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const [llm, scheduler, brief, autostart] = await Promise.all([
          listLlmProviders(),
          getSchedulerSettings(),
          getBriefSettings(),
          getAutostartSettings(),
        ]);
        if (cancelled) return;
        setProviderForms(
          llm.map((item) => ({
            id: item.id,
            name: item.name,
            baseUrl: item.baseUrl,
            model: item.model,
            apiKey: "",
            keyHint: item.keyHint,
            supportsVision: item.supportsVision,
          }))
        );
        setQuietEnabled(scheduler.quietEnabled);
        setQuietStart(scheduler.quietStart);
        setQuietEnd(scheduler.quietEnd);
        setExplorationEnabled(brief.explorationEnabled);
        setAutoStartEnabled(autostart.enabled);
        setAutoStartDevMode(autostart.devMode);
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

  function updateProvider(index: number, patch: Partial<ProviderForm>) {
    setProviderForms((prev) =>
      prev.map((item, i) => (i === index ? { ...item, ...patch } : item))
    );
  }

  function addProvider() {
    setProviderForms((prev) => [...prev, emptyProviderForm()]);
  }

  function removeProvider(index: number) {
    setProviderForms((prev) => prev.filter((_, i) => i !== index));
  }

  function moveProvider(index: number, delta: number) {
    setProviderForms((prev) => {
      const target = index + delta;
      if (target < 0 || target >= prev.length) return prev;
      const next = [...prev];
      [next[index], next[target]] = [next[target], next[index]];
      return next;
    });
  }

  function handleDrop(target: number) {
    if (dragIndex === null || dragIndex === target) return;
    setProviderForms((prev) => {
      const next = [...prev];
      const [moved] = next.splice(dragIndex, 1);
      next.splice(target, 0, moved);
      return next;
    });
    setDragIndex(null);
  }

  async function saveLlm() {
    setSavingLlm(true);
    setLlmMsg("");
    setLlmMsgOk(false);
    setLlmError("");
    try {
      await saveLlmProviders(
        providerForms.map((item) => ({
          id: item.id,
          name: item.name,
          baseUrl: item.baseUrl,
          model: item.model,
          apiKey: item.apiKey,
          supportsVision: item.supportsVision,
        }))
      );
      await reloadLlmProviders();
      setLlmMsg("已保存");
    } catch (e) {
      setLlmError(String(e));
    } finally {
      setSavingLlm(false);
    }
  }

  async function runTestLlm(index: number) {
    const target = providerForms[index];
    if (!target) return;
    setTestingIndex(index);
    setLlmMsg("");
    setLlmMsgOk(false);
    setLlmError("");
    try {
      const result = await testLlmProvider(
        target.id,
        target.baseUrl,
        target.model,
        target.apiKey
      );
      setLlmMsgOk(true);
      setLlmMsg(
        `「${target.name || result.model}」连接成功 · ${result.model} · ${result.latencyMs}ms`
      );
    } catch (e) {
      setLlmMsgOk(false);
      setLlmError(`「${target.name || target.model || "该供应商"}」${String(e)}`);
    } finally {
      setTestingIndex(null);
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
        saveAutostartSettings(autoStartEnabled),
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
            <div className="doc-section-head">
              <h2>模型服务</h2>
              <span className="doc-section-sub">
                列表顺序即优先级：靠前的优先使用，不可用时自动切换到下一位
              </span>
            </div>

            <div className="llm-provider-list">
              {providerForms.map((item, index) => (
                <div
                  key={item.id || `new-${index}`}
                  className={`llm-provider-card${dragIndex === index ? " dragging" : ""}`}
                  onDragOver={(e) => e.preventDefault()}
                  onDrop={() => handleDrop(index)}
                >
                  <div className="llm-provider-head">
                    <span
                      className="llm-provider-drag"
                      draggable
                      title="拖动调整优先级"
                      onDragStart={() => setDragIndex(index)}
                      onDragEnd={() => setDragIndex(null)}
                    >
                      ⋮⋮
                    </span>
                    <span className="llm-provider-order">{index + 1}</span>
                    <input
                      className="llm-provider-name"
                      value={item.name}
                      onChange={(e) => updateProvider(index, { name: e.currentTarget.value })}
                      placeholder="供应商名称（如 DeepSeek）"
                    />
                    <div className="llm-provider-ops">
                      <button
                        type="button"
                        className="nb-btn nb-btn-ghost"
                        disabled={index === 0}
                        title="上移"
                        onClick={() => moveProvider(index, -1)}
                      >
                        ↑
                      </button>
                      <button
                        type="button"
                        className="nb-btn nb-btn-ghost"
                        disabled={index === providerForms.length - 1}
                        title="下移"
                        onClick={() => moveProvider(index, 1)}
                      >
                        ↓
                      </button>
                    </div>
                  </div>

                  <label className="doc-field">
                    <span>接口地址（Base URL）</span>
                    <input
                      value={item.baseUrl}
                      onChange={(e) =>
                        updateProvider(index, { baseUrl: e.currentTarget.value })
                      }
                      placeholder="https://api.openai.com/v1"
                    />
                  </label>

                  <label className="doc-field">
                    <span>模型名称</span>
                    <input
                      value={item.model}
                      onChange={(e) => updateProvider(index, { model: e.currentTarget.value })}
                      placeholder="例如 gpt-4o / deepseek-chat"
                    />
                  </label>

                  <label className="doc-field">
                    <span>API Key</span>
                    <input
                      type="password"
                      value={item.apiKey}
                      onChange={(e) =>
                        updateProvider(index, { apiKey: e.currentTarget.value })
                      }
                      placeholder={
                        item.keyHint ? `已保存 ${item.keyHint}，留空保持不变` : "输入 API Key"
                      }
                    />
                  </label>

                  <label className="settings-check-row">
                    <input
                      type="checkbox"
                      checked={item.supportsVision}
                      onChange={(e) =>
                        updateProvider(index, { supportsVision: e.currentTarget.checked })
                      }
                    />
                    <span>支持图片识别（用于解析上传的图片）</span>
                  </label>

                  <div className="llm-provider-actions">
                    <button
                      type="button"
                      className="nb-btn nb-btn-outline"
                      onClick={() => void runTestLlm(index)}
                      disabled={testingIndex === index}
                    >
                      {testingIndex === index ? "测试中…" : "测试连接"}
                    </button>
                    <button
                      type="button"
                      className="nb-btn nb-btn-ghost"
                      onClick={() => removeProvider(index)}
                    >
                      删除
                    </button>
                  </div>
                </div>
              ))}
            </div>

            {providerForms.length === 0 ? (
              <p className="llm-provider-empty">
                还没有模型服务，点击下方「添加供应商」开始配置。
              </p>
            ) : null}

            {llmError ? <p className="err">{llmError}</p> : null}
            {llmMsg ? <p className={llmMsgOk ? "status ok" : "status"}>{llmMsg}</p> : null}

            <div className="settings-actions">
              <button type="button" className="nb-btn nb-btn-outline" onClick={addProvider}>
                添加供应商
              </button>
              <button
                type="button"
                className="nb-btn nb-btn-primary"
                onClick={() => void saveLlm()}
                disabled={savingLlm}
              >
                {savingLlm ? "保存中…" : "保存"}
              </button>
            </div>
          </section>
        ) : null}

        {tab === "providers" ? (
          <section className="doc-section">
            <div className="doc-section-head">
              <h2>检索信源</h2>
              <span className="doc-section-sub">
                启用并配置后可在监控任务中使用；RSS 具体订阅列表请在「RSS 订阅」分页管理
              </span>
            </div>
            {providerError ? <p className="err">{providerError}</p> : null}

            <div className="provider-grid">
              {providers.map((meta) => (
                <ProviderCard key={meta.id} meta={meta} onChanged={handleProvidersChanged} />
              ))}
            </div>
          </section>
        ) : null}

        {tab === "rss" ? (
          <section className="doc-section">
            <div className="doc-section-head">
              <h2>RSS 订阅源</h2>
              <span className="doc-section-sub">
                共 {feeds.length} 个订阅源（已启用 {feeds.filter((f) => f.enabled).length} 个）· 支持 RSS 与 Atom
              </span>
            </div>
            {providerError ? <p className="err">{providerError}</p> : null}
            <RssManager feeds={feeds} onChanged={handleProvidersChanged} />
          </section>
        ) : null}

        {tab === "background" ? (
          <section className="doc-section">
            <div className="doc-settings-list">
              <div className="doc-setting-row">
                <div className="doc-setting-info">
                  <div className="doc-setting-title">开机自启动</div>
                  <div className="doc-setting-desc">
                    系统启动后自动静默驻留托盘，并在网络连通后自动执行到期监控任务。
                    {autoStartDevMode
                      ? "（当前为开发调试模式，仅保存偏好，打包安装后自动写入系统启动项）"
                      : ""}
                  </div>
                </div>
                <button
                  type="button"
                  className="nb-switch"
                  aria-pressed={autoStartEnabled}
                  onClick={() => setAutoStartEnabled((v) => !v)}
                >
                  <span className={`nb-switch-track${autoStartEnabled ? " on" : ""}`}>
                    <span className="nb-switch-dot" />
                  </span>
                  <span className="nb-switch-text">
                    {autoStartEnabled ? "已开启" : "已关闭"}
                  </span>
                </button>
              </div>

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
