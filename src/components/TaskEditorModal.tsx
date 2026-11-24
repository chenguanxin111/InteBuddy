import { useEffect, useState } from "react";
import { getTaskDraft, updateTask } from "../api/tauri";
import type { Draft, ProviderMeta, TaskRow } from "../types";
import DraftEditor from "./DraftEditor";

type Props = {
  task: TaskRow;
  providers: ProviderMeta[];
  onClose: () => void;
  onSaved: (task: TaskRow) => void;
};

export default function TaskEditorModal({ task, providers, onClose, onSaved }: Props) {
  const [draft, setDraft] = useState<Draft | null>(null);
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    let cancelled = false;
    setDraft(null);
    setError("");
    void getTaskDraft(task.id)
      .then((value) => {
        if (!cancelled) setDraft(value);
      })
      .catch((e) => {
        if (!cancelled) setError(String(e));
      });
    return () => {
      cancelled = true;
    };
  }, [task.id]);

  async function save() {
    if (!draft) return;
    setSaving(true);
    setError("");
    try {
      const updated = await updateTask(task.id, draft);
      onSaved(updated);
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className="overlay" onClick={onClose}>
      <div className="modal wide" onClick={(e) => e.stopPropagation()}>
        <h2>编辑任务</h2>
        <p className="modal-sub">修改会立即生效，并重新计算下次执行时间。</p>

        {error ? <p className="err">{error}</p> : null}

        {draft ? (
          <div className="taskcard-body">
            <DraftEditor
              draft={draft}
              providers={providers}
              onChange={(patch) => setDraft((current) => (current ? { ...current, ...patch } : current))}
            />
            <div className="row">
              <button className="primary" onClick={() => void save()} disabled={saving}>
                {saving ? "保存中…" : "保存"}
              </button>
              <button className="ghost" onClick={onClose}>
                取消
              </button>
            </div>
          </div>
        ) : (
          <p className="hint">读取中…</p>
        )}
      </div>
    </div>
  );
}
