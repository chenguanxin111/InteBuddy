// 2.2A Copilot：带只读工具调用循环的自主对话编排。
// 负责组装消息、驱动 OpenAI/DeepSeek 兼容的流式 Function Calling、
// 执行 5 个只读工具、实时推送步骤，并在 4 轮后强制收敛，绝不死循环。

use std::sync::{Arc, Mutex};

use rusqlite::Connection;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter};

use crate::llm::{self, ChatContext, ToolCall};
use crate::runner;
use crate::settings::LlmConfig;
use crate::watchlist::store::{list_all_active_items, list_watchlists, WatchlistItemRow};
use crate::{logging, providers, tools};

/// 单轮对话最多执行 4 轮工具调用；第 5 次调用强制不带 tools，直接基于证据总结
pub const MAX_TOOL_ROUNDS: usize = 4;

const DEFAULT_DIVE_QUESTION: &str =
    "这条内容讲了什么？关键结论、影响与值得继续追踪的线索分别是什么？";

const SOURCE_NOTE: &str = "以下内容引用自知乎直答，回答用户时请明确标注引用自知乎直答";

/// Copilot 一轮对话的结果：正文、步骤与是否被用户停止
#[derive(Debug, Clone, Default)]
pub struct CopilotOutcome {
    pub text: String,
    pub stopped: bool,
    pub steps: Vec<Value>,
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
    context: &[ChatContext],
    active_view_context: Option<&str>,
    image_data_url: Option<&str>,
    cancel: &mut tokio::sync::oneshot::Receiver<()>,
) -> Result<CopilotOutcome, String> {
    let system = build_system_prompt(active_view_context, context);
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
    let mut final_text = String::new();
    let mut round = 0usize;
    let mut tools_disabled = false;
    let mut forced_notified = false;

    loop {
        // 每轮开始前都检查取消：用户点停止立即收手
        if is_cancelled(cancel) {
            return Ok(CopilotOutcome {
                text: final_text,
                stopped: true,
                steps,
            });
        }
        let allow_tools = !tools_disabled && round < MAX_TOOL_ROUNDS;
        if !allow_tools && !tools_disabled && !forced_notified {
            // 连续 4 轮后仍想调工具：第 5 次强制纯文本总结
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
        final_text.push_str(&outcome.text);
        if outcome.stopped {
            return Ok(CopilotOutcome {
                text: final_text,
                stopped: true,
                steps,
            });
        }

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
                    return Ok(CopilotOutcome { text: final_text, stopped: true, steps });
                }
                result = execute_tool(&db, &call.name, &args) => result,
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
                app,
                request_id,
                session_id,
                &mut steps,
                &step_id,
                &label,
                status,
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
    })
}

fn build_system_prompt(active_view_context: Option<&str>, context: &[ChatContext]) -> String {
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
        "你是 InteBuddy 的伴随对话助手，可以自主调用只读工具获取实时信息或读取本地数据。\n\
         今天是 {today}。\n\n\
         可用工具与调用时机：\n\
         1. search_intel：需要最新外部信息时做联网检索；\n\
         2. fetch_webpage：用户给出链接或需要查看某个网页正文时抓取；\n\
         3. deep_dive_with_zhihu：需要深挖某条情报、且已知条目 id 时调用；\n\
         4. query_watchlist：查询本地追踪清单、最近截止或参赛优先级；\n\
         5. get_brief_detail：读取今日/最新或指定简报的详情。\n\
         工具返回 {{\"error\": ...}} 时不要中断，向用户简要说明失败原因，并尝试替代工具或基于已有信息回答。\n\n\
         铁律：\n\
         1. 严禁编造事实；工具和上下文都没有的信息，必须明确说明未提供。\n\
         2. 涉及横向对比、多条数据罗列时，使用标准 Markdown 表格（表头 + |---| 分隔行）。\n\
         3. 你只能调用只读工具，严禁在未调用修改工具时声称“已修改数据库 / 已修改任务 / 已保存 / 已暂停”。\n\n\
         用户当前屏幕正在查看的内容（仅在用户问及“当前/今天/第几条/这个清单”等指代问题时参考）：\n{view}\n\n\
         用户挂载上下文：\n{context_text}"
    )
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
                "description": "联网检索最新情报。不传 provider 时自动选择可用的 Tavily/Exa/知乎/arXiv 源，返回最多 6 条结果。",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "检索关键词，尽量具体（主体 + 时间或事件）" },
                        "provider": {
                            "type": "string",
                            "description": "可选：指定情报源",
                            "enum": ["tavily", "exa", "zhihu_global", "zhihu_site", "arxiv"]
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
                "description": "查询本地 active 追踪清单及条目，按紧迫度与 P0/P1/P2 排序，最多返回 25 条。",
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
                            "description": "可选：按分级过滤",
                            "enum": ["P0", "P1", "P2"]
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
        }
    ])
}

