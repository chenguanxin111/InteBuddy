import { useEffect, useState } from "react";
import type { MouseEvent as ReactMouseEvent, ReactNode } from "react";
import { openExternal } from "../api/tauri";
import type { AnnotationRow, BriefItem, BriefView, SourceTier } from "../types";
import { SOURCE_LABEL, SOURCE_TIER_LABEL } from "../types";

type Props = {
  brief: BriefView;
  annotations: AnnotationRow[];
  feedbackMap: Record<number, "up" | "down">;
  onFeedback: (item: BriefItem, kind: "up" | "down", fromSelection?: boolean) => void;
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

/** 优先读取审校产出的 sourceTier，历史简报缺失时按 source 自动兜底映射 */
function resolveSourceTier(item: BriefItem): SourceTier {
  const raw = typeof item.scoreDetail?.sourceTier === "string"
    ? item.scoreDetail.sourceTier.trim().toLowerCase()
    : "";
  if (raw === "primary" || raw === "paper" || raw === "news" || raw === "community") {
    return raw;
  }
  switch (item.source) {
    case "arxiv":
      return "paper";
    case "rss":
      return "primary";
    case "zhihu_site":
    case "zhihu_global":
      return "community";
    default:
      return "news";
  }
}

/** brightdata / google_news / rss 携带真实媒体/频道名时直接展示，让用户一眼辨别来源 */
function resolveSourceDisplay(item: BriefItem): { text: string; title: string } {
  const baseLabel = SOURCE_LABEL[item.source] ?? item.source;
  const author = (item.author ?? "").trim();
  if (
    (item.source === "brightdata" || item.source === "google_news" || item.source === "rss") &&
    author
  ) {
    return {
      text: author,
      title: `${baseLabel} · ${author}`,
    };
  }
  return { text: baseLabel, title: baseLabel };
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
  if (authority > 0) {
    const sourceName = SOURCE_LABEL[item.source] ?? item.source;
    reasons.push(`来源权威度：${sourceName} ${authority.toFixed(2)}`);
  }

  const freshness = Number(detail.freshness ?? 0);
  if (freshness >= 0.75) reasons.push("新鲜度：近期发布，衰减很小");
  else if (freshness >= 0.35) reasons.push("新鲜度：本周内发布");
  else if (freshness > 0) reasons.push("新鲜度：发布时间较久，已做衰减");

  const titleHits = Number(detail.titleHits ?? 0);
  if (titleHits > 0) reasons.push(`关键词：标题命中 ${titleHits} 个检索词`);
  else if (isExplorationItem(item)) reasons.push("探索位：不含检索词，但用于避免信息茧房");

  const preference = Number(detail.preference ?? 0);
  if (preference > 0) reasons.push(`偏好加分：+${preference.toFixed(2)}（与你此前反馈一致）`);
  else if (preference < 0) reasons.push(`偏好减分：${preference.toFixed(2)}`);

  const soft = Number(detail.softPenalty ?? 0);
  if (soft < 0) reasons.push(`弱营销词扣分：${soft.toFixed(2)}`);

  const secondary = Number(detail.secondaryPenalty ?? 0);
  if (secondary < 0) reasons.push(`二手综述标题降权：${secondary.toFixed(2)}`);

  const quality = Number(detail.quality ?? 0);
  if (quality < 0) reasons.push("摘要偏短，质量分略低");

  if (!reasons.length) reasons.push("按来源权威度、新鲜度与关键词命中综合排序");
  return reasons;
}

export default function BriefArticle({
  brief,
  annotations,
  feedbackMap,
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

  // 划词浮条：点空白处、按 Esc 或滚动正文时自动收起，避免悬空留在屏幕上
  useEffect(() => {
    if (!selectionMark) return;
    const dismiss = () => setSelectionMark(null);
    const onPointerDown = (event: MouseEvent) => {
      const target = event.target as HTMLElement | null;
      if (target?.closest(".selection-actions")) return;
      dismiss();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      window.getSelection()?.removeAllRanges();
      dismiss();
    };
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    window.addEventListener("scroll", dismiss, true);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("scroll", dismiss, true);
    };
  }, [selectionMark]);

  // 根据该条目的批注记录拼出具体提示，如“已批注（赞 / 短评：xxx）：点击查看或删除”
  function annotationHint(item: BriefItem): string {
    const marks = annotations.filter((mark) => mark.itemId === item.id);
    if (marks.length === 0) return "已批注：点击查看或删除";
    const parts: string[] = [];
    if (marks.some((mark) => mark.action === "up")) parts.push("赞");
    if (marks.some((mark) => mark.action === "down")) parts.push("踩");
    if (marks.some((mark) => mark.action === "to_chat")) parts.push("加入对话");
    const notes = marks
      .map((mark) => (mark.note ?? "").trim())
      .filter(Boolean)
      .join("；");
    if (notes) parts.push(`短评：${notes.slice(0, 20)}`);
    else if (marks.some((mark) => mark.action === "comment")) parts.push("短评");
    if (parts.length === 0) return "已批注：点击查看或删除";
    return `已批注（${parts.join(" / ")}）：点击查看或删除`;
  }

  /**
   * 纯 React 节点高亮：把该条目下非空 quote 在正文中定位并包裹 <mark>。
   * 多处重叠时合并区间，找不到精确子串时安全跳过，绝不丢字。
   */
  function renderHighlighted(text: string, item: BriefItem): ReactNode {
    const hint = annotationHint(item);
    const quotes = Array.from(
      new Set(
        annotations
          .filter(
            (mark) =>
              mark.itemId === item.id &&
              mark.quote &&
              mark.quote.replace(/\s+/g, "").length >= 2
          )
          .map((mark) => mark.quote.trim())
      )
    ).filter((quote) => text.includes(quote));
    if (quotes.length === 0) return text;

    const ranges: Array<{ start: number; end: number }> = [];
    for (const quote of quotes) {
      let from = 0;
      while (ranges.length < 100) {
        const index = text.indexOf(quote, from);
        if (index < 0) break;
        ranges.push({ start: index, end: index + quote.length });
        from = index + quote.length;
      }
    }
    ranges.sort((a, b) => a.start - b.start || b.end - a.end);
    const merged: Array<{ start: number; end: number }> = [];
    for (const range of ranges) {
      const last = merged[merged.length - 1];
      if (last && range.start <= last.end) {
        if (range.end > last.end) last.end = range.end;
      } else {
        merged.push({ ...range });
      }
    }

    const nodes: ReactNode[] = [];
    let cursor = 0;
    merged.forEach((range, index) => {
      if (range.start > cursor) nodes.push(text.slice(cursor, range.start));
      nodes.push(
        <mark
          key={`quote-${item.id}-${range.start}-${index}`}
          className="quote-highlight"
          title={hint}
          onClick={(event) => {
            event.stopPropagation();
            onShowAnnotations(item);
          }}
        >
          {text.slice(range.start, range.end)}
        </mark>
      );
      cursor = range.end;
    });
    if (cursor < text.length) nodes.push(text.slice(cursor));
    return nodes;
  }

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

    // 划词浮条的赞/踩是显式批注动作，标记 fromSelection，不要走按钮的取消切换逻辑
    onFeedback(mark.item, action, true);
    onSaveAnnotation(mark.item, action, mark.text);
  }

  return (
    <section className="brief-article" onMouseUp={handleTextSelection}>
      {selectionMark ? (
        <div
          className="selection-actions"
          style={{ left: selectionMark.x, top: selectionMark.y }}
        >
          <button className="selection-btn primary" onClick={() => decideSelection("to_chat")}>
            加入对话
          </button>
          <button className="selection-btn" onClick={() => decideSelection("up")}>
            赞
          </button>
          <button className="selection-btn" onClick={() => decideSelection("down")}>
            踩
          </button>
          <button className="selection-btn" onClick={() => decideSelection("comment")}>
            短评
          </button>
          <button className="selection-close" title="关闭" onClick={clearSelection}>
            ×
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
                {(() => {
                  const tier = resolveSourceTier(item);
                  const src = resolveSourceDisplay(item);
                  return (
                    <>
                      <span className={`brief-tier-tag tier-${tier}`}>
                        {SOURCE_TIER_LABEL[tier]}
                      </span>
                      <span className="brief-meta-sep" aria-hidden="true">·</span>
                      <span className="brief-source-tag" title={src.title}>
                        {src.text}
                      </span>
                      {item.publishedAt ? (
                        <>
                          <span className="brief-meta-sep" aria-hidden="true">·</span>
                          <span className="brief-date">{item.publishedAt.slice(0, 10)}</span>
                        </>
                      ) : null}
                    </>
                  );
                })()}
                {isExplorationItem(item) ? (
                  <span className="explore-tag">探索发现</span>
                ) : null}
              </div>
              {item.summary ? (
                <p className="snippet">{renderHighlighted(item.summary, item)}</p>
              ) : null}
              {item.relation ? (
                <p className="relation">
                  与你关注点的关系：{renderHighlighted(item.relation, item)}
                </p>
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
                <div className="brief-actions-left">
                  <button
                    type="button"
                    className={`brief-icon-btn nb-tip feedback-btn${
                      feedbackMap[item.id] === "up" ? " active-up" : ""
                    }`}
                    aria-pressed={feedbackMap[item.id] === "up"}
                    data-tip={feedbackMap[item.id] === "up" ? "取消有用" : "有用"}
                    aria-label="有用"
                    onClick={() => onFeedback(item, "up")}
                  >
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round">
                      <path d="M7 10v12" />
                      <path d="M15 5.88 14 10h5.83a2 2 0 0 1 1.92 2.56l-2.33 8A2 2 0 0 1 17.5 22H4a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2h2.76a2 2 0 0 0 1.79-1.11L12 2a3.13 3.13 0 0 1 3 3.88Z" />
                    </svg>
                  </button>

                  <button
                    type="button"
                    className={`brief-icon-btn nb-tip feedback-btn${
                      feedbackMap[item.id] === "down" ? " active-down" : ""
                    }`}
                    aria-pressed={feedbackMap[item.id] === "down"}
                    data-tip={feedbackMap[item.id] === "down" ? "取消不感兴趣" : "不感兴趣"}
                    aria-label="不感兴趣"
                    onClick={() => onFeedback(item, "down")}
                  >
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round">
                      <path d="M17 14V2" />
                      <path d="M9 18.12 10 14H4.17a2 2 0 0 1-1.92-2.56l2.33-8A2 2 0 0 1 6.5 2H20a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2h-2.76a2 2 0 0 0-1.79 1.11L12 22a3.13 3.13 0 0 1-3-3.88Z" />
                    </svg>
                  </button>

                  <button
                    type="button"
                    className="brief-icon-btn nb-tip"
                    data-tip="写短评"
                    aria-label="写短评"
                    onClick={() => onComment(item)}
                  >
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round">
                      <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" />
                    </svg>
                  </button>

                  <span className="brief-actions-sep" aria-hidden="true" />

                  <button
                    type="button"
                    className="brief-action-btn"
                    onClick={() => onDive(item)}
                  >
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round">
                      <path d="M12 3l1.7 4.7L18.5 9.5l-4.8 1.8L12 16l-1.7-4.7L5.5 9.5l4.8-1.8L12 3z" />
                    </svg>
                    <span>深挖</span>
                  </button>

                  <button
                    type="button"
                    className="brief-action-btn"
                    onClick={() => onAddContext(item)}
                  >
                    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round">
                      <path d="M12 5v14M5 12h14" />
                    </svg>
                    <span>对话</span>
                  </button>

                  {annotationCount(item.id) > 0 ? (
                    <button
                      type="button"
                      className="brief-action-btn annot"
                      onClick={() => onShowAnnotations(item)}
                    >
                      批注 {annotationCount(item.id)}
                    </button>
                  ) : null}
                </div>

                <button
                  type="button"
                  className={`brief-reason-toggle${
                    expandedReasons.includes(item.id) ? " open" : ""
                  }`}
                  onClick={() => toggleReasons(item.id)}
                >
                  <span>推荐理由</span>
                  <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.6">
                    <path d="m4.5 6.5 3.5 3.5 3.5-3.5" strokeLinecap="round" strokeLinejoin="round" />
                  </svg>
                </button>
              </div>

              {expandedReasons.includes(item.id) ? (
                <ul className="reason-list">
                  {recommendationReasons(item).map((reason) => (
                    <li key={reason}>{reason}</li>
                  ))}
                </ul>
              ) : null}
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
