// 批量语义审校重排 + 跨源同事件合并 + 自我反思补搜。
// 降级与"正常过滤导致的空入选"严格区分：只有模型故障 / 非法 JSON / 全假 id 才降级规则排序。

use std::collections::HashSet;

use serde::{Deserialize, Deserializer};
use serde_json::json;

use crate::agent::Candidate;
use crate::llm;
use crate::settings::LlmConfig;
use crate::tasks::TaskConfig;

use super::planner::{arxiv_english_phrases, PlannerProvider};

// ---------- 容错反序列化 ----------

fn de_string<'de, D>(d: D) -> Result<String, D::Error>
where
    D: Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::String(s) => s,
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    })
}

fn de_i64<'de, D>(d: D) -> Result<i64, D::Error>
where
    D: Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::Number(n) => n.as_i64().unwrap_or(0),
        serde_json::Value::String(s) => s.trim().parse().unwrap_or(0),
        _ => 0,
    })
}

fn de_vec_i64<'de, D>(d: D) -> Result<Vec<i64>, D::Error>
where
    D: Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|x| match x {
                serde_json::Value::Number(n) => n.as_i64(),
                serde_json::Value::String(s) => s.trim().parse().ok(),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    })
}

fn de_bool<'de, D>(d: D) -> Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::Bool(b) => b,
        serde_json::Value::String(s) => s == "true" || s == "1",
        serde_json::Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
        _ => false,
    })
}

fn de_rejected<'de, D>(d: D) -> Result<Vec<RejectedItem>, D::Error>
where
    D: Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|x| serde_json::from_value::<RejectedItem>(x).ok())
            .collect(),
        _ => Vec::new(),
    })
}

fn de_selected<'de, D>(d: D) -> Result<Vec<SelectedItem>, D::Error>
where
    D: Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|x| serde_json::from_value::<SelectedItem>(x).ok())
            .collect(),
        _ => Vec::new(),
    })
}

// ---------- 数据结构 ----------

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RejectedItem {
    #[serde(default, deserialize_with = "de_i64")]
    pub id: i64,
    #[serde(default, deserialize_with = "de_string")]
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectedItem {
    #[serde(default, deserialize_with = "de_i64")]
    pub id: i64,
    #[serde(default, deserialize_with = "de_string")]
    pub event_group: String,
    #[serde(default, deserialize_with = "de_vec_i64")]
    pub merged_ids: Vec<i64>,
    #[serde(default, deserialize_with = "de_string")]
    pub recommend_reason: String,
    #[serde(default, deserialize_with = "de_bool")]
    pub is_exploration: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RerankDecision {
    #[serde(default, deserialize_with = "de_rejected")]
    pub rejected: Vec<RejectedItem>,
    #[serde(default, deserialize_with = "de_selected")]
    pub selected: Vec<SelectedItem>,
}

/// 重排最终结果：selected 带合并后的 score_detail，filtered 为需写入 run_items 的 (id, 原因)
#[derive(Debug, Clone)]
pub struct RerankOutcome {
    pub selected: Vec<Candidate>,
    pub filtered: Vec<(i64, String)>,
    /// true 表示模型故障/非法 JSON/全假 id，走了规则降级
    pub degraded: bool,
    /// 降级具体原因（服务调用失败/JSON 解析失败/校验未通过），用于日志与前端进度展示
    pub degrade_reason: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReflectionQuery {
    #[serde(default, deserialize_with = "de_string")]
    pub provider_id: String,
    #[serde(default, deserialize_with = "de_string")]
    pub query: String,
    #[serde(default, deserialize_with = "de_string")]
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReflectionPlan {
    #[serde(default, deserialize_with = "de_reflection_queries")]
    pub queries: Vec<ReflectionQuery>,
}

fn de_reflection_queries<'de, D>(d: D) -> Result<Vec<ReflectionQuery>, D::Error>
where
    D: Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|x| serde_json::from_value::<ReflectionQuery>(x).ok())
            .collect(),
        _ => Vec::new(),
    })
}

// ---------- Prompt ----------

const RERANK_PROMPT: &str = r#"你是 InteBuddy 的情报审校编辑。输入是一个情报任务、生效偏好和一批候选条目（JSON，含 id/title/snippet/source/publishedAt，部分条目带 webFetched=true 表示已抓取原文核验）。
只输出 JSON：
{"rejected":[{"id":123,"reason":"一句简洁中文淘汰原因"}],"selected":[{"id":456,"eventGroup":"事件归组名","mergedIds":[789],"recommendReason":"一句给用户看的中文推荐理由","isExploration":false}]}

