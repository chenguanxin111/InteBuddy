// 所有 Tauri 命令与事件监听都收敛在这里，组件不直接 invoke

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
import type {
  AnnotationRow,
  ApplyRssProposalResult,
  AutostartSettings,
  BriefSettings,
  ChatAttachmentPayload,
  ChatDeltaEvent,
  ChatDoneEvent,
  ChatErrorEvent,
  ChatSessionRow,
  ChatStepEvent,
  DiscoveredFeed,
  ItemDraft,
  ParseWatchlistResult,
  PreviewItem,
  Priority,
  RefineWatchlistResult,
  StoredChatMessage,
  StreamChatContext,
  StreamTurnReceipt,
  Watchlist,
  WatchlistBatchResult,
  WatchlistItem,
  WatchlistProbeOutcome,
  WatchlistProgressEvent,
  BriefSummary,
  BriefView,
  ChatContext,
  ChatResult,
  ChatTurn,
  Draft,
  BriefFeedbackState,
  FetchResult,
  FetchedPage,
  FilteredItem,
  Item,
  LlmProvider,
  LlmProviderInput,
  LlmSettings,
  PreferenceRow,
  ProviderMeta,
  ProviderTestResult,
  RunProgressEvent,
  RunLogRow,
  RunSummary,
  RssFeed,
  SchedulerSettings,
  TaskRow,
  UserProfile,
  WatchlistTriageApplyUpdate,
  ZhihuSettings,
} from "../types";

export const openExternal = (url: string) => openUrl(url);
export const revealFile = (path: string) => revealItemInDir(path);

export const listTasks = () => invoke<TaskRow[]>("list_tasks");
export const createTask = (draft: Draft) => invoke<TaskRow>("create_task", { draft });
export const updateTask = (id: number, draft: Draft) =>
  invoke<TaskRow>("update_task", { id, draft });
export const deleteTask = (id: number) => invoke<boolean>("delete_task", { id });
export const getTaskDraft = (id: number) => invoke<Draft>("get_task_draft", { id });
export const toggleTaskStatus = (id: number) =>
  invoke<TaskRow | null>("toggle_task_status", { id });

/** 最近执行记录（默认 30 条，最多 50 条） */
export const listRecentRuns = (limit = 30) =>
  invoke<RunLogRow[]>("list_recent_runs", { limit });

/** 验收用：把任务下次执行时间推到 delay 秒后（默认 120，范围 30~600） */
export const scheduleTaskTestRun = (taskId: number, delaySeconds = 120) =>
  invoke<string>("schedule_task_test_run", { taskId, delaySeconds });

export const listItems = (limit = 100) => invoke<Item[]>("list_items", { limit });
export const countItems = () => invoke<number>("count_items");
export const fetchArxiv = (query: string, limit = 20) =>
  invoke<FetchResult>("fetch_arxiv", { query, limit });

export const getLatestBrief = () => invoke<BriefView | null>("get_latest_brief");
export const getBrief = (id: number) => invoke<BriefView | null>("get_brief", { id });
export const listBriefs = (taskId: number | null, limit = 30) =>
  invoke<BriefSummary[]>("list_briefs", { taskId, limit });
export const getTodayMergedBrief = () =>
  invoke<BriefView | null>("get_today_merged_brief");
export const listFilteredItems = (briefId: number) =>
  invoke<FilteredItem[]>("list_filtered_items", { briefId });
export const restoreFilteredItem = (briefId: number, itemId: number) =>
  invoke<BriefView | null>("restore_filtered_item", { briefId, itemId });
export const runTaskNow = (id: number) => invoke<RunSummary>("run_task_now", { id });
export const stopTaskRun = (id: number) => invoke<boolean>("stop_task_run", { id });
export const getActiveRunTraces = () =>
  invoke<Record<string, RunProgressEvent[]>>("get_active_run_traces");

/** 提交反馈：后端毫秒级写库后立即返回一句即时结果，品味提炼在后台异步进行 */
export const submitFeedback = (
  itemId: number,
  briefId: number | null,
  kind: string,
  comment?: string
) =>
  invoke<string>("submit_feedback", {
    itemId,
    briefId,
    kind,
    comment: comment ?? null,
  });

/** 拉取某期简报里每个条目当前的反馈状态，用于恢复按钮高亮 */
export const listBriefFeedbacks = (briefId: number) =>
  invoke<BriefFeedbackState[]>("list_brief_feedbacks", { briefId });

