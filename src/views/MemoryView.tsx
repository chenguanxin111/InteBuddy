import { useEffect, useMemo, useRef, useState } from "react";
import {
  confirmPreference,
  getBriefSettings,
  getUserProfile,
  listPreferences,
  revokePreference,
  saveBriefSettings,
  saveUserProfile,
  updatePreference,
} from "../api/tauri";
import type { PreferenceRow, UserProfile } from "../types";

type AntiBubbleMode = "balanced" | "focused";

type ProfileForm = {
  identity: string;
  interests: string;
  readingStyle: string;
  redlines: string;
  antiBubbleMode: AntiBubbleMode;
};

type StatusFilter = "proposed" | "active" | "paused" | "revoked";
type ScopeFilter = "all" | "global" | number;

const STATUS_LABELS: Record<StatusFilter, string> = {
  proposed: "待确认",
  active: "生效中",
  paused: "已暂停",
  revoked: "已撤销",
};

function splitList(text: string): string[] {
  return text
    .split(/[、,，]/)
    .map((item) => item.trim())
    .filter(Boolean);
}

function formFromProfile(profile: UserProfile): ProfileForm {
  return {
    identity: profile.identity,
    interests: profile.interests.join("、"),
    readingStyle: profile.readingStyle,
    redlines: profile.redlines.join("、"),
    antiBubbleMode: profile.antiBubbleMode,
  };
}

function actionLabel(action: string): string {
  if (action === "up") return "有用";
  if (action === "down") return "不感兴趣";
  if (action === "comment") return "短评";
  return "对话确认";
}

function parseUtcMillis(value: string): number | null {
  const millis = new Date(`${value.replace(" ", "T")}Z`).getTime();
  return Number.isNaN(millis) ? null : millis;
}

/** 相对初始强度的留存百分比：刚启用 100%，30 天后 50%（pinned 恒为 100%） */
function retentionPercent(pref: PreferenceRow): number {
  if (pref.pinned) return 100;
  const created = parseUtcMillis(pref.createdAt);
  if (created == null) return 100;
  const days = Math.max(0, (Date.now() - created) / 86_400_000);
  return Math.round(Math.pow(0.5, days / 30) * 100);
}

function matchesStatus(pref: PreferenceRow, filter: StatusFilter): boolean {
  if (filter === "active") return pref.status === "active" && !pref.paused;
  if (filter === "paused") return pref.status === "active" && pref.paused;
  return pref.status === filter;
}

