import { useEffect, useState } from "react";
import { deepDiveItem, openExternal } from "../api/tauri";
import type { BriefItem, DeepDive } from "../types";

type Props = {
  item: BriefItem;
  onClose: () => void;
};

export default function DeepDiveDrawer({ item, onClose }: Props) {
  const [dive, setDive] = useState<DeepDive | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [question, setQuestion] = useState("");
  const [asked, setAsked] = useState("");

  async function run(text: string) {
    setLoading(true);
    setError("");
    try {
      const result = await deepDiveItem(item.id, text.trim() ? text.trim() : null);
      setDive(result);
      setAsked(text.trim());
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }

  useEffect(() => {
    void run("");
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [item.id]);

  return (
    <div className="drawer-mask" onClick={onClose}>
      <aside className="drawer" onClick={(e) => e.stopPropagation()}>
        <div className="drawer-head">
          <div>
            <h2>深度挖掘</h2>
            <p className="modal-sub">{item.title}</p>
          </div>
          <button className="ghost" onClick={onClose}>
            关闭
          </button>
        </div>

        <div className="drawer-body">
          <p className="dive-note">由知乎直答生成，仅供参考；事实请以原文为准。</p>

          {loading ? <p className="hint">正在请知乎直答展开…</p> : null}
          {error ? <p className="err">{error}</p> : null}

          {dive ? (
            <div className="dive-content">
              {asked ? <p className="dive-question">追问：{asked}</p> : null}
              <p className="dive-text">{dive.content}</p>
              <p className="dive-meta">
                {dive.model} · {dive.cached ? "缓存结果" : "本次生成"} · {dive.createdAt}
              </p>
            </div>
          ) : null}

          <div className="dive-ask">
            <textarea
              value={question}
              onChange={(e) => setQuestion(e.currentTarget.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !e.shiftKey) {
                  e.preventDefault();
                  if (question.trim() && !loading) void run(question);
                }
              }}
              placeholder="继续追问，例如：这对国内大模型公司意味着什么？"
              rows={2}
            />
            <button
              className="primary"
              disabled={loading || !question.trim()}
              onClick={() => void run(question)}
            >
              {loading ? "生成中…" : "追问"}
            </button>
          </div>

          <button className="link" onClick={() => void openExternal(item.url)}>
            打开原文
          </button>
        </div>
      </aside>
    </div>
  );
}
