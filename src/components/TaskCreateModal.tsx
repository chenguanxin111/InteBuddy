import { useState } from "react";
import { createTask } from "../api/tauri";
import type { Draft, ProviderMeta, TaskRow } from "../types";
import DraftEditor from "./DraftEditor";

type Props = {
  providers: ProviderMeta[];
  onClose: () => void;
  onCreated: (task: TaskRow) => void;
};

function emptyDraft(providers: ProviderMeta[]): Draft {
  return {
    name: "",
    topics: [],
    keywords: [],
    blocks: [],
    goal: "",
    angles: [],
    // 默认勾选已启用且已配置的情报源，用户仍可按需调整
    sources: providers
      .filter((provider) => provider.enabled && provider.configured)
      .map((provider) => provider.id),
    freq: { type: "daily", time: "08:30" },
    freqDays: [],
    timeWindowDays: 7,
    maxPerSource: 20,
    missing: [],
    question: "",
  };
}

export default function TaskCreateModal({ providers, onClose, onCreated }: Props) {
  const [draft, setDraft] = useState<Draft>(() => emptyDraft(providers));
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);

  const canSave = draft.name.trim().length > 0 && draft.keywords.length > 0 && !saving;

  async function save() {
    if (!canSave) return;
    setSaving(true);
    setError("");
    try {
      // 主题为空时用任务名兜底，保证简报与规划器有可用分组
      const payload: Draft = {
        ...draft,
        name: draft.name.trim(),
        topics: draft.topics.length ? draft.topics : [draft.name.trim()],
      };
      const created = await createTask(payload);
      onCreated(created);
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="overlay" onClick={onClose}>
      <div className="modal wide" onClick={(event) => event.stopPropagation()}>
        <h2>新建监控任务</h2>
        <p className="modal-sub">
          手动填写任务名称、监控目标与关注维度；保存后立即生效并按周期执行。
        </p>

        {error ? <p className="err">{error}</p> : null}

        <div className="taskcard-body">
          <DraftEditor
            draft={draft}
            providers={providers}
            onChange={(patch) => setDraft((current) => ({ ...current, ...patch }))}
          />
          {draft.keywords.length === 0 ? (
            <p className="hint">至少填写一个检索词后才能保存。</p>
          ) : null}
          <div className="row">
            <button className="primary" onClick={() => void save()} disabled={!canSave}>
              {saving ? "创建中…" : "创建任务"}
            </button>
            <button className="ghost" onClick={onClose}>
              取消
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
