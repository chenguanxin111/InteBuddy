// 前端共享类型：与 Rust 命令的 camelCase 输出保持一致

export type Workspace = "brief" | "items" | "schedule" | "memory" | "settings" | "watchlist";

export type Selection =
  | { kind: "today" }
  | { kind: "task"; taskId: number }
  | { kind: "watchlist"; watchlistId: number };

// ---------- 1.3 追踪清单（通用时刻表） ----------

/** 二元关注模型：focus=重点关注 / normal=普通追踪（全部持续追踪）；兼容历史 P0/P1/P2 字符串 */
export type Priority = "focus" | "normal";

export function isFocusPriority(priority?: string | null): boolean {
  if (!priority) return false;
  const p = priority.trim().toLowerCase();
  return p === "focus" || p === "p0";
}

export function priorityLabel(priority?: string | null): string {
  return isFocusPriority(priority) ? "重点关注" : "普通追踪";
}

export type Watchlist = {
  id: number;
  name: string;
  sourceFile: string | null;
  description: string | null;
  status: string;
  createdAt: string;
  rssFeedIds: number[];
  focusCount: number;
  itemCount: number;
};

export type WatchlistItem = {
  id: number;
  watchlistId: number;
  name: string;
  category: string | null;
  level: string | null;
  organizer: string | null;
  notes: string | null;
  priority: Priority;
  recurring: boolean;
  triageReason: string | null;
  state: string;
  estimatedWindow: string | null;
  estimatedMonth: number | null;
  exactStartAt: string | null;
  exactDeadline: string | null;
  verifiedUrl: string | null;
  latestUpdate: string | null;
  lastCheckedAt: string | null;
  nextCheckAt: string | null;
  remindedStage: number;
  createdAt: string;
  updatedAt: string;
};

/** 单条核验结果 */
export type WatchlistProbeOutcome = {
  itemId: number;
  state: string;
  nextCheckAt: string | null;
  estimatedMonth: number | null;
  exactDeadline: string | null;
  verifiedUrl: string | null;
  latestUpdate: string | null;
};

/** 分批摸底结果 */
export type WatchlistBatchResult = {
  total: number;
  succeeded: number;
  failed: number;
  remainingDue: number;
};

/** 追踪清单核验进度事件 */
export type WatchlistProgressEvent = {
  watchlistId: number;
  itemId: number;
  current: number;
  total: number;
  itemName: string;
  detail: string;
  done: boolean;
  batch?: number | null;
  batchTotal?: number | null;
  remainingDue?: number | null;
  autoPaused?: boolean;
};

/** AI 抽取预览条目（导入前可编辑） */
export type PreviewItem = {
  name: string;
  category: string | null;
  level: string | null;
  organizer: string | null;
  notes: string | null;
  estimatedWindow: string | null;
  estimatedMonth: number | null;
  priority: Priority;
  recurring?: boolean;
  triageReason: string | null;
};

export type ParseWatchlistResult = {
  items: PreviewItem[];
  recommendedRssIds?: number[];
  batchesOk: number;
  batchesFailed: number;
  usedVision: boolean;
  totalLines: number;
};

export type ItemDraft = {
  name: string;
  category?: string | null;
  level?: string | null;
  organizer?: string | null;
  notes?: string | null;
  priority?: string | null;
  recurring?: boolean | null;
  triageReason?: string | null;
  estimatedWindow?: string | null;
  estimatedMonth?: number | null;
  exactStartAt?: string | null;
  exactDeadline?: string | null;
  verifiedUrl?: string | null;
};

export type DraftUpdate = {
  index: number;
  priority?: Priority | null;
  triageReason?: string | null;
  notes?: string | null;
  estimatedWindow?: string | null;
};
export type RefineWatchlistResult = {
  reply: string;
  updates: DraftUpdate[];
  removeIndices: number[];
};
export type ChatTurn = { role: string; text: string };

export type Item = {
  id: number;
  source: string;
  title: string;
  url: string;
  author: string;
  publishedAt: string;
  snippet: string;
};

export type FetchResult = {
  fetched: number;
  inserted: number;
  skipped: number;
};

export type TaskRow = {
  id: number;
  name: string;
  status: string;
  freqType: string;
  freqTime: string;
  freqDays: number[];
  sources: string[];
  /** 自然语言监控目标：核心关注信号与排除边界 */
  goal?: string;
  /** 2-4 个互补的关注维度 */
  angles?: string[];
  nextRunAt: string | null;
  createdAt: string;
  timeWindowDays: number;
  maxPerSource: number;
};