async fn execute_tool(db: &Arc<Mutex<Connection>>, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "search_intel" => tool_search_intel(db, args).await,
        "fetch_webpage" => tool_fetch_webpage(args).await,
        "deep_dive_with_zhihu" => tool_deep_dive(db, args).await,
        "query_watchlist" => tool_query_watchlist(db, args).await,
        "get_brief_detail" => tool_get_brief_detail(db, args).await,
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
    None
}

/// 联网检索：按优先级自动挑选可用源，清空日报域名白名单，返回最多 6 条紧凑结果
async fn tool_search_intel(db: &Arc<Mutex<Connection>>, args: &Value) -> Result<Value, String> {
    let query = arg_str(args, "query").ok_or_else(|| "缺少 query 参数".to_string())?;
    let provider = arg_str(args, "provider");
    let days = arg_i64(args, "time_window_days").filter(|days| *days > 0);

    let (configs, available_ids) = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        let configs = providers::load_configs(&conn);
        let available_ids: Vec<String> =
            providers::available(&conn).into_iter().map(|item| item.id).collect();
        (configs, available_ids)
    };

    let sources = match plan_sources(provider.as_deref(), &available_ids) {
        Ok(sources) => sources,
        Err(message) => return Ok(json!({ "message": message, "results": [] })),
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
            // 知乎全网默认全库检索
            search_db: if source == "zhihu_global" {
                Some("all".to_string())
            } else {
                None
            },
        };
        match providers::search(source, &req, cfg, &[]).await {
            Ok(items) => {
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

/// 选择检索源：指定 provider 时只用一个；否则按 tavily、exa、zhihu_global、zhihu_site、arxiv 取前 2 个
fn plan_sources(provider: Option<&str>, available: &[String]) -> Result<Vec<String>, String> {
    match provider {
        Some(id) => {
            if id == "rss" {
                return Err(
                    "rss 订阅源不支持即时联网检索，请改用 tavily / exa / 知乎 / arXiv".to_string(),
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
            const PREFERRED: [&str; 5] = [
                "tavily",
                "exa",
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
                Err("当前没有可用联网情报源，请在设置页启用并配置 Tavily / Exa / 知乎 / arXiv 任一来源。"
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
            Some(priority) => &item.priority == priority,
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
                    .then_with(|| a.exact_deadline.as_deref().cmp(&b.exact_deadline.as_deref()))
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
                "p0Count": list.p0_count,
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
    match priority {
        "P0" => 0,
        "P1" => 1,
        "P2" => 2,
        _ => 3,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn mem_db() -> Arc<Mutex<Connection>> {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../schema.sql")).unwrap();
        Arc::new(Mutex::new(conn))
    }

    #[test]
    fn exposes_five_readonly_tools() {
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
                "get_brief_detail"
            ]
        );
    }

    #[test]
    fn tool_round_cap_is_four() {
        assert_eq!(MAX_TOOL_ROUNDS, 4);
    }

    #[test]
    fn parse_args_tolerates_invalid_json() {
        assert_eq!(parse_args(""), json!({}));
        assert_eq!(parse_args("{\"query\":\"固态电池\"}"), json!({"query": "固态电池"}));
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
        let prompt = build_system_prompt(Some("今日总览 · 3 条情报"), &[]);
        assert!(prompt.contains("严禁编造事实"));
        assert!(prompt.contains("标准 Markdown 表格"));
        assert!(prompt.contains("严禁在未调用修改工具时声称"));
        assert!(prompt.contains("今日总览 · 3 条情报"));
        assert!(prompt.contains("今天是"));
    }

    #[test]
    fn warning_label_marks_structured_failures() {
        assert!(tool_warning_label("fetch_webpage", &json!({ "error": "抓取失败" }))
            .unwrap()
            .contains("抓取失败"));
        assert!(tool_warning_label(
            "search_intel",
            &json!({ "count": 0, "message": "没有可用源", "results": [], "errors": [] })
        )
        .is_some());
        assert!(tool_warning_label(
            "search_intel",
            &json!({ "count": 0, "results": [], "errors": ["tavily: 超时"] })
        )
        .is_some());
        // 正常结果不应被误标为失败
        assert!(tool_warning_label(
            "search_intel",
            &json!({ "count": 3, "results": [{}, {}, {}], "errors": [] })
        )
        .is_none());
        assert!(tool_warning_label("query_watchlist", &json!({ "count": 0, "items": [] })).is_none());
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
            insert("暂不关注", "P2", "URGENT", "2026-11-30");
        }

        let result = tool_query_watchlist(&db, &json!({})).await.unwrap();
        let items = result["items"].as_array().unwrap();
        assert_eq!(items.len(), 4);
        // 先按紧迫度、再按分级：同为 URGENT 时 P1 在 P2 前
        assert_eq!(items[0]["name"], "最急赛事");
        assert_eq!(items[1]["name"], "暂不关注");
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

    #[tokio::test]
    async fn unknown_tool_returns_structured_error() {
        let db = mem_db();
        let result = execute_tool(&db, "no_such_tool", &json!({})).await.unwrap();
        assert!(result["error"].as_str().unwrap().contains("未知工具"));
    }
}
