// 批量语义审校重排 + 跨源同事件合并 + 自我反思补搜。
// 降级与"正常过滤导致的空入选"严格区分：只有模型故障 / 非法 JSON / 全假 id 才降级规则排序。

use std::collections::HashSet;

use serde::{Deserialize, Deserializer};
use serde_json::json;

use crate::agent::Candidate;
use crate::llm;
use crate::settings::LlmConfig;
use crate::tasks::TaskConfig;

use super::planner::{PlannerProvider, arxiv_english_phrases};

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

fn de_vec_string<'de, D>(d: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let v = serde_json::Value::deserialize(d)?;
    Ok(match v {
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|x| match x {
                serde_json::Value::String(s) => Some(s),
                serde_json::Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .collect(),
        serde_json::Value::String(s) if !s.trim().is_empty() => vec![s],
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
    /// 信源层级：primary（一手发布）/ paper（论文原文）/ news（一线报道）/ community（社区观点）
    #[serde(default, deserialize_with = "de_string")]
    pub source_tier: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RerankDecision {
    #[serde(default, deserialize_with = "de_rejected")]
    pub rejected: Vec<RejectedItem>,
    #[serde(default, deserialize_with = "de_selected")]
    pub selected: Vec<SelectedItem>,
    /// 任务 angles 中当前候选中 0 命中或缺乏一手实质信息的维度
    #[serde(default, deserialize_with = "de_vec_string")]
    pub missing_angles: Vec<String>,
    /// 定向补搜查询（换维度补搜 / 重大事件追一手）
    #[serde(default, deserialize_with = "de_reflection_queries")]
    pub follow_up_queries: Vec<ReflectionQuery>,
    /// 点名需要抓原文精读的主条目 id
    #[serde(default, deserialize_with = "de_vec_i64")]
    pub deep_read_ids: Vec<i64>,
}

/// 重排最终结果：selected 带合并后的 score_detail，filtered 为需写入 run_items 的 (id, 原因)
#[derive(Debug, Clone, Default)]
pub struct RerankOutcome {
    pub selected: Vec<Candidate>,
    pub filtered: Vec<(i64, String)>,
    /// true 表示模型故障/非法 JSON/全假 id，走了规则降级
    pub degraded: bool,
    /// 降级具体原因（服务调用失败/JSON 解析失败/校验未通过），用于日志与前端进度展示
    pub degrade_reason: Option<String>,
    /// 缺口诊断：当前候选中缺失的任务关注维度
    pub missing_angles: Vec<String>,
    /// 模型给出的定向补搜查询
    pub follow_up_queries: Vec<ReflectionQuery>,
    /// 需要抓原文精读的 selected 主条目 id
    pub deep_read_ids: Vec<i64>,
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

const RERANK_BATCH_PROMPT: &str = r#"你是 InteBuddy 的情报初审编辑。输入是任务背景和本批 6-12 条候选条目（JSON，含 id/title/snippet/source/author/publishedAt）。
本步只负责快速初审：淘汰明显噪音与红线条目，选出本批最有价值的最多 7 条晋级终审，并标出信源层级与事件归组。不要输出 missingAngles 或 deepReadIds。
只输出 JSON：
{"rejected":[{"id":123,"reason":"精简淘汰原因"}],"selected":[{"id":456,"eventGroup":"事件归组名","mergedIds":[789],"recommendReason":"一句中文推荐理由","sourceTier":"news"}]}

规则：
1. selected 按价值与相关性从高到低排序，最多 7 条；id 必须来自输入候选，禁止编造。
2. 【新闻与一手消息优先】优先保留一手发布、官方公告与一线媒体行业新闻；学术论文（paper）本批最多留 2 条，无新增事实的二手整合、盘点搬运或情绪帖默认淘汰或降权。
3. 【同事件合并一手为主】本批内若多条报道同一事件，必须选一手源/一线新闻作主条目 id，社区转述放入 mergedIds 或淘汰。
4. sourceTier 只能取 primary（一手发布）/ paper（论文原文）/ news（一线报道）/ community（社区观点）之一。
5. rejected 仅用于明显噪音、跑题、广告或命中红线/【少推/避开】主题的条目，原因不超过 12 字；弱负偏好重大突破可豁免。
6. recommendReason 不超过 30 字；只输出 JSON，不要解释或代码块标记。"#;

const RERANK_PROMPT: &str = r#"你是 InteBuddy 的情报审校编辑。输入是一个情报任务、生效偏好和一批候选条目（JSON，含 id/title/snippet/source/author/publishedAt，部分条目带 webFetched=true 表示已抓取原文核验）。
本步只负责四件事：精选、精简 rejected、标出缺失维度、点名精读条目。补搜查询由后续独立步骤生成，本步不要输出任何补搜查询。
只输出 JSON：
{"rejected":[{"id":123,"reason":"精简淘汰原因"}],"selected":[{"id":456,"eventGroup":"事件归组名","mergedIds":[789],"recommendReason":"一句给用户看的中文推荐理由","isExploration":false,"sourceTier":"news"}],"missingAngles":["缺失的关注维度"],"deepReadIds":[456]}

规则：
1. selected 按价值与相关性从高到低排序，目标 10 条左右（最多 10 条）；id 必须来自输入候选，禁止编造。
2. 【新闻一手为主、论文与社区限额】行业新闻、官方发布、商业化与产品动态（primary / news）为简报绝对主力（当候选充足时建议占 6-8 席）：
   - 学术论文（paper / arXiv）仅精选最具代表性的新技术突破，最多占 2 席（除非非论文候选不足）；
   - 社区观点（community / 知乎）仅在提供独特技术拆解或一线洞察时保留，最多占 2 席（当非社区候选充足时）；无新增事实的二手整合、盘点搬运或情绪帖默认淘汰。
3. 【同事件跨源合并强制一手为主】若多条候选报道同一件事，当同时命中一手新闻/官方 RSS/论文与知乎等社区转述时，必须选择一手源或一线新闻作为主条目 id，社区转述条目归入 mergedIds 或直接淘汰，严禁以二手社区帖为主条目去合并一手报道。mergedIds 不能是主条目自己，也不能是其他 selected 主条目。
4. sourceTier：为每条 selected 标注信源层级，只能取以下四个值之一：
   - primary：一手发布（官方博客、官方公告、开源仓库发布、一手 RSS）
   - paper：论文原文（arXiv 等学术论文）
   - news：一线报道（财联社、路透、TechCrunch、Bright Data / Google 新闻等权威媒体首发报道）
   - community：社区观点（知乎问答、论坛讨论、个人二次解读）
5. rejected 仅用于明显噪音、跑题、软文广告、无增量二手搬运或命中红线的条目，每条给一句不超过 12 字的精简淘汰原因；常规未入选的次要信息不必逐条写入 rejected 凑数；同一 id 不能既在 selected 又在 rejected。
6. recommendReason 用一句中文说清"为什么推荐给你"，不超过 30 字。
7. isExploration：仅当该条不完全匹配关键词但质量较高、值得作为延伸阅读时设为 true，其余为 false。（若输入明确要求不留探索位，则全部为 false）
8. eventGroup 用简短中文概括该条所属事件/主题。
9. 严禁为 preferences 中标注【少推/避开】的主题、以及 blocks 中的主题保留或推荐条目；语义审校时若候选主要讨论这些主题，必须放入 rejected 并说明依据（如“命中少推主题：政策”）。标注【多推/偏好】的主题可优先保留。但第 11 条的弱负偏好重大事件豁免优先。
10. 偏好、readingStyle 与 redlines 只用于提升信息密度、过滤低质噪音，绝不能借此收窄话题范围。
11. 【反茧房豁免】若某条是该领域真正重大的行业突破、关键发布或高价值反共识观点，即使触及 preferences 中的弱负偏好（权重绝对值小于 0.15），也应豁免保留，不得仅以“命中少推”为由淘汰。
12. 【破茧探索位】当输入允许探索位时，10 条入选里尽量保留 1 条高质量、跨子领域或不同立场的破茧延伸阅读，把 isExploration 设为 true，并在 recommendReason 中说明它的拓展视角价值（如“补充了对立观点”“提供了跨领域迁移视角”）。
13. missingAngles：对照输入 angles，指出哪些关注维度在候选中 0 命中或只有二手泛泛信息、缺乏一手实质内容；没有缺失就给空数组。
14. deepReadIds：从本次 selected 主条目里点名最多 5 条"标题重要或涉及核心数据，但当前摘要偏短 / 截断 / 缺关键细节"的条目 id，供后续撰稿前抓原文精读；不要点名 arxiv 条目。
15. 严禁编造日期、数字、链接；只输出 JSON，不要解释或代码块标记。"#;

const REFLECT_PROMPT: &str = r#"你是 InteBuddy 的检索策略反思器。某情报任务首轮检索后有效条目偏少、缺少某些关注维度，或重大事件只命中了知乎等社区二手讨论、缺乏一手报道。请给出最多 3 条定向补充查询。
只输出 JSON：
{"queries":[{"providerId":"tavily","query":"新检索词","reason":"一句中文说明为何换这个角度"}]}

规则：
1. 最多 3 条，providerId 必须来自输入可用源 id，query 不得为空。
2. 新 query 要与首轮已用查询明显不同（换说法、换子主题、放宽限定），不要原样重复。
3. 优先对准 missingAngles（缺失的关注维度）换维度或换源补搜；若首轮重要事件只命中知乎社区讨论或二手快讯、缺乏一手报道，必须优先向可用的 brightdata、google_news、tavily、exa 或 arxiv 定向追查该事件的官方发布、论文原文或一线媒体首发。
4. 【信源专长分工】学术论文/预印本补搜只分配给 arxiv；给 brightdata、google_news、tavily、exa 的补搜必须聚焦行业新闻、厂商官方公告、产品发布或商业化进展，严禁把 "arXiv" / "paper" 学术论文查询分配给 tavily 或 exa。
5. 中文源用中文词，arXiv 用英文词；给 brightdata 与 google_news 的检索词保持 2-4 个核心短语，不要用长串逗号或 AND。
6. 严禁为 blocks（屏蔽词）与 preferences 中【少推/避开】的主题生成任何检索词；也不要因为 userProfile 把跨领域任务掰偏。
7. 参考 today 的当前日期设计时效表达，避免过时年份。
8. 只输出 JSON，不要解释或代码块标记。"#;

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
/// 每期简报目标入选上限（新闻一手为主，论文与社区各限 2 席）
pub const MAX_SELECTED: usize = 10;
const MAX_PAPER_SLOTS: usize = 2;
const MAX_COMMUNITY_SLOTS: usize = 2;

/// 按信源自动兜底映射 sourceTier，兼容规则降级与历史简报
pub fn default_source_tier(source: &str) -> &'static str {
    match source {
        "arxiv" => "paper",
        "rss" => "primary",
        "brightdata" | "google_news" | "tavily" | "exa" => "news",
        "zhihu_site" | "zhihu_global" => "community",
        _ => "news",
    }
}

fn normalize_source_tier(raw: &str, source: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "primary" => "primary",
        "paper" => "paper",
        "news" => "news",
        "community" => "community",
        _ => default_source_tier(source),
    }
}

/// 严格校验模型结果并组装候选：
/// - 假 id 丢弃；入选/淘汰互斥（入选优先）
/// - mergedIds 必须是真实候选 id，排除主条目自身、其他入选主条目，且不跨条目重复引用
/// - 探索位关闭时强制 isExploration=false
/// - 若模型返回了 id 但全部是假 id，判定为故障（degraded=true）
pub fn validate_decision(
    decision: RerankDecision,
    candidates: &[Candidate],
    exploration_enabled: bool,
    available: &[PlannerProvider],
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
    // 代码层强制限制入选最多 10 条（在校验 mergedIds 前截断，避免被截掉的主条目带出合并项）
    selected_raw.truncate(MAX_SELECTED);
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
        // 本地聚类已产出的 mergedIds 可信：次要条目可能已不在 candidates 中，
        // 因此不做 valid_ids 校验，也不重复写入 filtered（已在 runner 聚类阶段记录）。
        for mid in existing_merged {
            if mid == item.id || selected_main_ids.contains(&mid) || !used_secondary.insert(mid) {
                continue;
            }
            if !clean_merged.contains(&mid) {
                clean_merged.push(mid);
            }
        }
        // 模型本次新返回的 mergedIds 保持严格校验，并记为已合并的过滤项
        for mid in item.merged_ids.iter().copied() {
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
            c.detail["sourceTier"] =
                json!(normalize_source_tier(&item.source_tier, &base.item.source));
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
        crate::logging::warn(&format!(
            "语义重排校验未通过：{}",
            degrade_reason.as_deref().unwrap_or("未知")
        ));
    }

    // 7) 缺口诊断与精读点名：followUpQueries 复用信源/arXiv 校验（上限 3 条），
    //    deepReadIds 只保留本次有效 selected 主条目中的非 arXiv 网页条目。
    let missing_angles: Vec<String> = decision
        .missing_angles
        .into_iter()
        .map(|angle| angle.trim().to_string())
        .filter(|angle| !angle.is_empty())
        .collect();
    let follow_up_queries = validate_supplementary_queries(
        ReflectionPlan {
            queries: decision.follow_up_queries,
        },
        available,
        3,
    );
    let mut deep_read_ids: Vec<i64> = Vec::new();
    for id in decision.deep_read_ids {
        if deep_read_ids.len() >= 5 {
            break;
        }
        if deep_read_ids.contains(&id) {
            continue;
        }
        let Some(candidate) = selected.iter().find(|c| c.id == id) else {
            continue;
        };
        if candidate.item.source == "arxiv" {
            continue;
        }
        let url = candidate.item.url.trim().to_ascii_lowercase();
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            continue;
        }
        deep_read_ids.push(id);
    }

    RerankOutcome {
        selected,
        filtered,
        degraded,
        degrade_reason,
        missing_angles,
        follow_up_queries,
        deep_read_ids,
    }
}

/// 规则降级排序：保留原有 score 排序 + 探索位逻辑，供模型故障时使用。
/// 每期目标最多 10 条；当新闻/一手候选充足时，学术论文（paper）与社区观点（community）各最多占 2 席，
/// 避免降级时论文或社区二手讨论挤占行业新闻主体。
pub fn rule_based_selection(candidates: &[Candidate], exploration_enabled: bool) -> Vec<Candidate> {
    let total_keep = MAX_SELECTED.min(candidates.len());
    let keep_count = if exploration_enabled && candidates.len() > 3 {
        total_keep.saturating_sub(1)
    } else {
        total_keep
    };

    let non_community_total = candidates
        .iter()
        .filter(|c| default_source_tier(&c.item.source) != "community")
        .count();
    let non_paper_total = candidates
        .iter()
        .filter(|c| default_source_tier(&c.item.source) != "paper")
        .count();
    let cap_community = non_community_total >= 4;
    let cap_paper = non_paper_total >= 4;

    let mut picked: Vec<Candidate> = Vec::with_capacity(total_keep);
    let mut picked_ids: HashSet<i64> = HashSet::new();
    let mut community_count = 0usize;
    let mut paper_count = 0usize;

    for c in candidates {
        if picked.len() >= keep_count {
            break;
        }
        let tier = default_source_tier(&c.item.source);
        if cap_community && tier == "community" && community_count >= MAX_COMMUNITY_SLOTS {
            continue;
        }
        if cap_paper && tier == "paper" && paper_count >= MAX_PAPER_SLOTS {
            continue;
        }
        if tier == "community" {
            community_count += 1;
        } else if tier == "paper" {
            paper_count += 1;
        }
        picked_ids.insert(c.id);
        picked.push(c.clone());
    }
    // 兜底：若受论文/社区限额后仍未填满 keep_count，再补回剩余高分项
    if picked.len() < keep_count {
        for c in candidates {
            if picked.len() >= keep_count {
                break;
            }
            if picked_ids.insert(c.id) {
                picked.push(c.clone());
            }
        }
    }

    if exploration_enabled && candidates.len() > picked.len() && picked.len() < total_keep {
        let mut explore: Option<Candidate> = None;
        let can_pick_explore = |c: &Candidate, comm_cnt: usize, pap_cnt: usize| -> bool {
            let tier = default_source_tier(&c.item.source);
            if cap_community && tier == "community" && comm_cnt >= MAX_COMMUNITY_SLOTS {
                return false;
            }
            if cap_paper && tier == "paper" && pap_cnt >= MAX_PAPER_SLOTS {
                return false;
            }
            true
        };
        for c in candidates {
            if picked_ids.contains(&c.id) || !can_pick_explore(c, community_count, paper_count) {
                continue;
            }
            let title_hits = c
                .detail
                .get("titleHits")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            if title_hits == 0 {
                let mut e = c.clone();
                e.detail["exploration"] = json!(true);
                e.detail["isExploration"] = json!(true);
                explore = Some(e);
                break;
            }
        }
        if explore.is_none() {
            for c in candidates {
                if picked_ids.contains(&c.id) || !can_pick_explore(c, community_count, paper_count)
                {
                    continue;
                }
                let mut e = c.clone();
                e.detail["exploration"] = json!(true);
                e.detail["isExploration"] = json!(true);
                explore = Some(e);
                break;
            }
        }
        if explore.is_none() {
            if let Some(c) = candidates.iter().find(|c| !picked_ids.contains(&c.id)) {
                let mut e = c.clone();
                e.detail["exploration"] = json!(true);
                e.detail["isExploration"] = json!(true);
                explore = Some(e);
            }
        }
        if let Some(e) = explore {
            picked.push(e);
        }
    }
    for c in &mut picked {
        c.detail["sourceTier"] = json!(default_source_tier(&c.item.source));
    }
    picked
}

// ---------- LLM 调用 ----------

/// 语义重排只判断主题相关性，不需要全文：首次摘要最多 140 字 + 补抓正文最多 240 字，
/// 重试时摘要压缩到 100 字；流式请求空闲 35 秒、总超时 150 秒。
fn rerank_snippet(candidate: &Candidate, summary_limit: usize) -> String {
    let summary = truncate(candidate.item.snippet.trim(), summary_limit);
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

#[allow(clippy::too_many_arguments)]
async fn request_decision_with_timeout(
    cfg: &LlmConfig,
    system: &str,
    task: &TaskConfig,
    prefs_summary: &str,
    reading_style: &str,
    redlines: &str,
    interests: &str,
    candidates: &[Candidate],
    today: &str,
    summary_limit: usize,
    idle_timeout_secs: u64,
    total_timeout_secs: u64,
    include_stage_a_hints: bool,
) -> Result<RerankDecision, String> {
    let payload = serde_json::json!(
        candidates
            .iter()
            .map(|c| {
                let mut item = serde_json::json!({
                    "id": c.id,
                    "title": c.item.title,
                    "snippet": rerank_snippet(c, summary_limit),
                    "source": c.item.source,
                    "author": c.item.author,
                    "publishedAt": c.item.published_at,
                    "webFetched": c.detail.get("webFetched").cloned().unwrap_or(json!(false)),
                });
                if include_stage_a_hints {
                    if let Some(obj) = item.as_object_mut() {
                        if let Some(v) = c
                            .detail
                            .get("eventGroup")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                        {
                            obj.insert("eventGroup".to_string(), json!(v));
                        }
                        if let Some(v) = c
                            .detail
                            .get("sourceTier")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                        {
                            obj.insert("sourceTier".to_string(), json!(v));
                        }
                        if let Some(v) = c
                            .detail
                            .get("recommendReason")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                        {
                            obj.insert("recommendReason".to_string(), json!(v));
                        }
                    }
                }
                item
            })
            .collect::<Vec<_>>()
    );
    let user = serde_json::json!({
        "taskName": task.name,
        "goal": task.goal,
        "angles": task.angles,
        "topics": task.topics,
        "blocks": task.blocks,
        "today": today,
        "preferences": prefs_summary,
        "readingStyle": reading_style,
        "redlines": redlines,
        "interests": interests,
        "candidates": payload,
    })
    .to_string();

    // 流式接收 + 空闲/总超时：长 JSON 或推理模型持续吐字期间不会被硬超时提前掐断
    let content =
        llm::json_completion_stream(cfg, system, &user, idle_timeout_secs, total_timeout_secs)
            .await?;
    parse_decision(&content)
}

/// 交错切分候选为 2 批，保证两批在分数排序与信源构成上都保持均衡
pub fn interleave_split(candidates: &[Candidate]) -> (Vec<Candidate>, Vec<Candidate>) {
    let mut a = Vec::with_capacity(candidates.len().div_ceil(2));
    let mut b = Vec::with_capacity(candidates.len() / 2);
    for (idx, item) in candidates.iter().enumerate() {
        if idx % 2 == 0 {
            a.push(item.clone());
        } else {
            b.push(item.clone());
        }
    }
    (a, b)
}

/// 当 Stage B 全局终审失败但 Stage A 分批初审已有结果时，保留初审的语义精选结果而非全盘退回原始规则排序
fn build_stage_a_fallback_outcome(
    finalists: Vec<Candidate>,
    filtered: Vec<(i64, String)>,
    exploration_enabled: bool,
) -> RerankOutcome {
    let mut sorted = finalists;
    sorted.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut selected = rule_based_selection(&sorted, exploration_enabled);
    for c in &mut selected {
        if c.detail
            .get("sourceTier")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().is_empty())
            .unwrap_or(true)
        {
            c.detail["sourceTier"] = json!(default_source_tier(&c.item.source));
        }
    }
    let selected_ids: HashSet<i64> = selected.iter().map(|c| c.id).collect();
    let mut clean_filtered = Vec::new();
    let mut seen_filtered = HashSet::new();
    for (id, reason) in filtered {
        if !selected_ids.contains(&id) && seen_filtered.insert(id) {
            clean_filtered.push((id, reason));
        }
    }
    RerankOutcome {
        selected,
        filtered: clean_filtered,
        degraded: false,
        degrade_reason: None,
        ..Default::default()
    }
}

/// 批量审校重排（无进度回调兼容封装）
#[allow(clippy::too_many_arguments, dead_code)]
pub async fn rerank_candidates(
    cfg: &LlmConfig,
    task: &TaskConfig,
    prefs_summary: &str,
    reading_style: &str,
    redlines: &str,
    interests: &str,
    candidates: &[Candidate],
    exploration_enabled: bool,
    today: &str,
    available: &[PlannerProvider],
) -> (RerankOutcome, bool) {
    rerank_candidates_with_progress(
        cfg,
        task,
        prefs_summary,
        reading_style,
        redlines,
        interests,
        candidates,
        exploration_enabled,
        today,
        available,
        |_, _| {},
    )
    .await
}

/// 批量审校重排（带实时子阶段心跳回调）：返回 (Outcome, 是否降级)。
/// - 候选 <= 10 条：单次流式审校（失败降载重试 1 次）；
/// - 候选 > 10 条（常规 16-24 条）：自动走「2 批并发初审 → 轻量全局终审」Map-Reduce 架构，
///   每批完成时即时触发 on_stage，消除长耗时黑盒等待。
#[allow(clippy::too_many_arguments)]
pub async fn rerank_candidates_with_progress<F>(
    cfg: &LlmConfig,
    task: &TaskConfig,
    prefs_summary: &str,
    reading_style: &str,
    redlines: &str,
    interests: &str,
    candidates: &[Candidate],
    exploration_enabled: bool,
    today: &str,
    available: &[PlannerProvider],
    mut on_stage: F,
) -> (RerankOutcome, bool)
where
    F: FnMut(&str, Vec<crate::agent::RunTraceItem>),
{
    use crate::agent::RunTraceItem;

    let exploration_hint = if exploration_enabled {
        ""
    } else {
        "\n额外要求：本次禁止设置探索位，所有 selected 的 isExploration 必须为 false。"
    };
    let system = format!("{}{}", RERANK_PROMPT, exploration_hint);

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
                ..Default::default()
            },
            true,
        )
    };

    // 候选 > 10 条：采用 2 批并发初审（Map）→ 轻量全局终审（Reduce）
    if candidates.len() > 10 {
        let (batch_a, batch_b) = interleave_split(candidates);
        let stage_a_started = std::time::Instant::now();
        let mut stage_items = vec![
            RunTraceItem::new(
                Some("初审 批1"),
                format!("{} 条候选", batch_a.len()),
                Some("审校中…"),
                Some("muted"),
            ),
            RunTraceItem::new(
                Some("初审 批2"),
                format!("{} 条候选", batch_b.len()),
                Some("审校中…"),
                Some("muted"),
            ),
            RunTraceItem::new(
                Some("全局终审"),
                "等待两批初审汇合",
                Some("排队中"),
                Some("muted"),
            ),
        ];
        on_stage(
            &format!("正在并发分批初审（2 批，共 {} 条候选）", candidates.len()),
            stage_items.clone(),
        );

        let mut join_set = tokio::task::JoinSet::new();
        for (idx, batch) in [(0usize, batch_a.clone()), (1usize, batch_b.clone())] {
            let cfg_c = cfg.clone();
            let task_c = task.clone();
            let prefs_c = prefs_summary.to_string();
            let style_c = reading_style.to_string();
            let red_c = redlines.to_string();
            let int_c = interests.to_string();
            let today_c = today.to_string();
            join_set.spawn(async move {
                let started = std::time::Instant::now();
                let res = request_decision_with_timeout(
                    &cfg_c,
                    RERANK_BATCH_PROMPT,
                    &task_c,
                    &prefs_c,
                    &style_c,
                    &red_c,
                    &int_c,
                    &batch,
                    &today_c,
                    110,
                    35,
                    100,
                    false,
                )
                .await;
                (idx, batch, res, started.elapsed().as_secs_f64())
            });
        }

        let mut results: [Option<(Vec<Candidate>, Result<RerankDecision, String>, f64)>; 2] =
            [None, None];
        let mut finished_batches = 0usize;
        while let Some(joined) = join_set.join_next().await {
            if let Ok((idx, batch, res, secs)) = joined {
                finished_batches += 1;
                let preview = match &res {
                    Ok(dec) => RunTraceItem::new(
                        Some(if idx == 0 {
                            "初审 批1"
                        } else {
                            "初审 批2"
                        }),
                        format!("{} 条候选", batch.len()),
                        Some(format!(
                            "晋级 {} 条 · {:.1}s",
                            dec.selected.len().min(7),
                            secs
                        )),
                        Some("ok"),
                    ),
                    Err(_) => RunTraceItem::new(
                        Some(if idx == 0 {
                            "初审 批1"
                        } else {
                            "初审 批2"
                        }),
                        format!("{} 条候选", batch.len()),
                        Some(format!("异常回退规则前 6 · {:.1}s", secs)),
                        Some("warn"),
                    ),
                };
                stage_items[idx] = preview;
                results[idx] = Some((batch, res, secs));
                if finished_batches == 1 {
                    on_stage(
                        &format!("分批初审已完成 1/2 批（{:.1}s），等待另一批汇合…", secs),
                        stage_items.clone(),
                    );
                }
            }
        }

        let mut finalists: Vec<Candidate> = Vec::new();
        let mut stage_a_filtered: Vec<(i64, String)> = Vec::new();
        let mut ok_batches = 0usize;
        let mut batch_errors: Vec<String> = Vec::new();

        for (idx, slot) in results.into_iter().enumerate() {
            let label = if idx == 0 { "批1" } else { "批2" };
            let Some((batch, res, secs)) = slot else {
                batch_errors.push(format!("{label}:任务异常退出"));
                continue;
            };
            match res {
                Ok(decision) => {
                    let mut out = validate_decision(decision, &batch, false, &[]);
                    if out.degraded {
                        let reason = out
                            .degrade_reason
                            .unwrap_or_else(|| "校验未通过".to_string());
                        crate::logging::warn(&format!(
                            "语义初审{label}校验未通过，该批局部回退规则前 6：{reason}"
                        ));
                        batch_errors.push(format!("{label}:{reason}"));
                        stage_items[idx] = RunTraceItem::new(
                            Some(format!("初审 {label}")),
                            format!("{} 条候选", batch.len()),
                            Some(format!("校验未通过，局部回退 · {:.1}s", secs)),
                            Some("warn"),
                        );
                        finalists.extend(rule_based_selection(&batch, false).into_iter().take(6));
                    } else {
                        ok_batches += 1;
                        out.selected.truncate(7);
                        stage_items[idx] = RunTraceItem::new(
                            Some(format!("初审 {label}")),
                            format!("{} 条候选", batch.len()),
                            Some(format!(
                                "晋级 {} 条，淘汰 {} 条 · {:.1}s",
                                out.selected.len(),
                                out.filtered.len(),
                                secs
                            )),
                            Some("ok"),
                        );
                        finalists.extend(out.selected);
                        stage_a_filtered.extend(out.filtered);
                    }
                }
                Err(e) => {
                    crate::logging::warn(&format!(
                        "语义初审{label}失败，该批局部回退规则前 6：{e}"
                    ));
                    batch_errors.push(format!("{label}:{e}"));
                    finalists.extend(rule_based_selection(&batch, false).into_iter().take(6));
                }
            }
        }

        crate::logging::info(&format!(
            "[耗时] 语义分批初审 {:.2}s（成功 {ok_batches}/2 批，晋级终审 {} 条，初审淘汰/合并 {} 条）",
            stage_a_started.elapsed().as_secs_f64(),
            finalists.len(),
            stage_a_filtered.len()
        ));

        if ok_batches == 0 {
            return fallback(format!("分批语义初审均失败：{}", batch_errors.join("；")));
        }

        // 若两批初审全部判定为噪音（合法空入选），直接返回无需再调终审
        if finalists.is_empty() {
            return (
                RerankOutcome {
                    selected: Vec::new(),
                    filtered: stage_a_filtered,
                    degraded: false,
                    ..Default::default()
                },
                false,
            );
        }

        // Stage B · 轻量全局终审（仅 ~10-14 条干净候选 + 80 字精简摘要 + 初审线索）
        stage_items[2] = RunTraceItem::new(
            Some("全局终审"),
            format!("对 {} 条晋级候选精选定稿与缺口诊断", finalists.len()),
            Some("终审中…"),
            Some("muted"),
        );
        on_stage(
            &format!(
                "两批初审完成（{} 条晋级），正在全局终审与缺口诊断…",
                finalists.len()
            ),
            stage_items.clone(),
        );
        let stage_b_started = std::time::Instant::now();
        let reduce_res = request_decision_with_timeout(
            cfg,
            &system,
            task,
            prefs_summary,
            reading_style,
            redlines,
            interests,
            &finalists,
            today,
            80,
            35,
            110,
            true,
        )
        .await;

        match reduce_res {
            Ok(decision) => {
                let mut outcome =
                    validate_decision(decision, &finalists, exploration_enabled, available);
                if outcome.degraded {
                    crate::logging::warn(&format!(
                        "语义全局终审校验未通过，保留分批初审精选结果：{}",
                        outcome.degrade_reason.as_deref().unwrap_or("未知")
                    ));
                    return (
                        build_stage_a_fallback_outcome(
                            finalists,
                            stage_a_filtered,
                            exploration_enabled,
                        ),
                        false,
                    );
                }
                // 合并 Stage A 淘汰/合并记录，确保与最终 selected 互斥且不重复
                let selected_ids: HashSet<i64> = outcome.selected.iter().map(|c| c.id).collect();
                let mut existing_filtered: HashSet<i64> =
                    outcome.filtered.iter().map(|(id, _)| *id).collect();
                for (id, reason) in stage_a_filtered {
                    if !selected_ids.contains(&id) && existing_filtered.insert(id) {
                        outcome.filtered.push((id, reason));
                    }
                }
                crate::logging::info(&format!(
                    "[耗时] 语义全局终审 {:.2}s（输入 {} 条，最终入选 {} 条，淘汰/合并 {} 条，缺失维度 {}，精读 {} 篇）",
                    stage_b_started.elapsed().as_secs_f64(),
                    finalists.len(),
                    outcome.selected.len(),
                    outcome.filtered.len(),
                    outcome.missing_angles.len(),
                    outcome.deep_read_ids.len()
                ));
                outcome.degrade_reason = None;
                return (outcome, false);
            }
            Err(e) => {
                crate::logging::warn(&format!(
                    "语义全局终审失败（{:.2}s），保留分批初审精选结果：{e}",
                    stage_b_started.elapsed().as_secs_f64()
                ));
                return (
                    build_stage_a_fallback_outcome(
                        finalists,
                        stage_a_filtered,
                        exploration_enabled,
                    ),
                    false,
                );
            }
        }
    }

    // 候选 <= 10 条：直接单次流式审校，失败后缩减摘要重试 1 次
    let mut decision_result = request_decision_with_timeout(
        cfg,
        &system,
        task,
        prefs_summary,
        reading_style,
        redlines,
        interests,
        candidates,
        today,
        120,
        35,
        120,
        false,
    )
    .await;

    if let Err(first_err) = &decision_result {
        crate::logging::warn(&format!(
            "语义重排首次失败，压缩摘要至 90 字后重试 1 次：{first_err}"
        ));
        match request_decision_with_timeout(
            cfg,
            &system,
            task,
            prefs_summary,
            reading_style,
            redlines,
            interests,
            candidates,
            today,
            90,
            35,
            120,
            false,
        )
        .await
        {
            Ok(decision) => decision_result = Ok(decision),
            Err(retry_err) => {
                decision_result = Err(format!("首次失败：{first_err}；重试失败：{retry_err}"));
            }
        }
    }

    let decision = match decision_result {
        Ok(decision) => decision,
        Err(e) => {
            crate::logging::warn(&format!("语义重排失败：模型调用或 JSON 解析异常 - {e}"));
            return fallback(format!("模型调用或 JSON 解析失败：{e}"));
        }
    };

    let mut outcome = validate_decision(decision, candidates, exploration_enabled, available);
    if outcome.degraded {
        let reason = outcome
            .degrade_reason
            .clone()
            .unwrap_or_else(|| "校验未通过".to_string());
        fallback(reason)
    } else {
        crate::logging::info(&format!(
            "语义重排成功：输入 {} 条候选，入选 {} 条，淘汰/合并 {} 条，缺失维度 {}，追搜 {} 路，精读 {} 篇",
            candidates.len(),
            outcome.selected.len(),
            outcome.filtered.len(),
            outcome.missing_angles.len(),
            outcome.follow_up_queries.len(),
            outcome.deep_read_ids.len()
        ));
        outcome.degrade_reason = None;
        (outcome, false)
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

/// 反思补搜：结合缺口诊断生成最多 3 条定向补充查询。失败返回 None（调用方跳过补搜）
#[allow(clippy::too_many_arguments)]
pub async fn reflect_queries(
    cfg: &LlmConfig,
    task: &TaskConfig,
    first_queries: &[String],
    situation: &str,
    available: &[PlannerProvider],
    prefs_summary: &str,
    missing_angles: &[String],
    rejected_summary: &str,
    today: &str,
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
        "goal": task.goal,
        "angles": task.angles,
        "topics": task.topics,
        "keywords": task.keywords,
        "blocks": task.blocks,
        "preferences": prefs_summary,
        "firstRoundQueries": first_queries,
        "situation": situation,
        "missingAngles": missing_angles,
        "rejectedSummary": rejected_summary,
        "today": today,
        "providers": providers_json,
    })
    .to_string();

    let content = match llm::json_completion_stream(cfg, REFLECT_PROMPT, &user, 30, 60).await {
        Ok(c) => c,
        Err(e) => {
            crate::logging::warn(&format!("反思补搜失败：模型服务调用异常 - {e}"));
            return None;
        }
    };
    let plan = match parse_reflection(&content) {
        Ok(p) => p,
        Err(e) => {
            crate::logging::warn(&format!(
                "反思补搜失败：模型输出 JSON 解析失败 - {e}；原始输出片段：{}",
                truncate(&content, 500)
            ));
            return None;
        }
    };
    let queries = validate_supplementary_queries(plan, available, 3);
    if queries.is_empty() {
        crate::logging::warn(
            "反思补搜：模型返回合法 JSON 但校验后没有任何有效查询（非法信源或 arXiv 清洗后为空）",
        );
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
    validate_supplementary_queries(plan, available, 2)
}

