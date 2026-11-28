// 2.2A Copilot：带只读工具调用循环的自主对话编排。
// 负责组装消息、驱动 OpenAI/DeepSeek 兼容的流式 Function Calling、
// 执行 5 个只读工具、实时推送步骤，并在 4 轮后强制收敛，绝不死循环。

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter};

use crate::llm::{self, ChatContext, ToolCall};
use crate::runner;
use crate::settings::LlmConfig;
use crate::watchlist::store::{WatchlistItemRow, list_all_active_items, list_watchlists};
use crate::{logging, providers, settings, tasks, tools};

/// 单轮对话最多执行 6 轮工具调用；第 7 次调用强制不带 tools，直接基于证据总结
pub const MAX_TOOL_ROUNDS: usize = 6;

const DEFAULT_DIVE_QUESTION: &str =
    "这条内容讲了什么？关键结论、影响与值得继续追踪的线索分别是什么？";

const SOURCE_NOTE: &str = "以下内容引用自知乎直答，回答用户时请明确标注引用自知乎直答";

/// 检测到“只动嘴不动手”时追加给模型的系统纠偏消息
const CORRECTION_PROMPT: &str = "系统检测：你刚才只输出了文字而没有实际调用 propose_* 工具函数，前端无法显示任何确认卡片。请立即调用对应的 propose_* 工具函数，不要再用纯文字假装。若确实无需修改任何状态，请直接说明原因。";

/// 模型仅用文字声称“已生成确认卡”的典型话术
fn claims_card_without_tool(text: &str) -> bool {
    const PHRASES: [&str; 8] = [
        "已为你生成确认卡",
        "已为你生成新的确认卡",
        "已生成新的确认卡",
        "已生成确认卡",
        "已生成清单草稿确认卡",
        "已生成清单确认卡",
        "点击确认后生效",
        "点击下方卡片",
    ];
    PHRASES.iter().any(|phrase| text.contains(phrase))
}

/// Copilot 一轮对话的结果：正文、步骤、确认提案与是否被用户停止
#[derive(Debug, Clone, Default)]
pub struct CopilotOutcome {
    pub text: String,
    pub stopped: bool,
    pub steps: Vec<Value>,
    /// 本轮生成的状态变更确认卡（持久化到 chat_messages.proposals_json）
    pub proposals: Vec<CopilotProposal>,
}