规则：
1. selected 按价值与相关性从高到低排序，最多 8 条；id 必须来自输入候选，禁止编造。
2. rejected 放边界噪音、跑题、软文广告，每条给一句人话淘汰原因；同一 id 不能既在 selected 又在 rejected。
3. mergedIds：若多条候选报道同一件事，保留信息最全的一条作主条目 id，其余次要条目 id 放入 mergedIds；mergedIds 不能是主条目自己，也不能是其他 selected 主条目。
4. recommendReason 用一句中文说清"为什么推荐给你"，不超过 30 字。
5. isExploration：仅当该条不完全匹配关键词但质量较高、值得作为延伸阅读时设为 true，其余为 false。（若输入明确要求不留探索位，则全部为 false）
6. eventGroup 用简短中文概括该条所属事件/主题。
7. 严禁为 preferences 中标注【少推/避开】的主题、以及 blocks 中的主题保留或推荐条目；语义审校时若候选主要讨论这些主题，必须放入 rejected 并说明依据（如“命中少推主题：政策”）。标注【多推/偏好】的主题可优先保留。但第 9 条的弱负偏好重大事件豁免优先。
8. 偏好、readingStyle 与 redlines 只用于提升信息密度、过滤低质噪音，绝不能借此收窄话题范围。
9. 【反茧房豁免】若某条是该领域真正重大的行业突破、关键发布或高价值反共识观点，即使触及 preferences 中的弱负偏好（权重绝对值小于 0.15），也应豁免保留，不得仅以“命中少推”为由淘汰。
10. 【破茧探索位】当输入允许探索位时，8 条入选里尽量保留 1 条高质量、跨子领域或不同立场的破茧延伸阅读，把 isExploration 设为 true，并在 recommendReason 中说明它的拓展视角价值（如“补充了对立观点”“提供了跨领域迁移视角”）。
11. 严禁编造日期、数字、链接；只输出 JSON，不要解释或代码块标记。"#;

const REFLECT_PROMPT: &str = r#"你是 InteBuddy 的检索策略反思器。某情报任务首轮检索后有效条目偏少或大多重复。请换角度或放宽维度，给出 1 到 2 条新的检索词建议。
只输出 JSON：
{"queries":[{"providerId":"tavily","query":"新检索词","reason":"一句中文说明为何换这个角度"}]}

规则：
1. 最多 2 条，providerId 必须来自输入可用源 id。
2. 新 query 要与首轮已用查询明显不同（换说法、换子主题、放宽限定），不要原样重复。
3. 中文源用中文词，arXiv 用英文词。
4. 只输出 JSON，不要解释或代码块标记。"#;

// ---------- JSON 容错解析 ----------

fn extract_json(text: &str) -> &str {
    let mut t = text.trim();
    if let Some(rest) = t.strip_prefix("```json") {
        t = rest.trim();
    } else if let Some(rest) = t.strip_prefix("```") {
        t = rest.trim();
    }
    if let Some(rest) = t.strip_suffix("```") {
        t = rest.trim();
    }
    t
}

/// 从模型输出容错解析重排结果：围栏、前后叙述文字、字段异常均兜底
pub fn parse_decision(content: &str) -> Result<RerankDecision, String> {
    let text = extract_json(content);
    if let Ok(d) = serde_json::from_str::<RerankDecision>(text) {
        return Ok(d);
    }
    let start = text.find('{').ok_or("重排结果中未找到 JSON 对象")?;
    let end = text.rfind('}').ok_or("重排结果中未找到 JSON 结束括号")?;
    if end <= start {
        return Err("重排结果 JSON 结构异常".to_string());
    }
    serde_json::from_str::<RerankDecision>(&text[start..=end])
        .map_err(|e| format!("解析重排结果失败: {e}"))
}

/// 从模型输出容错解析反思补搜计划
pub fn parse_reflection(content: &str) -> Result<ReflectionPlan, String> {
    let text = extract_json(content);
    if let Ok(p) = serde_json::from_str::<ReflectionPlan>(text) {
        return Ok(p);
    }
    let start = text.find('{').ok_or("反思结果中未找到 JSON 对象")?;
    let end = text.rfind('}').ok_or("反思结果中未找到 JSON 结束括号")?;
    if end <= start {
        return Err("反思结果 JSON 结构异常".to_string());
    }
    serde_json::from_str::<ReflectionPlan>(&text[start..=end])
        .map_err(|e| format!("解析反思结果失败: {e}"))
}

