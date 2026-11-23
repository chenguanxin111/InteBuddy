import { useState } from "react";
import type { BriefItem } from "../types";

type Props = {
  item: BriefItem;
  onClose: () => void;
  onSubmit: (text: string) => void;
};

export default function CommentModal({ item, onClose, onSubmit }: Props) {
  const [text, setText] = useState("");

  return (
    <div className="overlay" onClick={onClose}>
      <div className="modal" onClick={(e) => e.stopPropagation()}>
        <h2>给这条内容写句短评</h2>
        <p className="modal-sub">{item.title}</p>
        <textarea
          value={text}
          onChange={(e) => setText(e.currentTarget.value)}
          placeholder="例如：这种课程广告以后少推一点"
        />
        <div className="row">
          <button
            className="primary"
            disabled={!text.trim()}
            onClick={() => {
              onSubmit(text.trim());
              onClose();
            }}
          >
            提交
          </button>
          <button className="ghost" onClick={onClose}>
            取消
          </button>
        </div>
      </div>
    </div>
  );
}