export default function MemoryView({ refreshSignal = 0 }: { refreshSignal?: number }) {
  const [form, setForm] = useState<ProfileForm>({
    identity: "",
    interests: "",
    readingStyle: "",
    redlines: "",
    antiBubbleMode: "balanced",
  });
  const [savedForm, setSavedForm] = useState<ProfileForm | null>(null);
  const [explorationEnabled, setExplorationEnabled] = useState(true);
  const [preferences, setPreferences] = useState<PreferenceRow[]>([]);
  const [statusFilter, setStatusFilter] = useState<StatusFilter>("proposed");
  const [scopeFilter, setScopeFilter] = useState<ScopeFilter>("all");
  const [editingId, setEditingId] = useState<number | null>(null);
  const [editText, setEditText] = useState("");
  const [expandedId, setExpandedId] = useState<number | null>(null);
  const [loading, setLoading] = useState(false);
  const [savingProfile, setSavingProfile] = useState(false);
  const [savingExploration, setSavingExploration] = useState(false);
  const [error, setError] = useState("");
  const [toast, setToast] = useState("");

  const initializedRef = useRef(false);
  const lastSignalRef = useRef(refreshSignal);
  const dirtyRef = useRef(false);

  const dirty = savedForm !== null && JSON.stringify(form) !== JSON.stringify(savedForm);

  useEffect(() => {
    dirtyRef.current = dirty;
  }, [dirty]);

  useEffect(() => {
    if (!toast) return;
    const timer = window.setTimeout(() => setToast(""), 2400);
    return () => window.clearTimeout(timer);
  }, [toast]);

  async function loadAll() {
    setLoading(true);
    setError("");
    try {
      const [profile, prefs, brief] = await Promise.all([
        getUserProfile(),
        listPreferences(),
        getBriefSettings(),
      ]);
      const next = formFromProfile(profile);
      setForm(next);
      setSavedForm(next);
      setPreferences(prefs);
      setExplorationEnabled(brief.explorationEnabled);
      if (!initializedRef.current) {
        initializedRef.current = true;
        const proposed = prefs.filter((pref) => matchesStatus(pref, "proposed")).length;
        const active = prefs.filter((pref) => matchesStatus(pref, "active")).length;
        if (proposed > 0) setStatusFilter("proposed");
        else if (active > 0) setStatusFilter("active");
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    void loadAll();
  }, []);

  useEffect(() => {
    if (lastSignalRef.current === refreshSignal) return;
    lastSignalRef.current = refreshSignal;
    void (async () => {
      try {
        setPreferences(await listPreferences());
      } catch (e) {
        setError(String(e));
      }
      if (!dirtyRef.current) {
        try {
          const profile = await getUserProfile();
          const next = formFromProfile(profile);
          setForm(next);
          setSavedForm(next);
        } catch (e) {
          setError(String(e));
        }
      }
    })();
  }, [refreshSignal]);

  async function saveProfile() {
    setSavingProfile(true);
    setError("");
    const payload: UserProfile = {
      identity: form.identity.trim(),
      interests: splitList(form.interests),
      readingStyle: form.readingStyle.trim(),
      redlines: splitList(form.redlines),
      antiBubbleMode: form.antiBubbleMode,
    };
    try {
      await saveUserProfile(payload);
      const normalized = formFromProfile(payload);
      setForm(normalized);
      setSavedForm(normalized);
      setToast("画像已保存");
    } catch (e) {
      setError(String(e));
    } finally {
      setSavingProfile(false);
    }
  }

  async function toggleExploration(next: boolean) {
    const previous = explorationEnabled;
    setExplorationEnabled(next);
    setSavingExploration(true);
    setError("");
    try {
      await saveBriefSettings(next);
      setToast(next ? "已开启延伸推荐" : "已关闭延伸推荐");
    } catch (e) {
      setExplorationEnabled(previous);
      setError(String(e));
    } finally {
      setSavingExploration(false);
    }
  }

  async function refreshPreferences() {
    setPreferences(await listPreferences());
  }

  async function decide(pref: PreferenceRow, action: "confirm" | "revoke") {
    setError("");
    try {
      if (action === "confirm") {
        await confirmPreference(pref.id);
        setToast("已启用该偏好");
      } else {
        await revokePreference(pref.id);
        setToast("已撤销，后续简报不再应用");
      }
      await refreshPreferences();
    } catch (e) {
      setError(String(e));
    }
  }

  async function togglePinned(pref: PreferenceRow) {
    setError("");
    try {
      await updatePreference({ id: pref.id, pinned: !pref.pinned });
      setToast(pref.pinned ? "已取消常驻" : "已设为常驻");
      await refreshPreferences();
    } catch (e) {
      setError(String(e));
    }
  }

  async function togglePaused(pref: PreferenceRow) {
    setError("");
    try {
      await updatePreference({ id: pref.id, paused: !pref.paused });
      setToast(pref.paused ? "已恢复" : "已暂停");
      await refreshPreferences();
    } catch (e) {
      setError(String(e));
    }
  }

  function beginEdit(pref: PreferenceRow) {
    setEditingId(pref.id);
    setEditText(pref.ruleText);
    setError("");
  }

  async function saveEdit(pref: PreferenceRow) {
    const text = editText.trim();
    if (!text) {
      setError("偏好内容不能为空");
      return;
    }
    setError("");
    try {
      await updatePreference({ id: pref.id, ruleText: text });
      setEditingId(null);
      await refreshPreferences();
      setToast("已更新");
    } catch (e) {
      setError(String(e));
    }
  }

  function changeStatus(next: StatusFilter) {
    setStatusFilter(next);
    setEditingId(null);
  }

  const counts = useMemo(
    () => ({
      proposed: preferences.filter((p) => matchesStatus(p, "proposed")).length,
      active: preferences.filter((p) => matchesStatus(p, "active")).length,
      paused: preferences.filter((p) => matchesStatus(p, "paused")).length,
      revoked: preferences.filter((p) => matchesStatus(p, "revoked")).length,
    }),
    [preferences]
  );

  const scopeOptions = useMemo(() => {
    const map = new Map<number, string>();
    for (const pref of preferences) {
      if (pref.taskId != null) {
        map.set(pref.taskId, pref.taskName ?? `任务 #${pref.taskId}`);
      }
    }
    return Array.from(map, ([id, name]) => ({ id, name }));
  }, [preferences]);

  const groups = useMemo(() => {
    const filtered = preferences
      .filter((pref) => matchesStatus(pref, statusFilter))
      .filter((pref) => {
        if (scopeFilter === "all") return true;
        if (scopeFilter === "global") return pref.taskId == null;
        return pref.taskId === scopeFilter;
      });
    const map = new Map<string, { key: string; title: string; items: PreferenceRow[] }>();
    for (const pref of filtered) {
      const key = pref.taskId == null ? "global" : `task:${pref.taskId}`;
      const title =
        pref.taskId == null ? "全局偏好" : `${pref.taskName ?? `任务 #${pref.taskId}`}`;
      if (!map.has(key)) map.set(key, { key, title, items: [] });
      map.get(key)!.items.push(pref);
    }
    return Array.from(map.values());
  }, [preferences, statusFilter, scopeFilter]);

  return (
    <section className="page-view mem-view">
      <header className="ws-topbar">
        <div className="ws-topbar-left">
          <div className="ws-crumb">
            <span className="ws-crumb-current">个人画像与记忆</span>
          </div>
        </div>
        <div className="ws-topbar-right">
          {dirty ? (
            <span className="mem-save-state unsaved">未保存</span>
          ) : savedForm !== null ? (
            <span className="mem-save-state">已保存</span>
          ) : null}
          <button
            type="button"
            className={`nb-btn ${dirty ? "nb-btn-primary" : "nb-btn-outline"}`}
            disabled={!dirty || savingProfile}
            onClick={() => void saveProfile()}
          >
            {savingProfile ? "保存中…" : "保存画像"}
          </button>
        </div>
      </header>

      <div className="page-doc">
        <header className="doc-head">
          <h1>个人画像与记忆</h1>
          <p className="doc-sub">
            告诉助手你的背景与阅读偏好，后续简报会据此筛选内容与调整写法。
          </p>
        </header>

        {error ? <p className="err">{error}</p> : null}
        {loading && savedForm === null ? <p className="hint">读取中…</p> : null}

        {/* ---------- 个人画像 ---------- */}
        <section className="doc-section">
          <div className="doc-section-head">
            <h2>个人画像</h2>
          </div>

          <div className="mem-grid-2">
            <label className="doc-field">
              <span>身份与背景</span>
              <input
                value={form.identity}
                placeholder="例如：计算机专业学生，关注算法实习与学科竞赛"
                onChange={(e) => setForm({ ...form, identity: e.currentTarget.value })}
              />
            </label>
            <label className="doc-field">
              <span>长期关注方向</span>
              <input
                value={form.interests}
                placeholder="例如：大模型工程、开源生态、存储芯片"
                onChange={(e) => setForm({ ...form, interests: e.currentTarget.value })}
              />
            </label>
            <label className="doc-field">
              <span>阅读风格与深度</span>
              <textarea
                rows={2}
                value={form.readingStyle}
                placeholder="例如：偏重技术原理、一手来源与基准数据"
                onChange={(e) => setForm({ ...form, readingStyle: e.currentTarget.value })}
              />
            </label>
            <label className="doc-field">
              <span>不想看的内容</span>
              <textarea
                rows={2}
                value={form.redlines}
                placeholder="例如：培训软广、标题党、无增量搬运"
                onChange={(e) => setForm({ ...form, redlines: e.currentTarget.value })}
              />
            </label>
          </div>

          <div className="doc-settings-list">
            <div className="doc-setting-row">
              <div className="doc-setting-info">
                <div className="doc-setting-title">画像影响范围</div>
                <div className="doc-setting-desc">
                  均衡模式下仅用于调节深度与过滤噪音，不影响跨领域话题覆盖。
                </div>
              </div>
              <div className="nb-seg" role="group" aria-label="画像影响范围">
                <button
                  type="button"
                  className={form.antiBubbleMode === "balanced" ? "on" : ""}
                  onClick={() => setForm({ ...form, antiBubbleMode: "balanced" })}
                >
                  均衡
                </button>
                <button
                  type="button"
                  className={form.antiBubbleMode === "focused" ? "on" : ""}
                  onClick={() => setForm({ ...form, antiBubbleMode: "focused" })}
                >
                  深度定制
                </button>
              </div>
            </div>

            <div className="doc-setting-row">
              <div className="doc-setting-info">
                <div className="doc-setting-title">延伸推荐</div>
                <div className="doc-setting-desc">
                  每期简报保留 1 条高质量跨领域内容，避免视野过窄。
                </div>
              </div>
              <button
                type="button"
                className="nb-switch"
                aria-pressed={explorationEnabled}
                disabled={savingExploration}
                onClick={() => void toggleExploration(!explorationEnabled)}
              >
                <span className={`nb-switch-track${explorationEnabled ? " on" : ""}`}>
                  <span className="nb-switch-dot" />
                </span>
                <span className="nb-switch-text">{explorationEnabled ? "已开启" : "已关闭"}</span>
              </button>
            </div>
          </div>
        </section>

        {/* ---------- 偏好记忆 ---------- */}
        <section className="doc-section">
          <div className="doc-section-head">
            <h2>偏好记忆</h2>
          </div>

          <div className="wl-toolbar mem-toolbar">
            <div className="wl-tabs" role="tablist" aria-label="按状态筛选偏好">
              {(Object.keys(STATUS_LABELS) as StatusFilter[]).map((key) => (
                <button
                  key={key}
                  type="button"
                  role="tab"
                  aria-selected={statusFilter === key}
                  className={`wl-tab-btn${statusFilter === key ? " active" : ""}`}
                  onClick={() => changeStatus(key)}
                >
                  {STATUS_LABELS[key]} <span className="wl-tab-num">{counts[key]}</span>
                </button>
              ))}
            </div>

            <div className="wl-toolbar-right">
              <select
                className="wl-state-select"
                value={
                  scopeFilter === "all" || scopeFilter === "global"
                    ? scopeFilter
                    : `task:${scopeFilter}`
                }
                onChange={(e) => {
                  const value = e.currentTarget.value;
                  setEditingId(null);
                  if (value === "all" || value === "global") setScopeFilter(value);
                  else setScopeFilter(Number(value.replace("task:", "")));
                }}
                aria-label="按作用范围筛选"
              >
                <option value="all">全部范围</option>
                <option value="global">全局偏好</option>
                {scopeOptions.map((option) => (
                  <option key={option.id} value={`task:${option.id}`}>
                    {option.name}
                  </option>
                ))}
              </select>
            </div>
          </div>

          {!loading && groups.length === 0 ? (
            <p className="hint doc-empty">
              暂无偏好记录。在简报中多次标记「有用」或「不感兴趣」后会自动总结。
            </p>
          ) : null}

          {groups.map((group) => (
            <div className="mem-flat-group" key={group.key}>
              <div className="mem-flat-group-head">
                <span>{group.title}</span>
                <span className="mem-flat-count">{group.items.length}</span>
              </div>

              {group.items.map((pref) => {
                const prefer = pref.delta >= 0;
                const retention = retentionPercent(pref);
                const expanded = expandedId === pref.id;
                const editing = editingId === pref.id;
                const hasEvidence =
                  pref.evidenceItems.length > 0 ||
                  Boolean(pref.evidenceReason) ||
                  pref.evidenceSource === "chat";
                return (
                  <div className="mem-row" key={pref.id}>
                    <span
                      className={`mem-row-bar ${prefer ? "prefer" : "avoid"}`}
                      aria-hidden="true"
                    />
                    <div className="mem-row-main">
                      {editing ? (
                        <div className="mem-edit-inline">
                          <input
                            value={editText}
                            autoFocus
                            onChange={(e) => setEditText(e.currentTarget.value)}
                            onKeyDown={(e) => {
                              if (e.key === "Enter") {
                                e.preventDefault();
                                void saveEdit(pref);
                              } else if (e.key === "Escape") {
                                e.preventDefault();
                                setEditingId(null);
                              }
                            }}
                          />
                          <button
                            type="button"
                            className="nb-btn nb-btn-primary"
                            onClick={() => void saveEdit(pref)}
                          >
                            保存
                          </button>
                          <button
                            type="button"
                            className="nb-btn nb-btn-ghost"
                            onClick={() => setEditingId(null)}
                          >
                            取消
                          </button>
                        </div>
                      ) : (
                        <div className="mem-row-text">{pref.ruleText}</div>
                      )}

                      <div className="mem-row-meta">
                        <span className={`nb-tag ${prefer ? "neutral" : "avoid"}`}>
                          {pref.kind === "rule"
                            ? prefer
                              ? "偏好规则"
                              : "排除规则"
                            : prefer
                              ? "多推"
                              : "少推"}
                        </span>
                        <span
                          className="mem-row-weight"
                          title={
                            pref.pinned
                              ? "常驻偏好，不会随时间衰减"
                              : "长期未强化时会随时间自然衰减，点击「常驻」可固定"
                          }
                        >
                          {pref.paused
                            ? "已暂停"
                            : pref.pinned
                              ? "常驻"
                              : `权重 ${retention}%`}
                        </span>

                        {hasEvidence ? (
                          <button
                            type="button"
                            className="mem-inline-link"
                            onClick={() => setExpandedId(expanded ? null : pref.id)}
                          >
                            依据（
                            {pref.evidenceItems.length > 0
                              ? `${pref.evidenceItems.length}`
                              : "对话"}
                            ）{expanded ? "▴" : "▾"}
                          </button>
                        ) : null}

                        <div className="mem-row-actions">
                          {pref.status === "proposed" ? (
                            <>
                              <button
                                type="button"
                                className="mem-inline-link strong"
                                onClick={() => void decide(pref, "confirm")}
                              >
                                启用
                              </button>
                              <button
                                type="button"
                                className="mem-inline-link"
                                onClick={() => beginEdit(pref)}
                              >
                                编辑
                              </button>
                              <button
                                type="button"
                                className="mem-inline-link"
                                onClick={() => void decide(pref, "revoke")}
                              >
                                忽略
                              </button>
                            </>
                          ) : null}

                          {pref.status === "active" ? (
                            <>
                              <button
                                type="button"
                                className="mem-inline-link"
                                onClick={() => beginEdit(pref)}
                              >
                                编辑
                              </button>
                              <button
                                type="button"
                                className="mem-inline-link"
                                onClick={() => void togglePinned(pref)}
                              >
                                {pref.pinned ? "取消常驻" : "常驻"}
                              </button>
                              <button
                                type="button"
                                className="mem-inline-link"
                                onClick={() => void togglePaused(pref)}
                              >
                                {pref.paused ? "恢复" : "暂停"}
                              </button>
                              <button
                                type="button"
                                className="mem-inline-link danger"
                                onClick={() => void decide(pref, "revoke")}
                              >
                                撤销
                              </button>
                            </>
                          ) : null}
                        </div>
                      </div>

                      {expanded && hasEvidence ? (
                        <div className="mem-evidence-flat">
                          {pref.evidenceSource === "chat" ? (
                            <div className="mem-ev-note">
                              来自对话确认
                              {pref.evidenceReason ? `：${pref.evidenceReason}` : ""}
                            </div>
                          ) : pref.evidenceReason ? (
                            <div className="mem-ev-note">理由：{pref.evidenceReason}</div>
                          ) : null}
                          {pref.evidenceItems.map((evidence, index) => (
                            <div
                              className="mem-ev-item"
                              key={`${pref.id}-${evidence.itemId ?? "x"}-${index}`}
                            >
                              <span className="mem-ev-date">
                                {evidence.createdAt.slice(5, 16)}
                              </span>
                              <span
                                className={`nb-tag ${
                                  evidence.action === "down" ? "avoid" : "neutral"
                                }`}
                              >
                                {actionLabel(evidence.action)}
                              </span>
                              {evidence.title ? (
                                <span className="mem-ev-title">{evidence.title}</span>
                              ) : null}
                              {evidence.comment ? (
                                <div className="mem-ev-comment">“{evidence.comment}”</div>
                              ) : null}
                            </div>
                          ))}
                        </div>
                      ) : null}
                    </div>
                  </div>
                );
              })}
            </div>
          ))}
        </section>
      </div>

      {toast ? <div className="app-toast">{toast}</div> : null}
    </section>
  );
}