// ---------- 校验与组装 ----------

const MERGED_REASON: &str = "已合并至同事件主条目";

/// 严格校验模型结果并组装候选：
/// - 假 id 丢弃；入选/淘汰互斥（入选优先）
/// - mergedIds 必须是真实候选 id，排除主条目自身、其他入选主条目，且不跨条目重复引用
/// - 探索位关闭时强制 isExploration=false
/// - 若模型返回了 id 但全部是假 id，判定为故障（degraded=true）
pub fn validate_decision(
    decision: RerankDecision,
    candidates: &[Candidate],
    exploration_enabled: bool,
) -> RerankOutcome {
    let valid_ids: HashSet<i64> = candidates.iter().map(|c| c.id).collect();
    let by_id: std::collections::HashMap<i64, &Candidate> =
        candidates.iter().map(|c| (c.id, c)).collect();

    // 全假 id 判定基准：模型原始返回的任何 id 是否命中真实候选
    let model_selected_ids: Vec<i64> = decision.selected.iter().map(|i| i.id).collect();
    let model_rejected_ids: Vec<i64> = decision.rejected.iter().map(|i| i.id).collect();
    let model_any_id = !model_selected_ids.is_empty() || !model_rejected_ids.is_empty();
    let any_real_id = model_selected_ids
        .iter()
        .chain(model_rejected_ids.iter())
        .any(|id| valid_ids.contains(id));
    let all_fake = model_any_id && !any_real_id;

    // 1) 入选假 id 过滤 + 按 id 去重（保留首次出现顺序）
    let mut selected_raw: Vec<SelectedItem> = Vec::new();
    let mut selected_seen: HashSet<i64> = HashSet::new();
    for item in decision.selected {
        if !valid_ids.contains(&item.id) || !selected_seen.insert(item.id) {
            continue;
        }
        selected_raw.push(item);
    }
    // 代码层强制限制入选最多 8 条（在校验 mergedIds 前截断，避免被截掉的主条目带出合并项）
    selected_raw.truncate(8);
    let selected_main_ids: HashSet<i64> = selected_raw.iter().map(|i| i.id).collect();

    // 2) 淘汰假 id 过滤 + 与入选互斥
    let mut filtered: Vec<(i64, String)> = Vec::new();
    let mut filtered_seen: HashSet<i64> = HashSet::new();
    for rej in decision.rejected {
        if !valid_ids.contains(&rej.id)
            || selected_main_ids.contains(&rej.id)
            || !filtered_seen.insert(rej.id)
        {
            continue;
        }
        let reason = if rej.reason.trim().is_empty() {
            "语义审校判定为边界噪音".to_string()
        } else {
            rej.reason.trim().to_string()
        };
        filtered.push((rej.id, reason));
    }

    // 3) mergedIds 严格校验：真实候选、非自身、非其他主条目、不跨条目重复引用。
    //    先保留 B1 聚类阶段已写入的 mergedIds（不可被模型结果清零），再与模型本次返回的按序合并去重。
    let mut used_secondary: HashSet<i64> = HashSet::new();
    let mut merged_pairs: Vec<(i64, i64)> = Vec::new(); // (secondary_id, main_id)
    let mut clean_selected: Vec<(SelectedItem, Vec<i64>)> = Vec::new();
    for item in selected_raw {
        let existing_merged: Vec<i64> = by_id
            .get(&item.id)
            .and_then(|base| base.detail.get("mergedIds"))
            .and_then(|value| value.as_array())
            .map(|arr| arr.iter().filter_map(|v| v.as_i64()).collect())
            .unwrap_or_default();
        let mut clean_merged: Vec<i64> = Vec::new();
        for mid in existing_merged
            .into_iter()
            .chain(item.merged_ids.iter().copied())
        {
            if mid == item.id
                || !valid_ids.contains(&mid)
                || selected_main_ids.contains(&mid)
                || !used_secondary.insert(mid)
            {
                continue;
            }
            if !clean_merged.contains(&mid) {
                clean_merged.push(mid);
            }
            merged_pairs.push((mid, item.id));
        }
        clean_selected.push((item, clean_merged));
    }

    // 4) 被合并的次要条目写入 filtered（原因固定），并移除此前可能存在的同 id 淘汰项
    for (secondary, _main) in &merged_pairs {
        filtered.retain(|(id, _)| id != secondary);
        filtered.push((*secondary, MERGED_REASON.to_string()));
    }

    // 5) 组装 selected 候选：把审校字段合并进原 score_detail，保留规则分
    let mut selected: Vec<Candidate> = Vec::new();
    let mut exploration_used = false;
    for (item, clean_merged) in clean_selected {
        if let Some(base) = by_id.get(&item.id) {
            let mut c = (*base).clone();
            c.detail["recommendReason"] = json!(item.recommend_reason);
            c.detail["eventGroup"] = json!(item.event_group);
            c.detail["mergedIds"] = json!(clean_merged);
            // 探索位最多 1 条：超出或开关关闭时强制为 false
            let is_exploration = exploration_enabled && item.is_exploration && !exploration_used;
            if is_exploration {
                exploration_used = true;
            }
            c.detail["isExploration"] = json!(is_exploration);
            // 兼容旧键：写入统一的 isExploration，同时保留 exploration 供旧数据/前端读取
            c.detail["exploration"] = json!(is_exploration);
            selected.push(c);
        }
    }

    // 6) 故障判定：全假 id，或候选非空却 selected/filtered 全空（模型返回空对象/字段名写错），
    //    都判定为降级；只有真实候选 id 进了 rejected 导致 filtered 非空才是正常过滤。
    let empty_result = !candidates.is_empty() && selected.is_empty() && filtered.is_empty();
    let degraded = all_fake || empty_result;
    let degrade_reason = if all_fake {
        Some("模型返回的全部条目 id 都不在候选列表中（疑似编造 id）".to_string())
    } else if empty_result {
        Some("模型返回为空对象或字段名不匹配，selected 与 rejected 均为空".to_string())
    } else {
        None
    };
    if degraded {
        crate::logging::warn(&format!("语义重排校验未通过：{}", degrade_reason.as_deref().unwrap_or("未知")));
    }

    RerankOutcome {
        selected,
        filtered,
        degraded,
        degrade_reason,
    }
}

