import { useEffect, useState } from "react";
import {
  getLlmSettings,
  getSchedulerSettings,
  getZhihuSettings,
  saveLlmSettings,
  saveSchedulerSettings,
  saveZhihuSecret,
  testLlm,
  testZhihu,
} from "../api/tauri";

const HOURS = Array.from({ length: 24 }, (_, index) => index);

export default function SettingsView() {
  const [baseUrl, setBaseUrl] = useState("");
  const [model, setModel] = useState("");
  const [apiKey, setApiKey] = useState("");
  const [keyHint, setKeyHint] = useState("");
  const [supportsVision, setSupportsVision] = useState(false);
  const [savingLlm, setSavingLlm] = useState(false);
  const [testingLlm, setTestingLlm] = useState(false);
  const [llmMsg, setLlmMsg] = useState("");
  const [llmError, setLlmError] = useState("");

  const [zhihuHint, setZhihuHint] = useState("");
  const [zhihuSecret, setZhihuSecret] = useState("");
  const [savingZhihu, setSavingZhihu] = useState(false);
  const [testingZhihu, setTestingZhihu] = useState(false);
  const [zhihuMsg, setZhihuMsg] = useState("");
  const [zhihuError, setZhihuError] = useState("");

  const [quietEnabled, setQuietEnabled] = useState(true);
  const [quietStart, setQuietStart] = useState(22);
  const [quietEnd, setQuietEnd] = useState(8);
  const [savingScheduler, setSavingScheduler] = useState(false);
  const [schedulerMsg, setSchedulerMsg] = useState("");
  const [schedulerError, setSchedulerError] = useState("");

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const [llm, zhihu, scheduler] = await Promise.all([
          getLlmSettings(),
          getZhihuSettings(),
          getSchedulerSettings(),
        ]);
        if (cancelled) return;
        setBaseUrl(llm.baseUrl);
        setModel(llm.model);
        setKeyHint(llm.keyHint);
        setSupportsVision(llm.supportsVision);
        setZhihuHint(zhihu.keyHint);
        setQuietEnabled(scheduler.quietEnabled);
        setQuietStart(scheduler.quietStart);
        setQuietEnd(scheduler.quietEnd);
      } catch (e) {
        if (!cancelled) setLlmError(String(e));
      }
    })();
    return () => {
      cancelled = true;
    };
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

  async function saveZhihu() {
    setSavingZhihu(true);
    setZhihuMsg("");
    setZhihuError("");
    try {
      await saveZhihuSecret(zhihuSecret);
      const cfg = await getZhihuSettings();
      setZhihuHint(cfg.keyHint);
      setZhihuSecret("");
      setZhihuMsg("已保存");
    } catch (e) {
      setZhihuError(String(e));
    } finally {
      setSavingZhihu(false);
    }
  }

  async function runTestZhihu() {
    setTestingZhihu(true);
    setZhihuMsg("");
    setZhihuError("");
    try {
      const result = await testZhihu();
      setZhihuMsg(`连通正常 · ${result.latencyMs}ms · 样本 ${result.sampleCount} 条`);
    } catch (e) {
      setZhihuError(String(e));
    } finally {
      setTestingZhihu(false);
    }
  }

  async function saveScheduler() {
    setSavingScheduler(true);
    setSchedulerMsg("");
    setSchedulerError("");
    try {
      await saveSchedulerSettings(quietEnabled, quietStart, quietEnd);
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

      <section className="settings-card">
        <h3>知乎开放平台</h3>
        <label>
          Access Secret
          <input
            type="password"
            value={zhihuSecret}
            onChange={(e) => setZhihuSecret(e.currentTarget.value)}
            placeholder={zhihuHint ? `已保存 ${zhihuHint}，留空则不修改` : "尚未配置"}
          />
        </label>

        {zhihuError ? <p className="err">{zhihuError}</p> : null}
        {zhihuMsg ? <p className="status">{zhihuMsg}</p> : null}

        <div className="row">
          <button
            className="primary"
            onClick={() => void saveZhihu()}
            disabled={savingZhihu || !zhihuSecret.trim()}
          >
            {savingZhihu ? "保存中…" : "保存"}
          </button>
          <button className="ghost" onClick={() => void runTestZhihu()} disabled={testingZhihu}>
            {testingZhihu ? "测试中…" : "测试知乎连通"}
          </button>
        </div>
      </section>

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
    </section>
  );
}
