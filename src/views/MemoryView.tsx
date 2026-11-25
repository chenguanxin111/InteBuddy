import { useEffect, useState } from "react";
import { confirmPreference, listPreferences, revokePreference } from "../api/tauri";
import type { PreferenceRow } from "../types";

export default function MemoryView() {
  const [preferences, setPreferences] = useState<PreferenceRow[]>([]);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(false);

  async function load() {
    setLoading(true);
    setError("");
    try {
      setPreferences(await listPreferences());
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    void load();
  }, []);

  async function decide(id: number, action: "confirm" | "revoke") {
    try {
      if (action === "confirm") await confirmPreference(id);
      else await revokePreference(id);
      await load();
    } catch (e) {
      setError(String(e));
    }
  }

  return (
    <section className="page-view">
      <header className="page-head">
        <h2>记忆</h2>
        <p className="count">
          这些偏好会影响下一轮检索与排序。撤销只影响后续，不会改写已生成的简报。
        </p>
      </header>

      {error ? <p className="err">{error}</p> : null}
      {loading && preferences.length === 0 ? <p className="hint">读取中…</p> : null}

      {!loading && preferences.length === 0 ? (
        <p className="hint">还没有偏好。对同类内容累计两次“有用 / 不感兴趣”后会生成建议。</p>
      ) : null}

      <div className="pref-list">
        {preferences.map((pref) => (
          <div className="pref-row" key={pref.id}>
            <div>
              <div className="pref-title">
                {pref.kind === "rule"
                  ? "品味规则"
                  : pref.kind === "keyword"
                    ? "关键词"
                    : pref.kind === "source"
                      ? "信源"
                      : "偏好"}{" "}
                · {pref.target}
              </div>
              <div className="pref-meta">
                {pref.delta > 0 ? "多推" : "少推"} · 依据 {pref.evidenceCount} 次反馈 ·{" "}
                {pref.status === "active"
                  ? "生效中"
                  : pref.status === "proposed"
                    ? "待确认"
                    : "已撤销"}
              </div>
            </div>
            <div className="pref-actions">
              {pref.status === "proposed" ? (
                <button className="primary" onClick={() => void decide(pref.id, "confirm")}>
                  启用
                </button>
              ) : null}
              {pref.status !== "revoked" ? (
                <button className="ghost" onClick={() => void decide(pref.id, "revoke")}>
                  撤销
                </button>
              ) : null}
            </div>
          </div>
        ))}
      </div>
    </section>
  );
}