/// 统一的确认提案：只读查询自动执行，状态变更一律生成卡片，严禁静默写库
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopilotProposal {
    pub id: String,
    pub kind: String,
    pub status: String,
    pub payload: Value,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TaskChangePayload {
    action: String,
    task_id: Option<i64>,
    draft: llm::TaskDraft,
    reply: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct PreferenceUpdatePayload {
    scope: String,
    task_id: Option<i64>,
    task_name: Option<String>,
    rule_text: String,
    direction: String,
    reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProfileUpdatePayload {
    patch_summary: String,
    current_profile: String,
    updated_profile: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WatchlistTriagePayload {
    summary: String,
    updates: Vec<TriageUpdateItem>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TriageUpdateItem {
    item_id: i64,
    item_name: String,
    watchlist_name: String,
    old_priority: String,
    new_priority: String,
    reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WatchlistCreatePayload {
    summary: String,
    name: String,
    source_file: Option<String>,
    items: Vec<crate::watchlist::PreviewItem>,
    /// Agent 为该清单选定的 RSS 源 ID 列表（可为空）
    #[serde(default)]
    rss_feed_ids: Vec<i64>,
    /// 与 rss_feed_ids 对应的源名称，便于确认卡片直接展示
    #[serde(default)]
    rss_feed_names: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RssFeedsPayload {
    summary: String,
    task_id: Option<i64>,
    task_name: Option<String>,
    feeds: Vec<RssFeedProposalItem>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RssFeedProposalItem {
    name: String,
    url: String,
    site_url: String,
    tags: Vec<String>,
    latest_title: String,
    latest_published_at: String,
    reason: String,
}

fn push_proposal(
    proposals: &mut Vec<CopilotProposal>,
    request_id: &str,
    kind: &str,
    payload: Value,
) -> String {
    // 带 request_id 前缀，避免同一会话多条消息里的 prop-1 相互冲突
    let id = format!("{request_id}-prop-{}", proposals.len() + 1);
    proposals.push(CopilotProposal {
        id: id.clone(),
        kind: kind.to_string(),
        status: "pending".to_string(),
        payload,
    });
    id
}

/// 编排主流程：流式回答 + 工具调用循环
#[allow(clippy::too_many_arguments)]
pub async fn run(
    app: &AppHandle,
    db: Arc<Mutex<Connection>>,
    cfg: &LlmConfig,
    session_id: i64,
    request_id: &str,
    history: &[(String, String)],
    text: &str,
    source_text: Option<&str>,
    source_name: Option<&str>,
    context: &[ChatContext],
    active_view_context: Option<&str>,
    image_data_url: Option<&str>,
    cancel: &mut tokio::sync::oneshot::Receiver<()>,
) -> Result<CopilotOutcome, String> {
    let (profile, sources) = load_profile_and_sources(&db);
    let rss_catalog = load_rss_catalog(&db);
    let system = build_system_prompt(
        active_view_context,
        context,
        &load_task_catalog(&db),
        &profile,
        &sources,
        &rss_catalog,
    );
    let mut messages = Vec::new();
    messages.push(json!({ "role": "system", "content": system }));
    for (role, content) in history {
        messages.push(json!({ "role": role, "content": content }));
    }
    let user_content = match image_data_url.map(str::trim).filter(|url| !url.is_empty()) {
        Some(url) => json!([
            { "type": "text", "text": text },
            { "type": "image_url", "image_url": { "url": url } }
        ]),
        None => json!(text),
    };
    messages.push(json!({ "role": "user", "content": user_content }));

    let tools = tools_schema();
    let mut steps: Vec<Value> = Vec::new();
    let mut proposals: Vec<CopilotProposal> = Vec::new();
    let mut verified_rss: HashMap<String, tools::rss_discover::DiscoveredFeed> = HashMap::new();
    let mut final_text = String::new();
    let mut round = 0usize;
    let mut tools_disabled = false;
    let mut forced_notified = false;
    // 防幻觉纠偏每轮对话最多触发一次，避免模型反复空转
    let mut corrected_once = false;

    loop {
        // 每轮开始前都检查取消：用户点停止立即收手
        if is_cancelled(cancel) {
            return Ok(CopilotOutcome {
                text: final_text,
                stopped: true,
                steps,
                proposals,
            });
        }
        let allow_tools = !tools_disabled && round < MAX_TOOL_ROUNDS;
        // 仅在尚未生成任何确认卡时，触及轮次上限才提示用户；已生成确认卡后进入纯文本收尾属于正常收敛
        if !allow_tools && !tools_disabled && !forced_notified && proposals.is_empty() {
            forced_notified = true;
            emit_step(
                app,
                request_id,
                session_id,
                &mut steps,
                "tools",
                "已达到工具调用轮次上限，改为基于已获取的信息直接总结",
                "warn",
            );
        }
        let tools_param = if allow_tools { Some(&tools) } else { None };

        let delta_app = app.clone();
        let delta_request = request_id.to_string();
        let streamed = llm::stream_chat_with_tools(
            cfg,
            &messages,
            tools_param,
            move |delta| {
                let _ = delta_app.emit(
                    "chat://delta",
                    json!({
                        "requestId": delta_request,
                        "sessionId": session_id,
                        "content": delta,
                    }),
                );
            },
            cancel,
        )
        .await;

        let outcome = match streamed {
            Ok(outcome) => outcome,
            Err(e) if tools_param.is_some() && llm::is_tools_unsupported_error(&e) => {
                // 优雅降级：模型不支持 tools，就立刻切回纯流式对话，不让整轮报错
                logging::warn(&format!(
                    "chat 模型不支持工具调用 request={request_id}: {e}"
                ));
                emit_step(
                    app,
                    request_id,
                    session_id,
                    &mut steps,
                    "tools",
                    "当前模型不支持工具调用，已切换为纯对话回答",
                    "warn",
                );
                tools_disabled = true;
                continue;
            }
            Err(e) => return Err(e),
        };

        // 先并入本轮已流式输出的正文，确保用户中途停止时内容不丢失、能正常落库
        if outcome.stopped {
            final_text.push_str(&outcome.text);
            return Ok(CopilotOutcome {
                text: final_text,
                stopped: true,
                steps,
                proposals,
            });
        }

        // 防幻觉纠偏：模型只输出“已生成确认卡”的文字、却没真实调用 propose_* 工具时，
        // 丢弃这轮误输出并强制重来一次（整轮对话最多纠偏 1 次），把真正的确认卡拉出来。
        if allow_tools
            && outcome.tool_calls.is_empty()
            && proposals.is_empty()
            && !corrected_once
            && claims_card_without_tool(&outcome.text)
        {
            corrected_once = true;
            logging::warn(&format!(
                "chat 检测到仅文字声称已生成确认卡但无工具调用 request={request_id}，自动纠偏重试"
            ));
            emit_step(
                app,
                request_id,
                session_id,
                &mut steps,
                "guard",
                "检测到未触发工具调用，正在自动重新生成确认卡",
                "warn",
            );
            // 误输出不进终稿（前端 done 时会用 fullText 覆盖流式文本），只回喂给模型自我纠正
            messages.push(json!({ "role": "assistant", "content": outcome.text }));
            messages.push(json!({
                "role": "system",
                "content": CORRECTION_PROMPT,
            }));
            continue;
        }

        final_text.push_str(&outcome.text);

        if outcome.tool_calls.is_empty() {
            break;
        }
        if !allow_tools {
            // 强制纯文本轮模型仍返回工具调用：忽略，直接收尾
            break;
        }

        round += 1;
        let calls = normalize_calls(&outcome.tool_calls, round);
        messages.push(assistant_tool_message(&outcome.text, &calls));

        for (index, call) in calls.iter().enumerate() {
            if is_cancelled(cancel) {
                return Ok(CopilotOutcome {
                    text: final_text,
                    stopped: true,
                    steps,
                    proposals,
                });
            }
            let step_id = format!("tool-{round}-{index}");
            let args = parse_args(&call.arguments);
            emit_step(
                app,
                request_id,
                session_id,
                &mut steps,
                &step_id,
                &tool_running_label(&call.name, &args),
                "running",
            );

            let result = tokio::select! {
                _ = &mut *cancel => {
                    return Ok(CopilotOutcome { text: final_text, stopped: true, steps, proposals });
                }
                result = execute_tool(
                    app,
                    &db,
                    cfg,
                    &call.name,
                    &args,
                    &mut proposals,
                    request_id,
                    &mut verified_rss,
                    session_id,
                    &mut steps,
                    text,
                    source_text,
                    source_name,
                ) => result,
            };

            let (payload, status, label) = match result {
                Ok(payload) => match tool_warning_label(&call.name, &payload) {
                    // 结构化错误 / 检索无结果：步骤条标 warn，但 payload 仍回喂给模型继续作答
                    Some(label) => (payload, "warn", label),
                    None => {
                        let label = tool_done_label(&call.name, &payload);
                        (payload, "done", label)
                    }
                },
                Err(e) => {
                    logging::warn(&format!(
                        "chat 工具执行失败 tool={} request={request_id}: {e}",
                        call.name
                    ));
                    (
                        json!({ "error": e.clone() }),
                        "warn",
                        format!("工具执行失败：{}", clip(&e, 48)),
                    )
                }
            };
            emit_step(
                app, request_id, session_id, &mut steps, &step_id, &label, status,
            );
            // 工具结果（含结构化错误）一律回喂给模型，绝不中断整轮对话
            messages.push(json!({
                "role": "tool",
                "tool_call_id": call.id,
                "content": payload.to_string(),
            }));
        }

        // 过渡文字与下一轮总结之间补空行，避免 Markdown 标题粘在过渡语后面
        if !final_text.is_empty() && !final_text.ends_with('\n') {
            final_text.push_str("\n\n");
            let _ = app.emit(
                "chat://delta",
                json!({
                    "requestId": request_id,
                    "sessionId": session_id,
                    "content": "\n\n",
                }),
            );
        }
    }

    logging::info(&format!(
        "chat copilot 结束 request={request_id} 输出={}字 工具轮次={round} stopped=false",
        final_text.chars().count()
    ));
    Ok(CopilotOutcome {
        text: final_text,
        stopped: false,
        steps,
        proposals,
    })
}

fn build_system_prompt(
    active_view_context: Option<&str>,
    context: &[ChatContext],
    task_catalog: &str,
    profile: &str,
    sources: &str,
    rss_catalog: &str,
) -> String {
    let today = chrono::Local::now().format("%Y年%m月%d日 %A").to_string();
    let context_text = if context.is_empty() {
        "（无）".to_string()
    } else {
        context
            .iter()
            .map(|item| {
                let kind_label = match item.kind.as_str() {
                    "task" => "任务",
                    "item" => "情报条目",
                    "quote" => "原句",
                    "file" => "附件",
                    "view" => "阅读视角",
                    other => other,
                };
                format!("### [{}] {}\n{}", kind_label, item.title, item.content)
            })
            .collect::<Vec<_>>()
            .join("\n\n---\n\n")
    };
    let view = active_view_context
        .map(str::trim)
        .filter(|view| !view.is_empty())
        .unwrap_or("无");

    format!(
        "你是 InteBuddy 的伴随对话助手，可以自主调用工具获取实时信息、读取本地数据，或为状态变更生成确认卡片。\n\
         今天是 {today}。\n\n\
         只读工具与调用时机：\n\
         1. search_intel：查实时新闻、最新进展时联网检索；\n\
         2. fetch_webpage：用户给出链接或需要看具体网页正文时抓取；\n\
         3. deep_dive_with_zhihu：需要知乎社区深度解析、且已知条目 id 时调用；\n\
         4. query_watchlist：查时刻表追踪清单、最近截止节点或重点关注条目；\n\
         5. get_brief_detail：查简报全文或指定简报详情；\n\
         6. discover_rss：当用户想为某个主题或监控任务寻找、推荐、添加 RSS 情报源时，先调用 discover_rss(topic=...) 从内置目录实测筛选；如果返回的 newVerifiedCount（未订阅的新可用源）已经 >= 3，直接进入 propose_rss_feeds 生成确认卡，不要再额外调用 search_intel；仅当 newVerifiedCount < 3 且主题较细分时，才用 search_intel 搜索该领域独立垂直媒体或官方博客的主页域名并传给 discover_rss(urls=[...])（严禁把知乎问答、腾讯/网易/新浪/搜狐等无 RSS 聚合文章页传给 discover_rss）。\n\n\
         状态变更工具（一律只生成确认卡片，绝不直接写库）：\n\
         7. propose_task_change：新建或修改监控任务（改时间、频率、关键词、屏蔽词、信源）；update 时必须传 task_id，只传要改的字段；\n\
         8. propose_preference_update：用户表达以后想多看 / 少看某类内容；\n\
         9. propose_profile_update：根据对话更新个人背景画像；\n\
         10. propose_watchlist_create：用户要新建时刻表清单，或明确要把附件/粘贴文本整理成清单时调用；后端会自动抽取条目并结合当前已订阅 RSS 为该清单挑选匹配的 RSS 追踪源，生成草稿确认卡，不需要你把所有条目逐条重写进参数；\n\
         11. propose_watchlist_triage：批量调整已有清单条目的关注度（focus=重点关注 / normal=普通追踪）；所有条目都会一视同仁持续追踪，区别仅在于重点关注巡检更勤、排在前面；\n\
         12. propose_rss_feeds：把经过实测验证可用的 RSS/Atom 订阅源生成订阅确认卡（可选关联到某个监控任务）；严禁凭记忆编造未经验证的 RSS 地址，严禁只用纯文本列出链接而不调用 propose_rss_feeds 弹出订阅确认卡；\n\
         13. control_task：用户明确要求立即执行、暂停或恢复某个任务。\n\
         【强制 · 确认卡只能由真实工具调用产生】前端界面只会在你真实发起 propose_task_change、propose_preference_update、propose_profile_update、propose_watchlist_create、propose_watchlist_triage、propose_rss_feeds 函数调用后，才出现可点击的确认卡片；纯文字描述或 Markdown 表格永远不会产生任何确认按钮。用户要求新建/修改任务、调整偏好、更新画像、新建清单、调整条目重点关注或推荐/添加 RSS 订阅源时，必须真实调用对应工具函数，严禁只用文字假装“已生成确认卡”，严禁凭记忆编造未经验证的 RSS 地址或只用纯文本列出链接而不调用 propose_rss_feeds。\n\
         工具返回 {{\"error\": ...}} 时不要中断，向用户简要说明失败原因，并尝试替代工具或基于已有信息回答。\n\n\
         提案铁律：\n\
         1. 只读查询工具可直接执行；凡新建/修改任务、表达以后想多看或少看某类内容、更新个人背景画像、批量调整清单条目关注度，必须调用对应的 propose_* 工具弹出确认卡。\n\
         2. 在用户点击确认之前，严禁声称“我已为你改好 / 已保存 / 已暂停”；只有在真实调用了 propose_* 工具之后，才能说“已为你生成确认卡，点击确认后生效”。\n\
         3. 用户明确要求立即执行、暂停或恢复任务时，调用 control_task。\n\
         4. 严禁编造事实；工具和上下文都没有的信息，必须明确说明未提供。\n\
         5. 涉及横向对比、多条数据罗列时，使用标准 Markdown 表格（表头 + |---| 分隔行）。\n\
         6. 严禁在未调用修改工具时声称“已修改数据库 / 已修改任务 / 已保存 / 已暂停”。\n\n\
         【新建任务的自适应澄清（仅限新建任务）】\n\
         1. 用户要新建监控任务，但描述较宽泛、尚未明确核心关注视角、信息深度或排除范围时（例如只说“想关注存储芯片”“新建一个 AI 大模型任务”），严禁在首轮直接调用 propose_task_change；应先做 1-2 轮简洁的结构化追问。\n\
         2. 每轮追问最多 2-3 个高信息量问题，每个问题给出 2-3 个具体可选项以降低用户输入成本，并在末尾说明「也可以直接回复按默认创建」来跳过追问。\n\
         3. 追问重点围绕三方面：核心关注的子维度（用于形成 angles）；希望捕捉的高价值信号与想过滤的噪音类型（用于形成 goal 与 blocks）；期望的推送频率或信源倾向。\n\
         4. 出现以下任一情况时不再追问，立即调用 propose_task_change 生成完整任务确认卡：用户在首轮已清晰给出关注维度与筛选偏好；用户已经回答了澄清问题；用户明确要求按默认直接创建；本次是修改已有任务。\n\
         5. 修改类请求（改时间、频率、增删关键词或屏蔽词）一律直接生成 update 确认卡，严禁插入任何澄清追问。\n\
         6. 澄清阶段只做正常提问，严禁声称已生成确认卡；只有真实调用 propose_task_change 之后，才能提示用户点击确认卡生效。\n\n\
         【新建时刻表清单】\n\
         1. 当前阅读视角是“新建时刻表清单”，或用户明确说“导入清单 / 创建清单 / 整理成时刻表 / 把附件做成清单”时，调用 propose_watchlist_create。\n\
         2. 该工具会读取本轮附件全文或用户粘贴文本，并复用既有清单抽取工具自动抽取条目；你不需要把所有条目逐条重写进参数，只需传清单名称 name 和分级依据 background。\n\
         3. 用户已经给出完整清单或明确说“全收 / 按默认创建”时，立即调用，不要反复追问，也不要擅自删减条目；没有明确分级时由抽取工具按 background 判断。\n\
         4. 只有真实调用 propose_watchlist_create 之后，才能说“已生成清单草稿确认卡”；严禁只用 Markdown 表格假装已生成清单。\n\
         5. 普通对话中遇到 Excel/CSV 附件，不要自动当作清单；只有用户明确要求整理成清单时才调用该工具。\n\
         6. 只要本轮带清单附件或用户粘贴了清单文本，就优先在本轮调用工具生成草稿，再基于草稿追问；不要等到下一轮，否则附件全文不会进入工具。\n\n\
         【监控任务探讨中的 RSS 主动发现】\n\
         1. 当用户提出新建监控任务或与你探讨某个细分领域（如「无人驾驶」「具身智能」「固态电池」）时，先对照下方「当前已订阅的 RSS 情报源」检查该领域是否已有覆盖。\n\
         2. 若该领域在当前已订阅 RSS 中覆盖不足，你可以在探讨/澄清阶段或生成任务确认卡的同一轮，主动调用 discover_rss(topic=...) 从预置目录实测筛选；若返回的 newVerifiedCount（未订阅的新可用源）已 >= 3，直接使用这些结果调用 propose_rss_feeds 即可，不必再多跑一轮 search_intel；仅当 newVerifiedCount < 3 时，再配合 search_intel 寻找独立媒体或官网博客主页传给 discover_rss(urls=[...])（不要传知乎/腾讯/网易等聚合新闻页）。\n\
         3. 只要探测到实测可用的新 RSS 源，立即调用 propose_rss_feeds 弹出订阅确认卡供用户勾选（可与 propose_task_change 同轮生成双卡；若已有或将启用 RSS，任务 sources 可纳入 rss）。若探测无结果，如实说明并推荐使用 google_news / tavily / exa / arxiv 等实时源。\n\
         4. 严禁编造未经实测验证的 RSS 链接，严禁静默写入订阅列表。\n\n\
         当前个人画像（更新画像时必须在此基础上增补，严禁整体清空原内容）：\n{profile}\n\n\
         当前系统已启用可用的情报源（propose_task_change 的 sources 只能从这些里选）：\n{sources}\n\n\
         当前已订阅的 RSS 情报源（用于判断新任务领域是否已有 RSS 覆盖，缺失时主动调用 discover_rss 探测补充）：\n{rss_catalog}\n\n\
         现有监控任务清单（用户提到任务时按这里的精确 id 取 task_id，不要猜）：\n{task_catalog}\n\n\
         用户当前屏幕正在查看的内容（仅在用户问及“当前/今天/第几条/这个清单”等指代问题时参考）：\n{view}\n\n\
         用户挂载上下文：\n{context_text}"
    )
}

/// 把现有监控任务压成紧凑清单注入系统提示词，让模型直接拿到精确 task_id
fn load_task_catalog(db: &Arc<Mutex<Connection>>) -> String {
    let Ok(conn) = db.lock() else {
        return "（读取任务清单失败）".to_string();
    };
    let Ok(rows) = tasks::list(&conn) else {
        return "（读取任务清单失败）".to_string();
    };
    if rows.is_empty() {
        return "（暂无监控任务）".to_string();
    }
    rows.iter()
        .map(|row| {
            let draft = tasks::load_draft(&conn, row.id).ok().flatten();
            let keywords = draft
                .as_ref()
                .map(|draft| draft.keywords.iter().take(5).cloned().collect::<Vec<_>>())
                .unwrap_or_default();
            let blocks = draft
                .as_ref()
                .map(|draft| draft.blocks.iter().take(5).cloned().collect::<Vec<_>>())
                .unwrap_or_default();
            let sources = draft
                .as_ref()
                .map(|draft| draft.sources.clone())
                .unwrap_or_default();
            let goal = draft
                .as_ref()
                .map(|draft| draft.goal.trim().to_string())
                .unwrap_or_default();
            let angles = draft
                .as_ref()
                .map(|draft| draft.angles.clone())
                .unwrap_or_default();
            let mut line = format!(
                "- id={} | {} | status={} | {} {} | 关键词: {} | 屏蔽: {} | 信源: {}",
                row.id,
                row.name,
                row.status,
                row.freq_type,
                row.freq_time,
                if keywords.is_empty() {
                    "无".to_string()
                } else {
                    keywords.join("、")
                },
                if blocks.is_empty() {
                    "无".to_string()
                } else {
                    blocks.join("、")
                },
                if sources.is_empty() {
                    "无".to_string()
                } else {
                    sources.join("、")
                },
            );
            if !goal.is_empty() {
                line.push_str(&format!("\n  目标: {}", clip(&goal, 80)));
            }
            if !angles.is_empty() {
                line.push_str(&format!("\n  维度: {}", angles.join("、")));
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 当前个人画像与可用信源，供系统提示词做增量更新与信源校验。
/// 画像读取结构化 UserProfile 拼出的完整背景文本，保持全系统单一真相。
fn load_profile_and_sources(db: &Arc<Mutex<Connection>>) -> (String, String) {
    let Ok(conn) = db.lock() else {
        return (
            "（读取画像失败）".to_string(),
            "（读取信源失败）".to_string(),
        );
    };
    let profile_text = settings::get_user_profile(&conn).full_text();
    let profile = if profile_text.trim().is_empty() {
        "暂无".to_string()
    } else {
        profile_text
    };
    let available = providers::available(&conn);
    let sources = if available.is_empty() {
        "（暂无可用信源，请先到设置页配置并填写密钥）".to_string()
    } else {
        available
            .iter()
            .map(|provider| format!("{}（{}）", provider.id, provider.name))
            .collect::<Vec<_>>()
            .join("、")
    };
    (profile, sources)
}

/// 当前已启用的 RSS 订阅源摘要，供 Copilot 在任务探讨时判断是否需要主动发现垂类 RSS
fn load_rss_catalog(db: &Arc<Mutex<Connection>>) -> String {
    let Ok(conn) = db.lock() else {
        return "（读取 RSS 列表失败）".to_string();
    };
    let Ok(feeds) = providers::rss::list_enabled(&conn) else {
        return "（读取 RSS 列表失败）".to_string();
    };
    if feeds.is_empty() {
        return "（暂无已启用的 RSS 订阅源，探讨新任务时可主动调用 discover_rss 为用户推荐）"
            .to_string();
    }
    feeds
        .iter()
        .take(25)
        .map(|feed| {
            if feed.tags.is_empty() {
                format!("- {}", feed.name)
            } else {
                format!("- {}（标签: {}）", feed.name, feed.tags.join("、"))
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn emit_step(
    app: &AppHandle,
    request_id: &str,
    session_id: i64,
    steps: &mut Vec<Value>,
    step_id: &str,
    label: &str,
    status: &str,
) {
    crate::emit_chat_step(app, request_id, session_id, steps, step_id, label, status);
}

fn is_cancelled(cancel: &mut tokio::sync::oneshot::Receiver<()>) -> bool {
    use tokio::sync::oneshot::error::TryRecvError;
    match cancel.try_recv() {
        // 发送端被丢弃也视为取消，避免用户停止后循环继续跑
        Ok(()) | Err(TryRecvError::Closed) => true,
        Err(TryRecvError::Empty) => false,
    }
}

fn normalize_calls(calls: &[ToolCall], round: usize) -> Vec<ToolCall> {
    calls
        .iter()
        .enumerate()
        .map(|(index, call)| {
            let mut call = call.clone();
            if call.id.trim().is_empty() {
                call.id = format!("call_{round}_{index}");
            }
            call
        })
        .collect()
}

fn assistant_tool_message(text: &str, calls: &[ToolCall]) -> Value {
    let tool_calls: Vec<Value> = calls
        .iter()
        .map(|call| {
            json!({
                "id": call.id,
                "type": "function",
                "function": { "name": call.name, "arguments": call.arguments },
            })
        })
        .collect();
    json!({
        "role": "assistant",
        "content": text,
        "tool_calls": tool_calls,
    })
}

fn parse_args(raw: &str) -> Value {
    let raw = raw.trim();
    if raw.is_empty() {
        json!({})
    } else {
        serde_json::from_str(raw).unwrap_or_else(|_| json!({ "_raw": raw }))
    }
}

fn file_stem(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(stem, _)| stem)
        .unwrap_or(name)
        .trim()
        .to_string()
}

fn arg_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(|value| value.as_str())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn arg_i64(args: &Value, key: &str) -> Option<i64> {
    match args.get(key)? {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// 字符串数组参数：字段未传或 null 返回 None（保留原值）；
/// 显式传入数组（含空数组）返回 Some，用于支持“清空屏蔽词”这类操作。
fn arg_str_vec(args: &Value, key: &str) -> Option<Vec<String>> {
    match args.get(key)? {
        Value::Null => None,
        Value::Array(items) => Some(
            items
                .iter()
                .filter_map(|item| item.as_str().map(|text| text.trim().to_string()))
                .filter(|text| !text.is_empty())
                .collect(),
        ),
        // 也容忍模型把数组写成逗号/顿号分隔的字符串
        Value::String(text) => Some(
            text.split(['，', ',', '、'])
                .map(|part| part.trim().to_string())
                .filter(|part| !part.is_empty())
                .collect(),
        ),
        _ => None,
    }
}

/// 整数数组参数：字段未传或 null 返回 None；显式空数组返回 Some（用于清空 weekly 星期）
fn arg_i64_vec(args: &Value, key: &str) -> Option<Vec<i64>> {
    match args.get(key)? {
        Value::Null => None,
        Value::Array(items) => Some(
            items
                .iter()
                .filter_map(|item| match item {
                    Value::Number(number) => number.as_i64(),
                    Value::String(text) => text.trim().parse().ok(),
                    _ => None,
                })
                .collect(),
        ),
        Value::String(text) => Some(
            text.split(',')
                .filter_map(|part| part.trim().parse().ok())
                .collect(),
        ),
        _ => None,
    }
}

fn clip(text: &str, max: usize) -> String {
    let total = text.chars().count();
    if total <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

/// 5 个只读工具的 JSON Schema
pub fn tools_schema() -> Value {
    json!([
        {
            "type": "function",
            "function": {
                "name": "search_intel",
                "description": "联网检索最新情报。不传 provider 时自动选择可用且有配额的 Bright Data/Tavily/Exa/Google 新闻/知乎/arXiv 源，返回最多 6 条结果。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "检索关键词，尽量具体（主体 + 时间或事件）" },
                        "provider": {
                            "type": "string",
                            "description": "可选：指定情报源",
                            "enum": ["brightdata", "tavily", "exa", "google_news", "zhihu_global", "zhihu_site", "arxiv"]
                        },
                        "time_window_days": { "type": "integer", "description": "只保留最近多少天内发布的结果，可选" }
                    },
                    "required": ["query"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "fetch_webpage",
                "description": "抓取指定 http/https 网页的正文（最多约 3500 字），用于核实官网通知或文章内容。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "url": { "type": "string", "description": "要抓取的完整网址，必须以 http:// 或 https:// 开头" }
                    },
                    "required": ["url"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "deep_dive_with_zhihu",
                "description": "调用知乎直答对某条本地情报做深度解读。同一条目同一问题优先读缓存，不重复消耗额度。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "item_id": { "type": "integer", "description": "本地情报条目的 itemId" },
                        "question": { "type": "string", "description": "可选的追问角度；不传则做通用深挖" }
                    },
                    "required": ["item_id"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "query_watchlist",
                "description": "查询本地 active 时刻表清单及条目，按紧迫度与重点关注度排序，最多返回 25 条。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "keyword": { "type": "string", "description": "可选：按名称/类别/级别/最新进展过滤" },
                        "state": {
                            "type": "string",
                            "description": "可选：按状态过滤",
                            "enum": ["URGENT", "APPROACHING", "CONFIRMED", "UNLOCATED", "DORMANT", "EXPIRED"]
                        },
                        "priority": {
                            "type": "string",
                            "description": "可选：按关注度过滤（focus=重点关注，normal=普通追踪）",
                            "enum": ["focus", "normal"]
                        }
                    },
                    "required": []
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "get_brief_detail",
                "description": "读取今日总览/最新简报或指定简报的要点与条目明细（最多 20 条）。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "brief_id": { "type": "integer", "description": "可选：指定简报 id；不传则返回今日总览或最新一份" }
                    },
                    "required": []
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "discover_rss",
                "description": "按主题从内置活跃目录筛选，或对指定网站主页/博客/订阅地址自动嗅探并实测验证可用的 RSS/Atom 订阅源。topic 与 urls 至少传其一；所有返回源均已实测连通并解析出有效文章。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "topic": { "type": "string", "description": "可选：主题或领域关键词，如「具身智能与机器人」「半导体与存储」「AI 大模型」" },
                        "urls": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "可选：要探测的网站主页、博客或订阅地址数组，最多 6 个"
                        }
                    },
                    "required": []
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "propose_task_change",
                "description": "生成新建或修改监控任务的确认卡片。严禁直接写库。修改时只传需要改的字段，未传字段（含 goal、angles）保留原任务配置；用户只说改时间时只传 freq_time。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["create", "update"], "description": "create=新建任务，update=修改已有任务" },
                        "task_id": { "type": "integer", "description": "update 时必填，取系统提示词任务清单里的精确 id" },
                        "name": { "type": "string", "description": "任务名称，不超过 30 字" },
                        "topics": { "type": "array", "items": { "type": "string" }, "description": "主题数组，1-3 个简短主题；新建任务时也要正常填写，供简报分组使用" },
                        "keywords": { "type": "array", "items": { "type": "string" }, "description": "检索词数组，5-8 个，含同义词与英文写法" },
                        "blocks": { "type": "array", "items": { "type": "string" }, "description": "屏蔽词数组" },
                        "goal": { "type": "string", "description": "可选：自然语言监控目标，说清核心关注信号与排除边界，不超过 300 字" },
                        "angles": { "type": "array", "items": { "type": "string" }, "description": "可选：2-4 个互补的关注维度/子方向。每项必须是 4-12 字的精炼短标签（如「整机厂商与量产」「核心零部件供应链」「VLA 与具身智能」），严禁在标签里塞入括号举例；具体厂商名单与展开说明统一写进 goal" },
                        "sources": {
                            "type": "array",
                            "items": { "type": "string", "enum": ["zhihu_site", "zhihu_global", "arxiv", "google_news", "brightdata", "rss", "tavily", "exa"] }
                        },
                        "freq_type": { "type": "string", "enum": ["manual", "daily", "weekly"] },
                        "freq_time": { "type": "string", "description": "执行时间 HH:MM，支持 0:32 这类写法，后端会自动补零" },
                        "freq_days": { "type": "array", "items": { "type": "integer" }, "description": "weekly 时的星期数组 1-7（1=周一）" },
                        "time_window_days": { "type": "integer", "description": "检索时间窗天数；每日（daily）任务默认建议 3 天，每周/手动任务默认 7 天" },
                        "max_per_source": { "type": "integer", "description": "每个信源最多抓取条数，默认 20" },
                        "reply": { "type": "string", "description": "一句话说明本次改动点" }
                    },
                    "required": ["action", "reply"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "propose_preference_update",
                "description": "生成“以后多看/少看某类内容”的偏好确认卡片。严禁直接写库。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "scope": { "type": "string", "enum": ["global", "task"], "description": "global=全局偏好，task=只作用于某个任务" },
                        "task_id": { "type": "integer", "description": "scope=task 时必填" },
                        "rule_text": { "type": "string", "description": "自然语言的品味规则，如“少推政府通稿”" },
                        "direction": { "type": "string", "enum": ["prefer", "avoid"], "description": "prefer=多看，avoid=少看" },
                        "reason": { "type": "string", "description": "提炼出的原因" }
                    },
                    "required": ["scope", "rule_text", "direction", "reason"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "propose_profile_update",
                "description": "生成个人背景画像更新确认卡片。严禁直接写 settings。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "patch_summary": { "type": "string", "description": "一句话总结本次画像改动" },
                        "updated_profile": { "type": "string", "description": "建议更新后的完整画像文本" }
                    },
                    "required": ["patch_summary", "updated_profile"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "propose_watchlist_triage",
                "description": "生成批量调整时刻表条目关注度的确认卡片。严禁直接写库。所有条目都会持续追踪，priority 只接受 focus（重点关注）或 normal（普通追踪）。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "updates": {
                            "type": "array",
                            "description": "关注度调整项",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "item_id": { "type": "integer", "description": "watchlist_items 的条目 id" },
                                    "priority": { "type": "string", "enum": ["focus", "normal"] },
                                    "reason": { "type": "string", "description": "一句话调整理由" }
                                },
                                "required": ["item_id", "priority"]
                            }
                        },
                        "summary": { "type": "string", "description": "可选：一句话说明本次调整" }
                    },
                    "required": ["updates"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "propose_watchlist_create",
                "description": "把本轮附件全文或用户粘贴的清单文本交给后端抽取工具，自动整理为通用时刻表事件草稿，并从当前已订阅 RSS 中挑选该清单匹配的追踪源，生成确认卡（绝不直接写库）。用户要求全收时不得擅自删减条目。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string", "description": "可选：清单名称；不传则优先用附件文件名" },
                        "background": { "type": "string", "description": "可选：重点关注标准与背景说明，例如“顶会与核心产品发布设为重点关注”；不传则用用户本轮原话" },
                        "summary": { "type": "string", "description": "可选：一句话说明本次整理范围" },
                        "text": { "type": "string", "description": "可选：用户直接粘贴的清单文本；附件场景不要重复填写，留空由后端读取附件全文" },
                        "rss_feed_ids": {
                            "type": "array",
                            "items": { "type": "integer" },
                            "description": "可选：为这份清单选定的 RSS 源 ID 列表；留空则由后端结合清单主题自动匹配最相关的已订阅 RSS 源"
                        }
                    },
                    "required": []
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "propose_rss_feeds",
                "description": "生成 RSS 订阅源确认卡片，绝不静默写入 rss_feeds 表。传入的链接必须经过 discover_rss 实测验证或由本工具实时校验通过；未连通或已订阅的链接会自动过滤。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "summary": { "type": "string", "description": "一句话说明本批推荐的 RSS 订阅源" },
                        "task_id": { "type": "integer", "description": "可选：若用户是为某个监控任务补充 RSS 源，传入任务清单中的精确 id" },
                        "feeds": {
                            "type": "array",
                            "description": "要推荐给用户确认订阅的 RSS/Atom 源列表",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "name": { "type": "string", "description": "订阅源名称" },
                                    "url": { "type": "string", "description": "经实测验证可用的订阅地址（或可探测出订阅地址的网站链接）" },
                                    "tags": {
                                        "type": "array",
                                        "items": { "type": "string" },
                                        "description": "领域标签数组"
                                    },
                                    "reason": { "type": "string", "description": "一句话推荐理由" }
                                },
                                "required": ["name", "url"]
                            }
                        }
                    },
                    "required": ["summary", "feeds"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "control_task",
                "description": "立即执行、暂停或恢复某个监控任务。会直接改变任务状态。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "task_id": { "type": "integer", "description": "任务 id，取系统提示词任务清单里的精确 id" },
                        "action": { "type": "string", "enum": ["run_now", "pause", "resume"], "description": "run_now=立即执行，pause=暂停，resume=恢复" }
                    },
                    "required": ["task_id", "action"]
                }
            }
        }
    ])
}

#[allow(clippy::too_many_arguments)]
async fn execute_tool(
    app: &AppHandle,
    db: &Arc<Mutex<Connection>>,
    cfg: &LlmConfig,
    name: &str,
    args: &Value,
    proposals: &mut Vec<CopilotProposal>,
    request_id: &str,
    verified_rss: &mut HashMap<String, tools::rss_discover::DiscoveredFeed>,
    session_id: i64,
    steps: &mut Vec<Value>,
    user_text: &str,
    source_text: Option<&str>,
    source_name: Option<&str>,
) -> Result<Value, String> {
    match name {
        "search_intel" => tool_search_intel(db, args).await,
        "fetch_webpage" => tool_fetch_webpage(args).await,
        "deep_dive_with_zhihu" => tool_deep_dive(db, args).await,
        "query_watchlist" => tool_query_watchlist(db, args).await,
        "get_brief_detail" => tool_get_brief_detail(db, args).await,
        "discover_rss" => tool_discover_rss(db, args, verified_rss).await,
        "propose_task_change" => tool_propose_task_change(db, args, proposals, request_id),
        "propose_preference_update" => {
            tool_propose_preference_update(db, args, proposals, request_id)
        }
        "propose_profile_update" => tool_propose_profile_update(db, args, proposals, request_id),
        "propose_watchlist_create" => {
            tool_propose_watchlist_create(
                app,
                db,
                cfg,
                args,
                proposals,
                request_id,
                session_id,
                steps,
                user_text,
                source_text,
                source_name,
            )
            .await
        }
        "propose_watchlist_triage" => {
            tool_propose_watchlist_triage(db, args, proposals, request_id)
        }
        "propose_rss_feeds" => {
            tool_propose_rss_feeds(db, args, proposals, request_id, verified_rss).await
        }
        "control_task" => tool_control_task(app, db, cfg, args).await,
        other => Ok(json!({ "error": format!("未知工具：{other}") })),
    }
}

fn tool_running_label(name: &str, args: &Value) -> String {
    match name {
        "search_intel" => {
            let query = arg_str(args, "query").unwrap_or_default();
            if query.is_empty() {
                "正在联网搜索".to_string()
            } else {
                format!("正在联网搜索：{query}")
            }
        }
        "fetch_webpage" => {
            let url = arg_str(args, "url").unwrap_or_default();
            format!("正在抓取网页正文：{}", clip(&url, 48))
        }
        "deep_dive_with_zhihu" => format!(
            "正在调用知乎直答深挖（条目 #{}）",
            arg_i64(args, "item_id").unwrap_or(0)
        ),
        "query_watchlist" => match arg_str(args, "keyword") {
            Some(keyword) => format!("正在查询本地追踪清单：{keyword}"),
            None => "正在查询本地追踪清单".to_string(),
        },
        "get_brief_detail" => "正在读取简报详情".to_string(),
        "discover_rss" => match (arg_str(args, "topic"), arg_str_vec(args, "urls")) {
            (Some(topic), _) => format!("正在探测并验证 RSS 源：{}", clip(&topic, 32)),
            (None, Some(urls)) if !urls.is_empty() => {
                format!("正在探测网页 RSS 订阅地址（{} 个）", urls.len())
            }
            _ => "正在探测可用 RSS 源".to_string(),
        },
        "propose_task_change" => "正在生成任务变更确认卡".to_string(),
        "propose_preference_update" => "正在生成偏好更新确认卡".to_string(),
        "propose_profile_update" => "正在生成画像更新确认卡".to_string(),
        "propose_watchlist_create" => "正在读取清单并抽取条目".to_string(),
        "propose_watchlist_triage" => "正在生成清单分级确认卡".to_string(),
        "propose_rss_feeds" => "正在校验并生成 RSS 订阅确认卡".to_string(),
        "control_task" => match arg_str(args, "action").as_deref() {
            Some("pause") => "正在暂停任务".to_string(),
            Some("resume") => "正在恢复任务".to_string(),
            Some("run_now") => "正在启动任务后台执行".to_string(),
            _ => "正在控制任务".to_string(),
        },
        other => format!("正在执行工具：{other}"),
    }
}

fn tool_done_label(name: &str, payload: &Value) -> String {
    match name {
        "search_intel" => format!(
            "联网检索完成，返回 {} 条结果",
            payload["count"].as_u64().unwrap_or(0)
        ),
        "fetch_webpage" => "网页正文抓取完成".to_string(),
        "deep_dive_with_zhihu" => {
            if payload["cached"].as_bool() == Some(true) {
                "已命中知乎直答缓存".to_string()
            } else {
                "知乎直答深挖完成".to_string()
            }
        }
        "query_watchlist" => format!(
            "追踪清单查询完成，返回 {} 条",
            payload["count"].as_u64().unwrap_or(0)
        ),
        "get_brief_detail" => "简报详情读取完成".to_string(),
        "discover_rss" => format!(
            "RSS 探测完成，验证通过 {} 个可用源",
            payload["verifiedCount"].as_u64().unwrap_or(0)
        ),
        "propose_task_change" => "已生成任务变更确认卡".to_string(),
        "propose_preference_update" => "已生成偏好更新确认卡".to_string(),
        "propose_profile_update" => "已生成画像更新确认卡".to_string(),
        "propose_watchlist_create" => format!(
            "已生成清单草稿确认卡（{} 项）",
            payload["count"].as_u64().unwrap_or(0)
        ),
        "propose_watchlist_triage" => "已生成清单分级确认卡".to_string(),
        "propose_rss_feeds" => format!(
            "已生成 RSS 订阅确认卡（{} 个源）",
            payload["count"].as_u64().unwrap_or(0)
        ),
        "control_task" => payload["message"]
            .as_str()
            .map(|message| clip(message, 40))
            .unwrap_or_else(|| "任务控制完成".to_string()),
        other => format!("{other} 执行完成"),
    }
}

/// 识别“工具其实失败了”的 Ok 返回：结构化 error，或 search_intel 无结果且带错误/提示
fn tool_warning_label(name: &str, payload: &Value) -> Option<String> {
    if let Some(error) = payload
        .get("error")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|error| !error.is_empty())
    {
        return Some(format!("工具执行失败：{}", clip(error, 48)));
    }
    if name == "search_intel" && payload["count"].as_u64().unwrap_or(0) == 0 {
        if let Some(message) = payload
            .get("message")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|message| !message.is_empty())
        {
            return Some(format!("联网检索未获得结果：{}", clip(message, 48)));
        }
        let errors: Vec<String> = payload
            .get("errors")
            .and_then(|value| value.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        if !errors.is_empty() {
            return Some(format!("联网检索失败：{}", clip(&errors.join("；"), 48)));
        }
    }
    if name == "discover_rss"
        && payload["verifiedCount"].as_u64().unwrap_or(0) == 0
        && payload["probedCount"].as_u64().unwrap_or(0) > 0
    {
        return Some("RSS 探测未找到当前网络可连通的有效源".to_string());
    }
    None
}

/// 联网检索：按优先级自动挑选可用且有配额的源，清空日报域名白名单，返回最多 6 条紧凑结果；
/// 若首选源已达日/月配额上限，自动切换至下一个有配额的可用源。
async fn tool_search_intel(db: &Arc<Mutex<Connection>>, args: &Value) -> Result<Value, String> {
    let query = arg_str(args, "query").ok_or_else(|| "缺少 query 参数".to_string())?;
    let provider = arg_str(args, "provider");
    let days = arg_i64(args, "time_window_days").filter(|days| *days > 0);
    let today = providers::quota::local_today();

    let (configs, available_ids, quota_ok_ids, exhausted_ids) = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        let configs = providers::load_configs(&conn);
        let available_ids: Vec<String> = providers::available(&conn)
            .into_iter()
            .map(|item| item.id)
            .collect();
        let mut quota_ok_ids = Vec::new();
        let mut exhausted_ids = Vec::new();
        for id in &available_ids {
            if providers::quota::remaining_daily_monthly(&conn, id, &today) == Some(0) {
                exhausted_ids.push(id.clone());
            } else {
                quota_ok_ids.push(id.clone());
            }
        }
        (configs, available_ids, quota_ok_ids, exhausted_ids)
    };

    if let Some(ref requested) = provider {
        if exhausted_ids.iter().any(|id| id == requested) {
            return Ok(json!({
                "message": format!("情报源 {requested} 今日或本月配额已满，请切换其他可用源或在设置页调整配额上限。"),
                "results": []
            }));
        }
    }

    let sources = match plan_sources(provider.as_deref(), &quota_ok_ids) {
        Ok(sources) => sources,
        Err(message) => {
            let final_msg = if provider.is_none()
                && !available_ids.is_empty()
                && !exhausted_ids.is_empty()
            {
                format!(
                    "当前可用联网情报源（{}）今日或本月配额均已用满，请明日再试或在设置页调整配额上限。",
                    exhausted_ids.join("、")
                )
            } else {
                message
            };
            return Ok(json!({ "message": final_msg, "results": [] }));
        }
    };

    let since_secs = days.map(|days| chrono::Utc::now().timestamp() - days * 86_400);
    let mut results: Vec<Value> = Vec::new();
    let mut errors: Vec<String> = Vec::new();

    for source in &sources {
        let Some(cfg) = configs.get(source) else {
            continue;
        };
        let req = providers::SearchRequest {
            query: query.clone(),
            limit: 6,
            since_secs,
            // 清空日报专用域名白名单，避免即时检索被任务配置的域名限制
            domains: Vec::new(),
            exclude_domains: Vec::new(),
            // 知乎全网默认全库检索
            search_db: if source == "zhihu_global" {
                Some("all".to_string())
            } else {
                None
            },
            search_mode: None,
        };
        match providers::search(source, &req, cfg, &[]).await {
            Ok(items) => {
                // brightdata 仅 HTTP 2xx 成功才扣减；tavily/exa 同样在有效响应时记 1 次用量
                if providers::quota::is_metered(source) {
                    if let Ok(conn) = db.lock() {
                        let _ = providers::quota::record_usage(&conn, source, &today, 1);
                    }
                }
                for item in items {
                    if results.len() >= 6 {
                        break;
                    }
                    results.push(json!({
                        "title": item.title,
                        "snippet": clip(&item.snippet, 220),
                        "url": item.url,
                        "source": item.source,
                        "publishedAt": item.published_at,
                    }));
                }
            }
            Err(e) => errors.push(format!("{source}: {e}")),
        }
        if results.len() >= 6 {
            break;
        }
    }

    Ok(json!({
        "query": query,
        "sources": sources,
        "count": results.len(),
        "results": results,
        "errors": errors,
    }))
}

/// 选择检索源：指定 provider 时只用一个；否则按 brightdata、tavily、exa、google_news、zhihu_global、zhihu_site、arxiv 取前 2 个
fn plan_sources(provider: Option<&str>, available: &[String]) -> Result<Vec<String>, String> {
    match provider {
        Some(id) => {
            if id == "rss" {
                return Err(
                    "rss 订阅源不支持即时联网检索，请改用 brightdata / tavily / exa / google_news / 知乎 / arXiv".to_string(),
                );
            }
            if !available.iter().any(|item| item == id) {
                let hint = if available.is_empty() {
                    "无".to_string()
                } else {
                    available.join("、")
                };
                return Err(format!(
                    "情报源 {id} 当前未启用或未配置密钥；当前可用：{hint}"
                ));
            }
            Ok(vec![id.to_string()])
        }
        None => {
            const PREFERRED: [&str; 7] = [
                "brightdata",
                "tavily",
                "exa",
                "google_news",
                "zhihu_global",
                "zhihu_site",
                "arxiv",
            ];
            let sources: Vec<String> = PREFERRED
                .iter()
                .filter(|id| available.iter().any(|item| item == *id))
                .take(2)
                .map(|id| id.to_string())
                .collect();
            if sources.is_empty() {
                Err("当前没有可用联网情报源，请在设置页启用并配置 Bright Data / Tavily / Exa / Google 新闻 / 知乎 / arXiv 任一来源。"
                    .to_string())
            } else {
                Ok(sources)
            }
        }
    }
}

/// 抓取网页正文
async fn tool_fetch_webpage(args: &Value) -> Result<Value, String> {
    let url = arg_str(args, "url").ok_or_else(|| "缺少 url 参数".to_string())?;
    match tools::web_fetch::fetch_webpage(&url, 3500).await {
        Ok(page) => Ok(json!({
            "title": page.title,
            "finalUrl": page.final_url,
            "text": page.text,
        })),
        Err(e) => Ok(json!({ "error": format!("抓取网页失败：{e}") })),
    }
}

/// 知乎直答深挖：复用 deep_dive_core 的缓存与额度控制
async fn tool_deep_dive(db: &Arc<Mutex<Connection>>, args: &Value) -> Result<Value, String> {
    let item_id = arg_i64(args, "item_id").ok_or_else(|| "缺少 item_id 参数".to_string())?;
    let question = arg_str(args, "question").unwrap_or_else(|| DEFAULT_DIVE_QUESTION.to_string());

    match crate::deep_dive_core(db, item_id, &question).await {
        Ok(core) => Ok(json!({
            "content": core.content,
            "model": core.model,
            "cached": core.cached,
            "sourceNote": SOURCE_NOTE,
        })),
        Err(e) => Ok(json!({
            "error": e,
            "suggestion": "可以改用 search_intel 联网检索，或用 fetch_webpage 抓取原文后再回答",
        })),
    }
}

/// 查询本地 active 追踪清单与条目
async fn tool_query_watchlist(db: &Arc<Mutex<Connection>>, args: &Value) -> Result<Value, String> {
    let keyword = arg_str(args, "keyword").map(|value| value.to_lowercase());
    let state = arg_str(args, "state").map(|value| value.to_uppercase());
    let priority = arg_str(args, "priority").map(|value| value.to_uppercase());

    let (watchlists, items) = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        let watchlists = list_watchlists(&conn).map_err(|e| e.to_string())?;
        let items = list_all_active_items(&conn).map_err(|e| e.to_string())?;
        (watchlists, items)
    };

    let names: std::collections::HashMap<i64, String> = watchlists
        .iter()
        .filter(|list| list.status == "active")
        .map(|list| (list.id, list.name.clone()))
        .collect();

    let mut rows: Vec<&WatchlistItemRow> = items
        .iter()
        .filter(|item| names.contains_key(&item.watchlist_id))
        .filter(|item| match &keyword {
            Some(keyword) => {
                let haystack = format!(
                    "{} {} {} {}",
                    item.name,
                    item.category.clone().unwrap_or_default(),
                    item.level.clone().unwrap_or_default(),
                    item.latest_update.clone().unwrap_or_default()
                )
                .to_lowercase();
                haystack.contains(keyword)
            }
            None => true,
        })
        .filter(|item| match &state {
            Some(state) => &item.state == state,
            None => true,
        })
        .filter(|item| match &priority {
            Some(priority) => {
                crate::watchlist::state_machine::normalize_priority(&item.priority)
                    == crate::watchlist::state_machine::normalize_priority(priority)
            }
            None => true,
        })
        .collect();

    rows.sort_by(|a, b| {
        state_rank(&a.state)
            .cmp(&state_rank(&b.state))
            .then_with(|| priority_rank(&a.priority).cmp(&priority_rank(&b.priority)))
            .then_with(|| {
                // 有明确截止日期的排在无日期之前；同有日期时按日期升序
                a.exact_deadline
                    .is_none()
                    .cmp(&b.exact_deadline.is_none())
                    .then_with(|| {
                        a.exact_deadline
                            .as_deref()
                            .cmp(&b.exact_deadline.as_deref())
                    })
            })
            .then_with(|| a.id.cmp(&b.id))
    });

    let total = rows.len();
    let results: Vec<Value> = rows
        .into_iter()
        .take(25)
        .map(|item| {
            json!({
                "itemId": item.id,
                "watchlistId": item.watchlist_id,
                "watchlistName": names.get(&item.watchlist_id).cloned().unwrap_or_default(),
                "name": item.name,
                "priority": item.priority,
                "state": item.state,
                "estimatedWindow": item.estimated_window,
                "exactDeadline": item.exact_deadline,
                "latestUpdate": item.latest_update,
                "verifiedUrl": item.verified_url,
            })
        })
        .collect();

    Ok(json!({
        "count": results.len(),
        "total": total,
        "items": results,
        "watchlists": watchlists
            .iter()
            .filter(|list| list.status == "active")
            .map(|list| json!({
                "watchlistId": list.id,
                "name": list.name,
                "itemCount": list.item_count,
                "focusCount": list.focus_count,
                "rssFeedIds": list.rss_feed_ids,
            }))
            .collect::<Vec<_>>(),
    }))
}

fn state_rank(state: &str) -> usize {
    match state {
        "URGENT" => 0,
        "APPROACHING" => 1,
        "CONFIRMED" => 2,
        "UNLOCATED" => 3,
        "DORMANT" => 4,
        "EXPIRED" => 5,
        _ => 6,
    }
}

fn priority_rank(priority: &str) -> usize {
    if crate::watchlist::state_machine::is_focus(priority) {
        0
    } else {
        1
    }
}

/// 读取简报详情：不传 brief_id 时取今日总览或最新一份
async fn tool_get_brief_detail(db: &Arc<Mutex<Connection>>, args: &Value) -> Result<Value, String> {
    let brief_id = arg_i64(args, "brief_id");
    let brief = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        match brief_id {
            Some(id) => runner::get_brief(&conn, id).map_err(|e| e.to_string())?,
            None => match runner::today_merged_brief(&conn).map_err(|e| e.to_string())? {
                Some(brief) => Some(brief),
                None => runner::latest_brief(&conn).map_err(|e| e.to_string())?,
            },
        }
    };

    let Some(brief) = brief else {
        return Ok(json!({
            "message": if brief_id.is_some() {
                "未找到指定简报"
            } else {
                "当前还没有可用的简报"
            }
        }));
    };

    let items: Vec<Value> = brief
        .sections
        .iter()
        .flat_map(|section| section.items.iter())
        .take(20)
        .map(|item| {
            json!({
                "itemId": item.id,
                "title": item.title,
                "summary": item.summary,
                "source": item.source,
                "publishedAt": item.published_at,
                "url": item.url,
            })
        })
        .collect();

    Ok(json!({
        "briefId": brief.id,
        "taskName": brief.task_name,
        "createdAt": brief.created_at,
        "keyPoints": brief.key_points,
        "items": items,
    }))
}

/// 工具六：生成新建/修改任务确认卡，绝不直接写 tasks 表
fn tool_propose_task_change(
    db: &Arc<Mutex<Connection>>,
    args: &Value,
    proposals: &mut Vec<CopilotProposal>,
    request_id: &str,
) -> Result<Value, String> {
    let action = arg_str(args, "action").unwrap_or_default();
    if action != "create" && action != "update" {
        return Ok(json!({ "error": "action 只能是 create 或 update" }));
    }
    let task_id = arg_i64(args, "task_id");

    let (mut draft, available) = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        let available = providers::available(&conn);
        let draft = if action == "update" {
            let Some(id) = task_id else {
                return Ok(
                    json!({ "error": "修改任务必须提供 task_id，请从系统提示词的任务清单中取精确 id" }),
                );
            };
            match tasks::load_draft(&conn, id).map_err(|e| e.to_string())? {
                Some(draft) => draft,
                None => {
                    return Ok(json!({
                        "error": format!("任务 #{id} 不存在，请核对任务清单后重试，或改用 action=create 新建任务")
                    }));
                }
            }
        } else {
            llm::TaskDraft {
                name: String::new(),
                topics: Vec::new(),
                keywords: Vec::new(),
                blocks: Vec::new(),
                goal: String::new(),
                angles: Vec::new(),
                sources: Vec::new(),
                freq: llm::DraftFrequency {
                    freq_type: "daily".to_string(),
                    time: "08:30".to_string(),
                },
                time_window_days: 0,
                max_per_source: 0,
                freq_days: Vec::new(),
                missing: Vec::new(),
                question: String::new(),
            }
        };
        (draft, available)
    };

    // 只覆盖模型本次明确传入的字段，未传字段保留原任务值。
    // topics/keywords 传空数组视为无意义（不允许清空检索词），blocks/freq_days 允许显式清空。
    if let Some(value) = arg_str(args, "name") {
        draft.name = value;
    }
    if let Some(value) = arg_str_vec(args, "topics").filter(|values| !values.is_empty()) {
        draft.topics = value;
    }
    if let Some(value) = arg_str_vec(args, "keywords").filter(|values| !values.is_empty()) {
        draft.keywords = value;
    }
    if let Some(value) = arg_str_vec(args, "blocks") {
        draft.blocks = value;
    }
    // goal / angles：只有本次显式传入才更新，未传保留原任务值
    if let Some(value) = arg_str(args, "goal") {
        draft.goal = value;
    }
    if let Some(value) = arg_str_vec(args, "angles") {
        // update 时与 topics/keywords 一致：空数组视为未传，避免模型误传空数组清空原任务维度；
        // 如需清空请到编辑弹窗手动操作。
        if action != "update" || !value.is_empty() {
            draft.angles = value;
        }
    }
    if action == "update" {
        // 修改任务时若显式换了信源：只保留当前可用源；全部不可用时保留原信源并提示
        if let Some(value) = arg_str_vec(args, "sources").filter(|values| !values.is_empty()) {
            let allowed: Vec<&str> = available
                .iter()
                .map(|provider| provider.id.as_str())
                .collect();
            let filtered: Vec<String> = value
                .into_iter()
                .filter(|source| allowed.contains(&source.as_str()))
                .collect();
            if filtered.is_empty() {
                return Ok(json!({
                    "error": "你指定的信源当前均未启用或未配置密钥，已保留原任务信源。请改用当前可用信源重试"
                }));
            }
            draft.sources = filtered;
        }
    } else if let Some(value) = arg_str_vec(args, "sources") {
        draft.sources = value;
    }
    if let Some(value) = arg_str(args, "freq_type") {
        draft.freq.freq_type = value;
    }
    if let Some(value) = arg_str(args, "freq_time") {
        // 先做严格校验：非法时间（0点32 / 25:00）直接回结构化错误，
        // 不能静默落入 normalize 的 08:30 兜底，否则用户会以为改成功了。
        match llm::normalize_time(&value) {
            Some(time) => draft.freq.time = time,
            None => {
                return Ok(json!({
                    "error": format!("时间「{value}」无法识别，请使用 24 小时制 HH:MM（如 00:32、08:30）重试")
                }));
            }
        }
    }
    let mut clear_freq_days = false;
    if let Some(value) = arg_i64_vec(args, "freq_days") {
        // 显式传空数组表示清空星期；normalize 会把 weekly 的空数组补成周一，需要还原
        clear_freq_days = value.is_empty();
        draft.freq_days = value;
    }
    if let Some(value) = arg_i64(args, "time_window_days") {
        draft.time_window_days = value;
    }
    if let Some(value) = arg_i64(args, "max_per_source") {
        draft.max_per_source = value;
    }

    // 新建任务必须有名称与至少一个检索词（normalize 会自动补“未命名任务”，必须在此之前校验）
    if action == "create" && draft.name.trim().is_empty() && draft.keywords.is_empty() {
        return Ok(json!({
            "error": "新建任务缺少任务名称和检索词，请至少补齐 name 或 keywords 后重试"
        }));
    }

    // 修改既有任务时保留原信源，避免只改时间却把 sources 冲掉
    if action == "update" {
        llm::normalize_keep_sources(&mut draft, &available);
    } else {
        llm::normalize(&mut draft, &available);
    }
    if clear_freq_days {
        draft.freq_days.clear();
    }

    let reply = arg_str(args, "reply").unwrap_or_else(|| {
        if action == "update" {
            format!("已按你的要求修改任务「{}」", draft.name)
        } else {
            format!("已生成监控任务「{}」", draft.name)
        }
    });
    let name = draft.name.clone();
    let proposal_id = push_proposal(
        proposals,
        request_id,
        "task_change",
        serde_json::to_value(TaskChangePayload {
            action: action.clone(),
            task_id: if action == "create" { None } else { task_id },
            draft,
            reply: reply.clone(),
        })
        .unwrap_or_else(|_| json!({})),
    );

    Ok(json!({
        "proposalId": proposal_id,
        "action": action,
        "taskId": if action == "create" { Value::Null } else { json!(task_id) },
        "name": name,
        "reply": reply,
        "message": "已生成任务修改/新建确认卡，请提醒用户点击下方卡片的确认生效按钮",
    }))
}