export type Draft = {
  name: string;
  topics: string[];
  keywords: string[];
  blocks: string[];
  /** 自然语言监控目标：核心关注信号与排除边界 */
  goal?: string;
  /** 2-4 个互补的关注维度 */
  angles?: string[];
  sources: string[];
  freq: { type: string; time: string };
  freqDays: number[];
  timeWindowDays: number;
  maxPerSource: number;
  missing: string[];
  question: string;
};

export type ChatMessage = {
  id: number;
  role: "user" | "assistant";
  text: string;
  draft?: Draft;
  action?: "create" | "update";
  taskId?: number | null;
  confirmed?: boolean;
  /** 任务变更卡被放弃（不删除消息，只降级展示） */
  discarded?: boolean;
  failed?: boolean;
  superseded?: boolean;
  contexts?: string[];
  /** 2.2C 本轮 Agent 生成的状态变更确认卡 */
  proposals?: CopilotProposal[];
  /** 流式状态：正文仍在追加 */
  streaming?: boolean;
  /** 后端持久化后的消息 id（会话历史用） */
  messageId?: number | null;
  /** 执行步骤（chat://step 累积） */
  steps?: ChatStepView[];
  /** 本轮发送时挂载的上下文，供“重新生成”复用 */
  contextPayload?: StreamChatContext[];
  /** 追踪计划草稿卡（对话里上传文件解析后生成） */
  watchlistDraft?: {
    name: string;
    sourceFile: string | null;
    items: PreviewItem[];
    summary: string;
    confirmed?: boolean;
    discarded?: boolean;
  };
  /** 微调后的变更小标签（挂在助手回复气泡下） */
  watchlistChange?: { updated: number; removed: number; draftId: number };
};

/** 对话执行步骤（前端展示用） */
export type ChatStepView = {
  stepId: string;
  label: string;
  status: "running" | "done" | "warn";
};

export type PlanResult = {
  action: "create" | "update";
  taskId: number | null;
  draft: Draft;
  reply: string;
};

// ---------- 2.2B 统一确认提案 ----------

export type CopilotProposalKind =
  | "task_change"
  | "preference_update"
  | "profile_update"
  | "watchlist_create"
  | "watchlist_triage"
  | "rss_feeds";

export type CopilotProposalStatus = "pending" | "confirmed" | "discarded";

export type TaskChangeProposalPayload = {
  action: "create" | "update";
  taskId: number | null;
  draft: Draft;
  reply: string;
};

export type PreferenceUpdateProposalPayload = {
  scope: "global" | "task";
  taskId: number | null;
  taskName: string | null;
  ruleText: string;
  direction: "prefer" | "avoid";
  reason: string;
};

export type ProfileUpdateProposalPayload = {
  patchSummary: string;
  currentProfile: string;
  updatedProfile: string;
};

export type WatchlistTriagePriority = Priority | "P0" | "P1" | "P2";

export type WatchlistTriageProposalUpdate = {
  itemId: number;
  itemName: string;
  watchlistName: string;
  oldPriority: WatchlistTriagePriority;
  newPriority: WatchlistTriagePriority;
  reason: string;
};

export type WatchlistTriageProposalPayload = {
  summary: string;
  updates: WatchlistTriageProposalUpdate[];
};

export type WatchlistCreateProposalPayload = {
  summary: string;
  name: string;
  sourceFile: string | null;
  items: PreviewItem[];
  rssFeedIds?: number[];
  rssFeedNames?: string[];
};

export type DiscoveredFeed = {
  name: string;
  url: string;
  siteUrl: string;
  tags: string[];
  itemCount: number;
  latestTitle: string;
  latestPublishedAt: string;
  alreadySubscribed: boolean;
  origin: "direct" | "sniff" | "catalog";
};

export type RssFeedProposalItem = {
  name: string;
  url: string;
  siteUrl: string;
  tags: string[];
  latestTitle: string;
  latestPublishedAt: string;
  reason: string;
};

export type RssFeedsProposalPayload = {
  summary: string;
  taskId: number | null;
  taskName: string | null;
  feeds: RssFeedProposalItem[];
};

export type ApplyRssProposalResult = {
  added: number;
  skipped: number;
  attachedTaskName: string | null;
};