/// 补充查询通用校验：非法信源丢弃、空 query 丢弃、arXiv 只保留英文短语，最多 max 条。
fn validate_supplementary_queries(
    plan: ReflectionPlan,
    available: &[PlannerProvider],
    max: usize,
) -> Vec<ReflectionQuery> {
    let allowed: HashSet<&str> = available.iter().map(|p| p.id.as_str()).collect();
    let mut queries: Vec<ReflectionQuery> = Vec::new();
    for mut q in plan.queries {
        if queries.len() >= max {
            break;
        }
        if !allowed.contains(q.provider_id.as_str()) || q.query.trim().is_empty() {
            continue;
        }
        if matches!(q.provider_id.as_str(), "google_news" | "brightdata") {
            let compact = super::planner::sanitize_google_news_query(&q.query);
            if compact.is_empty() {
                continue;
            }
            q.query = compact;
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
        assert!(
            RERANK_PROMPT.contains("【反茧房豁免】"),
            "缺少反茧房豁免规则"
        );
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
        let candidates = vec![
            sample_candidate(1),
            sample_candidate(2),
            sample_candidate(3),
        ];
        let raw = r#"{"rejected":[{"id":2,"reason":"噪音"},{"id":999,"reason":"假id"}],"selected":[{"id":1,"recommendReason":"好"}]}"#;
        let d = parse_decision(raw).unwrap();
        let out = validate_decision(d, &candidates, true, &[]);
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
        let out = validate_decision(d, &candidates, true, &[]);
        assert!(out.degraded);
        assert!(out.selected.is_empty());
    }

    #[test]
    fn validate_empty_selected_normal_filter_not_degraded() {
        let candidates = vec![sample_candidate(1), sample_candidate(2)];
        let raw =
            r#"{"rejected":[{"id":1,"reason":"跑题"},{"id":2,"reason":"低质"}],"selected":[]}"#;
        let d = parse_decision(raw).unwrap();
        let out = validate_decision(d, &candidates, true, &[]);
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
        let out = validate_decision(d, &candidates, true, &[]);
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
        let out = validate_decision(d, &candidates, true, &[]);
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
        // 聚类已记录过 2，不再重复写入 filtered；只有模型新返回的 3 记为已合并
        assert_eq!(out.filtered.len(), 1);
        assert_eq!(out.filtered[0].0, 3);
        assert_eq!(out.filtered[0].1, MERGED_REASON);
    }

    #[test]
    fn validate_keeps_clustered_merged_id_missing_from_candidates() {
        // 真实链路中聚类次要条目已被移出候选池，901 不在 candidates 里
        let mut main = sample_candidate(1);
        main.detail["mergedIds"] = json!([901]);
        let candidates = vec![main, sample_candidate(2)];
        let raw = r#"{"rejected":[],"selected":[{"id":1,"recommendReason":"r"}]}"#;
        let d = parse_decision(raw).unwrap();
        let out = validate_decision(d, &candidates, true, &[]);
        assert_eq!(out.selected.len(), 1);
        let merged: Vec<i64> = out.selected[0].detail["mergedIds"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_i64())
            .collect();
        assert_eq!(merged, vec![901], "不在候选列表中的历史聚类 id 也必须保留");
        assert!(
            out.filtered.is_empty(),
            "已有聚类 id 不应触发错误的 filtered 写入: {:?}",
            out.filtered
        );
    }

    #[test]
    fn parse_decision_reads_new_fields_and_tolerates_legacy_json() {
        let raw = r#"{"rejected":[],"selected":[{"id":1,"recommendReason":"r"}],
            "missingAngles":["产能","价格"],"followUpQueries":[
                {"providerId":"tavily","query":"追官方发布","reason":"一手数据"}
            ],"deepReadIds":[1,"2"]}"#;
        let d = parse_decision(raw).unwrap();
        assert_eq!(d.missing_angles, vec!["产能", "价格"]);
        assert_eq!(d.follow_up_queries.len(), 1);
        assert_eq!(d.deep_read_ids, vec![1, 2]);

        // 缺省新字段的旧格式 JSON 仍应零报错解析
        let legacy = parse_decision(r#"{"rejected":[],"selected":[{"id":1}]}"#).unwrap();
        assert!(legacy.missing_angles.is_empty());
        assert!(legacy.follow_up_queries.is_empty());
        assert!(legacy.deep_read_ids.is_empty());
    }

    #[test]
    fn validate_filters_follow_up_queries_and_deep_read_ids() {
        let mut candidates: Vec<Candidate> = (1..=8).map(sample_candidate).collect();
        candidates[1].item.source = "arxiv".to_string(); // id=2 论文，不应精读
        candidates[2].item.url = "not-a-url".to_string(); // id=3 非网页链接
        let raw = r#"{"rejected":[],"selected":[
            {"id":1,"recommendReason":"r"},{"id":2,"recommendReason":"r"},
            {"id":3,"recommendReason":"r"},{"id":4,"recommendReason":"r"},
            {"id":5,"recommendReason":"r"},{"id":6,"recommendReason":"r"},
            {"id":7,"recommendReason":"r"},{"id":8,"recommendReason":"r"}
        ],
        "missingAngles":[" 产能 ","  ","价格"],
        "followUpQueries":[
            {"providerId":"tavily","query":"官方发布"},
            {"providerId":"unknown","query":"非法源"},
            {"providerId":"arxiv","query":"固态电池 量产"},
            {"providerId":"arxiv","query":"large language model"},
            {"providerId":"tavily","query":"第三条"},
            {"providerId":"tavily","query":"第四条"}
        ],
        "deepReadIds":[2,3,4,4,99,1,5,6,7,8]}"#;
        let d = parse_decision(raw).unwrap();
        let out = validate_decision(d, &candidates, true, &sample_available());

        assert_eq!(out.missing_angles, vec!["产能", "价格"]);
        assert_eq!(out.follow_up_queries.len(), 3, "追搜查询最多 3 条");
        assert_eq!(out.follow_up_queries[0].query, "官方发布");
        assert!(
            out.follow_up_queries[1]
                .query
                .contains("large language model")
                && !out.follow_up_queries[1].query.contains("固态电池"),
            "arXiv 查询应只保留英文短语"
        );
        assert_eq!(
            out.deep_read_ids,
            vec![4, 1, 5, 6, 7],
            "精读 id 需排除 arxiv/非网页/假 id/重复项并最多 5 条"
        );
    }

    #[test]
    fn validate_exploration_disabled_forces_false() {
        let candidates = vec![sample_candidate(1)];
        let raw =
            r#"{"rejected":[],"selected":[{"id":1,"recommendReason":"r","isExploration":true}]}"#;
        let d = parse_decision(raw).unwrap();
        let out = validate_decision(d, &candidates, false, &[]);
        assert_eq!(out.selected[0].detail["isExploration"], json!(false));
        assert_eq!(out.selected[0].detail["exploration"], json!(false));
    }

    #[test]
    fn validate_keeps_rule_scores_when_merging_fields() {
        let candidates = vec![sample_candidate(1)];
        let raw = r#"{"rejected":[],"selected":[{"id":1,"eventGroup":"E","recommendReason":"r"}]}"#;
        let d = parse_decision(raw).unwrap();
        let out = validate_decision(d, &candidates, true, &[]);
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
        assert!(
            with.iter()
                .any(|c| c.detail.get("isExploration") == Some(&json!(true)))
        );

        let without = rule_based_selection(&candidates, false);
        assert_eq!(without.len(), 8.min(candidates.len()));
        assert!(
            without
                .iter()
                .all(|c| c.detail.get("isExploration").is_none())
        );
    }

    #[test]
    fn validate_empty_result_marks_degraded() {
        let candidates = vec![sample_candidate(1), sample_candidate(2)];
        // 模型返回空对象（字段名写错）→ selected/filtered 全空 → 降级
        let raw = r#"{"foo":"bar"}"#;
        let d = parse_decision(raw).unwrap();
        let out = validate_decision(d, &candidates, true, &[]);
        assert!(out.degraded, "候选非空但结果全空应判定降级");
        assert!(out.selected.is_empty());

        // 候选为空时不算故障
        let raw2 = r#"{"rejected":[],"selected":[]}"#;
        let d2 = parse_decision(raw2).unwrap();
        let out2 = validate_decision(d2, &[], true, &[]);
        assert!(!out2.degraded, "候选为空时不算故障");
    }

    #[test]
    fn validate_caps_selected_at_ten_and_exploration_at_one() {
        let candidates: Vec<Candidate> = (1..=12).map(sample_candidate).collect();
        // 12 条全部入选且全部标探索位
        let sel: Vec<String> = (1..=12)
            .map(|id| format!(r#"{{"id":{id},"recommendReason":"r","isExploration":true}}"#))
            .collect();
        let raw = format!(r#"{{"rejected":[],"selected":[{}]}}"#, sel.join(","));
        let d = parse_decision(&raw).unwrap();
        let out = validate_decision(d, &candidates, true, &[]);
        assert_eq!(out.selected.len(), 10, "selected 最多 10 条");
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

    #[test]
    fn validate_decision_normalizes_and_falls_back_source_tier() {
        let mut c1 = sample_candidate(1);
        c1.item.source = "google_news".to_string();
        let mut c2 = sample_candidate(2);
        c2.item.source = "arxiv".to_string();
        let mut c3 = sample_candidate(3);
        c3.item.source = "zhihu_site".to_string();
        let candidates = vec![c1, c2, c3];

        let raw = r#"{"rejected":[],"selected":[
            {"id":1,"eventGroup":"芯片","recommendReason":"首发","sourceTier":"primary"},
            {"id":2,"eventGroup":"论文","recommendReason":"原文","sourceTier":"invalid_tier"},
            {"id":3,"eventGroup":"讨论","recommendReason":"观点"}
        ]}"#;
        let out = validate_decision(parse_decision(raw).unwrap(), &candidates, false, &[]);
        assert_eq!(out.selected[0].detail["sourceTier"], json!("primary"));
        assert_eq!(out.selected[1].detail["sourceTier"], json!("paper"));
        assert_eq!(out.selected[2].detail["sourceTier"], json!("community"));

        let fallback = rule_based_selection(&candidates, false);
        assert_eq!(fallback[0].detail["sourceTier"], json!("news"));
        assert_eq!(fallback[1].detail["sourceTier"], json!("paper"));
        assert_eq!(fallback[2].detail["sourceTier"], json!("community"));
    }

    #[test]
    fn interleave_split_balances_batches_and_preserves_all_items() {
        let candidates: Vec<Candidate> = (1..=15).map(sample_candidate).collect();
        let (a, b) = interleave_split(&candidates);
        assert_eq!(a.len(), 8);
        assert_eq!(b.len(), 7);
        assert_eq!(a[0].id, 1);
        assert_eq!(b[0].id, 2);
        assert_eq!(a[1].id, 3);
        assert_eq!(b[1].id, 4);
    }

    #[test]
    fn default_source_tier_maps_brightdata_to_news_and_rule_selection_caps_community_and_paper() {
        assert_eq!(default_source_tier("brightdata"), "news");

        // 构造 4 条高分知乎社区 + 4 条高分 arXiv 论文 + 6 条一手/新闻候选，
        // 验证降级规则排序将社区与论文各自控制在 <= 2 席，共选出 10 条
        let mut candidates = Vec::new();
        for i in 1..=4 {
            let mut c = sample_candidate(i);
            c.item.source = "zhihu_global".to_string();
            c.score = 0.96 - (i as f64) * 0.01;
            candidates.push(c);
        }
        for i in 5..=8 {
            let mut c = sample_candidate(i);
            c.item.source = "arxiv".to_string();
            c.score = 0.91 - ((i - 4) as f64) * 0.01;
            candidates.push(c);
        }
        for i in 9..=14 {
            let mut c = sample_candidate(i);
            c.item.source = if i % 2 == 0 { "brightdata" } else { "rss" }.to_string();
            c.score = 0.85 - ((i - 8) as f64) * 0.01;
            candidates.push(c);
        }

        let picked = rule_based_selection(&candidates, true);
        let comm_count = picked
            .iter()
            .filter(|c| default_source_tier(&c.item.source) == "community")
            .count();
        let paper_count = picked
            .iter()
            .filter(|c| default_source_tier(&c.item.source) == "paper")
            .count();
        assert!(
            comm_count <= 2,
            "社区占比不得超过 2 席，实际为 {comm_count}"
        );
        assert!(
            paper_count <= 2,
            "论文占比不得超过 2 席，实际为 {paper_count}"
        );
        assert_eq!(picked.len(), 10, "候选充足时应选满 10 条");
    }
}