/// 工具七：生成偏好更新确认卡，绝不直接写 preferences 表
fn tool_propose_preference_update(
    db: &Arc<Mutex<Connection>>,
    args: &Value,
    proposals: &mut Vec<CopilotProposal>,
    request_id: &str,
) -> Result<Value, String> {
    let scope = arg_str(args, "scope").unwrap_or_default();
    if scope != "global" && scope != "task" {
        return Ok(json!({ "error": "scope 只能是 global 或 task" }));
    }
    let direction = arg_str(args, "direction").unwrap_or_default();
    if direction != "prefer" && direction != "avoid" {
        return Ok(json!({ "error": "direction 只能是 prefer 或 avoid" }));
    }
    let Some(rule_text) = arg_str(args, "rule_text") else {
        return Ok(json!({ "error": "rule_text 不能为空" }));
    };
    let reason = arg_str(args, "reason").unwrap_or_else(|| rule_text.clone());
    let task_id = arg_i64(args, "task_id");

    let task_name = if scope == "task" {
        let Some(id) = task_id else {
            return Ok(json!({ "error": "scope=task 时必须提供 task_id" }));
        };
        let conn = db.lock().map_err(|e| e.to_string())?;
        let name: Option<String> = conn
            .query_row(
                "SELECT name FROM tasks WHERE id = ?1",
                rusqlite::params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        match name {
            Some(name) => Some(name),
            None => return Ok(json!({ "error": format!("任务 #{id} 不存在，请核对任务清单") })),
        }
    } else {
        None
    };

    let proposal_id = push_proposal(
        proposals,
        request_id,
        "preference_update",
        serde_json::to_value(PreferenceUpdatePayload {
            scope: scope.clone(),
            task_id: if scope == "task" { task_id } else { None },
            task_name: task_name.clone(),
            rule_text: rule_text.clone(),
            direction: direction.clone(),
            reason,
        })
        .unwrap_or_else(|_| json!({})),
    );

    Ok(json!({
        "proposalId": proposal_id,
        "scope": scope,
        "taskId": if scope == "task" { json!(task_id) } else { Value::Null },
        "taskName": task_name,
        "ruleText": rule_text,
        "direction": direction,
        "message": "已生成偏好更新确认卡，请提醒用户点击确认后生效",
    }))
}

/// 工具八：生成画像更新确认卡，绝不直接写 settings 表
fn tool_propose_profile_update(
    db: &Arc<Mutex<Connection>>,
    args: &Value,
    proposals: &mut Vec<CopilotProposal>,
    request_id: &str,
) -> Result<Value, String> {
    let Some(updated_profile) = arg_str(args, "updated_profile") else {
        return Ok(json!({ "error": "updated_profile 不能为空" }));
    };
    let patch_summary =
        arg_str(args, "patch_summary").unwrap_or_else(|| "更新个人背景画像".to_string());

    let current_profile = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        let text = settings::get_user_profile(&conn).full_text();
        if text.trim().is_empty() {
            "暂无".to_string()
        } else {
            text
        }
    };

    let proposal_id = push_proposal(
        proposals,
        request_id,
        "profile_update",
        serde_json::to_value(ProfileUpdatePayload {
            patch_summary: patch_summary.clone(),
            current_profile: current_profile.clone(),
            updated_profile: updated_profile.clone(),
        })
        .unwrap_or_else(|_| json!({})),
    );

    Ok(json!({
        "proposalId": proposal_id,
        "patchSummary": patch_summary,
        "currentProfile": current_profile,
        "updatedProfile": updated_profile,
        "message": "已生成画像更新确认卡，请提醒用户点击确认后生效",
    }))
}