export type CopilotProposal =
  | {
      id: string;
      kind: "task_change";
      status: CopilotProposalStatus;
      payload: TaskChangeProposalPayload;
    }
  | {
      id: string;
      kind: "preference_update";
      status: CopilotProposalStatus;
      payload: PreferenceUpdateProposalPayload;
    }
  | {
      id: string;
      kind: "profile_update";
      status: CopilotProposalStatus;
      payload: ProfileUpdateProposalPayload;
    }
  | {
      id: string;
      kind: "watchlist_create";
      status: CopilotProposalStatus;
      payload: WatchlistCreateProposalPayload;
    }
  | {
      id: string;
      kind: "watchlist_triage";
      status: CopilotProposalStatus;
      payload: WatchlistTriageProposalPayload;
    }
  | {
      id: string;
      kind: "rss_feeds";
      status: CopilotProposalStatus;
      payload: RssFeedsProposalPayload;
    };

/** 确认清单分级提案时提交给后端的单条更新 */
export type WatchlistTriageApplyUpdate = {
  itemId: number;
  priority: WatchlistTriagePriority;
  reason?: string;
};

/** 划词/条目所属的完整情报背景 */
export type ChatParentItem = {
  itemId: number;
  title: string;
  summary: string;
  source: string;
  publishedAt: string;
  url: string;
  taskName: string;
};

export type ChatContext = {
  id: number;
  kind: "task" | "item" | "quote" | "text";
  title: string;
  content: string;
  parentItem?: ChatParentItem;
  selectedQuote?: string;
};

export type ChatResult = {
  mode: "plan" | "answer";
  plan: PlanResult | null;
  answer: string;
};

// ---------- 2.1A 伴随对话：持久化会话与流式事件 ----------

/** 历史会话（列表用） */
export type ChatSessionRow = {
  id: number;
  title: string;
  createdAt: string;
  updatedAt: string;
  messageCount: number;
};

/** 持久化消息（与界面内的 ChatMessage 区分） */
export type StoredChatMessage = {
  id: number;
  sessionId: number;
  role: "user" | "assistant";
  content: string;
  contextsJson: string | null;
  stepsJson: string | null;
  draftJson: string | null;
  proposalsJson: string | null;
  createdAt: string;
};

/** 一轮流式对话的回执：sessionId 与 messageId 明确分开 */
export type StreamTurnReceipt = {
  sessionId: number;
  messageId: number | null;
};

/** 流式对话挂载上下文，可携带完整条目元数据 */
export type StreamChatContext = {
  id?: number;
  kind: string;
  title: string;
  content: string;
  meta?: Record<string, unknown> | null;
  /** 划词所属条目完整背景（向下兼容旧字段，可缺省） */
  parentItem?: ChatParentItem | null;
  /** 用户划选的原句（向下兼容旧字段，可缺省） */
  selectedQuote?: string | null;
};

/** 随一轮普通对话发送的附件；base64 只在内存中传递，不写库 */
export type ChatAttachmentPayload = {
  fileName: string;
  ext: string;
  isImage: boolean;
  imageDataUrl?: string;
  fileBase64?: string;
  text?: string;
};

/** 执行步骤事件 */
export type ChatStepEvent = {
  requestId: string;
  sessionId: number;
  stepId: string;
  label: string;
  status: "running" | "done" | "warn";
};

/** 文本增量事件 */
export type ChatDeltaEvent = {
  requestId: string;
  sessionId: number;
  content: string;
};

/** 一轮对话结束事件 */
export type ChatDoneEvent = {
  requestId: string;
  sessionId: number;
  messageId: number | null;
  fullText: string;
  stopped: boolean;
  plan?: PlanResult | null;
  /** 2.2B 本轮生成的状态变更确认卡 */
  proposals?: CopilotProposal[];
};

/** 对话错误事件 */
export type ChatErrorEvent = {
  requestId: string;
  sessionId: number;
  message: string;
};

export type SourceTier = "primary" | "paper" | "news" | "community";

export type BriefItem = {
  id: number;
  title: string;
  url: string;
  source: string;
  author?: string;
  publishedAt: string;
  summary: string;
  relation: string;
  /** scoreDetail 里的 mergedIds 是数组，放宽值类型以容纳它 */
  scoreDetail: Record<string, number | boolean | string | number[]>;
  relatedLinks: RelatedLink[];
};