export const listAnnotations = () => invoke<AnnotationRow[]>("list_annotations");
export const saveAnnotation = (
  itemId: number,
  action: string,
  note: string,
  quote: string
) =>
  invoke<AnnotationRow>("save_annotation", {
    itemId,
    action,
    note: note.trim() ? note.trim() : null,
    quote: quote.trim() ? quote.trim() : null,
  });
export const deleteAnnotation = (id: number) =>
  invoke<boolean>("delete_annotation", { id });

export const saveExport = (fileStem: string, kind: "md" | "png", data: string) =>
  invoke<string>("save_export", { fileStem, kind, data });

export const listPreferences = () => invoke<PreferenceRow[]>("list_preferences");
export const confirmPreference = (id: number) =>
  invoke<boolean>("confirm_preference", { id });
export const revokePreference = (id: number) =>
  invoke<boolean>("revoke_preference", { id });

/** 记忆页直接编辑：改规则文案、置顶常驻或暂停恢复 */
export const updatePreference = (args: {
  id: number;
  ruleText?: string | null;
  pinned?: boolean | null;
  paused?: boolean | null;
}) => invoke<boolean>("update_preference", args);

/** 结构化全局个人画像读写 */
export const getUserProfile = () => invoke<UserProfile>("get_user_profile");
export const saveUserProfile = (profile: UserProfile) =>
  invoke<void>("save_user_profile", { profile });

/** 2.2B 确认卡片：偏好规则落库 */
export const applyPreferenceProposal = (args: {
  ruleText: string;
  direction: "prefer" | "avoid";
  scope: "global" | "task";
  taskId?: number | null;
  reason?: string | null;
}) => invoke<number>("apply_preference_proposal", args);

/** 2.2B 确认卡片：个人画像落库 */
export const applyProfileProposal = (updatedProfile: string) =>
  invoke<void>("apply_profile_proposal", { updatedProfile });

/** 2.2B 确认卡片：批量分级落库并重算排期 */
export const applyWatchlistTriageProposal = (updates: WatchlistTriageApplyUpdate[]) =>
  invoke<number>("apply_watchlist_triage_proposal", { updates });

/** 确认卡片：批量订阅 RSS 源并可选为关联任务启用 RSS 信源 */
export const applyRssFeedsProposal = (args: {
  feeds: { name: string; url: string; tags: string[] }[];
  taskId?: number | null;
}) =>
  invoke<ApplyRssProposalResult>("apply_rss_feeds_proposal", {
    feeds: args.feeds,
    taskId: args.taskId ?? null,
  });

/** 2.2B 卡片确认/放弃后写回消息状态，避免重启复活 */
export const updateChatMessageProposals = (messageId: number, proposalsJson: string) =>
  invoke<boolean>("update_chat_message_proposals", { messageId, proposalsJson });

export const getLlmSettings = () => invoke<LlmSettings>("get_llm_settings");
export const listLlmProviders = () => invoke<LlmProvider[]>("list_llm_providers");
/** 提交顺序即供应商优先级 */
export const saveLlmProviders = (providers: LlmProviderInput[]) =>
  invoke<void>("save_llm_providers", { providers });
export const testLlmProvider = (
  providerId: string,
  baseUrl: string,
  model: string,
  apiKey: string
) =>
  invoke<{ model: string; latencyMs: number; reply: string }>("test_llm_provider", {
    providerId,
    baseUrl,
    model,
    apiKey,
  });

export const getZhihuSettings = () => invoke<ZhihuSettings>("get_zhihu_settings");
export const saveZhihuSecret = (secret: string) =>
  invoke<void>("save_zhihu_secret", { secret });
export const testZhihu = () =>
  invoke<{ latencyMs: number; sampleCount: number }>("test_zhihu");

export const listProviders = () => invoke<ProviderMeta[]>("list_providers");
export const saveProviderConfig = (
  id: string,
  enabled: boolean,
  apiKey?: string,
  domains?: string,
  searchDb?: string,
  searchDepth?: string,
  extra?: {
    zone?: string;
    searchMode?: string;
    monthlyQuota?: number;
    dailyQuotaLimit?: number;
    perTaskLimit?: number;
  }
) =>
  invoke<ProviderMeta>("save_provider_config", {
    id,
    enabled,
    apiKey: apiKey?.trim() ? apiKey : null,
    domains: domains ?? null,
    searchDb: searchDb ?? null,
    searchDepth: searchDepth ?? null,
    zone: extra?.zone ?? null,
    searchMode: extra?.searchMode ?? null,
    monthlyQuota: extra?.monthlyQuota ?? null,
    dailyQuotaLimit: extra?.dailyQuotaLimit ?? null,
    perTaskLimit: extra?.perTaskLimit ?? null,
  });
