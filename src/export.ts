// 简报导出：Markdown 文本与长图（PNG）
// 两种格式都必须带 AI 水印，并保留每条内容的原文链接。

export type ExportBriefItem = {
  id: number;
  title: string;
  url: string;
  source: string;
  publishedAt: string;
  summary: string;
  relation: string;
};

export type ExportBriefSection = {
  topic: string;
  items: ExportBriefItem[];
};

export type ExportBrief = {
  taskName: string;
  createdAt: string;
  keyPoints: string[];
  sections: ExportBriefSection[];
  degraded?: boolean;
};

const SOURCE_LABEL: Record<string, string> = {
  arxiv: "arXiv",
  google_news: "Google 新闻",
  brightdata: "Bright Data",
  rss: "RSS",
  zhihu_site: "知乎站内",
  zhihu_global: "知乎全网",
  tavily: "Tavily",
  exa: "Exa",
};

export function briefToMarkdown(brief: ExportBrief): string {
  const lines: string[] = [];
  lines.push(`# ${brief.taskName} · 情报简报`);
  lines.push("");
  lines.push(`> 生成时间：${brief.createdAt}`);
  lines.push(`> 由 InteBuddy 整理，事实请以原文为准；引用内容请以原文链接为准。`);
  if (brief.degraded) lines.push(`> 说明：本期模型摘要不可用，以下为规则筛选后的原始条目。`);
  lines.push("");

  if (brief.keyPoints.length) {
    lines.push("## 本期要点");
    lines.push("");
    for (const point of brief.keyPoints) lines.push(`- ${point}`);
    lines.push("");
  }

  for (const section of brief.sections) {
    lines.push(`## ${section.topic}`);
    lines.push("");
    for (const item of section.items) {
      lines.push(`### [${item.title}](${item.url})`);
      lines.push("");
      lines.push(
        `- 来源：${SOURCE_LABEL[item.source] ?? item.source} · ${item.publishedAt.slice(0, 10)}`
      );
      if (item.summary) lines.push(`- 摘要：${item.summary}`);
      if (item.relation) lines.push(`- 与你关注点的关系：${item.relation}`);
      lines.push(`- 原文：${item.url}`);
      lines.push("");
    }
  }

  if (!brief.sections.length) {
    lines.push("本期没有通过筛选的条目。");
    lines.push("");
  }

  lines.push("---");
  lines.push("");
  lines.push("**AI 整理，事实请以原文为准。** 由 InteBuddy 生成。");
  return lines.join("\n");
}

const WIDTH = 900;
const PAD = 48;
const FONT = '"Microsoft YaHei", "PingFang SC", "Noto Sans SC", sans-serif';

type Ctx = CanvasRenderingContext2D;

function wrap(ctx: Ctx, text: string, maxWidth: number): string[] {
  const cleaned = text.replace(/\s+/g, " ").trim();
  if (!cleaned) return [];
  const lines: string[] = [];
  let current = "";
  for (const ch of Array.from(cleaned)) {
    const next = current + ch;
    if (current && ctx.measureText(next).width > maxWidth) {
      lines.push(current);
      current = ch;
    } else {
      current = next;
    }
  }
  if (current) lines.push(current);
  return lines;
}

function write(
  ctx: Ctx,
  text: string,
  x: number,
  y: number,
  opts: { font: string; color: string; lineHeight: number; width?: number }
): number {
  if (!text) return y;
  ctx.font = opts.font;
  ctx.fillStyle = opts.color;
  const lines = wrap(ctx, text, opts.width ?? WIDTH - PAD * 2);
  for (const line of lines) {
    ctx.fillText(line, x, y);
    y += opts.lineHeight;
  }
  return y;
}

