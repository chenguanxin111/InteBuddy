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
      // 智能默认标签：有待确认先看待确认，否则优先看生效中，避免一进来面对空列表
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

  // 应用内联动刷新：偏好始终刷新；只有画像草稿未修改时才覆盖表单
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
      // 用顿号归一化后的数组回填，保证显示与落库一致
      const normalized = formFromProfile(payload);
      setForm(normalized);
      setSavedForm(normalized);
      setToast("个人画像已保存");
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
      setToast(next ? "已开启探索破茧位" : "已关闭探索破茧位");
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
        setToast("已启用该品味规则");
      } else {
        await revokePreference(pref.id);
        setToast("已撤销，仅影响后续简报执行，不改写历史简报");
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
      setToast(pref.pinned ? "已取消置顶" : "已置顶常驻，永不衰减");
      await refreshPreferences();
    } catch (e) {
      setError(String(e));
    }
  }

  async function togglePaused(pref: PreferenceRow) {
    setError("");
    try {
      await updatePreference({ id: pref.id, paused: !pref.paused });
      setToast(pref.paused ? "已恢复该规则" : "已暂停该规则，暂不参与排序");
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
      setError("规则文案不能为空");
      return;
    }
    setError("");
    try {
      await updatePreference({ id: pref.id, ruleText: text });
      setEditingId(null);
      await refreshPreferences();
      setToast("规则已更新");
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
        pref.taskId == null ? "全局偏好" : `任务 · ${pref.taskName ?? `#${pref.taskId}`}`;
      if (!map.has(key)) map.set(key, { key, title, items: [] });
      map.get(key)!.items.push(pref);
    }
    return Array.from(map.values());
  }, [preferences, statusFilter, scopeFilter]);

  return (
    <section className="page-view mem-page">
      <header className="page-head">
        <h2>个人画像与记忆</h2>
        <p className="count">
          画像与品味规则会参与后续检索、排序与撰稿；撤销或暂停只影响后续，不改写已生成的简报。
        </p>
      </header>

      {error ? <p className="err">{error}</p> : null}
      {loading && savedForm === null ? <p className="hint">读取中…</p> : null}

      {/* ---------- 全局个人画像与反茧房策略 ---------- */}
      <div className="mem-profile">
        <div className="mem-profile-head">
          <h3>个人画像</h3>
          <span className="mem-profile-tip">也可以在右侧对话里直接让 AI 帮你更新画像</span>
          {dirty ? (
            <span className="mem-unsaved">
              <i aria-hidden="true" />
              未保存
            </span>
          ) : (
            <span className="mem-saved">已保存</span>
          )}
          <button
            className={`mem-save${dirty ? " primary" : " ghost"}`}
            disabled={!dirty || savingProfile}
            onClick={() => void saveProfile()}
          >
            {savingProfile ? "保存中…" : "保存画像"}
          </button>
        </div>

        <div className="mem-profile-grid">
          <div className="mem-field">
            <label>身份与专业背景</label>
            <input
              className="mem-input"
              value={form.identity}
              placeholder="如：大三计算机专业学生，准备算法实习与学科竞赛"
              onChange={(e) => setForm({ ...form, identity: e.currentTarget.value })}
            />
          </div>
          <div className="mem-field">
            <label>核心长期关注方向</label>
            <input
              className="mem-input"
              value={form.interests}
              placeholder="如：AI 大模型工程、开源模型、存储芯片、重要高校赛事"
              onChange={(e) => setForm({ ...form, interests: e.currentTarget.value })}
            />
          </div>
          <div className="mem-field">
            <label>期望阅读风格与深度</label>
            <textarea
              className="mem-textarea"
              value={form.readingStyle}
              placeholder="如：偏重技术原理、一手来源与基准数据，少看情绪化口水文"
              onChange={(e) => setForm({ ...form, readingStyle: e.currentTarget.value })}
            />
          </div>
          <div className="mem-field">
            <label>全局噪音红线</label>
            <textarea
              className="mem-textarea"
              value={form.redlines}
              placeholder="如：培训机构软广、标题党、无增量搬运稿"
              onChange={(e) => setForm({ ...form, redlines: e.currentTarget.value })}
            />
          </div>
        </div>

        <div className="mem-anti">
          <div className="mem-setting-row">
            <div className="mem-setting-text">
              <div className="mem-setting-title">画像影响范围</div>
              <p className="mem-note">
                均衡模式下，画像只调节阅读深度、过滤红线并在竞赛清单中匹配专业，绝不把跨领域日报强行窄化。
              </p>
            </div>
            <div className="mem-setting-control">
              <div className="mem-seg" role="group" aria-label="画像影响范围">
                <button
                  type="button"
                  className={form.antiBubbleMode === "balanced" ? "on" : ""}
                  onClick={() => setForm({ ...form, antiBubbleMode: "balanced" })}
                >
                  均衡防茧房
                </button>
                <button
                  type="button"
                  className={form.antiBubbleMode === "focused" ? "on" : ""}
                  onClick={() => setForm({ ...form, antiBubbleMode: "focused" })}
                >
                  深度个性化
                </button>
              </div>
            </div>
          </div>

          <div className="mem-setting-row">
            <div className="mem-setting-text">
              <div className="mem-setting-title">探索破茧位</div>
              <p className="mem-note">
                每期日报尽量保留 1 条高质量跨子领域或不同视角内容，防止信息茧房。
              </p>
            </div>
            <div className="mem-setting-control">
              <button
                type="button"
                className="mem-switch"
                aria-pressed={explorationEnabled}
                disabled={savingExploration}
                onClick={() => void toggleExploration(!explorationEnabled)}
              >
                <span className={`mem-switch-track${explorationEnabled ? " on" : ""}`}>
                  <span className="mem-switch-dot" />
                </span>
                <span className="mem-switch-label">
                  {explorationEnabled ? "已开启" : "已关闭"}
                </span>
              </button>
            </div>
          </div>
        </div>
      </div>

      {/* ---------- 品味记忆中心 ---------- */}
      <div className="mem-center">
        <div className="mem-center-head">
          <h3>品味记忆中心</h3>
          <span className="mem-profile-tip">按任务隔离，绝不串味</span>
        </div>

        <div className="mem-filters">
          <div className="mem-filter-pills">
            {(Object.keys(STATUS_LABELS) as StatusFilter[]).map((key) => (
              <button
                key={key}
                type="button"
                className={`filter-pill${statusFilter === key ? " on" : ""}`}
                onClick={() => changeStatus(key)}
              >
                {STATUS_LABELS[key]}
                <span className="pill-count">{counts[key]}</span>
              </button>
            ))}
          </div>
          <select
            className="mem-select mem-scope-select"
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

        {!loading && groups.length === 0 ? (
          <p className="hint">当前筛选下还没有品味记忆。对同类内容累计两次反馈后会自动提炼。</p>
        ) : null}

        {groups.map((group) => (
          <div className="mem-group" key={group.key}>
            <div className="mem-group-head">
              <span>{group.title}</span>
              <span className="mem-group-count">{group.items.length} 条</span>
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
                <div className="mem-card" key={pref.id}>
                  <span className={`mem-bar ${prefer ? "prefer" : "avoid"}`} aria-hidden="true" />
                  <div className="mem-card-main">
                    <div className="mem-card-head">
                      <span className="mem-tag scope">
                        {pref.taskId == null
                          ? "全局偏好"
                          : `任务专属 · ${pref.taskName ?? `#${pref.taskId}`}`}
                      </span>
                      <span className={`mem-tag ${prefer ? "prefer" : "avoid"}`}>
                        {prefer ? "优先多推" : "尽量少推"}
                      </span>
                      <span className="mem-tag decay">
                        {pref.paused
                          ? "已暂停"
                          : pref.pinned
                            ? "常驻不衰减"
                            : `强度 ${retention}% · 30 天半衰期`}
                      </span>
                    </div>

                    {editing ? (
                      <div className="mem-edit">
                        <input
                          className="mem-input"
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
                        <button className="mem-btn primary" onClick={() => void saveEdit(pref)}>
                          保存
                        </button>
                        <button className="mem-btn" onClick={() => setEditingId(null)}>
                          取消
                        </button>
                      </div>
                    ) : (
                      <p className="mem-rule">{pref.ruleText}</p>
                    )}

                    <div className="mem-actions">
                      {pref.status === "proposed" ? (
                        <>
                          <button className="mem-btn primary" onClick={() => void decide(pref, "confirm")}>
                            启用
                          </button>
                          <button className="mem-btn" onClick={() => beginEdit(pref)}>
                            编辑
                          </button>
                          <button className="mem-btn" onClick={() => void decide(pref, "revoke")}>
                            忽略
                          </button>
                        </>
                      ) : null}

                      {pref.status === "active" ? (
                        <>
                          <button className="mem-btn" onClick={() => beginEdit(pref)}>
                            编辑
                          </button>
                          <button className="mem-btn" onClick={() => void togglePinned(pref)}>
                            {pref.pinned ? "取消置顶" : "置顶常驻"}
                          </button>
                          <button className="mem-btn" onClick={() => void togglePaused(pref)}>
                            {pref.paused ? "恢复" : "暂停"}
                          </button>
                          <button className="mem-btn danger" onClick={() => void decide(pref, "revoke")}>
                            撤销
                          </button>
                        </>
                      ) : null}
                    </div>

                    {hasEvidence ? (
                      <>
                        <button
                          type="button"
                          className="mem-evidence-toggle"
                          onClick={() => setExpandedId(expanded ? null : pref.id)}
                        >
                          查看溯源依据（
                          {pref.evidenceItems.length > 0
                            ? `${pref.evidenceItems.length} 条反馈`
                            : "对话确认"}
                          ）{expanded ? "▾" : "▸"}
                        </button>
                        {expanded ? (
                          <div className="mem-evidence">
                            {pref.evidenceSource === "chat" ? (
                              <div className="mem-evidence-reason">
                                来自对话确认
                                {pref.evidenceReason ? `：${pref.evidenceReason}` : ""}
                              </div>
                            ) : pref.evidenceReason ? (
                              <div className="mem-evidence-reason">
                                提炼理由：{pref.evidenceReason}
                              </div>
                            ) : null}
                            {pref.evidenceItems.map((evidence, index) => (
                              <div
                                className="mem-evidence-item"
                                key={`${pref.id}-${evidence.itemId ?? "x"}-${index}`}
                              >
                                <div className="mem-evidence-meta">
                                  <span className="mem-evidence-date">
                                    {evidence.createdAt.slice(0, 16)}
                                  </span>
                                  <span
                                    className={`mem-tag ${
                                      evidence.action === "up"
                                        ? "prefer"
                                        : evidence.action === "down"
                                          ? "avoid"
                                          : ""
                                    }`}
                                  >
                                    {actionLabel(evidence.action)}
                                  </span>
                                  {evidence.title ? (
                                    <span className="mem-evidence-title">{evidence.title}</span>
                                  ) : null}
                                </div>
                                {evidence.comment ? (
                                  <div className="mem-evidence-comment">“{evidence.comment}”</div>
                                ) : null}
                              </div>
                            ))}
                          </div>
                        ) : null}
                      </>
                    ) : null}
                  </div>
                </div>
              );
            })}
          </div>
        ))}
      </div>

      {toast ? <div className="app-toast">{toast}</div> : null}
    </section>
  );
}