export const testProvider = (id: string) =>
  invoke<ProviderTestResult>("test_provider", { id });

export const listRssFeeds = () => invoke<RssFeed[]>("list_rss_feeds");
export const saveRssFeed = (feed: {
  id: number | null;
  name: string;
  url: string;
  tags: string[];
  enabled: boolean;
}) => invoke<RssFeed>("save_rss_feed", feed);
export const deleteRssFeed = (id: number) =>
  invoke<boolean>("delete_rss_feed", { id });
export const testRssFeed = (url: string) =>
  invoke<ProviderTestResult>("test_rss_feed", { url });
export const discoverRssFromUrl = (url: string) =>
  invoke<DiscoveredFeed[]>("discover_rss_from_url", { url });

export const fetchWebpage = (url: string, maxChars = 4000) =>
  invoke<FetchedPage>("fetch_webpage", { url, maxChars });

export const getSchedulerSettings = () =>
  invoke<SchedulerSettings>("get_scheduler_settings");
export const saveSchedulerSettings = (
  quietEnabled: boolean,
  quietStart: number,
  quietEnd: number
) =>
  invoke<void>("save_scheduler_settings", {
    quietEnabled,
    quietStart,
    quietEnd,
  });

export const getBriefSettings = () =>
  invoke<BriefSettings>("get_brief_settings");
export const saveBriefSettings = (explorationEnabled: boolean) =>
  invoke<void>("save_brief_settings", { explorationEnabled });

export const getAutostartSettings = () =>
  invoke<AutostartSettings>("get_autostart_settings");
export const saveAutostartSettings = (enabled: boolean) =>
  invoke<void>("save_autostart_settings", { enabled });

export const chatTurn = (text: string, context: ChatContext[]) =>
  invoke<ChatResult>("chat_turn", {
    text,
    context: context.map(({ kind, title, content }) => ({ kind, title, content })),
  });
export const refineDraft = (draft: Draft, instruction: string) =>
  invoke<Draft>("refine_draft", { draft, instruction });

// ---------- 附件解析 ----------
export type ParsedAttachment = {
  text: string;
  rowCount: number;
};

/** 用 raw IPC 传原始字节，避免大文件 base64 撑爆 JSON 通道 */
export const parseAttachment = (bytes: Uint8Array, ext: string) =>
  invoke<ParsedAttachment>("parse_attachment", bytes, {
    headers: { "x-file-ext": ext },
  });

// ---------- 1.3 追踪清单 ----------
export const parseWatchlistInput = (args: {
  fileName?: string | null;
  text?: string | null;
  fileBase64?: string | null;
  imageDataUrl?: string | null;
  background?: string | null;
}) => invoke<ParseWatchlistResult>("parse_watchlist_input", args);

export const listWatchlists = () => invoke<Watchlist[]>("list_watchlists");
export const getWatchlistItems = (watchlistId: number) =>
  invoke<WatchlistItem[]>("get_watchlist_items", { watchlistId });
export const createWatchlistWithItems = (args: {
  name: string;
  sourceFile?: string | null;
  description?: string | null;
  rssFeedIds?: number[];
  items: ItemDraft[];
  autoProbe?: boolean;
}) => invoke<number>("create_watchlist_with_items", args);
export const updateWatchlistRssFeeds = (watchlistId: number, rssFeedIds: number[]) =>
  invoke<number[]>("update_watchlist_rss_feeds", { watchlistId, rssFeedIds });
export const stopWatchlistProbe = () => invoke<boolean>("stop_watchlist_probe");
export const deleteWatchlist = (watchlistId: number) =>
  invoke<void>("delete_watchlist", { watchlistId });
export const toggleWatchlistStatus = (watchlistId: number) =>
  invoke<string>("toggle_watchlist_status", { watchlistId });
export const updateWatchlistItem = (args: {
  itemId: number;
  name?: string | null;
  priority?: string | null;
  recurring?: boolean | null;
  notes?: string | null;
  estimatedWindow?: string | null;
  verifiedUrl?: string | null;
  triageReason?: string | null;
}) => invoke<void>("update_watchlist_item", args);
export const batchUpdatePriority = (itemIds: number[], priority: Priority) =>
  invoke<number>("batch_update_priority", { itemIds, priority });
export const addWatchlistItem = (watchlistId: number, item: ItemDraft) =>
  invoke<number>("add_watchlist_item", { watchlistId, item });
