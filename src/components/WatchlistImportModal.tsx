import { useEffect, useRef, useState } from "react";
import type { ReactNode } from "react";
import type { ParseWatchlistResult, PreviewItem, RssFeed } from "../types";
import { isFocusPriority } from "../types";
import { listRssFeeds, parseWatchlistInput } from "../api/tauri";
import { prepareFile } from "../api/fileReader";

type Props = {
  onClose: () => void;
  onImported: (watchlistId: number) => void;
  onConfirm: (args: {
    name: string;
    sourceFile: string | null;
    rssFeedIds: number[];
    items: PreviewItem[];
  }) => Promise<number>;
};

function icon(name: "upload" | "paste" | "file" | "close"): ReactNode {
  const paths: Record<string, ReactNode> = {
    upload: (
      <>
        <path d="M12 16V4m0 0L7 9m5-5 5 5" />
        <path d="M4 16v3a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-3" />
      </>
    ),
    paste: (
      <>
        <path d="M9 4h6v3H9z" />
        <path d="M7 6H5a1 1 0 0 0-1 1v12a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1V7a1 1 0 0 0-1-1h-2" />
        <path d="M8 12h8M8 16h5" />
      </>
    ),
    file: (
      <>
        <path d="M13 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V10Z" />
        <path d="M13 3v7h7" />
      </>
    ),
    close: <path d="M6 6l12 12M18 6 6 18" />,
  };
  return (
    <svg
      className="icon"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
    >
      {paths[name]}
    </svg>
  );
}

