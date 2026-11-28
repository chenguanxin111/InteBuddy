// LLM 调用：兼容 OpenAI 协议的 chat/completions
// 默认 DeepSeek，也可在设置里改为其他兼容服务（如 LongCat）。

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};

use crate::providers::ProviderOption;
use crate::settings::LlmConfig;

/// 容错：模型偶尔会把数组字段写成 false / null / 字符串，统一收敛为字符串数组
fn de_vec_string<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|item| match item {
                serde_json::Value::String(s) => Some(s),
                serde_json::Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .collect(),
        serde_json::Value::String(s) => {
            if s.trim().is_empty() {
                Vec::new()
            } else {
                vec![s]
            }
        }
        _ => Vec::new(),
    })
}

fn de_string<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::String(s) => s,
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    })
}

fn de_opt_i64<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::Number(n) => n.as_i64(),
        serde_json::Value::String(s) => s.parse().ok(),
        _ => None,
    })
}

fn de_vec_i64<'de, D>(deserializer: D) -> Result<Vec<i64>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|item| match item {
                serde_json::Value::Number(n) => n.as_i64(),
                serde_json::Value::String(s) => s.trim().parse().ok(),
                _ => None,
            })
            .collect(),
        serde_json::Value::String(s) => s
            .split(',')
            .filter_map(|part| part.trim().parse().ok())
            .collect(),
        _ => Vec::new(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftFrequency {
    #[serde(rename = "type", default, deserialize_with = "de_string")]
    pub freq_type: String,
    #[serde(default, deserialize_with = "de_string")]
    pub time: String,
}

fn de_freq<'de, D>(deserializer: D) -> Result<DraftFrequency, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    if value.is_object() {
        serde_json::from_value(value).map_err(serde::de::Error::custom)
    } else {
        Ok(default_freq())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskDraft {
    #[serde(default, deserialize_with = "de_string")]
    pub name: String,
    #[serde(default, deserialize_with = "de_vec_string")]
    pub topics: Vec<String>,
    #[serde(default, deserialize_with = "de_vec_string")]
    pub keywords: Vec<String>,
    #[serde(default, deserialize_with = "de_vec_string")]
    pub blocks: Vec<String>,
    /// 自然语言监控目标：核心关注信号与排除边界，直接指导检索规划与语义审校
    #[serde(default, deserialize_with = "de_string")]
    pub goal: String,
    /// 2-4 个互补的关注维度/子方向
    #[serde(default, deserialize_with = "de_vec_string")]
    pub angles: Vec<String>,
    #[serde(default, deserialize_with = "de_vec_string")]
    pub sources: Vec<String>,
    #[serde(default = "default_freq", deserialize_with = "de_freq")]
    pub freq: DraftFrequency,
    #[serde(default, deserialize_with = "de_i64")]
    pub time_window_days: i64,
    #[serde(default, deserialize_with = "de_i64")]
    pub max_per_source: i64,
    #[serde(default, deserialize_with = "de_vec_i64")]
    pub freq_days: Vec<i64>,
    #[serde(default, deserialize_with = "de_vec_string")]
    pub missing: Vec<String>,
    #[serde(default, deserialize_with = "de_string")]
    pub question: String,
}

fn default_freq() -> DraftFrequency {
    DraftFrequency {
        freq_type: "daily".to_string(),
        time: "08:30".to_string(),
    }
}

const SYSTEM_PROMPT: &str = r#"你是 InteBuddy 的任务配置解析器。把用户的一句话转换为 JSON，只输出 JSON，不要任何解释或代码块标记。

字段定义：
- name：任务名称，不超过 30 个字
- topics：主题数组，1-3 个，用于简报分组
- keywords：检索词数组，5-8 个，必须包含同义词与常见英文写法
- blocks：屏蔽词数组，用户没提就返回空数组
- goal：自然语言监控目标，一句话说清核心关注信号与排除边界（不超过 300 字），用户没提就返回空字符串
- angles：关注维度数组，2-4 个互补的子方向，用户没提就返回空数组
- sources：数组，取值只能是 zhihu_site、zhihu_global、arxiv、google_news、brightdata、rss、tavily、exa；实时新闻与行业首发优先用 brightdata、google_news 或 tavily，论文科研类用 arxiv，社区观点解读可用 zhihu_global / zhihu_site，订阅源用 rss，英文深度内容用 exa
- freq：{ "type": "manual"|"daily"|"weekly", "time": "HH:MM" }
- freqDays：仅 weekly 使用，1-7 的整数数组（1=周一），为空视为周一
- timeWindowDays：检索时间窗天数；每日（daily）任务默认建议 3，每周或手动任务默认 7
- maxPerSource：每个信源最多抓取条数，默认 20
- missing：缺少但必要的信息名称数组
- question：需要向用户追问的一句话，没有则为空字符串

规则：
1. 专有名词不确定时（如"学校认证赛事"里的学校名），不要编造，放入 missing，并在 question 中追问。
2. 用户未指定频率时，type 用 daily，time 用 08:30。
3. 只做信息抽取，不要添加用户没提到的屏蔽词或主题。
4. 所有字段都必须出现。"#;

const REFINE_PROMPT: &str = r#"你是 InteBuddy 的任务配置修改器。用户会给你当前任务配置（JSON）和一句修改要求。输出修改后的完整 JSON，字段结构与输入一致。

规则：
1. 只修改用户明确提到的字段，其余字段保持原值。
2. 不要删除已有的检索词、屏蔽词、goal 或 angles，除非用户明确要求删除。
3. 检索词保持在 5-8 个，可补充同义词。
4. 只输出 JSON，不要解释或代码块标记。"#;

const CHAT_PROMPT: &str = r#"你是 InteBuddy 的对话助手，同时负责监控任务的配置。输入包含已生效任务列表、用户附上的上下文（任务 / 情报条目 / 选中原句）、以及用户最新消息。

先判断意图，再输出 JSON：
A. 用户在新建或修改监控任务（关注什么、频率、屏蔽词、信源）→ mode=plan
B. 用户在询问、分析、总结上下文内容，或普通提问 → mode=answer

输出结构（二选一）：
{"mode":"plan","plan":{"action":"create|update","taskId":number|null,"draft":{...},"reply":"一句给用户看的说明"},"answer":""}
{"mode":"answer","plan":null,"answer":"回答正文"}

规则：
1. answer 模式必须基于提供的上下文回答，不得编造上下文里没有的事实；涉及具体条目时在正文中写明来源标题。
   若上下文为空数组，说明本轮没有额外挂载条目：直接基于用户消息作答或追问必要信息，不要回答"没有收到上下文/上下文为空"。
2. 回答控制在 300 字以内，先结论后依据。需要横向对比或罗列多条数据时，使用标准 Markdown 表格（表头 + |---| 分隔行）。
3. plan 模式的 draft 字段：name、topics、keywords（5-8 个，含同义词与英文写法）、blocks、goal（自然语言监控目标，说清核心关注信号与排除边界，可留空）、angles（2-4 个互补关注维度，可留空）、sources（zhihu_site/zhihu_global/arxiv/google_news/brightdata/rss/tavily/exa）、freq{type,time}、freqDays（weekly 的星期数组，1-7）、timeWindowDays（默认 7）、maxPerSource（默认 20）、missing、question。
4. update 时 draft 必须是修改后的完整配置，只改用户明确提到的字段；taskId 必须来自任务列表。未改动的 goal 与 angles 必须原样保留。
5. 已生效的任务同样可以修改：用户要求改时间/频率/关键词/屏蔽词/信源时必须输出 action=update 的 plan，不要回答“无法修改/没有权限”。
6. 结合“最近对话记录”和“当前阅读视角”理解省略表达：用户只说“把时间改成 0:15”“这次改成 0:30”时，根据上一轮提到的任务名、正在查看的任务 ID 和已生效任务列表定位 taskId，action 用 update。
7. 只有在完全无法确定要改哪个任务（任务列表为空或存在多个同样可能的任务）时，才用 answer 追问任务名称；不要因为用户没重复任务名就放弃修改。
8. 拿不准时：话里出现"关注 / 提醒 / 频率 / 屏蔽 / 每天 / 每周"等任务意图用 plan，否则用 answer。
9. 只输出 JSON，不要解释或代码块标记。"#;

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskBrief {
    pub id: i64,
    pub name: String,
    pub freq: String,
    pub keywords: Vec<String>,
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanResult {
    #[serde(default, deserialize_with = "de_string")]
    pub action: String,
    #[serde(default, deserialize_with = "de_opt_i64")]
    pub task_id: Option<i64>,
    #[serde(default)]
    pub draft: Option<TaskDraft>,
    #[serde(default, deserialize_with = "de_string")]
    pub reply: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatContext {
    #[serde(default, deserialize_with = "de_string")]
    pub kind: String,
    #[serde(default, deserialize_with = "de_string")]
    pub title: String,
    #[serde(default, deserialize_with = "de_string")]
    pub content: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatResult {
    pub mode: String,
    pub plan: Option<PlanResult>,
    pub answer: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawChat {
    #[serde(default, deserialize_with = "de_string")]
    mode: String,
    #[serde(default)]
    plan: Option<PlanResult>,
    #[serde(default, deserialize_with = "de_string")]
    answer: String,
}

/// 统一对话入口：模型自己判断是配置任务，还是就上下文回答问题。
pub async fn chat_turn(
    cfg: &LlmConfig,
    text: &str,
    tasks: &[TaskBrief],
    context: &[ChatContext],
    providers: &[ProviderOption],
    history: &[(String, String)],
) -> Result<ChatResult, String> {
    let tasks_json =
        serde_json::to_string(tasks).map_err(|e| format!("序列化任务列表失败: {e}"))?;
    let context_json =
        serde_json::to_string(context).map_err(|e| format!("序列化上下文失败: {e}"))?;
    let provider_text = providers_json(providers);
    let history_text = if history.is_empty() {
        "（无）".to_string()
    } else {
        history
            .iter()
            .map(|(role, content)| {
                let who = if role == "assistant" {
                    "助手"
                } else {
                    "用户"
                };
                format!("{who}：{}", truncate(content, 600))
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let user = format!(
        "当前可用情报源（sources 只能从这里选，不要选已停用或未配置密钥的源）：{provider_text}\n\
         最近对话记录（从旧到新）：\n{history_text}\n\
         已生效任务：{tasks_json}\n用户附上的上下文：{context_json}\n用户最新消息：{text}"
    );

    let content = post_chat(cfg, CHAT_PROMPT, &user, true).await?;
    let raw: RawChat = serde_json::from_str(strip_fences(&content))
        .map_err(|e| format!("解析对话结果失败: {e}"))?;

    if raw.mode.trim().to_lowercase() == "plan" {
        let mut plan = raw
            .plan
            .ok_or_else(|| "没有从这句话里提取到任务配置，请换个说法再试".to_string())?;
        let draft = plan
            .draft
            .as_mut()
            .ok_or_else(|| "没有从这句话里提取到任务配置，请换个说法再试".to_string())?;
        normalize(draft, providers);

        if plan.action != "update" {
            plan.action = "create".to_string();
            plan.task_id = None;
        }

        return Ok(ChatResult {
            mode: "plan".to_string(),
            plan: Some(plan),
            answer: String::new(),
        });
    }

    let answer = raw.answer.trim().to_string();
    if answer.is_empty() {
        return Err("模型没有给出有效回答，请换个问法再试".to_string());
    }

    Ok(ChatResult {
        mode: "answer".to_string(),
        plan: None,
        answer,
    })
}

fn endpoint(cfg: &LlmConfig) -> String {
    format!("{}/chat/completions", cfg.base_url.trim_end_matches('/'))
}

async fn post_chat(
    cfg: &LlmConfig,
    system: &str,
    user: &str,
    json_mode: bool,
) -> Result<String, String> {
    if cfg.api_key.trim().is_empty() {
        return Err("未配置 API Key，请在设置中填写模型服务的密钥".to_string());
    }

    let mut body = serde_json::json!({
        "model": cfg.model,
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": user }
        ],
        "temperature": 0.2
    });
    if json_mode {
        body["response_format"] = serde_json::json!({ "type": "json_object" });
    }

    post_body(cfg, body).await
}

/// 发送已组装好的请求体并返回模型文本输出（post_chat / vision_completion 共用）
/// 默认 120 秒超时，对瞬时网络错误、超时与 429/5xx 自动重试 1 次（间隔 1.5s）。
async fn post_body(cfg: &LlmConfig, body: serde_json::Value) -> Result<String, String> {
    post_body_with(cfg, body, 120, 1).await
}

/// 单次供应商调用的失败类型：
/// Switchable 表示网络 / 超时 / 限流 / 5xx 等可切换供应商的错误；
/// Fatal 表示 4xx 业务错误（密钥错误、参数错误等），换供应商也不会好。
#[derive(Debug)]
enum CallFailure {
    Switchable(String),
    Fatal(String),
}

/// 按优先级展开供应商链：主配置 + fallbacks
fn provider_chain(cfg: &LlmConfig) -> Vec<&LlmConfig> {
    std::iter::once(cfg).chain(cfg.fallbacks.iter()).collect()
}

fn provider_label(cfg: &LlmConfig) -> String {
    if cfg.model.trim().is_empty() {
        cfg.base_url.clone()
    } else {
        cfg.model.clone()
    }
}

fn no_key_error() -> String {
    "未配置 API Key，请在设置中填写模型服务的密钥".to_string()
}

/// 汇总多供应商失败信息，保留每个供应商的具体原因
fn all_providers_failed(failures: &[String]) -> String {
    format!("所有模型供应商均不可用：{}", failures.join("；"))
}

/// 单供应商请求实现：请求体中的 model 以该供应商配置为准。
async fn post_body_single(
    cfg: &LlmConfig,
    body: &serde_json::Value,
    timeout_secs: u64,
    max_retries: u32,
) -> Result<String, CallFailure> {
    if cfg.api_key.trim().is_empty() {
        return Err(CallFailure::Switchable("未配置 API Key".to_string()));
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(timeout_secs.max(1)))
        .build()
        .map_err(|e| CallFailure::Switchable(format!("创建请求客户端失败: {e}")))?;

    let mut payload_body = body.clone();
    if let Some(object) = payload_body.as_object_mut() {
        object.insert("model".to_string(), serde_json::json!(cfg.model));
    }

    let attempts = max_retries.saturating_add(1);
    let mut last_err = String::new();
    for attempt in 0..attempts {
        let res = client
            .post(endpoint(cfg))
            .bearer_auth(&cfg.api_key)
            .json(&payload_body)
            .send()
            .await;

        match res {
            Ok(response) => {
                let status = response.status();
                let payload = match response.text().await {
                    Ok(text) => text,
                    Err(e) => {
                        last_err = format_reqwest_error("读取响应", &e);
                        if attempt + 1 < attempts {
                            retry_wait(&last_err).await;
                            continue;
                        }
                        return Err(CallFailure::Switchable(last_err));
                    }
                };

                if status.is_success() {
                    let json: serde_json::Value = match serde_json::from_str(&payload) {
                        Ok(json) => json,
                        Err(e) => {
                            return Err(CallFailure::Switchable(format!("响应不是合法 JSON: {e}")));
                        }
                    };
                    return json["choices"][0]["message"]["content"]
                        .as_str()
                        .map(|s| s.to_string())
                        .ok_or_else(|| CallFailure::Switchable("响应中缺少模型输出".to_string()));
                }

                last_err = format!("模型服务返回 {}：{}", status, truncate(&payload, 240));
                // 仅 429 与 5xx 视为瞬时错误可重试/可切换，其余 4xx 业务错误直接失败
                let retriable = status.as_u16() == 429 || status.is_server_error();
                if retriable && attempt + 1 < attempts {
                    retry_wait(&last_err).await;
                    continue;
                }
                return Err(if retriable {
                    CallFailure::Switchable(last_err)
                } else {
                    CallFailure::Fatal(last_err)
                });
            }
            Err(e) => {
                last_err = format_reqwest_error("请求模型服务", &e);
                if attempt + 1 < attempts {
                    retry_wait(&last_err).await;
                    continue;
                }
                return Err(CallFailure::Switchable(last_err));
            }
        }
    }
    Err(CallFailure::Switchable(last_err))
}

/// 按优先级链发送请求：主供应商失败（网络/超时/限流/5xx）时自动切换下一个。
async fn post_body_with(
    cfg: &LlmConfig,
    body: serde_json::Value,
    timeout_secs: u64,
    max_retries: u32,
) -> Result<String, String> {
    let chain = provider_chain(cfg);
    if chain.iter().all(|p| p.api_key.trim().is_empty()) {
        return Err(no_key_error());
    }
    let mut failures: Vec<String> = Vec::new();
    for provider in chain {
        match post_body_single(provider, &body, timeout_secs, max_retries).await {
            Ok(text) => {
                if !failures.is_empty() {
                    crate::logging::info(&format!(
                        "已切换到备用模型供应商 {} 并成功返回",
                        provider_label(provider)
                    ));
                }
                return Ok(text);
            }
            Err(CallFailure::Fatal(msg)) => {
                if failures.is_empty() {
                    return Err(msg);
                }
                return Err(format!(
                    "{msg}（此前已跳过 {} 个不可用供应商）",
                    failures.len()
                ));
            }
            Err(CallFailure::Switchable(msg)) => {
                crate::logging::warn(&format!(
                    "模型供应商 {} 调用失败，尝试下一顺位：{msg}",
                    provider_label(provider)
                ));
                failures.push(format!("{}：{msg}", provider_label(provider)));
            }
        }
    }
    Err(all_providers_failed(&failures))
}

/// 把 reqwest 错误格式化为可诊断的中文信息：明确区分超时、连接失败与底层 source。
fn format_reqwest_error(context: &str, error: &reqwest::Error) -> String {
    let mut kinds: Vec<&str> = Vec::new();
    if error.is_timeout() {
        kinds.push("请求超时");
    }
    if error.is_connect() {
        kinds.push("连接失败");
    }
    if error.is_request() {
        kinds.push("请求发送失败");
    }
    if error.is_body() || error.is_decode() {
        kinds.push("响应读取/解码失败");
    }
    let kind = if kinds.is_empty() {
        "网络错误".to_string()
    } else {
        kinds.join(" / ")
    };

    let mut sources: Vec<String> = Vec::new();
    let mut cursor: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(error);
    let mut depth = 0;
    while let Some(source) = cursor.filter(|_| depth < 5) {
        let text = source.to_string();
        if !text.is_empty() && !sources.iter().any(|existing| existing == &text) {
            sources.push(text);
        }
        cursor = std::error::Error::source(source);
        depth += 1;
    }

    if sources.is_empty() {
        format!("{context}失败（{kind}）：{error}")
    } else {
        format!(
            "{context}失败（{kind}）：{error}；底层原因：{}",
            sources.join(" <- ")
        )
    }
}

/// 瞬时失败后的固定退避：间隔 1.5 秒重试一次
async fn retry_wait(reason: &str) {
    crate::logging::warn(&format!("模型请求失败，1.5s 后自动重试一次：{reason}"));
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
}

/// 工具调用的流式增量分片（index 相同的分片属于同一个调用）
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCallDelta {
    pub index: usize,
    pub id: Option<String>,
    pub name: Option<String>,
    pub arguments: String,
}

/// SSE 解析结果
#[derive(Debug, Clone, PartialEq)]
pub enum SseEvent {
    Delta(String),
    ToolCallDelta(ToolCallDelta),
    Done,
    Idle,
}

/// 一次完整的工具调用（由多个 ToolCallDelta 按 index 拼接而成）
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// 带工具调用的流式输出结果
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamToolOutcome {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    pub stopped: bool,
}

/// 模型服务不支持 tools 参数的可区分错误标记
pub const TOOLS_UNSUPPORTED_MARKER: &str = "[TOOLS_UNSUPPORTED]";

/// 判断错误信息是否表示“当前模型不支持 tools 参数”
pub fn is_tools_unsupported_error(message: &str) -> bool {
    message.contains(TOOLS_UNSUPPORTED_MARKER)
}

/// 增量字节缓冲：先按换行切出完整行再解码，中文多字节被 TCP 分片截断也不会乱码
#[derive(Debug, Default)]
pub struct SseBuffer {
    buf: Vec<u8>,
}

impl SseBuffer {
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.buf.extend_from_slice(chunk);
        let mut events = Vec::new();
        let mut consumed = 0usize;
        let mut cursor = 0usize;
        while cursor < self.buf.len() {
            if self.buf[cursor] == b'\n' {
                let line = String::from_utf8_lossy(&self.buf[consumed..cursor]).to_string();
                events.extend(parse_sse_events(&line));
                consumed = cursor + 1;
            }
            cursor += 1;
        }
        if consumed > 0 {
            self.buf.drain(..consumed);
        }
        events
    }

    /// 流结束时冲刷缓冲区：把最后一行没带换行符的残留字节也解析出来，避免丢尾字
    pub fn finish(&mut self) -> Vec<SseEvent> {
        if self.buf.is_empty() {
            return Vec::new();
        }
        let line = String::from_utf8_lossy(&self.buf).to_string();
        self.buf.clear();
        parse_sse_events(&line)
    }
}

/// 解析单行 SSE 为潜在一组事件：同一帧里可能同时包含正文增量与多个工具调用增量
pub fn parse_sse_events(line: &str) -> Vec<SseEvent> {
    let line = line.trim_end_matches('\r');
    let Some(payload) = line.strip_prefix("data:") else {
        return Vec::new();
    };
    let payload = payload.trim();
    if payload.is_empty() {
        return Vec::new();
    }
    if payload == "[DONE]" {
        return vec![SseEvent::Done];
    }
    let Ok(json) = serde_json::from_str::<serde_json::Value>(payload) else {
        return Vec::new();
    };

    let delta = &json["choices"][0]["delta"];
    let mut events = Vec::new();
    if let Some(text) = delta["content"].as_str() {
        if !text.is_empty() {
            events.push(SseEvent::Delta(text.to_string()));
        }
    }
    if let Some(calls) = delta["tool_calls"].as_array() {
        for call in calls {
            let index = call["index"].as_u64().unwrap_or(0) as usize;
            let id = call["id"]
                .as_str()
                .map(str::to_string)
                .filter(|value| !value.is_empty());
            let name = call["function"]["name"]
                .as_str()
                .map(str::to_string)
                .filter(|value| !value.is_empty());
            let arguments = call["function"]["arguments"]
                .as_str()
                .unwrap_or("")
                .to_string();
            if id.is_none() && name.is_none() && arguments.is_empty() {
                continue;
            }
            events.push(SseEvent::ToolCallDelta(ToolCallDelta {
                index,
                id,
                name,
                arguments,
            }));
        }
    }
    events
}

/// 解析单行 SSE：取该行最先出现的事件，供旧调用方与单测使用
pub fn parse_sse_line(line: &str) -> SseEvent {
    parse_sse_events(line)
        .into_iter()
        .next()
        .unwrap_or(SseEvent::Idle)
}

/// 流式输出结果
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamOutcome {
    pub text: String,
    pub stopped: bool,
}

/// OpenAI 兼容的 SSE 流式对话。on_delta 每收到一段增量立即回调；
/// 收到取消信号时中断读取，返回已生成的部分内容（stopped = true，不算错误）。
pub async fn stream_chat<F>(
    cfg: &LlmConfig,
    system: &str,
    history: &[(String, String)],
    user: &str,
    image_data_url: Option<&str>,
    mut on_delta: F,
    mut cancel: tokio::sync::oneshot::Receiver<()>,
) -> Result<StreamOutcome, String>
where
    F: FnMut(&str) + Send,
{
    if cfg.api_key.trim().is_empty() {
        return Err("未配置 API Key，请在设置中填写模型服务的密钥".to_string());
    }

    let mut messages = vec![serde_json::json!({ "role": "system", "content": system })];
    for (role, content) in history {
        messages.push(serde_json::json!({ "role": role, "content": content }));
    }
    // 有图片时按 OpenAI 兼容的多模态格式：user content 为 text + image_url 数组
    let user_content = match image_data_url.map(str::trim).filter(|url| !url.is_empty()) {
        Some(url) => serde_json::json!([
            { "type": "text", "text": user },
            { "type": "image_url", "image_url": { "url": url } }
        ]),
        None => serde_json::json!(user),
    };
    messages.push(serde_json::json!({ "role": "user", "content": user_content }));

    let body = serde_json::json!({
        "model": cfg.model,
        "messages": messages,
        "temperature": 0.7,
        "stream": true
    });

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|e| format!("创建请求客户端失败: {e}"))?;

    // 建立连接 / 等待首字节期间也要能被停止：否则模型思考时点停止会毫无反应
    crate::logging::info(&format!(
        "LLM 流式请求 model={} system={}字 历史={}条 用户={}字",
        cfg.model,
        system.chars().count(),
        history.len(),
        user.chars().count()
    ));
    let mut res = tokio::select! {
        _ = &mut cancel => {
            return Ok(StreamOutcome { text: String::new(), stopped: true });
        }
        sent = client
            .post(endpoint(cfg))
            .bearer_auth(&cfg.api_key)
            .json(&body)
            .send() => sent.map_err(|e| format!("请求模型服务失败: {e}"))?,
    };

    let status = res.status();
    if !status.is_success() {
        let payload = res.text().await.unwrap_or_default();
        crate::logging::warn(&format!(
            "LLM 流式响应非 200：{} {}",
            status,
            truncate(&payload, 240)
        ));
        return Err(format!(
            "模型服务返回 {}：{}",
            status,
            truncate(&payload, 240)
        ));
    }

    let mut buffer = SseBuffer::default();
    let mut text = String::new();
    let mut stopped = false;

    loop {
        tokio::select! {
            _ = &mut cancel => {
                stopped = true;
                break;
            }
            chunk = res.chunk() => {
                match chunk {
                    Ok(Some(bytes)) => {
                        for event in buffer.feed(&bytes) {
                            match event {
                                SseEvent::Delta(delta) => {
                                    text.push_str(&delta);
                                    on_delta(&delta);
                                }
                                SseEvent::Done => {
                                    return Ok(StreamOutcome { text, stopped: false });
                                }
                                SseEvent::ToolCallDelta(_) => {}
                                SseEvent::Idle => {}
                            }
                        }
                    }
                    Ok(None) => {
                        // 流已结束：把不带换行符的残留行也吐出去
                        for event in buffer.finish() {
                            match event {
                                SseEvent::Delta(delta) => {
                                    text.push_str(&delta);
                                    on_delta(&delta);
                                }
                                SseEvent::Done => {
                                    return Ok(StreamOutcome { text, stopped: false });
                                }
                                SseEvent::ToolCallDelta(_) => {}
                                SseEvent::Idle => {}
                            }
                        }
                        break;
                    }
                    Err(e) => return Err(format!("读取流式响应失败: {e}")),
                }
            }
        }
    }

    Ok(StreamOutcome { text, stopped })
}

/// OpenAI/DeepSeek 兼容的流式 Function Calling。
/// tools 为 Some 且非空时在请求体附加 tools 与 tool_choice=auto，仍保持 stream=true；
/// 正文增量实时回调 on_delta，tool_calls 分片按 index 聚合成完整调用。
/// cancel 信号在等待响应头与读取流两个阶段都生效。
/// 主供应商在开始吐字前失败时可自动切换到下一顺位；已吐字后不再切换，避免正文重复。
pub async fn stream_chat_with_tools<F>(
    cfg: &LlmConfig,
    messages: &[serde_json::Value],
    tools: Option<&serde_json::Value>,
    mut on_delta: F,
    cancel: &mut tokio::sync::oneshot::Receiver<()>,
) -> Result<StreamToolOutcome, String>
where
    F: FnMut(&str) + Send,
{
    let chain = provider_chain(cfg);
    if chain.iter().all(|p| p.api_key.trim().is_empty()) {
        return Err(no_key_error());
    }
    let mut failures: Vec<String> = Vec::new();
    for provider in chain {
        let mut emitted = false;
        match stream_tools_single(
            provider,
            messages,
            tools,
            &mut on_delta,
            cancel,
            &mut emitted,
        )
        .await
        {
            Ok(outcome) => {
                if !failures.is_empty() {
                    crate::logging::info(&format!(
                        "已切换到备用模型供应商 {} 并成功返回",
                        provider_label(provider)
                    ));
                }
                return Ok(outcome);
            }
            Err(CallFailure::Fatal(msg)) => {
                if failures.is_empty() {
                    return Err(msg);
                }
                return Err(format!(
                    "{msg}（此前已跳过 {} 个不可用供应商）",
                    failures.len()
                ));
            }
            Err(CallFailure::Switchable(msg)) => {
                if emitted {
                    // 已经向界面输出过正文，重试会造成重复内容，直接失败
                    return Err(msg);
                }
                crate::logging::warn(&format!(
                    "模型供应商 {} 流式对话失败，尝试下一顺位：{msg}",
                    provider_label(provider)
                ));
                failures.push(format!("{}：{msg}", provider_label(provider)));
            }
        }
    }
    Err(all_providers_failed(&failures))
}

/// 单供应商的流式工具调用实现（不做供应商切换）
async fn stream_tools_single<F>(
    cfg: &LlmConfig,
    messages: &[serde_json::Value],
    tools: Option<&serde_json::Value>,
    on_delta: &mut F,
    cancel: &mut tokio::sync::oneshot::Receiver<()>,
    emitted: &mut bool,
) -> Result<StreamToolOutcome, CallFailure>
where
    F: FnMut(&str) + Send,
{
    if cfg.api_key.trim().is_empty() {
        return Err(CallFailure::Switchable("未配置 API Key".to_string()));
    }

    let with_tools = tools
        .and_then(|value| value.as_array())
        .map(|items| !items.is_empty())
        .unwrap_or(false);
    let mut body = serde_json::json!({
        "model": cfg.model,
        "messages": messages,
        "temperature": 0.7,
        "stream": true
    });
    if with_tools {
        if let Some(tools) = tools {
            body["tools"] = tools.clone();
        }
        body["tool_choice"] = serde_json::json!("auto");
    }

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|e| CallFailure::Switchable(format!("创建请求客户端失败: {e}")))?;

    crate::logging::info(&format!(
        "LLM 工具流式请求 model={} messages={}条 tools={}",
        cfg.model,
        messages.len(),
        with_tools
    ));

    let mut res = tokio::select! {
        _ = &mut *cancel => {
            return Ok(StreamToolOutcome {
                text: String::new(),
                tool_calls: Vec::new(),
                stopped: true,
            });
        }
        sent = client
            .post(endpoint(cfg))
            .bearer_auth(&cfg.api_key)
            .json(&body)
            .send() => match sent {
                Ok(res) => res,
                Err(e) => {
                    return Err(CallFailure::Switchable(format_reqwest_error(
                        "请求模型服务",
                        &e,
                    )))
                }
            },
    };

    let status = res.status();
    if !status.is_success() {
        let payload = res.text().await.unwrap_or_default();
        let preview = truncate(&payload, 240);
        if with_tools && looks_like_tools_unsupported(status.as_u16(), &payload) {
            crate::logging::warn(&format!(
                "模型服务不支持 tools 参数：{} {}",
                status, preview
            ));
            return Err(CallFailure::Fatal(format!(
                "{TOOLS_UNSUPPORTED_MARKER}模型服务不支持 tools 参数（HTTP {status}）：{preview}"
            )));
        }
        crate::logging::warn(&format!("LLM 工具流式响应非 200：{} {}", status, preview));
        let retriable = status.as_u16() == 429 || status.is_server_error();
        return Err(if retriable {
            CallFailure::Switchable(format!("模型服务返回 {status}：{preview}"))
        } else {
            CallFailure::Fatal(format!("模型服务返回 {status}：{preview}"))
        });
    }

    let mut buffer = SseBuffer::default();
    let mut text = String::new();
    let mut tool_map: BTreeMap<usize, ToolCall> = BTreeMap::new();
    let mut stopped = false;

    loop {
        tokio::select! {
            _ = &mut *cancel => {
                stopped = true;
                break;
            }
            chunk = res.chunk() => {
                match chunk {
                    Ok(Some(bytes)) => {
                        let events = buffer.feed(&bytes);
                        let done = absorb_sse(events, &mut text, &mut tool_map, on_delta);
                        if !text.is_empty() {
                            *emitted = true;
                        }
                        if done {
                            return Ok(collect_tool_outcome(text, tool_map, false));
                        }
                    }
                    Ok(None) => {
                        // 流结束：冲刷最后一行不带换行的残留
                        let events = buffer.finish();
                        let done = absorb_sse(events, &mut text, &mut tool_map, on_delta);
                        if !text.is_empty() {
                            *emitted = true;
                        }
                        if done {
                            return Ok(collect_tool_outcome(text, tool_map, false));
                        }
                        break;
                    }
                    Err(e) => {
                        let msg = format!("读取流式响应失败: {e}");
                        return Err(if *emitted {
                            CallFailure::Fatal(msg)
                        } else {
                            CallFailure::Switchable(msg)
                        });
                    }
                }
            }
        }
    }

    Ok(collect_tool_outcome(text, tool_map, stopped))
}

/// 吸收一批 SSE 事件：正文回调，工具分片并入 map。返回是否遇到 [DONE]
fn absorb_sse<F>(
    events: Vec<SseEvent>,
    text: &mut String,
    tool_map: &mut BTreeMap<usize, ToolCall>,
    on_delta: &mut F,
) -> bool
where
    F: FnMut(&str),
{
    for event in events {
        match event {
            SseEvent::Delta(delta) => {
                text.push_str(&delta);
                on_delta(&delta);
            }
            SseEvent::ToolCallDelta(delta) => merge_tool_delta(tool_map, delta),
            SseEvent::Done => return true,
            SseEvent::Idle => {}
        }
    }
    false
}

fn merge_tool_delta(map: &mut BTreeMap<usize, ToolCall>, delta: ToolCallDelta) {
    let entry = map.entry(delta.index).or_default();
    if let Some(id) = delta.id {
        if entry.id.is_empty() {
            entry.id = id;
        } else if entry.id != id {
            // 只在片断与已拼接结果不同时追加：既防代理重复推完整 id，也绝不误吞碎片
            entry.id.push_str(&id);
        }
    }
    if let Some(name) = delta.name {
        if entry.name.is_empty() {
            entry.name = name;
        } else if entry.name != name {
            entry.name.push_str(&name);
        }
    }
    entry.arguments.push_str(&delta.arguments);
}

fn collect_tool_outcome(
    text: String,
    map: BTreeMap<usize, ToolCall>,
    stopped: bool,
) -> StreamToolOutcome {
    StreamToolOutcome {
        text,
        tool_calls: map.into_values().collect(),
        stopped,
    }
}

/// HTTP 400/422 且响应体提示 tool/function 不支持时，判定为模型不兼容 tools
fn looks_like_tools_unsupported(status: u16, payload: &str) -> bool {
    if status != 400 && status != 422 {
        return false;
    }
    let lower = payload.to_ascii_lowercase();
    lower.contains("tool") || lower.contains("function")
}

/// 多模态调用：同一条用户消息里同时放文字与图片（OpenAI 兼容 image_url 格式）。
/// 供图片清单提取使用，调用方需先确认模型 supportsVision。
pub async fn vision_completion(
    cfg: &LlmConfig,
    system: &str,
    user_text: &str,
    image_data_url: &str,
) -> Result<String, String> {
    let body = serde_json::json!({
        "model": cfg.model,
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": [
                { "type": "text", "text": user_text },
                { "type": "image_url", "image_url": { "url": image_data_url } }
            ]}
        ],
        "temperature": 0.2,
        "response_format": { "type": "json_object" }
    });
    post_body(cfg, body).await
}

async fn chat(cfg: &LlmConfig, system: &str, user: &str) -> Result<String, String> {
    post_chat(cfg, system, user, false).await
}

/// JSON 模式调用的薄封装：供 agent 层组装自己的 system/user prompt 使用。
pub async fn json_completion(cfg: &LlmConfig, system: &str, user: &str) -> Result<String, String> {
    post_chat(cfg, system, user, true).await
}

/// 可配置超时与重试次数的 JSON 模式调用，供需要严格控制单次耗时的场景使用。
pub async fn json_completion_with_timeout(
    cfg: &LlmConfig,
    system: &str,
    user: &str,
    timeout_secs: u64,
    max_retries: u32,
) -> Result<String, String> {
    let body = serde_json::json!({
        "model": cfg.model,
        "messages": [
            { "role": "system", "content": system },
            { "role": "user", "content": user }
        ],
        "temperature": 0.2,
        "response_format": { "type": "json_object" }
    });
    post_body_with(cfg, body, timeout_secs, max_retries).await
}

/// 基于流式接收的 JSON 补全：适合生成长 JSON 的审校/反思场景。
/// 连接与每次 chunk 读取施加空闲超时，整个请求再施加总超时；
/// 模型持续吐字期间不会被误杀，真正卡死才在空闲超时后快速失败。
/// 若兼容服务不支持 stream + json_object（400/422），自动回退一次非流式调用。
/// 主供应商失败（网络/超时/限流/5xx）时自动切换到下一顺位供应商。
pub async fn json_completion_stream(
    cfg: &LlmConfig,
    system: &str,
    user: &str,
    idle_timeout_secs: u64,
    total_timeout_secs: u64,
) -> Result<String, String> {
    let chain = provider_chain(cfg);
    if chain.iter().all(|p| p.api_key.trim().is_empty()) {
        return Err(no_key_error());
    }
    let mut failures: Vec<String> = Vec::new();
    for provider in chain {
        let body = serde_json::json!({
            "model": provider.model,
            "messages": [
                { "role": "system", "content": system },
                { "role": "user", "content": user }
            ],
            "temperature": 0.2,
            "stream": true,
            "response_format": { "type": "json_object" }
        });
        match json_stream_single(provider, body, idle_timeout_secs, total_timeout_secs).await {
            Ok(text) => {
                if !failures.is_empty() {
                    crate::logging::info(&format!(
                        "已切换到备用模型供应商 {} 并成功返回",
                        provider_label(provider)
                    ));
                }
                return Ok(text);
            }
            Err(CallFailure::Fatal(msg)) => {
                if failures.is_empty() {
                    return Err(msg);
                }
                return Err(format!(
                    "{msg}（此前已跳过 {} 个不可用供应商）",
                    failures.len()
                ));
            }
            Err(CallFailure::Switchable(msg)) => {
                crate::logging::warn(&format!(
                    "模型供应商 {} 流式调用失败，尝试下一顺位：{msg}",
                    provider_label(provider)
                ));
                failures.push(format!("{}：{msg}", provider_label(provider)));
            }
        }
    }
    Err(all_providers_failed(&failures))
}

enum StreamFailure {
    /// 兼容服务不支持 stream + json_object 组合（HTTP 400/422），可回退非流式
    Unsupported(String),
    Failed(String),
}

/// 单供应商的流式 JSON 请求实现（不做供应商切换）
async fn json_stream_single(
    cfg: &LlmConfig,
    body: serde_json::Value,
    idle_timeout_secs: u64,
    total_timeout_secs: u64,
) -> Result<String, CallFailure> {
    let idle = std::time::Duration::from_secs(idle_timeout_secs.max(1));
    let total = std::time::Duration::from_secs(total_timeout_secs.max(1));
    let endpoint_url = endpoint(cfg);
    let started = std::time::Instant::now();
    let raw_bytes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let content_chars = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let raw_bytes_inner = raw_bytes.clone();
    let content_chars_inner = content_chars.clone();

    let stream_attempt = async {
        let client = reqwest::Client::builder()
            .build()
            .map_err(|e| StreamFailure::Failed(format!("创建请求客户端失败: {e}")))?;
        let send = tokio::time::timeout(
            idle,
            client
                .post(&endpoint_url)
                .bearer_auth(&cfg.api_key)
                .json(&body)
                .send(),
        )
        .await;
        let mut res = match send {
            Err(_) => {
                return Err(StreamFailure::Failed(format!(
                    "建立连接空闲超时（{idle_timeout_secs}s）"
                )));
            }
            Ok(Err(e)) => {
                return Err(StreamFailure::Failed(format_reqwest_error(
                    "请求模型服务",
                    &e,
                )));
            }
            Ok(Ok(res)) => res,
        };

        let status = res.status();
        if !status.is_success() {
            let payload = res.text().await.unwrap_or_default();
            if matches!(status.as_u16(), 400 | 422) {
                return Err(StreamFailure::Unsupported(format!(
                    "HTTP {status}: {}",
                    truncate(&payload, 120)
                )));
            }
            return Err(StreamFailure::Failed(format!(
                "模型服务返回 {status}：{}",
                truncate(&payload, 240)
            )));
        }

        let mut buffer = SseBuffer::default();
        let mut text = String::new();
        let mut raw = String::new();
        loop {
            let chunk = tokio::time::timeout(idle, res.chunk()).await;
            match chunk {
                Err(_) => {
                    return Err(StreamFailure::Failed(format!(
                        "流式响应空闲超时（{idle_timeout_secs}s）"
                    )));
                }
                Ok(Err(e)) => {
                    return Err(StreamFailure::Failed(format_reqwest_error(
                        "读取流式响应",
                        &e,
                    )));
                }
                Ok(Ok(None)) => {
                    for event in buffer.finish() {
                        if let SseEvent::Delta(delta) = event {
                            content_chars_inner.fetch_add(
                                delta.chars().count(),
                                std::sync::atomic::Ordering::Relaxed,
                            );
                            text.push_str(&delta);
                        }
                    }
                    break;
                }
                Ok(Ok(Some(bytes))) => {
                    raw_bytes_inner.fetch_add(bytes.len(), std::sync::atomic::Ordering::Relaxed);
                    raw.push_str(&String::from_utf8_lossy(&bytes));
                    let mut done = false;
                    for event in buffer.feed(&bytes) {
                        match event {
                            SseEvent::Delta(delta) => {
                                content_chars_inner.fetch_add(
                                    delta.chars().count(),
                                    std::sync::atomic::Ordering::Relaxed,
                                );
                                text.push_str(&delta);
                            }
                            SseEvent::Done => done = true,
                            _ => {}
                        }
                    }
                    if done {
                        break;
                    }
                }
            }
        }

        if !text.trim().is_empty() {
            return Ok(text);
        }
        // 个别兼容服务忽略 stream 直接返回整段 JSON，做一次兜底解析
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(content) = json["choices"][0]["message"]["content"].as_str() {
                if !content.trim().is_empty() {
                    return Ok(content.to_string());
                }
            }
        }
        Err(StreamFailure::Failed("流式响应未包含模型输出".to_string()))
    };

    match tokio::time::timeout(total, stream_attempt).await {
        Err(_) => {
            let chars = content_chars.load(std::sync::atomic::Ordering::Relaxed);
            let bytes = raw_bytes.load(std::sync::atomic::Ordering::Relaxed);
            crate::logging::warn(&format!(
                "流式 JSON 总超时（{:.1}s / 上限 {}s）：已收正文 {} 字，原始流 {} 字节",
                started.elapsed().as_secs_f64(),
                total_timeout_secs,
                chars,
                bytes
            ));
            Err(CallFailure::Switchable(format!(
                "流式请求总超时（{total_timeout_secs}s，已收正文 {chars} 字 / 原始流 {bytes} 字节）"
            )))
        }
        Ok(Ok(text)) => Ok(text),
        Ok(Err(StreamFailure::Unsupported(reason))) => {
            let lower = reason.to_ascii_lowercase();
            if lower.contains("security_audit")
                || lower.contains("security_error")
                || reason.contains("违规")
            {
                crate::logging::warn(&format!(
                    "流式 JSON 请求触发网关安全审核拦截（{reason}），自动回退非流式重试"
                ));
            } else {
                crate::logging::warn(&format!(
                    "流式 JSON 请求不被支持（{reason}），回退非流式调用"
                ));
            }
            let mut fallback_body = body.clone();
            if let Some(object) = fallback_body.as_object_mut() {
                object.remove("stream");
            }
            post_body_single(cfg, &fallback_body, total_timeout_secs, 0).await
        }
        Ok(Err(StreamFailure::Failed(reason))) => {
            let chars = content_chars.load(std::sync::atomic::Ordering::Relaxed);
            let bytes = raw_bytes.load(std::sync::atomic::Ordering::Relaxed);
            crate::logging::warn(&format!(
                "流式 JSON 调用失败（{:.1}s，已收正文 {} 字 / 原始流 {} 字节）：{reason}",
                started.elapsed().as_secs_f64(),
                chars,
                bytes
            ));
            Err(CallFailure::Switchable(reason))
        }
    }
}

