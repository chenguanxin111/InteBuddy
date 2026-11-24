// 所有 Tauri 命令与事件监听都收敛在这里，组件不直接 invoke

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
import type {
  AnnotationRow,
  BriefSettings,
  BriefSummary,
  BriefView,
  ChatContext,
  ChatResult,
  DeepDive,
  Draft,
  FeedbackOutcome,
  FetchResult,
  FetchedPage,
  FilteredItem,
  Item,
  LlmSettings,
  PreferenceRow,
  ProviderMeta,
  ProviderTestResult,
  RunProgressEvent,
  RunSummary,
  RssFeed,
  SchedulerSettings,
  TaskRow,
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

export const submitFeedback = (
  itemId: number,
  briefId: number | null,
  kind: string,
  comment?: string
) =>
  invoke<FeedbackOutcome>("submit_feedback", {
    itemId,
    briefId,
    kind,
    comment: comment ?? null,
  });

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

export const deepDiveItem = (itemId: number, question: string | null) =>
  invoke<DeepDive>("deep_dive_item", { itemId, question });

export const saveExport = (fileStem: string, kind: "md" | "png", data: string) =>
  invoke<string>("save_export", { fileStem, kind, data });

export const listPreferences = () => invoke<PreferenceRow[]>("list_preferences");
export const confirmPreference = (id: number) =>
  invoke<boolean>("confirm_preference", { id });
export const revokePreference = (id: number) =>
  invoke<boolean>("revoke_preference", { id });

export const getLlmSettings = () => invoke<LlmSettings>("get_llm_settings");
export const saveLlmSettings = (
  baseUrl: string,
  model: string,
  apiKey: string,
  supportsVision: boolean
) =>
  invoke<void>("save_llm_settings", {
    baseUrl,
    model,
    apiKey,
    supportsVision,
  });
export const testLlm = () =>
  invoke<{ model: string; latencyMs: number; reply: string }>("test_llm");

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
  searchDepth?: string
) =>
  invoke<ProviderMeta>("save_provider_config", {
    id,
    enabled,
    apiKey: apiKey?.trim() ? apiKey : null,
    domains: domains ?? null,
    searchDb: searchDb ?? null,
    searchDepth: searchDepth ?? null,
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

export const chatTurn = (text: string, context: ChatContext[]) =>
  invoke<ChatResult>("chat_turn", {
    text,
    context: context.map(({ kind, title, content }) => ({ kind, title, content })),
  });
export const refineDraft = (draft: Draft, instruction: string) =>
  invoke<Draft>("refine_draft", { draft, instruction });

export const listenBriefOpen = (handler: (briefId: number | null) => void) =>
  listen<number | null>("brief://open", (event) => handler(event.payload));

export const listenTasksChanged = (handler: () => void) =>
  listen("tasks://changed", () => handler());

/** 订阅任务执行进度；返回 UnlistenFn 供组件卸载时清理 */
export const listenRunProgress = (handler: (event: RunProgressEvent) => void) =>
  listen<RunProgressEvent>("run://progress", (event) => handler(event.payload));