/// 工具九：生成清单分级确认卡，绝不直接写 watchlist_items 表
fn tool_propose_watchlist_triage(
    db: &Arc<Mutex<Connection>>,
    args: &Value,
    proposals: &mut Vec<CopilotProposal>,
    request_id: &str,
) -> Result<Value, String> {
    let Some(items) = args.get("updates").and_then(|value| value.as_array()) else {
        return Ok(json!({ "error": "updates 必须是数组" }));
    };

    let mut updates: Vec<TriageUpdateItem> = Vec::new();
    let mut skipped = 0usize;
    let mut seen: std::collections::HashSet<i64> = std::collections::HashSet::new();
    {
        let conn = db.lock().map_err(|e| e.to_string())?;
        for item in items {
            let item_id = item.get("item_id").and_then(|value| match value {
                Value::Number(number) => number.as_i64(),
                Value::String(text) => text.trim().parse().ok(),
                _ => None,
            });
            let Some(item_id) = item_id else {
                skipped += 1;
                continue;
            };
            let raw_priority = item
                .get("priority")
                .and_then(|value| value.as_str())
                .map(str::trim)
                .unwrap_or_default();
            if !matches!(
                raw_priority.to_ascii_lowercase().as_str(),
                "focus" | "normal" | "p0" | "p1" | "p2"
            ) {
                skipped += 1;
                continue;
            }
            let priority = crate::watchlist::state_machine::normalize_priority(raw_priority).to_string();
            let reason = item
                .get("reason")
                .and_then(|value| value.as_str())
                .map(|value| value.trim().to_string())
                .unwrap_or_default();

            let row: Option<(String, String, String)> = conn
                .query_row(
                    "SELECT i.name, i.priority, w.name
                       FROM watchlist_items i JOIN watchlists w ON w.id = i.watchlist_id
                      WHERE i.id = ?1",
                    rusqlite::params![item_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            let Some((item_name, raw_old_priority, watchlist_name)) = row else {
                skipped += 1;
                continue;
            };
            let old_priority =
                crate::watchlist::state_machine::normalize_priority(&raw_old_priority).to_string();
            if old_priority == priority {
                skipped += 1;
                continue;
            }
            // 只在真正产生变更时登记，避免前面“新旧相同”的冗余项让后续有效调整被误判为重复
            if !seen.insert(item_id) {
                skipped += 1;
                continue;
            }

            updates.push(TriageUpdateItem {
                item_id,
                item_name,
                watchlist_name,
                old_priority,
                new_priority: priority,
                reason,
            });
        }
    }

    if updates.is_empty() {
        return Ok(json!({
            "error": "没有有效的关注度调整项：priority 只接受 focus/normal，item_id 必须存在，且新旧状态需不同",
            "skipped": skipped,
        }));
    }

    let summary = arg_str(args, "summary")
        .unwrap_or_else(|| format!("已整理 {} 项时刻表关注度调整建议", updates.len()));
    let proposal_id = push_proposal(
        proposals,
        request_id,
        "watchlist_triage",
        serde_json::to_value(WatchlistTriagePayload {
            summary: summary.clone(),
            updates: updates.clone(),
        })
        .unwrap_or_else(|_| json!({})),
    );

    Ok(json!({
        "proposalId": proposal_id,
        "summary": summary,
        "count": updates.len(),
        "skipped": skipped,
        "updates": updates,
        "message": "已生成清单关注度确认卡，请提醒用户点击确认后生效",
    }))
}

/// 新建清单：复用既有清单抽取链路，并由 Agent 为该清单选定匹配的 RSS 源，生成草稿确认卡，绝不直接写库
#[allow(clippy::too_many_arguments)]
async fn tool_propose_watchlist_create(
    app: &AppHandle,
    db: &Arc<Mutex<Connection>>,
    cfg: &LlmConfig,
    args: &Value,
    proposals: &mut Vec<CopilotProposal>,
    request_id: &str,
    session_id: i64,
    steps: &mut Vec<Value>,
    user_text: &str,
    source_text: Option<&str>,
    source_name: Option<&str>,
) -> Result<Value, String> {
    let text = arg_str(args, "text")
        .or_else(|| {
            source_text
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| user_text.trim().to_string());
    if text.trim().is_empty() {
        return Ok(json!({
            "error": "没有可解析的清单文本：请上传附件或直接粘贴清单内容"
        }));
    }

    let lines: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    if lines.is_empty() {
        return Ok(json!({ "error": "清单文本为空，未读取到有效行" }));
    }

    let name = arg_str(args, "name")
        .or_else(|| {
            source_name
                .map(file_stem)
                .filter(|value| !value.trim().is_empty())
        })
        .unwrap_or_else(|| "新建时刻表清单".to_string());
    let background = arg_str(args, "background").unwrap_or_else(|| user_text.trim().to_string());
    let source_file = source_name.map(str::to_string);

    emit_step(
        app,
        request_id,
        session_id,
        steps,
        "watchlist-read",
        "正在读取清单文本",
        "running",
    );
    emit_step(
        app,
        request_id,
        session_id,
        steps,
        "watchlist-read",
        &format!("已读取清单文本 {} 行", lines.len()),
        "done",
    );
    emit_step(
        app,
        request_id,
        session_id,
        steps,
        "watchlist-extract",
        "正在抽取事件条目并挑选匹配 RSS 源",
        "running",
    );

    let (items, batches_ok, batches_failed) =
        match crate::watchlist::extract::extract_async(cfg, &lines, &background).await {
            Ok(result) => result,
            Err(error) => {
                emit_step(
                    app,
                    request_id,
                    session_id,
                    steps,
                    "watchlist-extract",
                    &format!("清单抽取失败：{}", clip(&error, 40)),
                    "warn",
                );
                return Ok(json!({ "error": error }));
            }
        };

    if items.is_empty() {
        emit_step(
            app,
            request_id,
            session_id,
            steps,
            "watchlist-extract",
            "未能抽取有效清单条目",
            "warn",
        );
        return Ok(json!({
            "error": "模型未能从清单中抽取有效条目",
            "totalLines": lines.len(),
        }));
    }

    // 加载已启用 RSS 源：若工具参数显式指定则过滤校验，否则由 Agent 结合清单主题自动挑选
    let enabled_feeds = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        providers::rss::list_enabled(&conn).unwrap_or_default()
    };
    let explicit_rss_ids: Vec<i64> = args
        .get("rss_feed_ids")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_i64())
                .filter(|id| enabled_feeds.iter().any(|f| f.id == *id))
                .collect()
        })
        .unwrap_or_default();
    let rss_feed_ids = if !explicit_rss_ids.is_empty() {
        explicit_rss_ids
    } else {
        crate::watchlist::extract::select_rss_feeds_for_watchlist(
            cfg,
            &name,
            &background,
            &items,
            &enabled_feeds,
        )
        .await
    };
    let rss_feed_names: Vec<String> = rss_feed_ids
        .iter()
        .filter_map(|id| enabled_feeds.iter().find(|f| f.id == *id).map(|f| f.name.clone()))
        .collect();

    let count = items.len();
    let focus_count = items
        .iter()
        .filter(|item| crate::watchlist::state_machine::is_focus(&item.priority))
        .count();
    let normal_count = count.saturating_sub(focus_count);
    let summary = arg_str(args, "summary").unwrap_or_else(|| {
        if rss_feed_names.is_empty() {
            format!("已整理 {count} 项事件（重点关注 {focus_count} / 普通追踪 {normal_count}）")
        } else {
            format!(
                "已整理 {count} 项事件（重点关注 {focus_count} / 普通追踪 {normal_count}），已匹配 {} 个 RSS 源",
                rss_feed_names.len()
            )
        }
    });

    let proposal_id = push_proposal(
        proposals,
        request_id,
        "watchlist_create",
        serde_json::to_value(WatchlistCreatePayload {
            summary: summary.clone(),
            name: name.clone(),
            source_file: source_file.clone(),
            items: items.clone(),
            rss_feed_ids: rss_feed_ids.clone(),
            rss_feed_names: rss_feed_names.clone(),
        })
        .unwrap_or_else(|_| json!({})),
    );

    emit_step(
        app,
        request_id,
        session_id,
        steps,
        "watchlist-extract",
        &format!("已生成清单草稿（{count} 项）"),
        "done",
    );

    Ok(json!({
        "proposalId": proposal_id,
        "summary": summary,
        "name": name,
        "sourceFile": source_file,
        "count": count,
        "focusCount": focus_count,
        "normalCount": normal_count,
        "rssFeedIds": rss_feed_ids,
        "rssFeedNames": rss_feed_names,
        "batchesOk": batches_ok,
        "batchesFailed": batches_failed,
        "message": "已生成清单草稿确认卡，请提醒用户点击确认后创建（确认后将自动后台先摸底前两批共 10 项）",
    }))
}