/// 解析任务配置；以 JSON 模式要求模型返回结构化结果。
pub async fn parse_task(
    cfg: &LlmConfig,
    text: &str,
    providers: &[ProviderOption],
) -> Result<TaskDraft, String> {
    let user = format!(
        "当前可用情报源（sources 只能从这里选）：{}\n用户描述：{text}",
        providers_json(providers)
    );
    let content = post_chat(cfg, SYSTEM_PROMPT, &user, true).await?;
    let mut draft: TaskDraft = serde_json::from_str(strip_fences(&content))
        .map_err(|e| format!("解析任务草稿失败: {e}"))?;
    normalize(&mut draft, providers);
    Ok(draft)
}

/// 在原任务上按一句话修改，返回修改后的完整草稿。
pub async fn refine_task(
    cfg: &LlmConfig,
    current: &TaskDraft,
    instruction: &str,
    providers: &[ProviderOption],
) -> Result<TaskDraft, String> {
    let current_json =
        serde_json::to_string(current).map_err(|e| format!("序列化当前配置失败: {e}"))?;
    let user = format!(
        "当前可用情报源（sources 只能从这里选）：{}\n当前配置：{current_json}\n修改要求：{instruction}",
        providers_json(providers)
    );

    let content = post_chat(cfg, REFINE_PROMPT, &user, true).await?;
    let mut draft: TaskDraft = serde_json::from_str(strip_fences(&content))
        .map_err(|e| format!("解析修改结果失败: {e}"))?;
    normalize(&mut draft, providers);
    Ok(draft)
}