/// 规则降级排序：保留原有 score 排序 + 探索位逻辑，供模型故障时使用。
/// 探索位关闭时不过度预留。
pub fn rule_based_selection(candidates: &[Candidate], exploration_enabled: bool) -> Vec<Candidate> {
    let total_keep = 8.min(candidates.len());
    let keep_count = if exploration_enabled && candidates.len() > 3 {
        total_keep.saturating_sub(1)
    } else {
        total_keep
    };

    let mut picked: Vec<Candidate> = candidates.iter().take(keep_count).cloned().collect();
    if exploration_enabled && candidates.len() > keep_count {
        let mut explore: Option<Candidate> = None;
        for c in candidates.iter().skip(keep_count) {
            let title_hits = c.detail.get("titleHits").and_then(|v| v.as_i64()).unwrap_or(0);
            if title_hits == 0 {
                let mut e = c.clone();
                e.detail["exploration"] = json!(true);
                e.detail["isExploration"] = json!(true);
                explore = Some(e);
                break;
            }
        }
        if explore.is_none() {
            let mut e = candidates[keep_count].clone();
            e.detail["exploration"] = json!(true);
            e.detail["isExploration"] = json!(true);
            explore = Some(e);
        }
        if let Some(e) = explore {
            picked.push(e);
        }
    }
    picked
}

// ---------- LLM 调用 ----------

/// 语义重排只判断主题相关性，不需要全文：摘要最多 250 字 + 补抓正文最多 240 字，
/// 单条候选总文本控制在 500 字以内，显著降低 token 与响应耗时。
fn rerank_snippet(candidate: &Candidate) -> String {
    let summary = truncate(candidate.item.snippet.trim(), 250);
    match candidate
        .enriched_text
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        Some(text) => format!("{summary}\n补抓正文：{}", truncate(text, 240)),
        None => summary,
    }
}

