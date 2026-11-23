import { useState } from "react";
import type { FilteredItem } from "../types";
import { SOURCE_LABEL } from "../types";

type Props = {
  items: FilteredItem[];
  onRestore: (item: FilteredItem) => void;
  restoringId: number | null;
};

export default function FilteredDrawer({ items, onRestore, restoringId }: Props) {
  const [open, setOpen] = useState(false);

  if (!items.length) return null;

  return (
    <section className="filtered">
      <button className="filtered-head" onClick={() => setOpen((current) => !current)}>
        <span>已过滤（{items.length} 条）</span>
        <span className="muted">{open ? "收起" : "查看原因与恢复"}</span>
      </button>

      {open ? (
        <div className="filtered-list">
          {items.map((item) => (
            <div className="filtered-item" key={item.id}>
              <div className="filtered-title">{item.title}</div>
              <div className="filtered-meta">
                <span className="badge">{SOURCE_LABEL[item.source] ?? item.source}</span>
                <span>{item.publishedAt.slice(0, 10)}</span>
              </div>
              <p className="filtered-reason">过滤原因：{item.reason || "未记录"}</p>
              <button
                className="chip-btn"
                disabled={restoringId === item.id}
                onClick={() => onRestore(item)}
              >
                {restoringId === item.id ? "恢复中…" : "恢复到本期"}
              </button>
            </div>
          ))}
        </div>
      ) : null}
    </section>
  );
}