export type RelatedLink = {
  title: string;
  url: string;
  source: string;
};

export type BriefSection = {
  topic: string;
  items: BriefItem[];
};

export type BriefView = {
  id: number;
  taskId: number | null;
  taskName: string;
  status: string;
  createdAt: string;
  keyPoints: string[];
  sections: BriefSection[];
  missingSources: string[];
  degraded: boolean;
  /** 本期对应的 Agent 执行轨迹（老数据无轨迹时为空或省略） */
  runTrace?: RunProgressEvent[];
};

export type BriefSummary = {
  id: number;
  taskId: number | null;
  taskName: string;
  status: string;
  createdAt: string;
  itemCount: number;
};

export type FilteredItem = {
  id: number;
  title: string;
  url: string;
  source: string;
  publishedAt: string;
  reason: string;
  scoreDetail: Record<string, number | boolean | string> | Record<string, never>;
};

export type RunSummary = {
  brief: BriefView;
  fetched: number;
  included: number;
  filtered: number;
};

export type RunStep =
  | "quota"
  | "plan"
  | "search"
  | "dedupe"
  | "rerank"
  | "reflect"
  | "rerank_final"
  | "fetch"
  | "brief"
  | "done";

export type RunStepStatus = "running" | "done" | "warn";

/** 单条结构化轨迹明细（一路子查询、某源抓回条数、审校批次心跳、原文精读状态等） */
export type RunTraceItem = {
  tag?: string;
  text: string;
  sub?: string;
  tone?: "ok" | "warn" | "muted" | string;
};

/** run://progress 事件载荷与持久化轨迹节点 */
export type RunProgressEvent = {
  taskId: number;
  step: RunStep;
  status: RunStepStatus;
  detail: string;
  summary?: string;
  durationMs?: number;
  items?: RunTraceItem[];
  elapsedSecs?: number;
};

export type PreferenceEvidenceItem = {
  itemId: number | null;
  title: string;
  action: string;
  comment: string;
  createdAt: string;
};

export type PreferenceRow = {
  id: number;
  kind: string;
  target: string;
  /** 人话自然语言规则；为空时后端已回退为 target */
  ruleText: string;
  delta: number;
  status: string;
  /** null 表示全局偏好；非空表示仅作用于指定任务 */
  taskId: number | null;
  taskName: string | null;
  /** 1=用户显式置顶/确认，永不衰减 */
  pinned: boolean;
  /** 1=临时暂停，不参与当前权重 */
  paused: boolean;
  evidenceCount: number;
  evidenceItems: PreferenceEvidenceItem[];
  /** 提炼或对话确认时给出的理由 */
  evidenceReason: string;
  /** 证据来源：feedback（赞踩短评）或 chat（对话确认） */
  evidenceSource: string;
  createdAt: string;
};

/** 结构化全局个人画像（全系统唯一画像真相） */
export type UserProfile = {
  identity: string;
  interests: string[];
  readingStyle: string;
  redlines: string[];
  /** balanced=均衡防茧房（默认），focused=深度个性化 */
  antiBubbleMode: "balanced" | "focused";
};

/** 简报里每个条目当前已选的反馈状态 */
export type BriefFeedbackState = {
  itemId: number;
  kind: "up" | "down";
};

export type LlmSettings = {
  baseUrl: string;
  model: string;
  keyHint: string;
  supportsVision: boolean;
};

/** 已保存的模型服务供应商（密钥只回传尾号提示） */
export type LlmProvider = {
  id: string;
  name: string;
  baseUrl: string;
  model: string;
  keyHint: string;
  supportsVision: boolean;
};

/** 提交给后端的供应商表单；apiKey 留空表示保持原密钥 */
export type LlmProviderInput = {
  id: string;
  name: string;
  baseUrl: string;
  model: string;
  apiKey: string;
  supportsVision: boolean;
};

export type ZhihuSettings = {
  keyHint: string;
  dailyUsed: number;
  dailyLimit: number;
};

export type SchedulerSettings = {
  quietEnabled: boolean;
  quietStart: number;
  quietEnd: number;
};

export type BriefSettings = {
  explorationEnabled: boolean;
};

export type AutostartSettings = {
  enabled: boolean;
  devMode: boolean;
};

