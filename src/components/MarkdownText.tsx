// 零依赖的轻量 Markdown 渲染：纯 React 节点，绝不使用 dangerouslySetInnerHTML
// 兼容流式输出中途尚未闭合的 ** 或 ``` 围栏，解析不完整也不会抛错/闪烁

import { useEffect, useState, type ReactNode } from "react";
import { openExternal } from "../api/tauri";

/** 行内语法：行内代码 / 粗体 / 斜体 / 链接 */
function renderInline(text: string, keyBase: string): ReactNode[] {
  const nodes: ReactNode[] = [];
  let buffer = "";
  let i = 0;
  let seq = 0;

  const flush = () => {
    if (buffer) {
      nodes.push(buffer);
      buffer = "";
    }
  };

  while (i < text.length) {
    const ch = text[i];

    // 行内代码：`code`
    if (ch === "`") {
      const end = text.indexOf("`", i + 1);
      if (end > i + 1) {
        flush();
        nodes.push(
          <code className="md-code" key={`${keyBase}-c${seq++}`}>
            {text.slice(i + 1, end)}
          </code>
        );
        i = end + 1;
        continue;
      }
      buffer += ch;
      i += 1;
      continue;
    }

    // 粗体：**bold**
    if (ch === "*" && text[i + 1] === "*") {
      const end = text.indexOf("**", i + 2);
      if (end > i + 2) {
        flush();
        nodes.push(
          <strong key={`${keyBase}-b${seq++}`}>
            {renderInline(text.slice(i + 2, end), `${keyBase}-b${seq}`)}
          </strong>
        );
        i = end + 2;
        continue;
      }
      // 未闭合：按字面量处理，流式输出时不会闪烁
      buffer += "**";
      i += 2;
      continue;
    }

    // 斜体：*italic*
    if (ch === "*") {
      const end = text.indexOf("*", i + 1);
      if (end > i + 1) {
        flush();
        nodes.push(
          <em key={`${keyBase}-i${seq++}`}>
            {renderInline(text.slice(i + 1, end), `${keyBase}-i${seq}`)}
          </em>
        );
        i = end + 1;
        continue;
      }
      buffer += ch;
      i += 1;
      continue;
    }

    // 链接：[文案](url) —— 只有 http/https 外链才渲染成可点击按钮，其它按纯文本
    if (ch === "[") {
      const match = /^\[([^\]]+)\]\(([^)\s]+)\)/.exec(text.slice(i));
      if (match && /^https?:\/\//i.test(match[2])) {
        flush();
        const [, label, url] = match;
        nodes.push(
          <button
            type="button"
            className="md-link"
            key={`${keyBase}-l${seq++}`}
            title={url}
            onClick={() => void openExternal(url)}
          >
            {label}
          </button>
        );
        i += match[0].length;
        continue;
      }
    }

    buffer += ch;
    i += 1;
  }

  flush();
  return nodes;
}

/** 围栏代码块：语言标签 + 复制代码 */
function CodeBlock({ lang, code }: { lang: string; code: string }) {
  const [copied, setCopied] = useState(false);

  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(false), 1600);
    return () => window.clearTimeout(timer);
  }, [copied]);

  async function copy() {
    try {
      await navigator.clipboard.writeText(code);
      setCopied(true);
    } catch {
      // 剪贴板不可用时静默，避免打断阅读
    }
  }

  return (
    <div className="md-codeblock">
      <div className="md-codeblock-head">
        <span className="md-codeblock-lang">{lang || "code"}</span>
        <button type="button" className="md-codeblock-copy" onClick={() => void copy()}>
          {copied ? "已复制" : "复制代码"}
        </button>
      </div>
      <pre>
        <code>{code}</code>
      </pre>
    </div>
  );
}

