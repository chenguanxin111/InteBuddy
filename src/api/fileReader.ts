// 前端文件预处理公共模块：10MB 检查、PDF 文本提取、图片 data URL、其他文件走 raw IPC 解析。
// 导入弹窗与右侧对话栏共用这一套逻辑。

import { getLlmSettings, parseAttachment } from "./tauri";

export const MAX_FILE_SIZE = 10 * 1024 * 1024;
export const SUPPORTED_EXTENSIONS = ["xlsx", "xls", "csv", "md", "txt", "docx", "pdf", "jpg", "jpeg", "png"];

export const VISION_DISABLED_MESSAGE =
  "当前模型未开启视觉识图，请到设置页开启视觉能力后再发图片提问（也可以在设置里切换支持视觉的模型，或改传 Excel、CSV、PDF、Word、文本文件）。";

export type PreparedFile = {
  fileName: string;
  ext: string;
  /** 文本/PDF/已解析文档的纯文本 */
  text?: string;
  /** 兼容旧调用：二进制文件的 base64（当前上传流程已改为 raw IPC，不再使用） */
  fileBase64?: string;
  /** 图片 data URL（后端 vision 使用） */
  imageDataUrl?: string;
  isImage: boolean;
  size: number;
};

export function extOf(name: string): string {
  const i = name.lastIndexOf(".");
  return i >= 0 ? name.slice(i + 1).toLowerCase() : "";
}

export function validateFile(file: File): string | null {
  const ext = extOf(file.name);
  if (!SUPPORTED_EXTENSIONS.includes(ext)) {
    return `暂不支持 .${ext} 格式，请上传 Excel、CSV、PDF、Word、Markdown、文本或图片文件`;
  }
  if (file.size > MAX_FILE_SIZE) {
    return `文件超过 10MB 上限（${(file.size / 1024 / 1024).toFixed(1)}MB）`;
  }
  return null;
}

/** 图片转 data URL（含前缀），后端按 OpenAI image_url 格式发送 */
export function imageToDataUrl(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(new Error("读取图片失败"));
    reader.readAsDataURL(file);
  });
}

/** PDF 前端提取纯文本（本地 worker，离线可用） */
export async function extractPdfText(file: File): Promise<string> {
  const pdfjs = await import("pdfjs-dist");
  // Vite 把 ?url 解析为本地打包的 worker 路径，不依赖外部 CDN
  const workerUrl = (await import("pdfjs-dist/build/pdf.worker.min.mjs?url")).default;
  pdfjs.GlobalWorkerOptions.workerSrc = workerUrl;
  const buffer = await file.arrayBuffer();
  const doc = await pdfjs.getDocument({ data: new Uint8Array(buffer) }).promise;
  const pages: string[] = [];
  for (let i = 1; i <= doc.numPages; i++) {
    const page = await doc.getPage(i);
    const content = await page.getTextContent();
    const items = content.items
      .map((item) => ("str" in item ? item.str : ""))
      .filter((s) => s.trim().length > 0);
    if (items.length > 0) pages.push(items.join(" "));
  }
  await doc.destroy();
  if (pages.length === 0) throw new Error("PDF 中没有可提取的文本内容");
  return pages.join("\n");
}

/**
 * 统一预处理入口：
 * - 图片：先查 supportsVision，false 直接抛友好提示；true 转 data URL
 * - PDF：前端用 pdfjs-dist 提取纯文本
 * - 其他（xlsx/xls/csv/md/txt/docx）：用 raw IPC 把原始字节交给后端 doc_reader 解码
 */
export async function prepareFile(file: File): Promise<PreparedFile> {
  const error = validateFile(file);
  if (error) throw new Error(error);
  const ext = extOf(file.name);
  const isImage = ["jpg", "jpeg", "png"].includes(ext);

  if (isImage) {
    const settings = await getLlmSettings();
    if (!settings.supportsVision) throw new Error(VISION_DISABLED_MESSAGE);
    return {
      fileName: file.name, ext, isImage: true, size: file.size,
      imageDataUrl: await imageToDataUrl(file),
    };
  }

  if (ext === "pdf") {
    return { fileName: file.name, ext, isImage: false, size: file.size, text: await extractPdfText(file) };
  }

  const parsed = await parseAttachment(new Uint8Array(await file.arrayBuffer()), ext);
  if (!parsed.text.trim()) throw new Error("文档中没有可读取的文字内容");
  return {
    fileName: file.name, ext, isImage: false, size: file.size, text: parsed.text,
  };
}