/// 一次调用 DeepSeek 做批量审校重排；返回 (Outcome, 是否降级)
pub async fn rerank_candidates(
    cfg: &LlmConfig,
    task: &TaskConfig,
    prefs_summary: &str,
    reading_style: &str,
    redlines: &str,
    interests: &str,
    candidates: &[Candidate],
    exploration_enabled: bool,
) -> (RerankOutcome, bool) {
    let payload = serde_json::json!(
        candidates
            .iter()
            .map(|c| serde_json::json!({
                "id": c.id,
                "title": c.item.title,
                "snippet": rerank_snippet(c),
                "source": c.item.source,
                "publishedAt": c.item.published_at,
                "webFetched": c.detail.get("webFetched").cloned().unwrap_or(json!(false)),
            }))
            .collect::<Vec<_>>()
    );
    let exploration_hint = if exploration_enabled {
        ""
    } else {
        "\n额外要求：本次禁止设置探索位，所有 selected 的 isExploration 必须为 false。"
    };
    let system = format!(
        "{}{}",
        RERANK_PROMPT,
        exploration_hint
    );
    let user = serde_json::json!({
        "taskName": task.name,
        "topics": task.topics,
        "blocks": task.blocks,
        "preferences": prefs_summary,
        "readingStyle": reading_style,
        "redlines": redlines,
        "interests": interests,
        "candidates": payload,
    })
    .to_string();

    // 降级时统一走这里：记全原因（服务调用失败 / JSON 解析失败 / 校验未通过），
    // 并把原因回传给调用方展示在进度条上，绝不静默吞掉。
    let fallback = |reason: String| {
        crate::logging::warn(&format!("语义重排降级为规则排序，原因：{reason}"));
        (
            RerankOutcome {
                selected: rule_based_selection(candidates, exploration_enabled),
                filtered: Vec::new(),
                degraded: true,
                degrade_reason: Some(reason),
            },
            true,
        )
    };

    match llm::json_completion(cfg, &system, &user).await {
        Ok(content) => match parse_decision(&content) {
            Ok(decision) => {
                let mut outcome = validate_decision(decision, candidates, exploration_enabled);
                if outcome.degraded {
                    let reason = outcome.degrade_reason.clone().unwrap_or_else(|| "校验未通过".to_string());
                    fallback(reason)
                } else {
                    // 记录模型返回的规模，便于核对是否按预期产出
                    crate::logging::info(&format!(
                        "语义重排成功：输入 {} 条候选，入选 {} 条，淘汰/合并 {} 条",
                        candidates.len(), outcome.selected.len(), outcome.filtered.len()
                    ));
                    outcome.degrade_reason = None;
                    (outcome, false)
                }
            }
            Err(e) => {
                // 打印模型原始输出的前 500 字，用于判断是 JSON 格式问题还是内容问题
                crate::logging::warn(&format!(
                    "语义重排失败：模型输出无法解析为 JSON - {e}；原始输出片段：{}",
                    truncate(&content, 500)
                ));
                fallback(format!("模型输出 JSON 解析失败：{e}"))
            }
        },
        Err(e) => {
            // 这里区分服务不可用（网络/超时/HTTP 错误/API Key）与模型内容问题
            crate::logging::warn(&format!("语义重排失败：模型服务调用异常 - {e}"));
            fallback(format!("模型服务调用失败：{e}"))
        }
    }
}

/// 截断字符串（按字符），用于日志片段
fn truncate(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() > max {
        chars[..max].iter().collect::<String>() + "…"
    } else {
        s.to_string()
    }
}

/// 反思补搜：调用模型给出 1-2 条新查询。失败返回 None（调用方跳过补搜）
pub async fn reflect_queries(
    cfg: &LlmConfig,
    task: &TaskConfig,
    first_queries: &[String],
    situation: &str,
    available: &[PlannerProvider],
) -> Option<Vec<ReflectionQuery>> {
    if available.is_empty() {
        return None;
    }
    let providers_json: Vec<serde_json::Value> = available
        .iter()
        .map(|p| json!({ "id": p.id, "languages": p.languages }))
        .collect();
    let user = serde_json::json!({
        "taskName": task.name,
        "topics": task.topics,
        "keywords": task.keywords,
        "firstRoundQueries": first_queries,
        "situation": situation,
        "providers": providers_json,
    })
    .to_string();

    let content = match llm::json_completion(cfg, REFLECT_PROMPT, &user).await {
        Ok(c) => c,
        Err(e) => {
            crate::logging::warn(&format!("反思补搜失败：模型服务调用异常 - {e}"));
            return None;
        }
    };
    let plan = match parse_reflection(&content) {
        Ok(p) => p,
        Err(e) => {
            crate::logging::warn(&format!("反思补搜失败：模型输出 JSON 解析失败 - {e}；原始输出片段：{}", truncate(&content, 500)));
            return None;
        }
    };
    let queries = validate_reflection_queries(plan, available);
    if queries.is_empty() {
        crate::logging::warn("反思补搜：模型返回合法 JSON 但校验后没有任何有效查询（非法信源或 arXiv 清洗后为空）");
        None
    } else {
        Some(queries)
    }
}

