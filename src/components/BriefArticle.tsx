import { useState } from "react";
import type { MouseEvent as ReactMouseEvent } from "react";
import { openExternal } from "../api/tauri";
import type { AnnotationRow, BriefItem, BriefView } from "../types";
import { SOURCE_LABEL } from "../types";

type Props = {
  brief: BriefView;
  annotations: AnnotationRow[];
  onFeedback: (item: BriefItem, kind: "up" | "down") => void;
  onComment: (item: BriefItem, quote?: string) => void;
  onDive: (item: BriefItem) => void;
  onAddContext: (item: BriefItem, quote?: string) => void;
  onSaveAnnotation: (item: BriefItem, action: string, quote: string) => void;
  onShowAnnotations: (item: BriefItem) => void;
};

/** 兼容新旧探索位键名：优先 isExploration，其次旧版 exploration */
function isExplorationItem(item: BriefItem): boolean {
  const detail = item.scoreDetail ?? {};
  return detail.isExploration === true || detail.exploration === true;
}

function recommendationReasons(item: BriefItem): string[] {
  const detail = item.scoreDetail ?? {};
  const reasons: string[] = [];

  // 模型生成的推荐理由优先放第一行
  const modelReason = typeof detail.recommendReason === "string" ? detail.recommendReason.trim() : "";
  if (modelReason) reasons.push(`✦ ${modelReason}`);
  // 已抓取原文核验标记
  if (detail.webFetched === true) reasons.push("已抓取原文核验，摘要含原文关键段落");

  const authority = Number(detail.authority ?? 0);
  if (authority >= 0.99) reasons.push("来源权威度：arXiv 论文 1.00");
  else if (authority >= 0.8) reasons.push("来源权威度：知乎站内 0.85");
  else if (authority > 0) reasons.push("来源权威度：知乎全网 0.70");

  const freshness = Number(detail.freshness ?? 0);
  if (freshness >= 0.75) reasons.push("新鲜度：近期发布，衰减很小");
  else if (freshness >= 0.35) reasons.push("新鲜度：本周内发布");
  else if (freshness > 0) reasons.push("新鲜度：发布时间较久，已做衰减");

  const titleHits = Number(detail.titleHits ?? 0);
  if (titleHits > 0) reasons.push(`关键词：标题命中 ${titleHits} 个检索词`);
  else if (detail.exploration) reasons.push("探索位：不含检索词，但用于避免信息茧房");

  const preference = Number(detail.preference ?? 0);
  if (preference > 0) reasons.push(`偏好加分：+${preference.toFixed(2)}（与你此前反馈一致）`);
  else if (preference < 0) reasons.push(`偏好减分：${preference.toFixed(2)}`);

  const soft = Number(detail.softPenalty ?? 0);
  if (soft < 0) reasons.push(`弱营销词扣分：${soft.toFixed(2)}`);

  const quality = Number(detail.quality ?? 0);
  if (quality < 0) reasons.push("摘要偏短，质量分略低");

  if (!reasons.length) reasons.push("按来源权威度、新鲜度与关键词命中综合排序");
  return reasons;
}