/// 只读工具：按主题从内置活跃目录筛选，或对指定网站主页/订阅链接自动嗅探并实测连通性
async fn tool_discover_rss(
    db: &Arc<Mutex<Connection>>,
    args: &Value,
    verified_rss: &mut HashMap<String, tools::rss_discover::DiscoveredFeed>,
) -> Result<Value, String> {
    let topic = arg_str(args, "topic");
    let urls = arg_str_vec(args, "urls").unwrap_or_default();
    if topic.is_none() && urls.is_empty() {
        return Ok(json!({
            "error": "topic 和 urls 至少需要传一个（例如传入领域关键词 topic，或传入网站主页 urls 数组）"
        }));
    }

    let existing_urls = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        providers::rss::list(&conn)
            .map_err(|e| format!("读取现有 RSS 订阅源失败: {e}"))?
            .into_iter()
            .map(|feed| feed.url)
            .collect::<Vec<_>>()
    };

    let result =
        tools::rss_discover::discover_feeds(topic.as_deref(), &urls, &existing_urls, 8).await;

    for feed in &result.feeds {
        let norm = tools::rss_discover::normalize_feed_url(&feed.url);
        verified_rss.insert(norm, feed.clone());
    }

    let new_verified_count = result
        .feeds
        .iter()
        .filter(|feed| !feed.already_subscribed)
        .count();

    Ok(json!({
        "probedCount": result.probed_count,
        "verifiedCount": result.verified_count,
        "newVerifiedCount": new_verified_count,
        "failedCount": result.failed_count,
        "feeds": result.feeds,
    }))
}