export const deleteWatchlistItem = (itemId: number) =>
  invoke<void>("delete_watchlist_item", { itemId });
export const refineWatchlistDraft = (
  draft: PreviewItem[],
  userMessage: string,
  history: ChatTurn[] = [],
  background: string = ""
) => invoke<RefineWatchlistResult>("refine_watchlist_draft", { draft, userMessage, history, background });

// ---------- 1.3B 追踪清单：核验与排期 ----------
export const probeWatchlistItem = (itemId: number) =>
  invoke<WatchlistProbeOutcome>("probe_watchlist_item", { itemId });
export const probeWatchlistBatch = (watchlistId: number | null = null, maxItems?: number) =>
  invoke<WatchlistBatchResult>("probe_watchlist_batch", { watchlistId, maxItems });
export const rolloverWatchlistItem = (itemId: number) =>
  invoke<void>("rollover_watchlist_item", { itemId });
export const listUpcomingDeadlines = (days = 14) =>
  invoke<WatchlistItem[]>("list_upcoming_deadlines", { days });
export const listenWatchlistOpen = (handler: (watchlistId: number | null) => void) =>
  listen<number | null>("watchlist://open", (event) => handler(event.payload));
export const listenWatchlistProgress = (handler: (payload: WatchlistProgressEvent) => void) =>
  listen<WatchlistProgressEvent>("watchlist://progress", (event) => handler(event.payload));

// ---------- 2.1A 伴随对话：会话、流式与停止 ----------
export const listChatSessions = () => invoke<ChatSessionRow[]>("list_chat_sessions");
export const createChatSession = (title: string | null = null) =>
  invoke<number>("create_chat_session", { title });
export const getChatMessages = (sessionId: number) =>
  invoke<StoredChatMessage[]>("get_chat_messages", { sessionId });
export const deleteChatSession = (sessionId: number) =>
  invoke<boolean>("delete_chat_session", { sessionId });
export const stopChatStream = (requestId: string) =>
  invoke<boolean>("stop_chat_stream", { requestId });

export type StreamChatTurnArgs = {
  sessionId: number | null;
  requestId: string;
  text: string;
  context: StreamChatContext[];
  activeViewContext: string | null;
  /** 重新生成时跳过写库，避免重复用户消息 */
  skipSaveUser?: boolean;
  /** 普通对话附件：图片走多模态，文档提取文本后作为上下文 */
  attachments?: ChatAttachmentPayload[];
};

export const streamChatTurn = (args: StreamChatTurnArgs) =>
  invoke<StreamTurnReceipt>("stream_chat_turn", args);

/** 重新生成前：删除该会话最后一条 assistant 及其之后的旧回复 */
export const deleteTrailingAssistant = (sessionId: number) =>
  invoke<number>("delete_trailing_assistant", { sessionId });
/** 草稿确认后清空库里的草稿，避免重载后复活 */
export const clearChatMessageDraft = (messageId: number) =>
  invoke<boolean>("clear_chat_message_draft", { messageId });
/** 放弃草稿时同步删除该条消息 */
export const deleteChatMessage = (messageId: number) =>
  invoke<boolean>("delete_chat_message", { messageId });

export const listenChatStep = (handler: (payload: ChatStepEvent) => void) =>
  listen<ChatStepEvent>("chat://step", (event) => handler(event.payload));
export const listenChatDelta = (handler: (payload: ChatDeltaEvent) => void) =>
  listen<ChatDeltaEvent>("chat://delta", (event) => handler(event.payload));
export const listenChatDone = (handler: (payload: ChatDoneEvent) => void) =>
  listen<ChatDoneEvent>("chat://done", (event) => handler(event.payload));
export const listenChatError = (handler: (payload: ChatErrorEvent) => void) =>
  listen<ChatErrorEvent>("chat://error", (event) => handler(event.payload));

export const listenBriefOpen = (handler: (briefId: number | null) => void) =>
  listen<number | null>("brief://open", (event) => handler(event.payload));

export const listenTasksChanged = (handler: () => void) =>
  listen("tasks://changed", () => handler());

/** 订阅任务执行进度；返回 UnlistenFn 供组件卸载时清理 */
export const listenRunProgress = (handler: (event: RunProgressEvent) => void) =>
  listen<RunProgressEvent>("run://progress", (event) => handler(event.payload));

/** 任务级品味建议生成后推送的待确认提案 */
export const listenPreferenceProposed = (handler: (row: PreferenceRow) => void) =>
  listen<PreferenceRow>("preference://proposed", (event) => handler(event.payload));
