import { useRef, useState } from "react";
import type { ReactNode } from "react";
import type { ParseWatchlistResult, PreviewItem, Priority } from "../types";
import { parseWatchlistInput } from "../api/tauri";
import { prepareFile } from "../api/fileReader";

type Props = {
  onClose: () => void;
  onImported: (watchlistId: number) => void;
  onConfirm: (args: {
    name: string;
    sourceFile: string | null;
    items: PreviewItem[];
  }) => Promise<number>;
};

function icon(name: "upload" | "paste" | "file" | "close"): ReactNode {
  const paths: Record<string, ReactNode> = {
    upload: <><path d="M12 16V4m0 0L7 9m5-5 5 5" /><path d="M4 16v3a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-3" /></>,
    paste: <><path d="M9 4h6v3H9z" /><path d="M7 6H5a1 1 0 0 0-1 1v12a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1V7a1 1 0 0 0-1-1h-2" /><path d="M8 12h8M8 16h5" /></>,
    file: <><path d="M13 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V10Z" /><path d="M13 3v7h7" /></>,
    close: <path d="M6 6l12 12M18 6 6 18" />,
  };
  return (
    <svg className="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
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
  const [parsing, setParsing] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [dragOver, setDragOver] = useState(false);
  const [sourceFileName, setSourceFileName] = useState<string | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);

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

  function reselect() {
    setPreview(null);
    setEditing([]);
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
        items: editing,
      });
      onImported(id);
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  }

  const counts = {
    P0: editing.filter((i) => i.priority === "P0").length,
    P1: editing.filter((i) => i.priority === "P1").length,
    P2: editing.filter((i) => i.priority === "P2").length,
  };

  return (
    <div className="overlay" onClick={onClose}>
      <div className="modal wide wl-import-modal" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <h2>导入时刻表清单</h2>
          <button className="ghost modal-x" onClick={onClose} title="关闭">{icon("close")}</button>
        </div>
        <p className="modal-sub">支持 Excel / CSV / PDF / Word / 文本 / 图片，自动结构化并按你的背景预分级。</p>

        {error ? <p className="err">{error}</p> : null}

        <div className="wl-import-grid">
          <label className="field">
            <span>清单名称</span>
            <input value={name} onChange={(e) => setName(e.target.value)} placeholder="如：校级认定学科竞赛名单" />
          </label>
          <label className="field">
            <span>你的专业与背景（可选，用于 P0/P1/P2 分级）</span>
            <input
              value={background}
              onChange={(e) => setBackground(e.target.value)}
              placeholder="如：计算机大三，关注 AI 和算法类竞赛"
            />
          </label>
        </div>

        <div className="wl-tabs">
          <button className={`wl-tab ${tab === "file" ? "on" : ""}`} onClick={() => setTab("file")}>{icon("upload")} 上传文件</button>
          <button className={`wl-tab ${tab === "paste" ? "on" : ""}`} onClick={() => setTab("paste")}>{icon("paste")} 粘贴文本</button>
        </div>

        {tab === "file" ? (
          <div
            className={`wl-dropzone ${dragOver ? "drag-over" : ""}`}
            onDragOver={(e) => { e.preventDefault(); setDragOver(true); }}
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
            <div className="wl-drop-sub">支持 xlsx / xls / csv / md / txt / docx / pdf / jpg / png · 单个文件 ≤ 10MB</div>
            {sourceFileName ? <div className="wl-drop-file">{icon("file")} {sourceFileName}</div> : null}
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
              placeholder="直接粘贴一段清单文本，每行一项…"
              rows={6}
            />
            <button className="primary" onClick={() => void handlePasteParse()} disabled={parsing || !pasteText.trim()}>
              {parsing ? "解析中…" : "解析文本"}
            </button>
          </div>
        )}

        {parsing ? <p className="status">正在解析文件…</p> : null}

        {preview ? (
          <div className="wl-preview">
            <div className="wl-summary">
              共解析 {preview.totalLines} 行，成功 {preview.batchesOk} 批
              {preview.batchesFailed > 0 ? `，失败 ${preview.batchesFailed} 批` : ""}
              {preview.usedVision ? "（视觉模型）" : ""} ·
              当前 P0 {counts.P0} / P1 {counts.P1} / P2 {counts.P2}
              <button className="ghost wl-reselect" onClick={reselect}>重新选择</button>
            </div>
            <div className="wl-table">
              <div className="wl-row wl-head">
                <span>名称</span><span>级别</span><span>分级</span><span>理由</span><span></span>
              </div>
              {editing.map((item, index) => (
                <div className="wl-row" key={`${item.name}-${index}`}>
                  <input value={item.name} onChange={(e) => patchItem(index, { name: e.target.value })} />
                  <span className="wl-cell">{item.level ?? "—"}</span>
                  <select
                    className={`wl-pri-select pri-${item.priority}`}
                    value={item.priority}
                    onChange={(e) => patchItem(index, { priority: e.target.value as Priority })}
                  >
                    <option value="P0">P0</option>
                    <option value="P1">P1</option>
                    <option value="P2">P2</option>
                  </select>
                  <span className="wl-cell" title={item.triageReason ?? ""}>{item.triageReason ?? "—"}</span>
                  <button className="wl-remove" title="删除该行" onClick={() => removeItem(index)}>×</button>
                </div>
              ))}
            </div>
          </div>
        ) : null}

        <div className="row">
          <button className="ghost" onClick={onClose}>取消</button>
          <button className="primary" onClick={() => void confirmImport()} disabled={saving || editing.length === 0}>
            {saving ? "导入中…" : "确认导入"}
          </button>
        </div>
      </div>
    </div>
  );
}