/// 状态变更工具：生成 RSS 订阅确认卡，绝不静默写 rss_feeds 表，且强制校验每条链接的真实可达性
async fn tool_propose_rss_feeds(
    db: &Arc<Mutex<Connection>>,
    args: &Value,
    proposals: &mut Vec<CopilotProposal>,
    request_id: &str,
    verified_rss: &mut HashMap<String, tools::rss_discover::DiscoveredFeed>,
) -> Result<Value, String> {
    let Some(raw_feeds) = args.get("feeds").and_then(|value| value.as_array()) else {
        return Ok(json!({ "error": "feeds 必须是非空数组" }));
    };
    if raw_feeds.is_empty() {
        return Ok(json!({ "error": "feeds 不能为空数组" }));
    }

    let task_id = arg_i64(args, "task_id");
    let (existing_urls, existing_norms, task_name) = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        let existing_urls: Vec<String> = providers::rss::list(&conn)
            .map_err(|e| format!("读取现有 RSS 订阅源失败: {e}"))?
            .into_iter()
            .map(|feed| feed.url)
            .collect();
        let existing_norms: HashSet<String> = existing_urls
            .iter()
            .map(|url| tools::rss_discover::normalize_feed_url(url))
            .collect();
        let task_name = match task_id {
            Some(id) => {
                let name: Option<String> = conn
                    .query_row(
                        "SELECT name FROM tasks WHERE id = ?1",
                        rusqlite::params![id],
                        |row| row.get(0),
                    )
                    .optional()
                    .map_err(|e| e.to_string())?;
                match name {
                    Some(name) => Some(name),
                    None => {
                        return Ok(json!({
                            "error": format!("任务 #{id} 不存在，请核对任务清单中的精确 task_id")
                        }));
                    }
                }
            }
            None => None,
        };
        (existing_urls, existing_norms, task_name)
    };

    let mut accepted: Vec<RssFeedProposalItem> = Vec::new();
    let mut seen_batch: HashSet<String> = HashSet::new();
    let mut unreachable: Vec<Value> = Vec::new();
    let mut already_subscribed: Vec<String> = Vec::new();

    for item in raw_feeds {
        let raw_url = item
            .get("url")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .unwrap_or_default();
        if raw_url.is_empty() {
            unreachable.push(json!({ "url": "", "reason": "链接为空" }));
            continue;
        }
        let raw_name = item
            .get("name")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .unwrap_or_default();
        let raw_tags = arg_str_vec(item, "tags").unwrap_or_default();
        let reason = item
            .get("reason")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .unwrap_or_default()
            .to_string();

        let norm = tools::rss_discover::normalize_feed_url(raw_url);
        let verified = if let Some(cached) = verified_rss.get(&norm).cloned() {
            cached
        } else {
            match tools::rss_discover::discover_from_url(raw_url, &existing_urls).await {
                Ok(found) if !found.is_empty() => {
                    for feed in &found {
                        let key = tools::rss_discover::normalize_feed_url(&feed.url);
                        verified_rss.insert(key, feed.clone());
                    }
                    found
                        .iter()
                        .find(|feed| !feed.already_subscribed)
                        .cloned()
                        .unwrap_or_else(|| found[0].clone())
                }
                Ok(_) => {
                    unreachable.push(json!({
                        "url": raw_url,
                        "reason": "未探测到可用的 RSS/Atom 订阅地址"
                    }));
                    continue;
                }
                Err(err) => {
                    unreachable.push(json!({
                        "url": raw_url,
                        "reason": err
                    }));
                    continue;
                }
            }
        };

        let final_norm = tools::rss_discover::normalize_feed_url(&verified.url);
        if existing_norms.contains(&final_norm) {
            already_subscribed.push(verified.url.clone());
            continue;
        }
        if !seen_batch.insert(final_norm) {
            continue;
        }

        let name = if raw_name.is_empty() {
            verified.name.clone()
        } else {
            raw_name.to_string()
        };
        let tags = if raw_tags.is_empty() {
            verified.tags.clone()
        } else {
            raw_tags
        };

        accepted.push(RssFeedProposalItem {
            name,
            url: verified.url,
            site_url: verified.site_url,
            tags,
            latest_title: verified.latest_title,
            latest_published_at: verified.latest_published_at,
            reason,
        });
    }

    if accepted.is_empty() {
        return Ok(json!({
            "error": "没有可生成确认卡的新订阅源：所有候选链接均无法连通/解析失败，或已在订阅列表中",
            "unreachable": unreachable,
            "alreadySubscribed": already_subscribed,
            "hint": "请改用 discover_rss 或先用 search_intel 搜索该领域站点主页再探测，不要编造未验证链接"
        }));
    }

    let summary = arg_str(args, "summary")
        .unwrap_or_else(|| format!("已实测验证 {} 个可用 RSS 订阅源", accepted.len()));
    let proposal_id = push_proposal(
        proposals,
        request_id,
        "rss_feeds",
        serde_json::to_value(RssFeedsPayload {
            summary: summary.clone(),
            task_id,
            task_name: task_name.clone(),
            feeds: accepted.clone(),
        })
        .unwrap_or_else(|_| json!({})),
    );

    Ok(json!({
        "proposalId": proposal_id,
        "summary": summary,
        "taskId": task_id,
        "taskName": task_name,
        "count": accepted.len(),
        "skippedAlreadySubscribed": already_subscribed,
        "skippedUnreachable": unreachable,
        "feeds": accepted,
        "message": "已生成 RSS 订阅确认卡，请提醒用户点击确认后生效",
    }))
}

