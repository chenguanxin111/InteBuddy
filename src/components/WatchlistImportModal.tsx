import { useRef, useState } from "react";
import type { ParseWatchlistResult, PreviewItem } from "../types";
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

export default function WatchlistImportModal({ onClose, onImported, onConfirm }: Props) {
  const [name, setName] = useState("");
  const [background, setBackground] = useState("");
  const [pasteText, setPasteText] = useState("");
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
        fileName: "粘贴清单.txt",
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
      <div className="modal wide" onClick={(e) => e.stopPropagation()}>
        <h2>导入时刻表清单</h2>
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
          {parsing ? "正在解析文件…" : "拖入文件，或点击选择（单个文件 ≤ 10MB）"}
          <input
            ref={fileRef}
            type="file"
            accept=".xlsx,.xls,.csv,.md,.txt,.docx,.pdf,.jpg,.jpeg,.png"
            hidden
            onChange={(e) => {
              const file = e.target.files?.[0];
              if (file) void handleFile(file);
              e.target.value = "";
            }}
          />
        </div>

        <div className="wl-paste">
          <textarea
            value={pasteText}
            onChange={(e) => setPasteText(e.target.value)}
            placeholder="也可以直接粘贴一段清单文本，每行一项…"
            rows={3}
          />
          <button onClick={() => void handlePasteParse()} disabled={parsing || !pasteText.trim()}>
            解析文本
          </button>
        </div>

        {preview ? (
          <div className="wl-preview">
            <div className="wl-summary">
              共解析 {preview.totalLines} 行，成功 {preview.batchesOk} 批
              {preview.batchesFailed > 0 ? `，失败 ${preview.batchesFailed} 批` : ""}
              {preview.usedVision ? "（视觉模型）" : ""} ·
              当前 P0 {counts.P0} / P1 {counts.P1} / P2 {counts.P2}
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
                    value={item.priority}
                    onChange={(e) => patchItem(index, { priority: e.target.value as PreviewItem["priority"] })}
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
          <button onClick={onClose}>取消</button>
          <button className="primary" onClick={() => void confirmImport()} disabled={saving || editing.length === 0}>
            {saving ? "导入中…" : "确认导入"}
          </button>
        </div>
      </div>
    </div>
  );
}