export default function BriefArticle({
  brief,
  annotations,
  onFeedback,
  onComment,
  onDive,
  onAddContext,
  onSaveAnnotation,
  onShowAnnotations,
}: Props) {
  const [expandedReasons, setExpandedReasons] = useState<number[]>([]);
  const [selectionMark, setSelectionMark] = useState<{
    item: BriefItem;
    text: string;
    x: number;
    y: number;
  } | null>(null);

  function toggleReasons(itemId: number) {
    setExpandedReasons((current) =>
      current.includes(itemId) ? current.filter((id) => id !== itemId) : [...current, itemId]
    );
  }

  function annotationCount(itemId: number) {
    return annotations.filter((mark) => mark.itemId === itemId).length;
  }

  function clearSelection() {
    window.getSelection()?.removeAllRanges();
    setSelectionMark(null);
  }

  function handleTextSelection(event: ReactMouseEvent<HTMLElement>) {
    const target = event.target as HTMLElement;
    if (target.closest(".selection-actions")) return;

    const selection = window.getSelection();
    if (!selection || selection.isCollapsed || selection.rangeCount === 0) {
      setSelectionMark(null);
      return;
    }

    const text = selection.toString().replace(/\s+/g, " ").trim();
    if (!text) {
      setSelectionMark(null);
      return;
    }

    const range = selection.getRangeAt(0);
    const node = range.commonAncestorContainer;
    const element =
      node.nodeType === Node.ELEMENT_NODE ? (node as Element) : node.parentElement;
    const host = element?.closest("[data-item-id]") as HTMLElement | null;
    const itemId = host?.dataset.itemId ? Number(host.dataset.itemId) : 0;
    if (!itemId) {
      setSelectionMark(null);
      return;
    }

    const item = brief.sections
      .flatMap((section) => section.items)
      .find((entry) => entry.id === itemId);
    if (!item) return;

    const rect = range.getBoundingClientRect();
    const x = Math.max(12, Math.min(rect.left + rect.width / 2 - 150, window.innerWidth - 316));
    const y = rect.top > 190 ? rect.top - 54 : Math.min(rect.bottom + 10, window.innerHeight - 70);
    setSelectionMark({ item, text: text.slice(0, 300), x, y });
  }

  function decideSelection(action: "up" | "down" | "comment" | "to_chat") {
    const mark = selectionMark;
    if (!mark) return;

    if (action === "comment") {
      onComment(mark.item, mark.text);
      clearSelection();
      return;
    }

    clearSelection();
    if (action === "to_chat") {
      onAddContext(mark.item, mark.text);
      onSaveAnnotation(mark.item, "to_chat", mark.text);
      return;
    }

    onFeedback(mark.item, action);
    onSaveAnnotation(mark.item, action, mark.text);
  }

  return (
    <section className="brief-article" onMouseUp={handleTextSelection}>
      {selectionMark ? (
        <div
          className="selection-actions"
          style={{ left: selectionMark.x, top: selectionMark.y }}
        >
          <span className="selection-actions-title">这段怎么处理？</span>
          <button className="chip-btn" onClick={() => decideSelection("up")}>
            赞
          </button>
          <button className="chip-btn" onClick={() => decideSelection("down")}>
            踩
          </button>
          <button className="chip-btn" onClick={() => decideSelection("comment")}>
            短评
          </button>
          <button className="chip-btn" onClick={() => decideSelection("to_chat")}>
            加入对话
          </button>
          <button className="link" onClick={clearSelection}>
            取消
          </button>
        </div>
      ) : null}

      {brief.keyPoints.length > 0 ? (
        <div className="keypoints">
          <h3>本期要点</h3>
          <ul>
            {brief.keyPoints.map((point, index) => (
              <li key={index}>{point}</li>
            ))}
          </ul>
        </div>
      ) : null}

      {brief.sections.map((section) => (
        <div className="brief-section" key={section.topic}>
          <h3>{section.topic}</h3>
          {section.items.map((item) => (
            <article className="brief-item" key={item.id} data-item-id={item.id}>
              <button className="title" onClick={() => void openExternal(item.url)}>
                {item.title}
              </button>
              <div className="meta">
                <span className="badge">{SOURCE_LABEL[item.source] ?? item.source}</span>
                <span>{item.publishedAt.slice(0, 10)}</span>
                {isExplorationItem(item) ? (
                  <span className="explore-tag">探索发现</span>
                ) : null}
              </div>
              {item.summary ? <p className="snippet">{item.summary}</p> : null}
              {item.relation ? (
                <p className="relation">与你关注点的关系：{item.relation}</p>
              ) : null}

              <button className="link" onClick={() => toggleReasons(item.id)}>
                {expandedReasons.includes(item.id) ? "收起推荐理由" : "为什么推荐给我"}
              </button>
              {expandedReasons.includes(item.id) ? (
                <ul className="reason-list">
                  {recommendationReasons(item).map((reason) => (
                    <li key={reason}>{reason}</li>
                  ))}
                </ul>
              ) : null}

              {item.relatedLinks && item.relatedLinks.length > 0 ? (
                <div className="related-links">
                  <span className="related-links-label">同事件其他报道</span>
                  {item.relatedLinks.map((link) => (
                    <button
                      className="related-link"
                      key={link.url}
                      title={link.url}
                      onClick={() => void openExternal(link.url)}
                    >
                      <span className="badge muted">{SOURCE_LABEL[link.source] ?? link.source}</span>
                      <span className="related-link-title">{link.title}</span>
                    </button>
                  ))}
                </div>
              ) : null}

              <div className="brief-actions">
                <button className="chip-btn" onClick={() => onFeedback(item, "up")}>
                  有用
                </button>
                <button className="chip-btn" onClick={() => onFeedback(item, "down")}>
                  不感兴趣
                </button>
                <button className="chip-btn" onClick={() => onComment(item)}>
                  短评
                </button>
                <button className="chip-btn" onClick={() => onDive(item)}>
                  深挖
                </button>
                <button className="chip-btn" onClick={() => onAddContext(item)}>
                  加入对话
                </button>
                {annotationCount(item.id) > 0 ? (
                  <button className="chip-btn annot" onClick={() => onShowAnnotations(item)}>
                    批注 {annotationCount(item.id)}
                  </button>
                ) : null}
              </div>
            </article>
          ))}
        </div>
      ))}

      {brief.sections.length === 0 ? (
        <p className="empty">本期没有通过筛选的条目，可以放宽检索词或屏蔽词再试。</p>
      ) : null}
    </section>
  );
}