fn providers_json(providers: &[ProviderOption]) -> String {
    serde_json::to_string(providers).unwrap_or_else(|_| "[]".to_string())
}

fn de_i64<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::Number(n) => n.as_i64().unwrap_or(0),
        serde_json::Value::String(s) => s.parse().unwrap_or(0),
        _ => 0,
    })
}

fn de_vec_section<'de, D>(deserializer: D) -> Result<Vec<BriefSection>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|item| serde_json::from_value::<BriefSection>(item).ok())
            .collect(),
        _ => Vec::new(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BriefItemRef {
    #[serde(default, deserialize_with = "de_i64")]
    pub id: i64,
    #[serde(default, deserialize_with = "de_string")]
    pub summary: String,
    #[serde(default, deserialize_with = "de_string")]
    pub relation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BriefSection {
    #[serde(default, deserialize_with = "de_string")]
    pub topic: String,
    #[serde(default, deserialize_with = "de_vec_section_items")]
    pub items: Vec<BriefItemRef>,
}

fn de_vec_section_items<'de, D>(deserializer: D) -> Result<Vec<BriefItemRef>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|item| serde_json::from_value::<BriefItemRef>(item).ok())
            .collect(),
        _ => Vec::new(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BriefDigest {
    #[serde(default, deserialize_with = "de_vec_string")]
    pub key_points: Vec<String>,
    #[serde(default, deserialize_with = "de_vec_section")]
    pub sections: Vec<BriefSection>,
}

const BRIEF_PROMPT: &str = r#"你是 InteBuddy 的情报简报编辑。输入包含任务名称和一批已筛选的条目（JSON，含 id、title、snippet、source、publishedAt，部分条目含 eventGroup 事件归组名、recommendReason 推荐理由、webFetched 是否已抓原文核验）。snippet 中若含"补抓正文"段，是已核验的原文关键段落，请优先据此归纳。
只输出 JSON：
{"keyPoints":["3-5 条要点"],"sections":[{"topic":"主题","items":[{"id":123,"summary":"一句话摘要","relation":"与用户关注点的关系"}]}]}

规则：
1. 只能使用输入条目中的信息，严禁编造输入中未出现过的任何日期、数字、指标、报名入口或链接。
2. 每条 summary 用中文陈述事实，并按信息密度分层：
   - 常规快讯：60-90 字讲清核心事实；
   - webFetched=true（已精读原文）或涉及重要技术/行业突破的重点条目：可扩展到 100-160 字，优先提炼原文中的关键数字、基准指标、版本节点、机构/产品进展或核心论据。
3. relation 参考该条的 recommendReason，用一句话说清"与用户关注点的关系"，不超过 30 字。
4. 按主题分组，优先贴合任务的 angles 与 topics，并参考 eventGroup 归组，主题最多 4 个；输入的每一条 selected 条目都必须且仅归入一个分组，不得遗漏、重复或编造不存在的条目 id。
5. keyPoints 3-5 条：做跨条目的核心洞察与趋势综合，概括本期最重要的变化或结论，并明确对应具体事件或关键事实；禁止对单条标题做机械复述。
6. 输入可能包含用户身份背景与期望阅读风格：它们只用于调节表达深度、术语解释程度和 relation 的写法（可更贴合其专业视角），严禁据此隐藏、删减或弱化任何已入选条目的关键事实。
7. 只输出 JSON，不要解释或代码块标记。"#;

const BRIEF_BATCH_PROMPT: &str = r#"你是 InteBuddy 的情报简报分批撰稿编辑。输入包含任务背景和本批 3-4 条已筛选条目（JSON，含 id、title、snippet、source、publishedAt、eventGroup、recommendReason、webFetched）。
你只需为本批每一条写出高质量中文摘要、与关注点的关系和建议栏目名，无需写全局要点。
只输出 JSON：
{"items":[{"id":123,"topic":"建议栏目名","summary":"中文事实摘要","relation":"与用户关注点的关系"}]}

规则：
1. 只能使用输入条目中的信息，严禁编造输入中未出现过的任何日期、数字、指标或链接。
2. summary 用中文陈述事实：常规快讯 60-90 字；webFetched=true 或重要技术/行业突破可扩展到 100-160 字，优先提炼关键数字、指标、版本或机构进展。
3. relation 参考 recommendReason，一句话不超过 30 字。
4. topic 优先贴合任务的 angles 或 eventGroup（4-12 字短栏目名）。
5. 输入中的每一条 id 都必须且仅出现一次，不得遗漏或编造 id。
6. 只输出 JSON，不要解释或代码块标记。"#;

const BRIEF_REDUCE_PROMPT: &str = r#"你是 InteBuddy 的简报总编。输入包含任务背景与已经撰写好的全部条目摘要（每条含 id、title、suggestedTopic、summary）。
请完成两件事：（1）将所有条目归并整理为最多 4 个清晰栏目；（2）跨全部条目提炼 3-5 条核心趋势要点（keyPoints）。
只输出 JSON：
{"keyPoints":["3-5 条跨条目核心洞察"],"sections":[{"topic":"栏目名","itemIds":[123,456]}]}

规则：
1. 输入中的每个 id 都必须且仅归入一个栏目，严禁编造不存在的 id。
2. 栏目数最多 4 个，优先贴合任务的 angles，名称精炼（4-12 字）。
3. keyPoints 3-5 条：做跨条目的核心洞察与变化综合，明确对应具体事件或关键数据，禁止机械复述单条标题。
4. 只输出 JSON，不要解释或代码块标记。"#;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BriefBatchItem {
    #[serde(default, deserialize_with = "de_i64")]
    id: i64,
    #[serde(default, deserialize_with = "de_string")]
    topic: String,
    #[serde(default, deserialize_with = "de_string")]
    summary: String,
    #[serde(default, deserialize_with = "de_string")]
    relation: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BriefBatchOutput {
    #[serde(default)]
    items: Vec<BriefBatchItem>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BriefReduceSection {
    #[serde(default, deserialize_with = "de_string")]
    topic: String,
    #[serde(default, deserialize_with = "de_vec_i64")]
    item_ids: Vec<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BriefReduceOutput {
    #[serde(default, deserialize_with = "de_vec_string")]
    key_points: Vec<String>,
    #[serde(default)]
    sections: Vec<BriefReduceSection>,
}

fn extract_json_slice(content: &str) -> Result<&str, String> {
    let text = strip_fences(content);
    let start = text
        .find('{')
        .ok_or_else(|| "解析简报失败: 结果中未找到 JSON 对象".to_string())?;
    let end = text
        .rfind('}')
        .ok_or_else(|| "解析简报失败: 结果中未找到 JSON 结束括号".to_string())?;
    if end <= start {
        return Err("解析简报失败: JSON 结构异常".to_string());
    }
    Ok(&text[start..=end])
}

fn parse_brief_digest(content: &str) -> Result<BriefDigest, String> {
    let text = strip_fences(content);
    if let Ok(digest) = serde_json::from_str::<BriefDigest>(text) {
        return Ok(digest);
    }
    let slice = extract_json_slice(content)?;
    serde_json::from_str::<BriefDigest>(slice).map_err(|e| format!("解析简报失败: {e}"))
}

fn parse_brief_batch(content: &str) -> Result<Vec<BriefBatchItem>, String> {
    let text = strip_fences(content);
    if let Ok(parsed) = serde_json::from_str::<BriefBatchOutput>(text) {
        return Ok(parsed.items);
    }
    let slice = extract_json_slice(content)?;
    serde_json::from_str::<BriefBatchOutput>(slice)
        .map(|parsed| parsed.items)
        .map_err(|e| format!("解析分批简报失败: {e}"))
}

fn parse_brief_reduce(content: &str) -> Result<BriefReduceOutput, String> {
    let text = strip_fences(content);
    if let Ok(parsed) = serde_json::from_str::<BriefReduceOutput>(text) {
        return Ok(parsed);
    }
    let slice = extract_json_slice(content)?;
    serde_json::from_str::<BriefReduceOutput>(slice).map_err(|e| format!("解析总编汇总失败: {e}"))
}

fn fallback_batch_item(raw: &serde_json::Value, default_topic: &str) -> BriefBatchItem {
    let id = raw.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
    let topic = raw
        .get("eventGroup")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_topic)
        .to_string();
    let snippet = raw
        .get("snippet")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let title = raw
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let summary = if snippet.is_empty() {
        title.to_string()
    } else {
        truncate(snippet, 160)
    };
    let relation = raw
        .get("recommendReason")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("命中你的关注方向")
        .to_string();
    BriefBatchItem {
        id,
        topic,
        summary,
        relation,
    }
}

/// 将分批撰写的条目与总编汇总结果组装为完整 BriefDigest；
/// 若总编汇总失败（reduced=None），自动按分批建议主题归组并保留全部已写好的深度摘要，绝不丢稿。
fn assemble_reduced_brief(
    reduced: Option<BriefReduceOutput>,
    ordered_ids: &[i64],
    written: &std::collections::HashMap<i64, BriefBatchItem>,
    fallback_topic: &str,
) -> BriefDigest {
    let mut used = std::collections::HashSet::new();
    let mut sections: Vec<BriefSection> = Vec::new();
    let mut key_points: Vec<String> = Vec::new();

    if let Some(red) = reduced {
        key_points = red
            .key_points
            .into_iter()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .take(5)
            .collect();
        for sec in red.sections {
            let topic = if sec.topic.trim().is_empty() {
                fallback_topic.to_string()
            } else {
                sec.topic.trim().to_string()
            };
            let mut items = Vec::new();
            for id in sec.item_ids {
                if !used.insert(id) {
                    continue;
                }
                if let Some(w) = written.get(&id) {
                    items.push(BriefItemRef {
                        id,
                        summary: w.summary.clone(),
                        relation: w.relation.clone(),
                    });
                }
            }
            if !items.is_empty() {
                sections.push(BriefSection { topic, items });
            }
        }
    }

    // 把总编遗漏或降级时的条目按分批建议 topic 归组补齐，确保 100% 保留已写摘要
    let mut grouped_order: Vec<String> = Vec::new();
    let mut grouped_map: std::collections::HashMap<String, Vec<BriefItemRef>> =
        std::collections::HashMap::new();
    for &id in ordered_ids {
        if !used.insert(id) {
            continue;
        }
        if let Some(w) = written.get(&id) {
            let topic = if w.topic.trim().is_empty() {
                fallback_topic.to_string()
            } else {
                w.topic.trim().to_string()
            };
            if !grouped_map.contains_key(&topic) {
                grouped_order.push(topic.clone());
            }
            grouped_map.entry(topic).or_default().push(BriefItemRef {
                id,
                summary: w.summary.clone(),
                relation: w.relation.clone(),
            });
        }
    }
    for topic in grouped_order {
        if let Some(items) = grouped_map.remove(&topic) {
            if let Some(existing) = sections.iter_mut().find(|s| s.topic == topic) {
                existing.items.extend(items);
            } else {
                sections.push(BriefSection { topic, items });
            }
        }
    }

    if key_points.is_empty() {
        for &id in ordered_ids.iter().take(4) {
            if let Some(w) = written.get(&id) {
                if !w.summary.trim().is_empty() {
                    key_points.push(truncate(w.summary.trim(), 60));
                }
            }
        }
    }

    BriefDigest {
        key_points,
        sections,
    }
}

async fn request_brief_batch(
    cfg: &LlmConfig,
    header: &str,
    batch_items: &[serde_json::Value],
) -> Result<Vec<BriefBatchItem>, String> {
    let payload =
        serde_json::to_string(batch_items).map_err(|e| format!("序列化分批条目失败: {e}"))?;
    let user = format!("{header}本批精选条目：{payload}");
    let content = json_completion_stream(cfg, BRIEF_BATCH_PROMPT, &user, 35, 100).await?;
    let items = parse_brief_batch(&content)?;
    if items.is_empty() {
        return Err("分批简报返回空 items".to_string());
    }
    Ok(items)
}

/// 根据入选条目生成简报结构（无回调兼容封装）
#[allow(clippy::too_many_arguments, dead_code)]
pub async fn generate_brief(
    cfg: &LlmConfig,
    task_name: &str,
    today: &str,
    goal: &str,
    angles: &[String],
    items: &serde_json::Value,
    identity: &str,
    reading_style: &str,
) -> Result<BriefDigest, String> {
    generate_brief_with_progress(
        cfg,
        task_name,
        today,
        goal,
        angles,
        items,
        identity,
        reading_style,
        |_, _| {},
    )
    .await
}

/// 根据入选条目生成简报结构（全流式接收 + 实时分批心跳回调；
/// >4 条时自动走 2 批并发撰稿 → 轻量总编汇总，局部容错不丢稿）。
#[allow(clippy::too_many_arguments)]
pub async fn generate_brief_with_progress<F>(
    cfg: &LlmConfig,
    task_name: &str,
    today: &str,
    goal: &str,
    angles: &[String],
    items: &serde_json::Value,
    identity: &str,
    reading_style: &str,
    mut on_stage: F,
) -> Result<BriefDigest, String>
where
    F: FnMut(&str, Vec<crate::agent::RunTraceItem>),
{
    use crate::agent::RunTraceItem;

    let mut header = format!("任务名称：{task_name}\n当前日期：{today}\n");
    if !goal.trim().is_empty() {
        header.push_str(&format!("监控目标：{}\n", goal.trim()));
    }
    if !angles.is_empty() {
        header.push_str(&format!("关注维度：{}\n", angles.join("、")));
    }
    if !identity.trim().is_empty() {
        header.push_str(&format!("用户身份与专业背景：{}\n", identity.trim()));
    }
    if !reading_style.trim().is_empty() {
        header.push_str(&format!("期望阅读风格：{}\n", reading_style.trim()));
    }

    let arr = items.as_array();
    // 条目 <= 4 时单次流式生成即可，避免多余开销
    if arr.map(|list| list.len() <= 4).unwrap_or(true) {
        let count = arr.map(|l| l.len()).unwrap_or(0);
        on_stage(
            &format!("正在流式撰写 {count} 条深度简报…"),
            vec![RunTraceItem::new(
                Some("单批综编"),
                format!("{count} 条入选条目"),
                Some("生成中…"),
                Some("muted"),
            )],
        );
        let payload = serde_json::to_string(items).map_err(|e| format!("序列化条目失败: {e}"))?;
        let user = format!("{header}精选候选条目：{payload}");
        let content = json_completion_stream(cfg, BRIEF_PROMPT, &user, 35, 120).await?;
        return parse_brief_digest(&content);
    }

    let list = arr.unwrap();
    let mid = list.len().div_ceil(2);
    let (batch_a, batch_b) = list.split_at(mid);
    let default_topic = angles
        .first()
        .map(String::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(task_name);

    let mut stage_items = vec![
        RunTraceItem::new(
            Some("撰稿 批1"),
            format!("{} 条精选条目", batch_a.len()),
            Some("撰稿中…"),
            Some("muted"),
        ),
        RunTraceItem::new(
            Some("撰稿 批2"),
            format!("{} 条精选条目", batch_b.len()),
            Some("撰稿中…"),
            Some("muted"),
        ),
        RunTraceItem::new(
            Some("总编汇总"),
            "等待分批摘要完成",
            Some("排队中"),
            Some("muted"),
        ),
    ];
    on_stage(
        &format!("正在并发分批撰写深度摘要（2 批，共 {} 条）", list.len()),
        stage_items.clone(),
    );

    // Stage A · 2 路并发流式撰稿，单批完成即时回传心跳，单批失败仅该批回退摘要
    let mut join_set = tokio::task::JoinSet::new();
    for (idx, slice) in [(0usize, batch_a.to_vec()), (1usize, batch_b.to_vec())] {
        let cfg_c = cfg.clone();
        let header_c = header.clone();
        join_set.spawn(async move {
            let started = std::time::Instant::now();
            let res = request_brief_batch(&cfg_c, &header_c, &slice).await;
            (idx, slice.len(), res, started.elapsed().as_secs_f64())
        });
    }

    let mut results: [Option<Result<Vec<BriefBatchItem>, String>>; 2] = [None, None];
    let mut finished = 0usize;
    while let Some(joined) = join_set.join_next().await {
        if let Ok((idx, len, res, secs)) = joined {
            finished += 1;
            let tag = if idx == 0 {
                "撰稿 批1"
            } else {
                "撰稿 批2"
            };
            stage_items[idx] = match &res {
                Ok(written_items) => RunTraceItem::new(
                    Some(tag),
                    format!("{len} 条精选条目"),
                    Some(format!("完成 {} 条 · {:.1}s", written_items.len(), secs)),
                    Some("ok"),
                ),
                Err(_) => RunTraceItem::new(
                    Some(tag),
                    format!("{len} 条精选条目"),
                    Some(format!("异常回退原摘要 · {:.1}s", secs)),
                    Some("warn"),
                ),
            };
            results[idx] = Some(res);
            if finished == 1 {
                on_stage(
                    &format!("分批撰稿已完成 1/2 批（{:.1}s），等待另一批完成…", secs),
                    stage_items.clone(),
                );
            }
        }
    }

    let res_a = results[0]
        .take()
        .unwrap_or_else(|| Err("批1 任务异常退出".to_string()));
    let res_b = results[1]
        .take()
        .unwrap_or_else(|| Err("批2 任务异常退出".to_string()));

    if let (Err(err_a), Err(err_b)) = (&res_a, &res_b) {
        return Err(format!("分批简报撰稿均失败：批1({err_a})；批2({err_b})"));
    }

    let mut written: std::collections::HashMap<i64, BriefBatchItem> =
        std::collections::HashMap::new();
    match res_a {
        Ok(items_a) => {
            for item in items_a {
                if !item.summary.trim().is_empty() {
                    written.insert(item.id, item);
                }
            }
        }
        Err(e) => crate::logging::warn(&format!("简报第 1 批撰稿失败，该批回退原摘要: {e}")),
    }
    match res_b {
        Ok(items_b) => {
            for item in items_b {
                if !item.summary.trim().is_empty() {
                    written.insert(item.id, item);
                }
            }
        }
        Err(e) => crate::logging::warn(&format!("简报第 2 批撰稿失败，该批回退原摘要: {e}")),
    }

    let mut ordered_ids: Vec<i64> = Vec::with_capacity(list.len());
    let mut reduce_entries: Vec<serde_json::Value> = Vec::with_capacity(list.len());
    for raw in list {
        let id = raw.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        if id == 0 {
            continue;
        }
        ordered_ids.push(id);
        let entry = written
            .entry(id)
            .or_insert_with(|| fallback_batch_item(raw, default_topic));
        let title = raw.get("title").and_then(|v| v.as_str()).unwrap_or("");
        reduce_entries.push(serde_json::json!({
            "id": id,
            "title": title,
            "suggestedTopic": entry.topic,
            "summary": entry.summary,
        }));
    }

    // Stage B · 轻量总编汇总（只传已写好的紧凑摘要，不传精读长原文）
    stage_items[2] = RunTraceItem::new(
        Some("总编汇总"),
        format!("归类 {} 条摘要并提炼核心要点", reduce_entries.len()),
        Some("汇总中…"),
        Some("muted"),
    );
    on_stage(
        "2 批撰稿已完成，正在总编汇总要点与分栏…",
        stage_items.clone(),
    );
    let reduce_payload = serde_json::to_string(&reduce_entries)
        .map_err(|e| format!("序列化总编汇总输入失败: {e}"))?;
    let reduce_user = format!(
        "任务名称：{task_name}\n当前日期：{today}\n关注维度：{}\n已撰写条目摘要：{reduce_payload}",
        if angles.is_empty() {
            "无".to_string()
        } else {
            angles.join("、")
        }
    );

    let reduced = match json_completion_stream(cfg, BRIEF_REDUCE_PROMPT, &reduce_user, 35, 80).await
    {
        Ok(content) => match parse_brief_reduce(&content) {
            Ok(parsed) => Some(parsed),
            Err(e) => {
                crate::logging::warn(&format!(
                    "简报总编汇总解析失败，按分批建议主题自动归组并保留全部摘要: {e}"
                ));
                None
            }
        },
        Err(e) => {
            crate::logging::warn(&format!(
                "简报总编汇总超时或失败，按分批建议主题自动归组并保留全部摘要: {e}"
            ));
            None
        }
    };

    Ok(assemble_reduced_brief(
        reduced,
        &ordered_ids,
        &written,
        default_topic,
    ))
}

const DISTILL_PROMPT: &str = r#"你是 InteBuddy 的任务级品味提炼器。输入：任务名称、该任务最近几条未聚合的用户反馈（每条含标题、摘要前150字、动作 up/down/comment、用户短评），以及该任务已有生效规则。

请从这几条反馈中提炼一条「任务级自然语言品味规则」，严格输出 JSON：
{"shouldPropose":true,"direction":"prefer","ruleText":"一句精炼具体的自然语言品味规则（12到30字）","reason":"一句话说明为什么提炼出这条规则"}

质量铁律与反茧房原则：
1. 必须提炼具体的「内容形态、信息深度或视角偏好」，例如「优先保留带基准测试数据的开源模型发布」「减少无实质进展的泛泛融资通稿」；绝对不要输出空泛的大类词。
2. 不要把某一篇新闻里的单个公司名或人名当成永久封杀规则，否则会形成信息茧房。
3. 如果反馈彼此无关、没有共同规律，或用户短评只是随意感叹（如「不错」「看看」）没有明确取舍，或与已有规则重复，直接返回 shouldPropose 为 false，宁缺毋滥。
4. 严禁编造反馈里没有出现过的原因。
5. direction 只能是 prefer 或 avoid：若规则核心诉求是排除、剔除、过滤、减少或不要推送某类内容（如「剔除无关主题」「减少宣传通稿」），direction 必须为 avoid；若核心诉求是优先保留、多看某类内容，才用 prefer；shouldPropose 为 false 时 ruleText 与 reason 可为空。
6. 只输出 JSON，不要解释或代码块标记。"#;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DistillResult {
    pub should_propose: bool,
    pub direction: String,
    pub rule_text: String,
    pub reason: String,
}

/// 容错解析品味提炼结果：围栏、前后叙述、缺字段、shouldPropose=false 全部兜底
pub fn parse_distill_result(content: &str) -> DistillResult {
    let text = strip_fences(content);
    let value = serde_json::from_str::<serde_json::Value>(text)
        .or_else(|_| {
            let start = text.find('{').ok_or_else(|| {
                serde_json::Error::io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "no json object",
                ))
            })?;
            let end = text.rfind('}').ok_or_else(|| {
                serde_json::Error::io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "no json end",
                ))
            })?;
            serde_json::from_str(&text[start..=end])
        })
        .unwrap_or(serde_json::Value::Null);

    let should_propose = value
        .get("shouldPropose")
        .or_else(|| value.get("should_propose"))
        .map(|v| {
            v.as_bool().unwrap_or_else(|| {
                v.as_str()
                    .map(|s| s.trim().eq_ignore_ascii_case("true"))
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false);
    let direction = value
        .get("direction")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_lowercase();
    let rule_text = value
        .get("ruleText")
        .or_else(|| value.get("rule_text"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let reason = value
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();

    if !should_propose || rule_text.is_empty() {
        return DistillResult {
            should_propose: false,
            direction: String::new(),
            rule_text: String::new(),
            reason,
        };
    }
    DistillResult {
        should_propose: true,
        direction: if direction == "avoid" {
            "avoid".to_string()
        } else {
            "prefer".to_string()
        },
        rule_text,
        reason,
    }
}

/// 从一批任务反馈中异步提炼任务级自然语言品味规则（宁缺毋滥，防信息茧房）
pub async fn distill_task_preference(
    cfg: &LlmConfig,
    task_name: &str,
    feedbacks_json: &str,
    existing_rules: &str,
) -> Result<DistillResult, String> {
    let user = format!(
        "任务名称：{task_name}\n最近反馈（JSON）：{feedbacks_json}\n已有生效规则（JSON）：{existing_rules}"
    );
    let content = post_chat(cfg, DISTILL_PROMPT, &user, true).await?;
    Ok(parse_distill_result(&content))
}

/// 连通性测试：发一条极短请求，返回模型回复片段与耗时。
pub async fn ping(cfg: &LlmConfig) -> Result<serde_json::Value, String> {
    let started = std::time::Instant::now();
    let reply = chat(cfg, "你是一个连通性测试助手。", "只回复两个字：正常").await?;
    Ok(serde_json::json!({
        "ok": true,
        "model": cfg.model,
        "latencyMs": started.elapsed().as_millis(),
        "reply": truncate(reply.trim(), 60)
    }))
}

fn strip_fences(s: &str) -> &str {
    let trimmed = s.trim();
    let trimmed = trimmed.strip_prefix("```json").unwrap_or(trimmed);
    let trimmed = trimmed.strip_prefix("```").unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix("```").unwrap_or(trimmed);
    trimmed.trim()
}

/// 把 0:15 / 8:30 这类单小时格式补齐为 00:15 / 08:30；非法时间返回 None
pub(crate) fn normalize_time(value: &str) -> Option<String> {
    // 中文全角冒号先转半角，再按 HH:MM 校验（0:32 / 00:32 都能收敛）
    let value = value.trim().replace('：', ":");
    let value = value.as_str();
    let (hour, minute) = value.split_once(':')?;
    if hour.is_empty() || minute.is_empty() || hour.len() > 2 || minute.len() > 2 {
        return None;
    }
    if !hour.chars().all(|c| c.is_ascii_digit()) || !minute.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let h: u32 = hour.parse().ok()?;
    let m: u32 = minute.parse().ok()?;
    if h > 23 || m > 59 {
        return None;
    }
    Some(format!("{h:02}:{m:02}"))
}

fn normalize_with(draft: &mut TaskDraft, providers: &[ProviderOption], filter_sources: bool) {
    draft.name = draft.name.trim().to_string();
    draft.topics.retain(|t| !t.trim().is_empty());
    draft.keywords.retain(|k| !k.trim().is_empty());
    draft.blocks.retain(|b| !b.trim().is_empty());
    // 监控目标：去首尾空白并限制长度，避免模型输出过长拖累后续规划与审校提示词
    draft.goal = truncate(draft.goal.trim(), 300);
    // 关注维度：逐项去空白、按顺序去重、最多保留 5 项
    let mut angles: Vec<String> = Vec::new();
    for angle in draft.angles.drain(..) {
        let angle = angle.trim().to_string();
        if angle.is_empty() || angles.iter().any(|existing| existing == &angle) {
            continue;
        }
        angles.push(angle);
        if angles.len() >= 5 {
            break;
        }
    }
    draft.angles = angles;
    draft.sources.retain(|s| {
        matches!(
            s.as_str(),
            "zhihu_site"
                | "zhihu_global"
                | "arxiv"
                | "google_news"
                | "brightdata"
                | "rss"
                | "tavily"
                | "exa"
        )
    });

    // 只保留当前真正启用的、已配置密钥的情报源；被停用的源不允许静默留在草稿里。
    // 局部修改既有任务时关闭该过滤，避免用户只改时间却把原信源冲掉。
    if filter_sources {
        let allowed: Vec<&str> = providers
            .iter()
            .map(|provider| provider.id.as_str())
            .collect();
        draft
            .sources
            .retain(|source| allowed.contains(&source.as_str()));
    }

    // 主题缺失回填：优先取 angles 的简短主词（最多 3 个），其次任务名；
    // 只有 topics / angles / name 全部为空时才把「主题」加入 missing。
    if draft.topics.is_empty() {
        let mut from_angles: Vec<String> = Vec::new();
        for angle in &draft.angles {
            if let Some(topic) = short_topic_from_angle(angle) {
                if !from_angles.contains(&topic) {
                    from_angles.push(topic);
                }
            }
            if from_angles.len() >= 3 {
                break;
            }
        }
        if !from_angles.is_empty() {
            draft.topics = from_angles;
        } else if !draft.name.is_empty() {
            draft.topics.push(draft.name.clone());
        }
    }

    if draft.name.is_empty() {
        draft.name = draft
            .topics
            .first()
            .cloned()
            .unwrap_or_else(|| "未命名任务".to_string());
    }
    if !matches!(draft.freq.freq_type.as_str(), "manual" | "daily" | "weekly") {
        draft.freq.freq_type = "daily".to_string();
    }
    draft.freq.time = normalize_time(&draft.freq.time).unwrap_or_else(|| "08:30".to_string());
    if draft.time_window_days <= 0 {
        draft.time_window_days = if draft.freq.freq_type == "daily" {
            3
        } else {
            7
        };
    }
    draft.time_window_days = draft.time_window_days.clamp(1, 90);
    if draft.max_per_source <= 0 {
        draft.max_per_source = 20;
    }
    draft.max_per_source = draft.max_per_source.clamp(5, 50);
    draft.freq_days.retain(|day| (1..=7).contains(day));
    draft.freq_days.sort_unstable();
    draft.freq_days.dedup();
    if draft.freq.freq_type == "weekly" {
        if draft.freq_days.is_empty() {
            draft.freq_days.push(1);
        }
    } else {
        draft.freq_days.clear();
    }
    if draft.sources.is_empty() && !draft.keywords.is_empty() {
        match fallback_source(providers, &draft.keywords) {
            Some(source) => draft.sources.push(source),
            None => draft.missing.push("可用情报源".to_string()),
        }
    }
    if draft.topics.is_empty() {
        draft.missing.push("主题".to_string());
    }
    if draft.keywords.is_empty() {
        draft.missing.push("检索词".to_string());
    }
}

pub(crate) fn normalize(draft: &mut TaskDraft, providers: &[ProviderOption]) {
    normalize_with(draft, providers, true);
}

/// 从关注维度标签中提取括号前的简短主词，用于主题回填。
fn short_topic_from_angle(angle: &str) -> Option<String> {
    let head = angle.split(['(', '（']).next().unwrap_or(angle).trim();
    let head = if head.is_empty() { angle.trim() } else { head };
    if head.is_empty() {
        None
    } else {
        Some(head.to_string())
    }
}

/// 局部修改既有任务时使用：保留原任务信源，只做时间/频率等格式规范化
pub(crate) fn normalize_keep_sources(draft: &mut TaskDraft, providers: &[ProviderOption]) {
    normalize_with(draft, providers, false);
}

/// 兜底选择真正可用的信源：英文任务优先 arXiv，中文任务优先实时新闻与知乎全网。
fn fallback_source(providers: &[ProviderOption], keywords: &[String]) -> Option<String> {
    let has_ascii = keywords
        .iter()
        .any(|keyword| keyword.chars().any(|c| c.is_ascii_alphabetic()));
    let order: &[&str] = if has_ascii {
        &[
            "arxiv",
            "brightdata",
            "google_news",
            "tavily",
            "exa",
            "zhihu_global",
            "zhihu_site",
            "rss",
        ]
    } else {
        &[
            "brightdata",
            "google_news",
            "tavily",
            "zhihu_global",
            "exa",
            "zhihu_site",
            "rss",
            "arxiv",
        ]
    };

    order
        .iter()
        .find(|id| providers.iter().any(|provider| provider.id == **id))
        .map(|id| (*id).to_string())
}

fn truncate(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        s.to_string()
    } else {
        chars[..max].iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_distill_result_reads_valid_json() {
        let raw = r#"```json
{"shouldPropose":true,"direction":"avoid","ruleText":"减少无实质进展的泛泛融资通稿","reason":"多条反馈都对空泛融资消息点了不感兴趣"}
```"#;
        let parsed = parse_distill_result(raw);
        assert!(parsed.should_propose);
        assert_eq!(parsed.direction, "avoid");
        assert_eq!(parsed.rule_text, "减少无实质进展的泛泛融资通稿");
        assert!(parsed.reason.contains("融资"));
    }

    #[test]
    fn parse_distill_result_falls_back_to_false() {
        // shouldPropose=false 明确拒绝
        let parsed = parse_distill_result(r#"{"shouldPropose":false,"reason":"反馈彼此无关"}"#);
        assert!(!parsed.should_propose);
        assert!(parsed.rule_text.is_empty());

        // 非法 JSON / 空内容 / 缺字段都要安全兜底
        assert!(!parse_distill_result("这不是 JSON").should_propose);
        assert!(!parse_distill_result("").should_propose);
        assert!(!parse_distill_result(r#"{"direction":"prefer"}"#).should_propose);

        // shouldPropose 为 true 但 ruleText 为空时也不能落库
        let empty_rule =
            parse_distill_result(r#"{"shouldPropose":true,"direction":"prefer","ruleText":"   "}"#);
        assert!(!empty_rule.should_propose);

        // 字符串形式的布尔值也要兼容
        let string_true = parse_distill_result(
            r#"前言 {"shouldPropose":"true","direction":"prefer","ruleText":"优先保留带基准测试数据的模型发布"} 后记"#,
        );
        assert!(string_true.should_propose);
        assert_eq!(string_true.direction, "prefer");
    }

    #[test]
    fn fallback_source_skips_unavailable_providers() {
        let providers = vec![
            ProviderOption {
                id: "arxiv".to_string(),
                name: "arXiv".to_string(),
                languages: vec!["en".to_string()],
            },
            ProviderOption {
                id: "zhihu_global".to_string(),
                name: "知乎全网".to_string(),
                languages: vec!["zh".to_string()],
            },
        ];

        assert_eq!(
            fallback_source(&providers, &["LLM".to_string()]).as_deref(),
            Some("arxiv")
        );
        assert_eq!(
            fallback_source(&providers, &["人工智能".to_string()]).as_deref(),
            Some("zhihu_global")
        );
        assert!(fallback_source(&[], &["人工智能".to_string()]).is_none());
    }

    fn deltas(events: &[SseEvent]) -> String {
        events
            .iter()
            .filter_map(|e| match e {
                SseEvent::Delta(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn sse_buffer_handles_multibyte_across_chunks() {
        let line = "data: {\"choices\":[{\"delta\":{\"content\":\"中文测试，跨块不乱码\"}}]}\n\n";
        let bytes = line.as_bytes();
        let mut buffer = SseBuffer::default();
        let mut events = Vec::new();
        // 逐字节喂入，制造最坏分片
        for byte in bytes {
            events.extend(buffer.feed(&[*byte]));
        }
        assert_eq!(deltas(&events), "中文测试，跨块不乱码");
    }

    #[test]
    fn sse_buffer_handles_blank_lines_and_done() {
        let mut buffer = SseBuffer::default();
        assert!(buffer.feed(b"\n\n").is_empty());

        let events =
            buffer.feed(b"data: {\"choices\":[{\"delta\":{\"content\":\"A\"}}]}\r\ndata: [DONE]\n");
        assert_eq!(deltas(&events), "A");
        assert!(events.contains(&SseEvent::Done));

        assert_eq!(parse_sse_line("event: ping"), SseEvent::Idle);
        assert_eq!(parse_sse_line("data: {oops}"), SseEvent::Idle);
        assert_eq!(
            parse_sse_line("data: {\"choices\":[{\"delta\":{}}]}"),
            SseEvent::Idle
        );
    }

    #[test]
    fn sse_buffer_keeps_partial_line_until_newline() {
        let mut buffer = SseBuffer::default();
        let first = "data: {\"choices\":[{\"delta\":{\"content\":\"上半";
        let second = "段\"}}]}\n";
        assert!(buffer.feed(first.as_bytes()).is_empty());
        assert_eq!(deltas(&buffer.feed(second.as_bytes())), "上半段");
    }

    #[test]
    fn sse_buffer_finish_flushes_trailing_line() {
        let mut buffer = SseBuffer::default();
        // 最后一帧没有换行符，靠 finish 冲刷
        let tail = "data: {\"choices\":[{\"delta\":{\"content\":\"尾字\"}}]}";
        assert!(buffer.feed(tail.as_bytes()).is_empty());
        assert_eq!(deltas(&buffer.finish()), "尾字");
        // 冲刷后缓冲区清空，不会重复输出
        assert!(buffer.finish().is_empty());
    }

    #[test]
    fn sse_buffer_stitches_parallel_tool_calls() {
        // 两个并行调用；arguments 被切碎在多行 SSE 里，且包含中文（逐字节喂入模拟最坏分片）
        let stream = concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[",
            "{\"index\":0,\"id\":\"call_a\",\"function\":{\"name\":\"search_intel\",\"arguments\":\"\"}},",
            "{\"index\":1,\"id\":\"call_b\",\"function\":{\"name\":\"fetch_web\",\"arguments\":\"{\\\"url\\\":\\\"http\"}}",
            "]}}]}\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"query\\\":\\\"固\"}}]}}]}\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"态电池\\\"}\"}}]}}]}\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"function\":{\"name\":\"page\",\"arguments\":\"s://example.com\\\"}\"}}]}}]}\n",
            "data: [DONE]\n",
        );
        let mut buffer = SseBuffer::default();
        let mut map: BTreeMap<usize, ToolCall> = BTreeMap::new();
        let mut done = false;
        for byte in stream.as_bytes() {
            for event in buffer.feed(&[*byte]) {
                match event {
                    SseEvent::ToolCallDelta(delta) => merge_tool_delta(&mut map, delta),
                    SseEvent::Done => done = true,
                    _ => {}
                }
            }
        }
        for event in buffer.finish() {
            if let SseEvent::ToolCallDelta(delta) = event {
                merge_tool_delta(&mut map, delta);
            }
        }

        assert!(done);
        let calls: Vec<ToolCall> = map.into_values().collect();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].id, "call_a");
        assert_eq!(calls[0].name, "search_intel");
        assert_eq!(calls[0].arguments, "{\"query\":\"固态电池\"}");
        assert_eq!(calls[1].id, "call_b");
        assert_eq!(calls[1].name, "fetch_webpage");
        assert_eq!(calls[1].arguments, "{\"url\":\"https://example.com\"}");
    }

    #[test]
    fn parse_sse_events_reads_content_and_tool_calls_together() {
        let line = r#"data: {"choices":[{"delta":{"content":"好的","tool_calls":[{"index":0,"id":"c1","function":{"name":"query_watchlist","arguments":"{}"}}]}}]}"#;
        let events = parse_sse_events(line);
        assert_eq!(events.len(), 2);
        assert_eq!(events[0], SseEvent::Delta("好的".to_string()));
        assert!(matches!(events[1], SseEvent::ToolCallDelta(_)));
        assert_eq!(parse_sse_line(line), SseEvent::Delta("好的".to_string()));
    }

    #[test]
    fn detects_tools_unsupported_errors() {
        assert!(looks_like_tools_unsupported(
            400,
            r#"{"error":{"message":"tools is not supported"}}"#
        ));
        assert!(looks_like_tools_unsupported(
            422,
            "unknown parameter: function"
        ));
        assert!(!looks_like_tools_unsupported(500, "tool"));
        assert!(!looks_like_tools_unsupported(400, "invalid api key"));
        assert!(is_tools_unsupported_error(&format!(
            "{TOOLS_UNSUPPORTED_MARKER}xx"
        )));
    }

    #[test]
    fn clock_time_is_zero_padded() {
        assert_eq!(normalize_time("0:15").as_deref(), Some("00:15"));
        assert_eq!(normalize_time("8:30").as_deref(), Some("08:30"));
        assert_eq!(normalize_time("08:30").as_deref(), Some("08:30"));
        assert_eq!(normalize_time("9:5").as_deref(), Some("09:05"));
        assert_eq!(normalize_time("25:00"), None);
        assert_eq!(normalize_time("08:70"), None);
        assert_eq!(normalize_time("abc"), None);

        // 草稿归一化时不再把 0:15 重置成默认的 08:30
        let mut draft = TaskDraft {
            name: "测试".to_string(),
            topics: vec![],
            keywords: vec![],
            blocks: vec![],
            goal: String::new(),
            angles: vec![],
            sources: vec![],
            freq: DraftFrequency {
                freq_type: "daily".to_string(),
                time: "0:15".to_string(),
            },
            time_window_days: 0,
            max_per_source: 0,
            freq_days: vec![],
            missing: vec![],
            question: String::new(),
        };
        normalize(&mut draft, &[]);
        assert_eq!(draft.freq.time, "00:15");
    }

    #[test]
    fn legacy_task_draft_json_defaults_goal_and_angles() {
        // 旧版本持久化的草稿 JSON 没有 goal / angles，必须能安全反序列化
        let raw = r#"{"name":"老任务","topics":["AI"],"keywords":["大模型"],"blocks":[],"sources":["zhihu_global"],"freq":{"type":"daily","time":"08:30"},"timeWindowDays":7,"maxPerSource":20,"freqDays":[],"missing":[],"question":""}"#;
        let draft: TaskDraft = serde_json::from_str(raw).unwrap();
        assert_eq!(draft.goal, "");
        assert!(draft.angles.is_empty());
    }

    #[test]
    fn brief_prompt_enforces_layered_density_and_synthesis() {
        assert!(
            BRIEF_PROMPT.contains("60-90 字"),
            "缺少常规快讯的 60-90 字分层"
        );
        assert!(
            BRIEF_PROMPT.contains("100-160 字"),
            "缺少重点条目 100-160 字的扩展分层"
        );
        assert!(
            BRIEF_PROMPT.contains("跨条目的核心洞察与趋势综合"),
            "缺少 keyPoints 跨条目综合要求"
        );
        assert!(
            BRIEF_PROMPT.contains("严禁编造输入中未出现过的任何日期、数字、指标"),
            "缺少严禁编造事实约束"
        );
        assert!(
            BRIEF_PROMPT.contains("必须且仅归入一个分组"),
            "缺少每条精选条目必须且仅归入一个分组的要求"
        );
    }

    #[test]
    fn normalize_cleans_blank_and_duplicate_angles() {
        let mut draft = TaskDraft {
            name: "测试".to_string(),
            topics: vec!["AI".to_string()],
            keywords: vec!["大模型".to_string()],
            blocks: vec![],
            goal: "  盯住模型发布与基准测试信号，排除营销通稿  ".to_string(),
            angles: vec![
                " 产能 ".to_string(),
                "".to_string(),
                "产能".to_string(),
                "   ".to_string(),
                "价格".to_string(),
                "技术".to_string(),
                "供应链".to_string(),
                "生态".to_string(),
                "第六项".to_string(),
            ],
            sources: vec![],
            freq: DraftFrequency {
                freq_type: "daily".to_string(),
                time: "08:30".to_string(),
            },
            time_window_days: 7,
            max_per_source: 20,
            freq_days: vec![],
            missing: vec![],
            question: String::new(),
        };

        normalize(&mut draft, &[]);

        assert_eq!(draft.goal, "盯住模型发布与基准测试信号，排除营销通稿");
        assert_eq!(
            draft.angles,
            vec!["产能", "价格", "技术", "供应链", "生态"],
            "空白项应剔除、重复项应去重、最多保留 5 项"
        );
    }

    #[test]
    fn normalize_backfills_missing_topics_from_angles_or_name() {
        let base = || TaskDraft {
            name: "人形机器人行业动向".to_string(),
            topics: Vec::new(),
            keywords: vec!["人形机器人".to_string()],
            blocks: Vec::new(),
            goal: "跟踪整机量产与零部件供应链进展".to_string(),
            angles: vec![
                "整机厂商与量产（Optimus、宇树、Figure）".to_string(),
                "核心零部件供应链".to_string(),
            ],
            sources: vec!["zhihu_global".to_string()],
            freq: DraftFrequency {
                freq_type: "daily".to_string(),
                time: "17:00".to_string(),
            },
            time_window_days: 7,
            max_per_source: 20,
            freq_days: Vec::new(),
            missing: Vec::new(),
            question: String::new(),
        };

        let mut from_angles = base();
        normalize(&mut from_angles, &[]);
        assert_eq!(
            from_angles.topics,
            vec!["整机厂商与量产", "核心零部件供应链"],
            "主题缺失时应从 angles 截取括号前主词回填"
        );
        assert!(
            !from_angles.missing.iter().any(|item| item == "主题"),
            "有 angles 时不应再提示缺主题"
        );

        let mut from_name = base();
        from_name.angles.clear();
        normalize(&mut from_name, &[]);
        assert_eq!(from_name.topics, vec!["人形机器人行业动向"]);
        assert!(!from_name.missing.iter().any(|item| item == "主题"));
    }

    #[test]
    fn assemble_reduced_brief_preserves_batch_summaries_and_handles_reduce_fallback() {
        let mut written = std::collections::HashMap::new();
        written.insert(
            1,
            BriefBatchItem {
                id: 1,
                topic: "Robotaxi 落地".to_string(),
                summary: "Waymo 扩大旧金山无人车队规模至 2000 辆。".to_string(),
                relation: "核心商业化节点".to_string(),
            },
        );
        written.insert(
            2,
            BriefBatchItem {
                id: 2,
                topic: "端到端架构".to_string(),
                summary: "特斯拉发布 FSD v15 端到端架构更新。".to_string(),
                relation: "关键技术演进".to_string(),
            },
        );
        written.insert(
            3,
            BriefBatchItem {
                id: 3,
                topic: "Robotaxi 落地".to_string(),
                summary: "百度萝卜快跑在武汉实现单车盈亏平衡。".to_string(),
                relation: "国内商业化进展".to_string(),
            },
        );

        // 正常总编汇总（哪怕遗漏 id=3 也应自动补齐）
        let reduced = BriefReduceOutput {
            key_points: vec!["中美 Robotaxi 均迎来规模化临界点".to_string()],
            sections: vec![
                BriefReduceSection {
                    topic: "商业化落地".to_string(),
                    item_ids: vec![1, 999],
                },
                BriefReduceSection {
                    topic: "端到端技术".to_string(),
                    item_ids: vec![2],
                },
            ],
        };
        let digest = assemble_reduced_brief(Some(reduced), &[1, 2, 3], &written, "默认栏目");
        assert_eq!(digest.key_points.len(), 1);
        let total_items: usize = digest.sections.iter().map(|s| s.items.len()).sum();
        assert_eq!(total_items, 3, "假 id 应过滤，遗漏条目应自动补回");

        // 总编汇总失败时（None）应保留全部深度摘要并按建议主题分组
        let fallback = assemble_reduced_brief(None, &[1, 2, 3], &written, "默认栏目");
        assert_eq!(fallback.sections.len(), 2);
        assert!(!fallback.key_points.is_empty());
        assert_eq!(fallback.sections[0].items.len(), 2);
        assert_eq!(
            fallback.sections[0].items[0].summary,
            "Waymo 扩大旧金山无人车队规模至 2000 辆。"
        );
    }
}