/// 反思查询校验：最多 2 条、非法信源丢弃、arXiv 只保留英文短语（清洗后为空则丢弃）。
/// 独立于 LLM 调用的纯函数，便于单元测试。
pub fn validate_reflection_queries(
    plan: ReflectionPlan,
    available: &[PlannerProvider],
) -> Vec<ReflectionQuery> {
    let allowed: HashSet<&str> = available.iter().map(|p| p.id.as_str()).collect();
    let mut queries: Vec<ReflectionQuery> = Vec::new();
    for mut q in plan.queries {
        if queries.len() >= 2 {
            break;
        }
        if !allowed.contains(q.provider_id.as_str()) || q.query.trim().is_empty() {
            continue;
        }
        if q.provider_id == "arxiv" {
            // 复用 planner 的英文短语清洗：中文/非 ASCII 词一律丢弃
            let phrases = arxiv_english_phrases(&q.query);
            let built = crate::providers::arxiv::build_query(&phrases);
            match built {
                Some(valid) => q.query = valid,
                None => continue, // 清洗后无有效英文词，丢弃该条
            }
        }
        queries.push(q);
    }
    queries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::NewItem;
    use crate::providers;

    fn sample_candidate(id: i64) -> Candidate {
        Candidate {
            item: NewItem {
                source: "tavily".to_string(),
                external_id: id.to_string(),
                title: format!("测试条目标题 {id}"),
                url: format!("https://example.com/{id}"),
                url_norm: format!("https://example.com/{id}"),
                title_fp: providers::fingerprint(&format!("测试条目标题 {id}")),
                author: "tester".to_string(),
                published_at: "2026-11-22T08:00:00Z".to_string(),
                snippet: "一段用于测试的摘要内容".to_string(),
            },
            id,
            score: 0.7,
            detail: json!({"authority": 0.75, "titleHits": 1}),
            enriched_text: None,
        }
    }

    #[test]
    fn rerank_prompt_contains_anti_bubble_exemption_and_exploration() {
        assert!(RERANK_PROMPT.contains("【反茧房豁免】"), "缺少反茧房豁免规则");
        assert!(
            RERANK_PROMPT.contains("0.15"),
            "缺少弱负偏好（权重绝对值小于 0.15）豁免阈值"
        );
        assert!(
            RERANK_PROMPT.contains("【破茧探索位】") && RERANK_PROMPT.contains("isExploration"),
            "缺少破茧探索位规则"
        );
        assert!(
            RERANK_PROMPT.contains("绝不能借此收窄话题范围"),
            "缺少偏好不得收窄话题范围的约束"
        );
    }

    #[test]
    fn parse_decision_tolerates_fences_and_bad_fields() {
        let raw = r#"说明如下：
```json
{"rejected":[{"id":1,"reason":"跑题"},{"id":"oops","reason":null}],"selected":[{"id":2,"eventGroup":"某事件","mergedIds":["3"],"recommendReason":"相关","isExploration":"false"}]}
```"#;
        let d = parse_decision(raw).unwrap();
        assert_eq!(d.rejected.len(), 2);
        assert_eq!(d.selected.len(), 1);
        assert_eq!(d.selected[0].merged_ids, vec![3]);
        assert!(!d.selected[0].is_exploration);
    }

    #[test]
    fn validate_filters_fake_ids_and_mutual_exclusion() {
        let candidates = vec![sample_candidate(1), sample_candidate(2), sample_candidate(3)];
        let raw = r#"{"rejected":[{"id":2,"reason":"噪音"},{"id":999,"reason":"假id"}],"selected":[{"id":1,"recommendReason":"好"}]}"#;
        let d = parse_decision(raw).unwrap();
        let out = validate_decision(d, &candidates, true);
        assert_eq!(out.selected.len(), 1);
        assert_eq!(out.selected[0].id, 1);
        // id=2 既在 rejected 又不在 selected，应作为 filtered 保留；假 id 999 丢弃
        assert_eq!(out.filtered.len(), 1);
        assert_eq!(out.filtered[0].0, 2);
        assert!(!out.degraded);
    }

    #[test]
    fn validate_all_fake_ids_marks_degraded() {
        let candidates = vec![sample_candidate(1), sample_candidate(2)];
        let raw = r#"{"rejected":[{"id":999,"reason":"假"}],"selected":[{"id":888,"recommendReason":"假"}]}"#;
        let d = parse_decision(raw).unwrap();
        let out = validate_decision(d, &candidates, true);
        assert!(out.degraded);
        assert!(out.selected.is_empty());
    }

    #[test]
    fn validate_empty_selected_normal_filter_not_degraded() {
        let candidates = vec![sample_candidate(1), sample_candidate(2)];
        let raw = r#"{"rejected":[{"id":1,"reason":"跑题"},{"id":2,"reason":"低质"}],"selected":[]}"#;
        let d = parse_decision(raw).unwrap();
        let out = validate_decision(d, &candidates, true);
        assert!(!out.degraded, "全部 rejected 属正常过滤，不应降级");
        assert!(out.selected.is_empty());
        assert_eq!(out.filtered.len(), 2);
    }

    #[test]
    fn validate_merged_ids_strict_rules() {
        let candidates = vec![
            sample_candidate(1),
            sample_candidate(2),
            sample_candidate(3),
            sample_candidate(4),
        ];
        // 主1 合并 2、3；主4 也想合并 2（重复引用，应被拒）；主条目自身 1 也应被排除
        let raw = r#"{"rejected":[],"selected":[
            {"id":1,"eventGroup":"E1","mergedIds":[1,2,3,999],"recommendReason":"r1"},
            {"id":4,"eventGroup":"E2","mergedIds":[2,3],"recommendReason":"r2"}
        ]}"#;
        let d = parse_decision(raw).unwrap();
        let out = validate_decision(d, &candidates, true);
        assert_eq!(out.selected.len(), 2);
        let e1 = out.selected.iter().find(|c| c.id == 1).unwrap();
        let merged = e1.detail["mergedIds"].as_array().unwrap();
        let merged_ids: Vec<i64> = merged.iter().map(|v| v.as_i64().unwrap()).collect();
        assert_eq!(merged_ids, vec![2, 3]); // 排除自身 1、假 id 999
        let e4 = out.selected.iter().find(|c| c.id == 4).unwrap();
        assert_eq!(e4.detail["mergedIds"].as_array().unwrap().len(), 0); // 2、3 已被引用
        // 被合并的 2、3 应写入 filtered，原因为"已合并至同事件主条目"
        assert!(out.filtered.iter().all(|(_, r)| r == MERGED_REASON));
        assert_eq!(out.filtered.len(), 2);
    }

    #[test]
    fn validate_preserves_clustered_merged_ids_and_merges_model_ids() {
        // B1 聚类阶段已把次要条目 2 写入主候选 detail["mergedIds"]
        let mut main = sample_candidate(1);
        main.detail["mergedIds"] = json!([2]);
        let candidates = vec![
            main,
            sample_candidate(2),
            sample_candidate(3),
            sample_candidate(4),
        ];
        // 模型只返回 3（并重复带上了 2），不得把聚类得到的 2 清零
        let raw = r#"{"rejected":[],"selected":[
            {"id":1,"eventGroup":"E","mergedIds":[3,2],"recommendReason":"r"}
        ]}"#;
        let d = parse_decision(raw).unwrap();
        let out = validate_decision(d, &candidates, true);
        assert_eq!(out.selected.len(), 1);
        let merged: Vec<i64> = out.selected[0].detail["mergedIds"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_i64())
            .collect();
        assert_eq!(
            merged,
            vec![2, 3],
            "聚类 mergedIds 不得被清零，且需与模型结果按序去重合并"
        );
        // 2、3 均应记录为已合并的过滤项
        assert_eq!(out.filtered.len(), 2);
        assert!(out.filtered.iter().all(|(_, reason)| reason == MERGED_REASON));
    }

    #[test]
    fn validate_exploration_disabled_forces_false() {
        let candidates = vec![sample_candidate(1)];
        let raw = r#"{"rejected":[],"selected":[{"id":1,"recommendReason":"r","isExploration":true}]}"#;
        let d = parse_decision(raw).unwrap();
        let out = validate_decision(d, &candidates, false);
        assert_eq!(out.selected[0].detail["isExploration"], json!(false));
        assert_eq!(out.selected[0].detail["exploration"], json!(false));
    }

    #[test]
    fn validate_keeps_rule_scores_when_merging_fields() {
        let candidates = vec![sample_candidate(1)];
        let raw = r#"{"rejected":[],"selected":[{"id":1,"eventGroup":"E","recommendReason":"r"}]}"#;
        let d = parse_decision(raw).unwrap();
        let out = validate_decision(d, &candidates, true);
        let c = &out.selected[0];
        assert_eq!(c.detail["authority"], json!(0.75));
        assert_eq!(c.detail["titleHits"], json!(1));
        assert_eq!(c.detail["eventGroup"], json!("E"));
        assert_eq!(c.detail["recommendReason"], json!("r"));
    }

    #[test]
    fn rule_based_respects_exploration_toggle() {
        let mut candidates: Vec<Candidate> = (1..=6)
            .map(|id| {
                let mut c = sample_candidate(id);
                c.detail["titleHits"] = json!(1);
                c
            })
            .collect();
        candidates[4].detail["titleHits"] = json!(0);

        let with = rule_based_selection(&candidates, true);
        assert_eq!(with.len(), 8.min(candidates.len()));
        assert!(with.iter().any(|c| c.detail.get("isExploration") == Some(&json!(true))));

        let without = rule_based_selection(&candidates, false);
        assert_eq!(without.len(), 8.min(candidates.len()));
        assert!(without.iter().all(|c| c.detail.get("isExploration").is_none()));
    }

    #[test]
    fn validate_empty_result_marks_degraded() {
        let candidates = vec![sample_candidate(1), sample_candidate(2)];
        // 模型返回空对象（字段名写错）→ selected/filtered 全空 → 降级
        let raw = r#"{"foo":"bar"}"#;
        let d = parse_decision(raw).unwrap();
        let out = validate_decision(d, &candidates, true);
        assert!(out.degraded, "候选非空但结果全空应判定降级");
        assert!(out.selected.is_empty());

        // 候选为空时不算故障
        let raw2 = r#"{"rejected":[],"selected":[]}"#;
        let d2 = parse_decision(raw2).unwrap();
        let out2 = validate_decision(d2, &[], true);
        assert!(!out2.degraded, "候选为空时不算故障");
    }

    #[test]
    fn validate_caps_selected_at_eight_and_exploration_at_one() {
        let candidates: Vec<Candidate> = (1..=12).map(sample_candidate).collect();
        // 12 条全部入选且全部标探索位
        let sel: Vec<String> = (1..=12)
            .map(|id| format!(r#"{{"id":{id},"recommendReason":"r","isExploration":true}}"#))
            .collect();
        let raw = format!(r#"{{"rejected":[],"selected":[{}]}}"#, sel.join(","));
        let d = parse_decision(&raw).unwrap();
        let out = validate_decision(d, &candidates, true);
        assert_eq!(out.selected.len(), 8, "selected 最多 8 条");
        let exploration_count = out
            .selected
            .iter()
            .filter(|c| c.detail.get("isExploration") == Some(&json!(true)))
            .count();
        assert_eq!(exploration_count, 1, "探索位最多 1 条");
    }

    fn sample_available() -> Vec<PlannerProvider> {
        vec![
            PlannerProvider {
                id: "tavily".to_string(),
                name: "Tavily".to_string(),
                languages: vec!["zh".to_string(), "en".to_string()],
                supports_domain_filter: true,
            },
            PlannerProvider {
                id: "arxiv".to_string(),
                name: "arXiv".to_string(),
                languages: vec!["en".to_string()],
                supports_domain_filter: false,
            },
        ]
    }

    #[test]
    fn parse_reflection_tolerates_fences_and_bad_fields() {
        let raw = "说明：\n```json\n{\"queries\":[{\"providerId\":\"tavily\",\"query\":\"固态电池 量产\",\"reason\":\"换角度\"},{\"providerId\":\"arxiv\",\"query\":123}]}\n```";
        let plan = parse_reflection(raw).unwrap();
        assert_eq!(plan.queries.len(), 2);
        assert_eq!(plan.queries[0].query, "固态电池 量产");
        assert_eq!(plan.queries[1].query, "123");
    }

    #[test]
    fn validate_reflection_filters_illegal_and_cleans_arxiv() {
        let raw = r#"{"queries":[
            {"providerId":"tavily","query":"换角度的词"},
            {"providerId":"unknown","query":"非法源"},
            {"providerId":"arxiv","query":"固态电池 large language model 量产"},
            {"providerId":"arxiv","query":"纯中文词"},
            {"providerId":"exa","query":"第三条超限"}
        ]}"#;
        let plan = parse_reflection(raw).unwrap();
        let queries = validate_reflection_queries(plan, &sample_available());
        assert_eq!(queries.len(), 2, "最多 2 条且非法源/纯中文 arXiv 被丢弃");
        assert_eq!(queries[0].provider_id, "tavily");
        assert_eq!(queries[1].provider_id, "arxiv");
        // arXiv 查询只保留英文短语
        assert!(queries[1].query.contains("large language model"));
        assert!(!queries[1].query.contains("固态电池"));
        assert!(queries[1].query.contains("all:\""));
    }
}