const FENCE = /^\s*```(\S*)\s*$/;
const HEADING = /^(#{1,3})\s+(.*)$/;
const UL_ITEM = /^\s*[-*+]\s+(.*)$/;
const OL_ITEM = /^\s*(\d+)[.)]\s+(.*)$/;
const QUOTE = /^\s*>\s?(.*)$/;
const TABLE_SEP = /^\s*\|?\s*:?-{2,}:?\s*(\|\s*:?-{2,}:?\s*)+\|?\s*$/;
const HR = /^\s*([-*_])\s*(\1\s*){2,}$/;

/** 表格起始：当前行含 |，且下一行是 |---| 分隔行 */
function isTableStart(lines: string[], index: number): boolean {
  return (
    lines[index].includes("|") &&
    index + 1 < lines.length &&
    TABLE_SEP.test(lines[index + 1])
  );
}

function splitRow(line: string): string[] {
  let row = line.trim();
  if (row.startsWith("|")) row = row.slice(1);
  if (row.endsWith("|")) row = row.slice(0, -1);
  return row.split("|").map((cell) => cell.trim());
}

/** 从分隔行解析对齐方式 */
function parseAligns(separator: string): Array<"left" | "center" | "right" | undefined> {
  return splitRow(separator).map((cell) => {
    const left = cell.startsWith(":");
    const right = cell.endsWith(":");
    if (left && right) return "center";
    if (right) return "right";
    if (left) return "left";
    return undefined;
  });
}

function isBlockStart(line: string): boolean {
  return (
    !line.trim() ||
    FENCE.test(line) ||
    HEADING.test(line) ||
    UL_ITEM.test(line) ||
    OL_ITEM.test(line) ||
    QUOTE.test(line) ||
    HR.test(line)
  );
}

export default function MarkdownText({ text }: { text: string }) {
  const lines = text.replace(/\r\n/g, "\n").split("\n");
  const blocks: ReactNode[] = [];
  let i = 0;
  let key = 0;

  while (i < lines.length) {
    const line = lines[i];

    if (!line.trim()) {
      i += 1;
      continue;
    }

    // 围栏代码块：未闭合也照常渲染，流式时先按代码块展示
    const fence = FENCE.exec(line);
    if (fence) {
      const lang = fence[1] ?? "";
      const code: string[] = [];
      i += 1;
      while (i < lines.length) {
        if (/^\s*```\s*$/.test(lines[i])) {
          i += 1;
          break;
        }
        code.push(lines[i]);
        i += 1;
      }
      blocks.push(<CodeBlock key={`code-${key++}`} lang={lang} code={code.join("\n")} />);
      continue;
    }

    // 标题
    const heading = HEADING.exec(line);
    if (heading) {
      const level = heading[1].length;
      const content = renderInline(heading[2], `h${key}`);
      const Tag = (`h${level}` as unknown) as "h1";
      blocks.push(
        <Tag className={`md-heading md-h${level}`} key={`h-${key++}`}>
          {content}
        </Tag>
      );
      i += 1;
      continue;
    }

    // 无序列表
    if (UL_ITEM.test(line)) {
      const items: string[] = [];
      while (i < lines.length) {
        const item = UL_ITEM.exec(lines[i]);
        if (!item) break;
        items.push(item[1]);
        i += 1;
      }
      blocks.push(
        <ul className="md-list" key={`ul-${key++}`}>
          {items.map((item, idx) => (
            <li key={idx}>{renderInline(item, `ul${key}-${idx}`)}</li>
          ))}
        </ul>
      );
      continue;
    }

    // 有序列表
    if (OL_ITEM.test(line)) {
      const items: string[] = [];
      while (i < lines.length) {
        const item = OL_ITEM.exec(lines[i]);
        if (!item) break;
        items.push(item[2]);
        i += 1;
      }
      blocks.push(
        <ol className="md-list md-list-ordered" key={`ol-${key++}`}>
          {items.map((item, idx) => (
            <li key={idx}>{renderInline(item, `ol${key}-${idx}`)}</li>
          ))}
        </ol>
      );
      continue;
    }

    // 引用块
    if (QUOTE.test(line)) {
      const quoteLines: string[] = [];
      while (i < lines.length) {
        const quote = QUOTE.exec(lines[i]);
        if (!quote) break;
        quoteLines.push(quote[1]);
        i += 1;
      }
      blocks.push(
        <blockquote className="md-quote" key={`q-${key++}`}>
          {quoteLines.map((quote, idx) => (
            <p key={idx}>{renderInline(quote, `q${key}-${idx}`)}</p>
          ))}
        </blockquote>
      );
      continue;
    }

    // 表格：表头 + |---| 分隔行 + 数据行
    if (isTableStart(lines, i)) {
      const header = splitRow(line);
      const aligns = parseAligns(lines[i + 1]);
      i += 2;
      const rows: string[][] = [];
      while (i < lines.length && lines[i].trim() && lines[i].includes("|")) {
        rows.push(splitRow(lines[i]));
        i += 1;
      }
      blocks.push(
        <div className="md-table-wrap" key={`table-${key++}`}>
          <table className="md-table">
            <thead>
              <tr>
                {header.map((cell, index) => (
                  <th key={index} style={{ textAlign: aligns[index] }}>
                    {renderInline(cell, `th${key}-${index}`)}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.map((row, rowIndex) => (
                <tr key={rowIndex}>
                  {header.map((_, cellIndex) => (
                    <td key={cellIndex} style={{ textAlign: aligns[cellIndex] }}>
                      {renderInline(row[cellIndex] ?? "", `td${key}-${rowIndex}-${cellIndex}`)}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
      continue;
    }

    // 分割线
    if (HR.test(line)) {
      blocks.push(<hr className="md-hr" key={`hr-${key++}`} />);
      i += 1;
      continue;
    }

    // 普通段落：连续行合并，保留换行
    const paragraph: string[] = [];
    while (i < lines.length && !isBlockStart(lines[i]) && !isTableStart(lines, i)) {
      paragraph.push(lines[i]);
      i += 1;
    }
    if (paragraph.length === 0) {
      // 兜底：避免极端输入导致死循环
      paragraph.push(line);
      i += 1;
    }
    blocks.push(
      <p className="md-p" key={`p-${key++}`}>
        {paragraph.map((row, idx) => (
          <span key={idx}>
            {idx > 0 ? <br /> : null}
            {renderInline(row, `p${key}-${idx}`)}
          </span>
        ))}
      </p>
    );
  }

  return <div className="md-body">{blocks}</div>;
}