function paint(ctx: Ctx, brief: ExportBrief): number {
  ctx.textBaseline = "top";
  ctx.fillStyle = "#ffffff";
  ctx.fillRect(0, 0, WIDTH, ctx.canvas.height);

  let y = PAD;

  y = write(ctx, "InteBuddy · 个人情报简报", PAD, y, {
    font: `13px ${FONT}`,
    color: "#9ca3af",
    lineHeight: 18,
  });
  y += 8;

  y = write(ctx, brief.taskName, PAD, y, {
    font: `bold 30px ${FONT}`,
    color: "#111827",
    lineHeight: 40,
  });
  y += 4;

  y = write(
    ctx,
    `${brief.createdAt}${brief.degraded ? " · 降级输出（模型摘要不可用）" : ""}`,
    PAD,
    y,
    { font: `13px ${FONT}`, color: "#6b7280", lineHeight: 18 }
  );
  y += 20;

  ctx.fillStyle = "#e5e7eb";
  ctx.fillRect(PAD, y, WIDTH - PAD * 2, 1);
  y += 28;

  if (brief.keyPoints.length) {
    y = write(ctx, "本期要点", PAD, y, {
      font: `bold 19px ${FONT}`,
      color: "#111827",
      lineHeight: 28,
    });
    y += 6;
    for (const point of brief.keyPoints) {
      ctx.font = `15px ${FONT}`;
      ctx.fillStyle = "#374151";
      ctx.fillText("·", PAD, y);
      y = write(ctx, point, PAD + 18, y, {
        font: `15px ${FONT}`,
        color: "#374151",
        lineHeight: 24,
        width: WIDTH - PAD * 2 - 18,
      });
      y += 4;
    }
    y += 20;
  }

  for (const section of brief.sections) {
    y = write(ctx, section.topic, PAD, y, {
      font: `bold 20px ${FONT}`,
      color: "#1f2937",
      lineHeight: 30,
    });
    y += 10;

    for (const item of section.items) {
      y = write(ctx, item.title, PAD, y, {
        font: `bold 16px ${FONT}`,
        color: "#111827",
        lineHeight: 24,
        width: WIDTH - PAD * 2,
      });
      y += 4;

      const meta = `${SOURCE_LABEL[item.source] ?? item.source} · ${item.publishedAt.slice(0, 10)}`;
      y = write(ctx, meta, PAD, y, {
        font: `12px ${FONT}`,
        color: "#9ca3af",
        lineHeight: 18,
      });
      y += 6;

      if (item.summary) {
        y = write(ctx, item.summary, PAD, y, {
          font: `14px ${FONT}`,
          color: "#374151",
          lineHeight: 22,
        });
        y += 6;
      }

      if (item.relation) {
        y = write(ctx, `与你关注点的关系：${item.relation}`, PAD, y, {
          font: `13px ${FONT}`,
          color: "#6b7280",
          lineHeight: 20,
        });
        y += 6;
      }

      y = write(ctx, item.url, PAD, y, {
        font: `11px ${FONT}`,
        color: "#2563eb",
        lineHeight: 16,
        width: WIDTH - PAD * 2,
      });
      y += 22;
    }
    y += 10;
  }

  if (!brief.sections.length) {
    y = write(ctx, "本期没有通过筛选的条目。", PAD, y, {
      font: `15px ${FONT}`,
      color: "#6b7280",
      lineHeight: 24,
    });
    y += 20;
  }

  ctx.fillStyle = "#f3f4f6";
  ctx.fillRect(0, y, WIDTH, 72);
  y += 20;
  y = write(ctx, "AI 整理，事实请以原文为准", PAD, y, {
    font: `bold 13px ${FONT}`,
    color: "#4b5563",
    lineHeight: 18,
  });
  y += 4;
  y = write(ctx, `由 InteBuddy 生成 · ${brief.createdAt}`, PAD, y, {
    font: `11px ${FONT}`,
    color: "#9ca3af",
    lineHeight: 16,
  });

  return y + 24;
}

/// 把简报绘制为长图并返回 data URL（PNG）
export async function briefToPng(brief: ExportBrief): Promise<string> {
  const measure = document.createElement("canvas").getContext("2d");
  if (!measure) throw new Error("当前环境不支持导出图片");

  const height = Math.ceil(paint(measure, brief));
  const scale = 2;

  const canvas = document.createElement("canvas");
  canvas.width = WIDTH * scale;
  canvas.height = height * scale;

  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("当前环境不支持导出图片");

  ctx.scale(scale, scale);
  paint(ctx, brief);

  return canvas.toDataURL("image/png");
}

/// 生成带时间戳的导出文件名（不含扩展名，扩展名由后端按格式补全）
export function exportFileStem(brief: ExportBrief): string {
  const stamp = new Date()
    .toLocaleString("zh-CN", { hour12: false })
    .replace(/[/:]/g, "-")
    .replace(/\s+/g, "_");
  return `${brief.taskName}-简报-${stamp}`;
}