/** 调度与运行日志：单次执行记录 */
export type RunLogRow = {
  id: number;
  taskId: number | null;
  taskName: string;
  trigger: string;
  status: string;
  startedAt: string;
  finishedAt: string | null;
  durationSecs: number | null;
  error: string | null;
  briefId: number | null;
  fetchedCount: number;
  includedCount: number;
  filteredCount: number;
  missingSources: string[];
};

export type AnnotationRow = {
  id: number;
  itemId: number;
  action: string;
  note: string;
  quote: string;
  snippet: string;
  createdAt: string;
};

export type ProviderCapabilities = {
  supportsTimeFilter: boolean;
  supportsDomainFilter: boolean;
  languages: string[];
  dailyQuota: number | null;
};

export type ProviderMeta = {
  id: string;
  name: string;
  kind: string;
  builtin: boolean;
  requiresKey: boolean;
  configured: boolean;
  enabled: boolean;
  capabilities: ProviderCapabilities;
  description: string;
  keyHint: string;
  domains: string;
  searchDb: string;
  searchDepth: string;
  zone: string;
  searchMode: string;
  monthlyQuota: number;
  dailyQuotaLimit: number;
  perTaskLimit: number;
  dailySearchUsed: number;
  monthlySearchUsed: number;
  dailyUsed: number | null;
};

export type RssFeed = {
  id: number;
  name: string;
  url: string;
  tags: string[];
  enabled: boolean;
  createdAt: string;
};

export type ProviderTestResult = {
  latencyMs: number;
  sampleCount: number;
  firstTitle: string;
};

export type FetchedPage = {
  title: string;
  text: string;
  finalUrl: string;
};

export const SOURCE_LABEL: Record<string, string> = {
  arxiv: "arXiv",
  google_news: "Google 新闻",
  brightdata: "Bright Data",
  rss: "RSS",
  zhihu_site: "知乎站内",
  zhihu_global: "知乎全网",
  tavily: "Tavily",
  exa: "Exa",
};

export const SOURCE_TIER_LABEL: Record<SourceTier, string> = {
  primary: "一手发布",
  paper: "论文原文",
  news: "一线报道",
  community: "社区观点",
};

export const CONTEXT_LABEL: Record<string, string> = {
  task: "任务",
  item: "情报",
  quote: "原句",
  text: "文本",
  view: "阅读视角",
  file: "附件",
};

export const ACTION_LABEL: Record<string, string> = {
  up: "赞",
  down: "踩",
  comment: "短评",
  to_chat: "加入对话",
};

export function taskFreqText(task: TaskRow): string {
  if (task.freqType === "manual") return "手动执行";
  if (task.freqType === "weekly") {
    const names = ["一", "二", "三", "四", "五", "六", "日"];
    const days = task.freqDays?.length
      ? task.freqDays.map((day) => `周${names[day - 1] ?? day}`).join("、")
      : "周一";
    return `每${days} ${task.freqTime}`;
  }
  return `每天 ${task.freqTime}`;
}

export function freqText(freq: Draft["freq"], freqDays: number[] = []): string {
  if (freq.type === "manual") return "手动执行";
  if (freq.type === "weekly") {
    const names = ["一", "二", "三", "四", "五", "六", "日"];
    const days = freqDays.length
      ? freqDays.map((day) => `周${names[day - 1] ?? day}`).join("、")
      : "周一";
    return `每${days} ${freq.time}`;
  }
  return `每天 ${freq.time}`;
}

export function splitTerms(value: string): string[] {
  return value
    .split(/[,，、;；\s]+/)
    .map((term) => term.trim())
    .filter(Boolean);
}

/** 把结构化草稿翻译成人话，先给结论再挂细节 */
export function summarize(draft: Draft): string {
  const parts: string[] = [];
  const topic = draft.topics.length ? draft.topics.join("、") : draft.name;
  parts.push(`我理解你要关注「${topic}」。`);
  if (draft.keywords.length) parts.push(`检索词：${draft.keywords.join("、")}。`);
  if (draft.blocks.length) parts.push(`会排除：${draft.blocks.join("、")}。`);
  const sources = draft.sources.map((s) => SOURCE_LABEL[s] ?? s).join("、");
  parts.push(
    `频率：${freqText(draft.freq, draft.freqDays)}${
      sources ? `；来源：${sources}` : ""
    }；时间窗 ${draft.timeWindowDays} 天。`
  );
  if (draft.question) parts.push(draft.question);
  return parts.join("");
}