/// 工具十：立即执行 / 暂停 / 恢复任务
async fn tool_control_task(
    app: &AppHandle,
    db: &Arc<Mutex<Connection>>,
    cfg: &LlmConfig,
    args: &Value,
) -> Result<Value, String> {
    let Some(task_id) = arg_i64(args, "task_id") else {
        return Ok(json!({ "error": "缺少 task_id 参数" }));
    };
    let action = arg_str(args, "action").unwrap_or_default();
    if !matches!(action.as_str(), "run_now" | "pause" | "resume") {
        return Ok(json!({ "error": "action 只能是 run_now、pause 或 resume" }));
    }

    let found = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        conn.query_row(
            "SELECT name, status, freq_type, freq_time, freq_days FROM tasks WHERE id = ?1",
            rusqlite::params![task_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            },
        )
        .optional()
        .map_err(|e| e.to_string())?
    };
    let Some((name, status, freq_type, freq_time, freq_days_text)) = found else {
        return Ok(json!({ "error": format!("任务 #{task_id} 不存在，请核对任务清单") }));
    };

    match action.as_str() {
        "run_now" => {
            if cfg.api_key.trim().is_empty() {
                return Ok(json!({ "error": "尚未配置模型 Key，无法执行任务，请先在设置页填写" }));
            }
            let db_bg = db.clone();
            let cfg_bg = cfg.clone();
            let app_bg = app.clone();
            // 后台异步执行，避免对话协程被几十秒的抓取阻塞
            tauri::async_runtime::spawn(async move {
                match runner::run_task(&db_bg, &cfg_bg, task_id, Some(&app_bg), "manual").await {
                    Ok(summary) => {
                        logging::info(&format!(
                            "对话触发任务 #{task_id} 执行完成：抓取 {}，入选 {}，过滤 {}",
                            summary.fetched, summary.included, summary.filtered
                        ));
                        // 记录执行时间，并通知前端刷新任务列表与最新简报
                        if let Ok(conn) = db_bg.lock() {
                            let _ = conn.execute(
                                "UPDATE tasks SET last_run_at = datetime('now') WHERE id = ?1",
                                rusqlite::params![task_id],
                            );
                        }
                        let _ = app_bg.emit("tasks://changed", ());
                        // 静默时段不打扰用户
                        use chrono::Timelike;
                        let quiet = db_bg
                            .lock()
                            .ok()
                            .map(|conn| {
                                let scheduler = settings::scheduler_settings(&conn);
                                let hour = chrono::Local::now().hour();
                                settings::is_quiet_hour(&scheduler, hour)
                            })
                            .unwrap_or(false);
                        if quiet {
                            logging::info(&format!(
                                "静默时段，跳过任务 #{task_id} 完成通知（简报 #{}）",
                                summary.brief.id
                            ));
                        } else {
                            crate::scheduler::notify(&app_bg, 1, Some(summary.brief.id));
                        }
                    }
                    Err(e) => logging::warn(&format!("对话触发任务 #{task_id} 执行失败: {e}")),
                }
            });
            Ok(json!({
                "taskId": task_id,
                "action": "run_now",
                "message": format!("已启动任务「{name}」的后台抓取与简报生成，稍后完成后会自动通知并更新简报"),
            }))
        }
        _ => {
            let target = if action == "pause" {
                "paused"
            } else {
                "active"
            };
            if status == target {
                return Ok(json!({
                    "taskId": task_id,
                    "action": action,
                    "message": format!(
                        "任务「{name}」当前已是{}状态，无需重复操作",
                        if target == "paused" { "暂停" } else { "启用" }
                    ),
                }));
            }
            let freq_days: Vec<i64> = freq_days_text
                .as_deref()
                .and_then(|text| serde_json::from_str(text).ok())
                .unwrap_or_default();
            let next_run = if target == "active" && freq_type != "manual" {
                tasks::compute_next(&freq_type, &freq_time, &freq_days)
            } else {
                None
            };
            {
                let conn = db.lock().map_err(|e| e.to_string())?;
                conn.execute(
                    "UPDATE tasks SET status = ?2, next_run_at = ?3, updated_at = datetime('now')
                      WHERE id = ?1",
                    rusqlite::params![task_id, target, next_run],
                )
                .map_err(|e| e.to_string())?;
            }
            // 左侧栏立刻刷新
            let _ = app.emit("tasks://changed", ());
            Ok(json!({
                "taskId": task_id,
                "action": action,
                "message": format!(
                    "已将任务「{name}」{}",
                    if target == "paused" { "暂停" } else { "恢复" }
                ),
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem_db() -> Arc<Mutex<Connection>> {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../schema.sql")).unwrap();
        Arc::new(Mutex::new(conn))
    }

    #[test]
    fn exposes_readonly_and_proposal_tools() {
        let names: Vec<String> = tools_schema()
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["function"]["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            names,
            vec![
                "search_intel",
                "fetch_webpage",
                "deep_dive_with_zhihu",
                "query_watchlist",
                "get_brief_detail",
                "discover_rss",
                "propose_task_change",
                "propose_preference_update",
                "propose_profile_update",
                "propose_watchlist_create",
                "propose_watchlist_triage",
                "propose_rss_feeds",
                "control_task"
            ]
        );
    }

    #[test]
    fn tool_round_cap_is_six() {
        assert_eq!(MAX_TOOL_ROUNDS, 6);
    }

    #[test]
    fn parse_args_tolerates_invalid_json() {
        assert_eq!(parse_args(""), json!({}));
        assert_eq!(
            parse_args("{\"query\":\"固态电池\"}"),
            json!({"query": "固态电池"})
        );
        assert_eq!(parse_args("not-json"), json!({"_raw": "not-json"}));
    }

    #[test]
    fn plan_sources_prefers_available_providers() {
        let available = vec!["arxiv".to_string(), "tavily".to_string()];
        assert_eq!(
            plan_sources(None, &available).unwrap(),
            vec!["tavily".to_string(), "arxiv".to_string()]
        );
        assert_eq!(
            plan_sources(Some("arxiv"), &available).unwrap(),
            vec!["arxiv".to_string()]
        );
        assert!(plan_sources(Some("zhihu_global"), &available).is_err());
        assert!(plan_sources(None, &[]).is_err());
        assert!(plan_sources(Some("rss"), &["rss".to_string()]).is_err());
    }

    #[test]
    fn system_prompt_keeps_iron_rules() {
        let prompt = build_system_prompt(
            Some("今日总览 · 3 条情报"),
            &[],
            "- id=1 | 存储芯片动向 | status=active",
            "计算机专业，关注大模型",
            "zhihu_global（知乎全网）",
            "- 36氪（标签: 科技商业、AI）",
        );
        assert!(prompt.contains("严禁编造事实"));
        assert!(prompt.contains("标准 Markdown 表格"));
        assert!(prompt.contains("严禁在未调用修改工具时声称"));
        assert!(prompt.contains("已为你生成确认卡"));
        assert!(prompt.contains("id=1 | 存储芯片动向"));
        assert!(prompt.contains("计算机专业，关注大模型"));
        assert!(prompt.contains("zhihu_global（知乎全网）"));
        assert!(prompt.contains("今日总览 · 3 条情报"));
        assert!(prompt.contains("今天是"));
        // 新建任务自适应澄清：宽泛描述先追问，修改类请求不得追问
        assert!(prompt.contains("新建任务的自适应澄清"));
        assert!(prompt.contains("1-2 轮"));
        assert!(prompt.contains("按默认创建"));
        assert!(prompt.contains("修改类请求"));
        assert!(prompt.contains("严禁插入任何澄清追问"));
        assert!(prompt.contains("discover_rss"));
        assert!(prompt.contains("propose_rss_feeds"));
        assert!(prompt.contains("propose_watchlist_create"));
        assert!(prompt.contains("新建时刻表清单"));
        assert!(prompt.contains("监控任务探讨中的 RSS 主动发现"));
        assert!(prompt.contains("36氪（标签: 科技商业、AI）"));
    }

    #[test]
    fn warning_label_marks_structured_failures() {
        assert!(
            tool_warning_label("fetch_webpage", &json!({ "error": "抓取失败" }))
                .unwrap()
                .contains("抓取失败")
        );
        assert!(
            tool_warning_label(
                "search_intel",
                &json!({ "count": 0, "message": "没有可用源", "results": [], "errors": [] })
            )
            .is_some()
        );
        assert!(
            tool_warning_label(
                "search_intel",
                &json!({ "count": 0, "results": [], "errors": ["tavily: 超时"] })
            )
            .is_some()
        );
        // 正常结果不应被误标为失败
        assert!(
            tool_warning_label(
                "search_intel",
                &json!({ "count": 3, "results": [{}, {}, {}], "errors": [] })
            )
            .is_none()
        );
        assert!(
            tool_warning_label("query_watchlist", &json!({ "count": 0, "items": [] })).is_none()
        );
    }

    #[tokio::test]
    async fn query_watchlist_places_dated_items_before_undated() {
        let db = mem_db();
        {
            let conn = db.lock().unwrap();
            conn.execute(
                "INSERT INTO watchlists (name, status) VALUES ('截止排序', 'active')",
                [],
            )
            .unwrap();
            let watchlist_id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO watchlist_items (watchlist_id, name, priority, state)
                 VALUES (?1, '无日期', 'P0', 'CONFIRMED')",
                rusqlite::params![watchlist_id],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO watchlist_items (watchlist_id, name, priority, state, exact_deadline)
                 VALUES (?1, '有日期', 'P0', 'CONFIRMED', '2026-12-31')",
                rusqlite::params![watchlist_id],
            )
            .unwrap();
        }

        let result = tool_query_watchlist(&db, &json!({})).await.unwrap();
        let items = result["items"].as_array().unwrap();
        assert_eq!(items[0]["name"], "有日期");
        assert_eq!(items[1]["name"], "无日期");
    }

    #[tokio::test]
    async fn query_watchlist_sorts_by_urgency_and_priority() {
        let db = mem_db();
        {
            let conn = db.lock().unwrap();
            conn.execute(
                "INSERT INTO watchlists (name, status) VALUES ('竞赛清单', 'active')",
                [],
            )
            .unwrap();
            let watchlist_id = conn.last_insert_rowid();
            let insert = |name: &str, priority: &str, state: &str, deadline: &str| {
                conn.execute(
                    "INSERT INTO watchlist_items (watchlist_id, name, priority, state, exact_deadline)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    rusqlite::params![watchlist_id, name, priority, state, deadline],
                )
                .unwrap();
            };
            insert("一般赛事", "P1", "APPROACHING", "2026-12-20");
            insert("最急赛事", "P1", "URGENT", "2026-12-01");
            insert("重点赛事", "P0", "APPROACHING", "2026-12-05");
            insert("低优先级赛事", "P2", "URGENT", "2026-11-30");
        }

        let result = tool_query_watchlist(&db, &json!({})).await.unwrap();
        let items = result["items"].as_array().unwrap();
        assert_eq!(items.len(), 4);
        // 先按紧迫度、再按分级：同为 URGENT 时 P1 在 P2 前
        assert_eq!(items[0]["name"], "最急赛事");
        assert_eq!(items[1]["name"], "低优先级赛事");
        assert_eq!(items[2]["name"], "重点赛事");
        assert_eq!(items[3]["name"], "一般赛事");
        assert_eq!(items[0]["watchlistName"], "竞赛清单");
    }

    #[tokio::test]
    async fn query_watchlist_filters_by_keyword_and_priority() {
        let db = mem_db();
        {
            let conn = db.lock().unwrap();
            conn.execute(
                "INSERT INTO watchlists (name, status) VALUES ('认证清单', 'active')",
                [],
            )
            .unwrap();
            let watchlist_id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO watchlist_items (watchlist_id, name, priority, state)
                 VALUES (?1, '蓝桥杯', 'P0', 'CONFIRMED'), (?1, '数学建模', 'P1', 'DORMANT')",
                rusqlite::params![watchlist_id],
            )
            .unwrap();
        }

        let result = tool_query_watchlist(&db, &json!({ "keyword": "蓝桥", "priority": "P0" }))
            .await
            .unwrap();
        let items = result["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["name"], "蓝桥杯");
    }

    #[tokio::test]
    async fn get_brief_detail_without_brief_returns_hint() {
        let db = mem_db();
        let result = tool_get_brief_detail(&db, &json!({})).await.unwrap();
        assert_eq!(result["message"], "当前还没有可用的简报");
    }

    #[tokio::test]
    async fn fetch_webpage_rejects_non_http_url() {
        let result = tool_fetch_webpage(&json!({ "url": "ftp://example.com/a" }))
            .await
            .unwrap();
        assert!(result["error"].as_str().unwrap().contains("只支持"));
    }

    #[tokio::test]
    async fn deep_dive_returns_structured_error_for_missing_item() {
        let db = mem_db();
        let result = tool_deep_dive(&db, &json!({ "item_id": 999_999 }))
            .await
            .unwrap();
        assert!(result["error"].as_str().unwrap().contains("条目不存在"));
        assert!(result["suggestion"].as_str().is_some());
    }

    #[test]
    fn propose_task_change_update_merges_only_given_fields() {
        let db = mem_db();
        let task_id = {
            let mut conn = db.lock().unwrap();
            let draft = llm::TaskDraft {
                name: "存储芯片动向".to_string(),
                topics: vec!["半导体".to_string()],
                keywords: vec!["存储芯片".to_string(), "DRAM".to_string()],
                blocks: vec!["政府通稿".to_string()],
                goal: String::new(),
                angles: Vec::new(),
                sources: vec!["zhihu_global".to_string()],
                freq: llm::DraftFrequency {
                    freq_type: "daily".to_string(),
                    time: "08:30".to_string(),
                },
                time_window_days: 7,
                max_per_source: 20,
                freq_days: Vec::new(),
                missing: Vec::new(),
                question: String::new(),
            };
            tasks::create(&mut conn, &draft).unwrap().id
        };

        let mut proposals = Vec::new();
        let result = tool_propose_task_change(
            &db,
            &json!({
                "action": "update",
                "task_id": task_id,
                "freq_time": "0：32",
                "reply": "把推送时间改成 0:32"
            }),
            &mut proposals,
            "req-1",
        )
        .unwrap();

        assert!(result.get("error").is_none(), "不应报错：{result}");
        assert_eq!(proposals.len(), 1);
        assert!(proposals[0].id.starts_with("req-1-prop-"));
        assert_eq!(proposals[0].kind, "task_change");
        assert_eq!(proposals[0].status, "pending");
        let payload = &proposals[0].payload;
        assert_eq!(payload["action"], "update");
        assert_eq!(payload["taskId"], task_id);
        // 全角冒号 + 1 位小时自动规范化
        assert_eq!(payload["draft"]["freq"]["time"], "00:32");
        // 未传字段完整保留
        assert_eq!(payload["draft"]["name"], "存储芯片动向");
        assert_eq!(payload["draft"]["keywords"], json!(["存储芯片", "DRAM"]));
        assert_eq!(payload["draft"]["topics"], json!(["半导体"]));
        assert_eq!(payload["draft"]["blocks"], json!(["政府通稿"]));
        assert_eq!(payload["draft"]["sources"], json!(["zhihu_global"]));
        assert_eq!(payload["draft"]["timeWindowDays"], 7);
    }

    #[test]
    fn propose_task_change_create_writes_goal_and_angles() {
        let db = mem_db();
        let mut proposals = Vec::new();
        let result = tool_propose_task_change(
            &db,
            &json!({
                "action": "create",
                "name": "存储芯片动向",
                "topics": ["半导体"],
                "keywords": ["存储芯片", "DRAM", "HBM"],
                "goal": "盯住 HBM 与 DDR5 价格与扩产信号，排除营销通稿",
                "angles": ["产能与扩产", "价格趋势", "技术路线"],
                "reply": "新建存储芯片监控任务"
            }),
            &mut proposals,
            "req-goal",
        )
        .unwrap();

        assert!(result.get("error").is_none(), "不应报错：{result}");
        assert_eq!(proposals.len(), 1);
        let draft = &proposals[0].payload["draft"];
        assert_eq!(
            draft["goal"],
            "盯住 HBM 与 DDR5 价格与扩产信号，排除营销通稿"
        );
        assert_eq!(
            draft["angles"],
            json!(["产能与扩产", "价格趋势", "技术路线"])
        );
    }

    #[test]
    fn propose_task_change_update_only_freq_keeps_goal_and_angles() {
        let db = mem_db();
        let task_id = {
            let mut conn = db.lock().unwrap();
            let draft = llm::TaskDraft {
                name: "存储芯片动向".to_string(),
                topics: vec!["半导体".to_string()],
                keywords: vec!["存储芯片".to_string()],
                blocks: Vec::new(),
                goal: "盯住 HBM 扩产信号与价格趋势".to_string(),
                angles: vec!["产能".to_string(), "价格".to_string()],
                sources: vec!["zhihu_global".to_string()],
                freq: llm::DraftFrequency {
                    freq_type: "daily".to_string(),
                    time: "08:30".to_string(),
                },
                time_window_days: 7,
                max_per_source: 20,
                freq_days: Vec::new(),
                missing: Vec::new(),
                question: String::new(),
            };
            tasks::create(&mut conn, &draft).unwrap().id
        };

        let mut proposals = Vec::new();
        let result = tool_propose_task_change(
            &db,
            &json!({
                "action": "update",
                "task_id": task_id,
                "freq_time": "21:05",
                "reply": "把推送时间改成 21:05"
            }),
            &mut proposals,
            "req-keep-goal",
        )
        .unwrap();

        assert!(result.get("error").is_none(), "不应报错：{result}");
        let draft = &proposals[0].payload["draft"];
        assert_eq!(draft["freq"]["time"], "21:05");
        assert_eq!(
            draft["goal"], "盯住 HBM 扩产信号与价格趋势",
            "只改时间时必须保留原 goal"
        );
        assert_eq!(
            draft["angles"],
            json!(["产能", "价格"]),
            "只改时间时必须保留原 angles"
        );
    }

    #[test]
    fn propose_task_change_update_ignores_empty_angles() {
        let db = mem_db();
        let task_id = {
            let mut conn = db.lock().unwrap();
            let draft = llm::TaskDraft {
                name: "存储芯片动向".to_string(),
                topics: vec!["半导体".to_string()],
                keywords: vec!["存储芯片".to_string()],
                blocks: Vec::new(),
                goal: "盯住 HBM 扩产信号与价格趋势".to_string(),
                angles: vec!["产能".to_string(), "价格".to_string()],
                sources: vec!["zhihu_global".to_string()],
                freq: llm::DraftFrequency {
                    freq_type: "daily".to_string(),
                    time: "08:30".to_string(),
                },
                time_window_days: 7,
                max_per_source: 20,
                freq_days: Vec::new(),
                missing: Vec::new(),
                question: String::new(),
            };
            tasks::create(&mut conn, &draft).unwrap().id
        };

        let mut proposals = Vec::new();
        let result = tool_propose_task_change(
            &db,
            &json!({
                "action": "update",
                "task_id": task_id,
                "angles": [],
                "reply": "小幅调整任务"
            }),
            &mut proposals,
            "req-empty-angles",
        )
        .unwrap();

        assert!(result.get("error").is_none(), "不应报错：{result}");
        let draft = &proposals[0].payload["draft"];
        assert_eq!(
            draft["angles"],
            json!(["产能", "价格"]),
            "update 误传空数组时不得清空原任务关注维度"
        );
    }

    #[test]
    fn propose_task_change_update_rejects_missing_task() {
        let db = mem_db();
        let mut proposals = Vec::new();
        let result = tool_propose_task_change(
            &db,
            &json!({ "action": "update", "task_id": 999_999, "freq_time": "9:00" }),
            &mut proposals,
            "req-2",
        )
        .unwrap();
        assert!(result["error"].as_str().unwrap().contains("不存在"));
        assert!(proposals.is_empty());
    }

    #[test]
    fn propose_watchlist_triage_filters_invalid_and_fills_old_priority() {
        let db = mem_db();
        let (blue, innovation) = {
            let conn = db.lock().unwrap();
            conn.execute(
                "INSERT INTO watchlists (name, status) VALUES ('竞赛清单', 'active')",
                [],
            )
            .unwrap();
            let watchlist_id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO watchlist_items (watchlist_id, name, priority, state)
                 VALUES (?1, '蓝桥杯', 'P1', 'CONFIRMED')",
                rusqlite::params![watchlist_id],
            )
            .unwrap();
            let blue = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO watchlist_items (watchlist_id, name, priority, state)
                 VALUES (?1, '大创', 'P0', 'CONFIRMED')",
                rusqlite::params![watchlist_id],
            )
            .unwrap();
            let innovation = conn.last_insert_rowid();
            (blue, innovation)
        };

        let mut proposals = Vec::new();
        let result = tool_propose_watchlist_triage(
            &db,
            &json!({
                "updates": [
                    { "item_id": blue, "priority": "P9" },
                    { "item_id": 999_999, "priority": "P0" },
                    { "item_id": blue, "priority": "P1" },
                    { "item_id": blue, "priority": "P0", "reason": "重点冲奖" },
                    { "item_id": blue, "priority": "P2" },
                    { "item_id": innovation, "priority": "p2", "reason": "顺延到下一年" }
                ],
                "summary": "调整重点赛事"
            }),
            &mut proposals,
            "req-3",
        )
        .unwrap();

        assert_eq!(result["count"], 2);
        assert_eq!(proposals.len(), 1);
        let updates = proposals[0].payload["updates"].as_array().unwrap();
        assert_eq!(updates.len(), 2);
        assert_eq!(updates[0]["itemId"], blue);
        assert_eq!(updates[0]["itemName"], "蓝桥杯");
        assert_eq!(updates[0]["watchlistName"], "竞赛清单");
        assert_eq!(updates[0]["oldPriority"], "normal");
        assert_eq!(updates[0]["newPriority"], "focus");
        assert_eq!(updates[0]["reason"], "重点冲奖");
        assert_eq!(updates[1]["itemName"], "大创");
        assert_eq!(updates[1]["oldPriority"], "focus");
        assert_eq!(updates[1]["newPriority"], "normal");
    }

    #[test]
    fn propose_watchlist_triage_without_valid_items_returns_error() {
        let db = mem_db();
        let mut proposals = Vec::new();
        let result = tool_propose_watchlist_triage(
            &db,
            &json!({ "updates": [{ "item_id": 1, "priority": "高" }] }),
            &mut proposals,
            "req-4",
        )
        .unwrap();
        assert!(result["error"].as_str().unwrap().contains("没有有效"));
        assert!(proposals.is_empty());
    }

    fn seed_task(db: &Arc<Mutex<Connection>>, blocks: Vec<String>, freq_days: Vec<i64>) -> i64 {
        let mut conn = db.lock().unwrap();
        let draft = llm::TaskDraft {
            name: "存储芯片动向".to_string(),
            topics: vec!["半导体".to_string()],
            keywords: vec!["存储芯片".to_string()],
            blocks,
            goal: String::new(),
            angles: Vec::new(),
            sources: vec!["zhihu_global".to_string()],
            freq: llm::DraftFrequency {
                freq_type: "weekly".to_string(),
                time: "08:30".to_string(),
            },
            time_window_days: 7,
            max_per_source: 20,
            freq_days,
            missing: Vec::new(),
            question: String::new(),
        };
        tasks::create(&mut conn, &draft).unwrap().id
    }

    #[test]
    fn propose_task_change_clears_blocks_and_freq_days_with_explicit_empty_arrays() {
        let db = mem_db();
        let task_id = seed_task(&db, vec!["政府通稿".to_string()], vec![1, 3]);
        let mut proposals = Vec::new();
        let result = tool_propose_task_change(
            &db,
            &json!({
                "action": "update",
                "task_id": task_id,
                "blocks": [],
                "freq_days": [],
                "reply": "清空屏蔽词"
            }),
            &mut proposals,
            "req-5",
        )
        .unwrap();

        assert!(result.get("error").is_none(), "不应报错：{result}");
        let draft = &proposals[0].payload["draft"];
        assert_eq!(draft["blocks"], json!([]), "显式空数组必须清空屏蔽词");
        assert_eq!(draft["freqDays"], json!([]), "显式空数组必须清空星期");
        // 未传字段仍然保留
        assert_eq!(draft["keywords"], json!(["存储芯片"]));
        assert_eq!(draft["sources"], json!(["zhihu_global"]));
    }

    #[test]
    fn propose_task_change_rejects_invalid_freq_time() {
        let db = mem_db();
        let task_id = seed_task(&db, Vec::new(), vec![1]);
        let mut proposals = Vec::new();
        for invalid in ["0点32", "25:00"] {
            let result = tool_propose_task_change(
                &db,
                &json!({ "action": "update", "task_id": task_id, "freq_time": invalid }),
                &mut proposals,
                "req-6",
            )
            .unwrap();
            assert!(
                result["error"].as_str().unwrap().contains("HH:MM"),
                "非法时间 {invalid} 必须返回 HH:MM 提示：{result}"
            );
        }
        assert!(proposals.is_empty(), "非法时间不能生成确认卡");
    }

    #[test]
    fn propose_rss_feeds_uses_verified_cache_and_filters_subscribed() {
        let db = mem_db();
        let task_id = {
            let conn = db.lock().unwrap();
            providers::rss::save(
                &conn,
                None,
                "36氪",
                "https://36kr.com/feed",
                &["科技".to_string()],
                true,
            )
            .unwrap();
            conn.execute("INSERT INTO tasks (name) VALUES ('具身智能动向')", [])
                .unwrap();
            conn.last_insert_rowid()
        };

        let mut cache: HashMap<String, tools::rss_discover::DiscoveredFeed> = HashMap::new();
        let hf_url = "https://huggingface.co/blog/feed.xml";
        cache.insert(
            tools::rss_discover::normalize_feed_url(hf_url),
            tools::rss_discover::DiscoveredFeed {
                name: "Hugging Face Blog".to_string(),
                url: hf_url.to_string(),
                site_url: "https://huggingface.co/blog".to_string(),
                tags: vec!["AI".to_string(), "开源".to_string()],
                item_count: 10,
                latest_title: "Latest HF Post".to_string(),
                latest_published_at: "2026-11-26".to_string(),
                already_subscribed: false,
                origin: "catalog".to_string(),
            },
        );
        let kr_url = "https://36kr.com/feed";
        cache.insert(
            tools::rss_discover::normalize_feed_url(kr_url),
            tools::rss_discover::DiscoveredFeed {
                name: "36氪".to_string(),
                url: kr_url.to_string(),
                site_url: "https://36kr.com".to_string(),
                tags: vec!["科技".to_string()],
                item_count: 15,
                latest_title: "36kr News".to_string(),
                latest_published_at: "2026-11-26".to_string(),
                already_subscribed: true,
                origin: "catalog".to_string(),
            },
        );

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut proposals = Vec::new();
        let res = rt
            .block_on(tool_propose_rss_feeds(
                &db,
                &json!({
                    "summary": "推荐具身智能与 AI 开源博客源",
                    "task_id": task_id,
                    "feeds": [
                        { "name": "36氪", "url": kr_url, "reason": "已订阅应自动过滤" },
                        { "name": "Hugging Face 官方博客", "url": hf_url, "reason": "一线开源模型发布" }
                    ]
                }),
                &mut proposals,
                "req-rss-1",
                &mut cache,
            ))
            .unwrap();

        assert!(res.get("error").is_none(), "不应报错: {res}");
        assert_eq!(proposals.len(), 1);
        assert_eq!(proposals[0].kind, "rss_feeds");
        assert_eq!(proposals[0].payload["taskId"], json!(task_id));
        assert_eq!(proposals[0].payload["taskName"], json!("具身智能动向"));
        let feeds = proposals[0].payload["feeds"].as_array().unwrap();
        assert_eq!(feeds.len(), 1);
        assert_eq!(feeds[0]["url"], json!(hf_url));
        assert_eq!(feeds[0]["latestTitle"], json!("Latest HF Post"));
        assert_eq!(feeds[0]["siteUrl"], json!("https://huggingface.co/blog"));

        // 全部已订阅时不得生成空卡片
        let mut empty_proposals = Vec::new();
        let err_res = rt
            .block_on(tool_propose_rss_feeds(
                &db,
                &json!({
                    "summary": "重复订阅测试",
                    "feeds": [{ "name": "36氪", "url": kr_url }]
                }),
                &mut empty_proposals,
                "req-rss-2",
                &mut cache,
            ))
            .unwrap();
        assert!(err_res.get("error").is_some(), "无新源应返回结构化错误");
        assert!(empty_proposals.is_empty(), "无有效新源绝不能生成空卡片");
    }
}