export default function WatchlistImportModal({ onClose, onImported, onConfirm }: Props) {
  const [name, setName] = useState("");
  const [background, setBackground] = useState("");
  const [pasteText, setPasteText] = useState("");
  const [tab, setTab] = useState<"file" | "paste">("file");
  const [preview, setPreview] = useState<ParseWatchlistResult | null>(null);
  const [editing, setEditing] = useState<PreviewItem[]>([]);
  const [allRss, setAllRss] = useState<RssFeed[]>([]);
  const [selectedRssIds, setSelectedRssIds] = useState<number[]>([]);
  const [showRssPicker, setShowRssPicker] = useState(false);
  const [parsing, setParsing] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [dragOver, setDragOver] = useState(false);
  const [sourceFileName, setSourceFileName] = useState<string | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    void listRssFeeds()
      .then((feeds) => setAllRss(feeds.filter((f) => f.enabled)))
      .catch(() => setAllRss([]));
  }, []);

  async function handleFile(file: File) {
    setError("");
    setParsing(true);
    try {
      const prepared = await prepareFile(file);
      setSourceFileName(file.name);
      if (!name.trim()) setName(file.name.replace(/\.[^.]+$/, ""));
      const result = await parseWatchlistInput({
        fileName: prepared.fileName,
        text: prepared.text ?? null,
        fileBase64: prepared.fileBase64 ?? null,
        imageDataUrl: prepared.imageDataUrl ?? null,
        background: background.trim() || null,
      });
      setPreview(result);
      setEditing(result.items);
      setSelectedRssIds(result.recommendedRssIds ?? []);
    } catch (e) {
      setError(String(e));
    } finally {
      setParsing(false);
    }
  }

  async function handlePasteParse() {
    if (!pasteText.trim()) {
      setError("请先粘贴清单文本");
      return;
    }
    setError("");
    setParsing(true);
    try {
      const result = await parseWatchlistInput({
        fileName: name.trim() || "粘贴清单.txt",
        text: pasteText,
        background: background.trim() || null,
      });
      setPreview(result);
      setEditing(result.items);
      setSelectedRssIds(result.recommendedRssIds ?? []);
    } catch (e) {
      setError(String(e));
    } finally {
      setParsing(false);
    }
  }

  function patchItem(index: number, patch: Partial<PreviewItem>) {
    setEditing((rows) => rows.map((row, i) => (i === index ? { ...row, ...patch } : row)));
  }

  function removeItem(index: number) {
    setEditing((rows) => rows.filter((_, i) => i !== index));
  }

  function toggleRss(feedId: number) {
    setSelectedRssIds((prev) =>
      prev.includes(feedId) ? prev.filter((id) => id !== feedId) : [...prev, feedId]
    );
  }

  function reselect() {
    setPreview(null);
    setEditing([]);
    setSelectedRssIds([]);
    setShowRssPicker(false);
    setSourceFileName(null);
  }

  async function confirmImport() {
    if (!name.trim()) {
      setError("请填写清单名称");
      return;
    }
    if (editing.length === 0) {
      setError("没有可导入的条目");
      return;
    }
    setError("");
    setSaving(true);
    try {
      const id = await onConfirm({
        name: name.trim(),
        sourceFile: sourceFileName,
        rssFeedIds: selectedRssIds,
        items: editing,
      });
      onImported(id);
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  }

  const focusCount = editing.filter((i) => isFocusPriority(i.priority)).length;
  const normalCount = editing.length - focusCount;
  const selectedRssNames = allRss
    .filter((f) => selectedRssIds.includes(f.id))
    .map((f) => f.name);

  return (
    <div className="overlay" onClick={onClose}>
      <div className="modal wide wl-import-modal" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <h2>导入时刻表清单</h2>
          <button className="ghost modal-x" onClick={onClose} title="关闭">
            {icon("close")}
          </button>
        </div>
        <p className="modal-sub">
          支持任意带时间节点的事件清单（会议截稿、产品发布、考试报名、财报、政策申报、影视游戏发售等）；导入后将自动在后台先摸底前两批（共 10 项）。
        </p>

        {error ? <p className="err">{error}</p> : null}

        <div className="wl-import-grid">
          <label className="field">
            <span>清单名称</span>
            <input
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder="如：2026 AI 顶会截稿日 / 重点科技发布会"
            />
          </label>
          <label className="field">
            <span>重点关注依据（可选，供 Agent 标注重点关注与匹配 RSS）</span>
            <input
              value={background}
              onChange={(e) => setBackground(e.target.value)}
              placeholder="如：重点关注系统安全与大模型顶会，其余常规追踪"
            />
          </label>
        </div>

        <div className="wl-tabs">
          <button className={`wl-tab ${tab === "file" ? "on" : ""}`} onClick={() => setTab("file")}>
            {icon("upload")} 上传文件
          </button>
          <button
            className={`wl-tab ${tab === "paste" ? "on" : ""}`}
            onClick={() => setTab("paste")}
          >
            {icon("paste")} 粘贴文本
          </button>
        </div>

        {tab === "file" ? (
          <div
            className={`wl-dropzone ${dragOver ? "drag-over" : ""}`}
            onDragOver={(e) => {
              e.preventDefault();
              setDragOver(true);
            }}
            onDragLeave={() => setDragOver(false)}
            onDrop={(e) => {
              e.preventDefault();
              setDragOver(false);
              const file = e.dataTransfer.files[0];
              if (file) void handleFile(file);
            }}
            onClick={() => fileRef.current?.click()}
          >
            <div className="wl-drop-icon">{icon("upload")}</div>
            <div className="wl-drop-title">拖入文件，或点击选择</div>
            <div className="wl-drop-sub">
              支持 xlsx / xls / csv / md / txt / docx / pdf / jpg / png · 单个文件 ≤ 10MB
            </div>
            {sourceFileName ? (
              <div className="wl-drop-file">
                {icon("file")} {sourceFileName}
              </div>
            ) : null}
            <input
              ref={fileRef}
              type="file"
              hidden
              accept=".xlsx,.xls,.csv,.md,.txt,.docx,.pdf,.jpg,.jpeg,.png"
              onChange={(e) => {
                const file = e.target.files?.[0];
                if (file) void handleFile(file);
                e.target.value = "";
              }}
            />
          </div>
        ) : (
          <div className="wl-paste">
            <textarea
              value={pasteText}
              onChange={(e) => setPasteText(e.target.value)}
              placeholder="直接粘贴一段事件清单文本，每行一项…"
              rows={6}
            />
            <button
              className="primary"
              onClick={() => void handlePasteParse()}
              disabled={parsing || !pasteText.trim()}
            >
              {parsing ? "解析中…" : "解析文本"}
            </button>
          </div>
        )}

        {parsing ? <p className="status">正在抽取事件并匹配 RSS 情报源…</p> : null}

        {preview ? (
          <div className="wl-preview">
            <div className="wl-summary">
              共解析 {preview.totalLines} 行，成功 {preview.batchesOk} 批
              {preview.batchesFailed > 0 ? `，失败 ${preview.batchesFailed} 批` : ""}
              {preview.usedVision ? "（视觉模型）" : ""} · 重点关注 {focusCount} 项 / 普通追踪{" "}
              {normalCount} 项（全量持续追踪）
              <button className="ghost wl-reselect" onClick={reselect}>
                重新选择
              </button>
            </div>

            {allRss.length > 0 ? (
              <div className="wl-rss-bind-box">
                <div className="wl-rss-bind-head">
                  <span className="wl-rss-bind-label">
                    Agent 匹配的 RSS 追踪源（{selectedRssIds.length} 个）：
                  </span>
                  <span className="wl-rss-bind-names">
                    {selectedRssNames.length > 0
                      ? selectedRssNames.join("、")
                      : "无直接匹配源（将使用联网检索与官网直抓）"}
                  </span>
                  <button
                    type="button"
                    className="mem-inline-link"
                    onClick={() => setShowRssPicker((v) => !v)}
                  >
                    {showRssPicker ? "收起" : "调整 RSS"}
                  </button>
                </div>
                {showRssPicker ? (
                  <div className="wl-rss-chip-grid">
                    {allRss.map((feed) => {
                      const active = selectedRssIds.includes(feed.id);
                      return (
                        <button
                          key={feed.id}
                          type="button"
                          className={`wl-rss-chip${active ? " on" : ""}`}
                          onClick={() => toggleRss(feed.id)}
                          title={feed.tags.join(" · ") || feed.url}
                        >
                          {feed.name}
                        </button>
                      );
                    })}
                  </div>
                ) : null}
              </div>
            ) : null}

            <div className="wl-table">
              <div className="wl-row wl-head">
                <span>事件名称</span>
                <span>类型/标签</span>
                <span>关注</span>
                <span>说明</span>
                <span></span>
              </div>
              {editing.map((item, index) => {
                const focused = isFocusPriority(item.priority);
                const meta = [item.category, item.level].filter(Boolean).join(" · ") || "—";
                return (
                  <div className="wl-row" key={`${item.name}-${index}`}>
                    <input
                      value={item.name}
                      onChange={(e) => patchItem(index, { name: e.target.value })}
                    />
                    <span className="wl-cell" title={meta}>
                      {meta}
                    </span>
                    <button
                      type="button"
                      className={`wl-focus-toggle${focused ? " on" : ""}`}
                      onClick={() =>
                        patchItem(index, { priority: focused ? "normal" : "focus" })
                      }
                      title={focused ? "点击取消重点关注" : "点击设为重点关注"}
                    >
                      {focused ? "★ 重点" : "☆ 普通"}
                    </button>
                    <span className="wl-cell" title={item.triageReason ?? ""}>
                      {item.triageReason ?? "—"}
                    </span>
                    <button
                      className="wl-remove"
                      title="删除该行"
                      onClick={() => removeItem(index)}
                    >
                      ×
                    </button>
                  </div>
                );
              })}
            </div>
          </div>
        ) : null}

        <div className="row">
          <button className="ghost" onClick={onClose}>
            取消
          </button>
          <button
            className="primary"
            onClick={() => void confirmImport()}
            disabled={saving || editing.length === 0}
          >
            {saving ? "导入中…" : "确认导入并启动首批摸底"}
          </button>
        </div>
      </div>
    </div>
  );
}
