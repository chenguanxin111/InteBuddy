// 查询策略规划与补抓候选筛选：把“怎么搜、补抓哪些”从 runner 中剥离出来。

use std::collections::HashSet;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::json;

use crate::providers;
use crate::settings::LlmConfig;
use crate::tasks::TaskConfig;

use super::Candidate;

/// 传给规划模型的单个可用情报源摘要（含能力与语言）
#[derive(Debug, Clone)]
pub struct PlannerProvider {
    pub id: String,
    pub name: String,
    pub languages: Vec<String>,
    pub supports_domain_filter: bool,
}

/// 单组子查询计划
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubQuery {
    #[serde(default, deserialize_with = "de_string")]
    pub provider_id: String,
    #[serde(default, deserialize_with = "de_string")]
    pub query: String,
    /// 该路子查询服务的关注维度；广度保底视角也在这里标注
    #[serde(default, deserialize_with = "de_string")]
    pub angle: String,
    #[serde(default, deserialize_with = "de_vec_string")]
    pub domains: Vec<String>,
    #[serde(default, deserialize_with = "de_string")]
    pub reason: String,
}

/// 一次执行的完整检索计划
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchPlan {
    #[serde(default, deserialize_with = "de_string")]
    pub rationale: String,
    #[serde(default, deserialize_with = "de_queries")]
    pub queries: Vec<SubQuery>,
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
        serde_json::Value::String(s) if !s.trim().is_empty() => vec![s],
        _ => Vec::new(),
    })
}

fn de_queries<'de, D>(deserializer: D) -> Result<Vec<SubQuery>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|item| serde_json::from_value::<SubQuery>(item).ok())
            .collect(),
        _ => Vec::new(),
    })
}

const PLANNER_PROMPT: &str = r#"你是 InteBuddy 的情报检索规划器。输入是一个情报任务、当前日期、上期已推送标题和当前真实可用的情报源。
只输出 JSON：
{"rationale":"一句话说明你的规划思路","queries":[{"providerId":"tavily","query":"具体检索词","angle":"该路服务的关注维度或广度视角","domains":["可选域名白名单"],"reason":"为什么这么搜"}]}

规则：
1. 输出 4 到 6 组互补的子查询，结合 taskName 与 goal 提炼核心信号，优先覆盖 angles（关注维度）中的每个方向；方向多于查询数时至少覆盖最重要的几项，同时保留广度视角。
2. 每路查询都要标注 angle：写明它服务于 angles 中的哪个关注维度，广度保底的一路标注为「广度保底」。
3. 参考 today（当前本地日期）与 windowDays 设计契合当前时效性的查询表达（如最新、本月、今年），不要沿用已经过时的年份或旧事件措辞。
4. 参考 recentBriefTitles（该任务最近已推送的标题）：避免重复检索上期已充分报道过的旧事件，改为追其后续进展或换新的切面。
5. providerId 必须来自输入 providers 的 id，禁止编造未提供的情报源，且尽量覆盖所有可用源。
6. 给 arxiv 的 query 只能使用英文检索词或英文短语（arXiv 是英文学术库），中文词不会被命中；可用逗号或 OR 分隔多个英文短语。
7. 中文源（zhihu_site / zhihu_global）用中文检索词；google_news、tavily、exa 均支持中英文，但给 google_news 的检索词必须保持 2 到 4 个核心短语（空格分隔，禁止长串 AND/OR 或复杂语法），且单次任务最多分配 2 到 3 路给 google_news；rss 用简短关键词。
8. domains 只有在 provider 的 supportsDomainFilter 为 true 时才有意义，否则留空数组；不要编造域名。
9. 每组 query 都不能为空字符串。
10. rationale 和每条 reason 用简短中文说明，方便用户看懂 Agent 为什么这么搜。
11. 严禁为 taskPreferences 中标注【少推/避开】的主题、以及 blocks（屏蔽词）中的主题规划任何检索词；标注【多推/偏好】的主题可以适当倾斜。
12. 【反茧房】必须以当前任务自身的 topics、angles 与 keywords 为核心展开检索，禁止因为 userProfile 里的个人身份、专业或兴趣，把跨领域任务强行掰偏成个人偏好方向。
13. 【广度保底】4 到 6 路查询中至少保留 1 路覆盖该任务领域的广度视角或重要行业进展，不要把全部查询都缩窄成极窄细分词，确保能捕捉该领域真正重大的变化。
14. userProfile 只用于理解阅读深度与噪音过滤，不构成对任务主题的收窄；taskPreferences 里的【少推/避开】红线只用于排除，绝不为它们生成任何检索词。
15. 只输出 JSON，不要解释或代码块标记。"#;

/// 从模型输出中容错解析检索计划：支持围栏、前后叙述文字、字段缺失或类型异常。
pub fn parse_plan(content: &str) -> Result<SearchPlan, String> {
    let mut text = content.trim();
    if let Some(rest) = text.strip_prefix("```json") {
        text = rest.trim();
    } else if let Some(rest) = text.strip_prefix("```") {
        text = rest.trim();
    }
    if let Some(rest) = text.strip_suffix("```") {
        text = rest.trim();
    }

    if let Ok(plan) = serde_json::from_str::<SearchPlan>(text) {
        return Ok(plan);
    }

    let start = text.find('{').ok_or("规划结果中未找到 JSON 对象")?;
    let end = text.rfind('}').ok_or("规划结果中未找到 JSON 结束括号")?;
    if end <= start {
        return Err("规划结果 JSON 结构异常".to_string());
    }
    serde_json::from_str::<SearchPlan>(&text[start..=end])
        .map_err(|e| format!("解析检索计划失败: {e}"))
}

/// 从模型给出的 arXiv query 中提取英文短语：
/// 先按逗号 / OR / 分号切成片段，丢弃片段中不含英文字母的词（中文等），
/// 片段内连续的英文词保留为一个完整短语（不按空格拆成单个词）。
pub fn arxiv_english_phrases(query: &str) -> Vec<String> {
    let normalized = query
        .replace(" OR ", ",")
        .replace(" or ", ",")
        .replace(" Or ", ",")
        .replace('，', ",")
        .replace('、', ",")
        .replace(';', ",")
        .replace('；', ",");

    let mut phrases = Vec::new();
    for segment in normalized.split(',') {
        let kept: Vec<String> = segment
            .split_whitespace()
            .filter(|word| word.chars().any(|c| c.is_ascii_alphabetic()))
            .map(|word| {
                word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '+')
                    .to_string()
            })
            .filter(|word| !word.is_empty())
            .collect();
        if !kept.is_empty() {
            phrases.push(kept.join(" "));
        }
    }
    phrases
}

/// 精简 google_news 检索词：去除布尔连接符与多余引号，保留 2-4 个核心词段，避免长串 AND 导致空结果或风控
pub fn sanitize_google_news_query(raw: &str) -> String {
    let cleaned = raw
        .replace(['"', '\'', '“', '”', '(', ')', '（', '）', ',', '，', '、', ';', '；'], " ");
    let terms: Vec<&str> = cleaned
        .split_whitespace()
        .filter(|token| {
            let lower = token.to_ascii_lowercase();
            !token.is_empty() && !matches!(lower.as_str(), "and" | "or" | "not")
        })
        .take(4)
        .collect();
    terms.join(" ")
}

/// 代码兜底校验：非法信源丢弃、arXiv 保留英文短语、google_news 限制短语与路数上限、空查询过滤、
/// 域名护栏（zhihu_global 清空、tavily/exa 仅保留合法域名且最多 3 个）、
/// 漏源补全、最多 6 组。
pub fn normalize_plan(
    plan: SearchPlan,
    task: &TaskConfig,
    available: &[PlannerProvider],
) -> SearchPlan {
    let allowed: HashSet<&str> = available.iter().map(|p| p.id.as_str()).collect();
    let mut queries: Vec<SubQuery> = Vec::new();
    let mut google_news_count = 0usize;

    for mut query in plan.queries {
        if queries.len() >= 6 {
            break;
        }
        if !allowed.contains(query.provider_id.as_str()) {
            continue;
        }
        // 空查询直接丢弃（RSS 是本地关键词匹配，允许空串拉取全部）
        if query.provider_id != "rss" && query.query.trim().is_empty() {
            continue;
        }
        query.angle = query.angle.trim().to_string();

        if query.provider_id == "google_news" {
            // 单次任务最多分配 3 路给 google_news，防止触发风控或断连放大耗时
            if google_news_count >= 3 {
                continue;
            }
            let compact = sanitize_google_news_query(&query.query);
            if compact.is_empty() {
                continue;
            }
            query.query = compact;
            google_news_count += 1;
        }

        if query.provider_id == "arxiv" {
            let mut phrases = arxiv_english_phrases(&query.query);
            if phrases.is_empty() {
                // 模型塞了纯中文：回退用任务关键词里的英文短语
                phrases = task
                    .keywords
                    .iter()
                    .flat_map(|kw| arxiv_english_phrases(kw))
                    .collect();
            }
            match providers::arxiv::build_query(&phrases) {
                Some(valid) => query.query = valid,
                None => continue, // 规划后仍无有效英文查询，交给 runner 记入 missing
            }
        }

        // 域名护栏：避免模型编造域名把搜索结果打成 0 条。
        // zhihu_global 一律清空，执行时只用用户在设置里配置的 domains。
        if query.provider_id == "zhihu_global" {
            query.domains.clear();
        } else if matches!(query.provider_id.as_str(), "tavily" | "exa") {
            let mut cleaned: Vec<String> = Vec::new();
            for domain in query.domains.drain(..) {
                let domain = domain.trim().to_lowercase();
                if is_valid_domain(&domain) && !cleaned.contains(&domain) {
                    cleaned.push(domain);
                }
                if cleaned.len() >= 3 {
                    break;
                }
            }
            query.domains = cleaned;
        } else {
            let supports_domains = available
                .iter()
                .find(|p| p.id == query.provider_id)
                .map(|p| p.supports_domain_filter)
                .unwrap_or(false);
            if !supports_domains {
                query.domains.clear();
            }
        }

        queries.push(query);
    }

    // 漏源补全：模型漏掉的可用源补一条默认关键词子查询，确保勾选的源都跑到
    if available.len() > 1 {
        let covered: HashSet<String> = queries.iter().map(|q| q.provider_id.clone()).collect();
        for provider in available {
            if queries.len() >= 6 {
                break;
            }
            if covered.contains(&provider.id) {
                continue;
            }
            let default_query = if provider.id == "arxiv" {
                match providers::arxiv::build_query(&task.keywords) {
                    Some(valid) => valid,
                    None => continue,
                }
            } else {
                let terms: Vec<String> = if task.keywords.is_empty() {
                    if task.topics.is_empty() {
                        vec![task.name.clone()]
                    } else {
                        task.topics.clone()
                    }
                } else {
                    task.keywords.clone()
                };
                terms
                    .iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            if default_query.trim().is_empty() {
                continue;
            }
            queries.push(SubQuery {
                provider_id: provider.id.clone(),
                query: default_query,
                angle: String::new(),
                domains: Vec::new(),
                reason: "模型计划遗漏该信源，自动补全默认关键词检索".to_string(),
            });
        }
    }

    SearchPlan {
        rationale: plan.rationale,
        queries,
    }
}

/// 基本域名格式校验：非空、不含空白、不含协议头、不含路径与查询串、
/// 包含点号且不以点号开头或结尾。
fn is_valid_domain(value: &str) -> bool {
    let domain = value.trim();
    !domain.is_empty()
        && !domain.chars().any(char::is_whitespace)
        && !domain.contains("://")
        && !domain.contains('/')
        && !domain.contains('?')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
}

/// 降级规则规划：模型失败/超时/解析失败时按任务关键词为每个可用源生成一组子查询。
pub fn fallback_plan(task: &TaskConfig, available: &[PlannerProvider]) -> SearchPlan {
    let keyword_query = task
        .keywords
        .iter()
        .take(3)
        .cloned()
        .collect::<Vec<_>>()
        .join(" ");
    let mut queries = Vec::new();

    for provider in available.iter().take(6) {
        let query = if provider.id == "arxiv" {
            match providers::arxiv::build_query(&task.keywords) {
                Some(valid) => valid,
                None => continue,
            }
        } else {
            keyword_query.clone()
        };
        queries.push(SubQuery {
            provider_id: provider.id.clone(),
            query,
            angle: String::new(),
            domains: Vec::new(),
            reason: "模型规划不可用，按规则拆分关键词".to_string(),
        });
    }

    SearchPlan {
        rationale: "已降级为规则拆词检索".to_string(),
        queries,
    }
}

/// 调用模型生成检索计划；任何失败都降级为规则规划，返回 (计划, 是否降级)。
/// today 为当前本地日期（YYYY-MM-DD），recent_brief_titles 为该任务最近 1-2 期已推送标题。
pub async fn plan_queries(
    cfg: &LlmConfig,
    task: &TaskConfig,
    available: &[PlannerProvider],
    user_profile: &str,
    task_preferences: &str,
    today: &str,
    recent_brief_titles: &[String],
) -> (SearchPlan, bool) {
    if available.is_empty() {
        return (fallback_plan(task, available), false);
    }

    let providers_json: Vec<serde_json::Value> = available
        .iter()
        .map(|p| {
            json!({
                "id": p.id,
                "name": p.name,
                "languages": p.languages,
                "supportsDomainFilter": p.supports_domain_filter,
            })
        })
        .collect();
    let user = json!({
        "taskName": task.name,
        "goal": task.goal,
        "angles": task.angles,
        "topics": task.topics,
        "keywords": task.keywords,
        "blocks": task.blocks,
        "windowDays": task.window_days,
        "today": today,
        "recentBriefTitles": recent_brief_titles,
        "providers": providers_json,
        "userProfile": user_profile,
        "taskPreferences": task_preferences,
    })
    .to_string();

    let fallback = || fallback_plan(task, available);
    match crate::llm::json_completion(cfg, PLANNER_PROMPT, &user).await {
        Ok(content) => match parse_plan(&content) {
            Ok(plan) => {
                let normalized = normalize_plan(plan, task, available);
                if normalized.queries.is_empty() {
                    crate::logging::warn("查询规划降级：模型返回合法 JSON 但校验后没有任何有效子查询（全为假 id 或不合法信源）");
                    (fallback(), true)
                } else {
                    (normalized, false)
                }
            }
            Err(e) => {
                crate::logging::warn(&format!("查询规划降级：模型输出 JSON 解析失败 - {e}；原始输出片段：{}", truncate_plan(&content, 500)));
                (fallback(), true)
            }
        },
        Err(e) => {
            crate::logging::warn(&format!("查询规划降级：模型服务调用异常 - {e}"));
            (fallback(), true)
        }
    }
}

/// 截断字符串（按字符），用于日志片段
fn truncate_plan(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() > max {
        chars[..max].iter().collect::<String>() + "…"
    } else {
        s.to_string()
    }
}

/// 从已按初打分排序的候选中挑选最需要补抓正文的条目（最多 max 条）。
/// 只检查前 10 条；排除 arXiv、非网页链接、摘要已足够完整的条目。
pub fn pick_enrichment_candidates(scored: &[Candidate], max: usize) -> Vec<usize> {
    let mut picked = Vec::new();
    for (index, candidate) in scored.iter().take(10).enumerate() {
        if picked.len() >= max {
            break;
        }
        if candidate.item.source == "arxiv" {
            continue;
        }
        let url = candidate.item.url.trim().to_lowercase();
        if !url.starts_with("http://") && !url.starts_with("https://") {
            continue;
        }
        let snippet = candidate.item.snippet.trim_end();
        let len = snippet.chars().count();
        let truncated = snippet.ends_with("…")
            || snippet.ends_with("...")
            || snippet.ends_with("⋯")
            || snippet.ends_with("•••");
        if len < 80 || (truncated && len < 220) {
            picked.push(index);
        }
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::NewItem;

    fn sample_task() -> TaskConfig {
        TaskConfig {
            name: "AI 模型发布动向".to_string(),
            topics: vec!["AI 模型".to_string(), "大模型发布".to_string()],
            keywords: vec![
                "大模型".to_string(),
                "GPT-5".to_string(),
                "发布".to_string(),
                "open source model".to_string(),
            ],
            blocks: Vec::new(),
            goal: String::new(),
            angles: Vec::new(),
            sources: vec!["tavily".to_string(), "arxiv".to_string()],
            window_days: 7,
            max_per_source: 20,
        }
    }

    fn sample_providers() -> Vec<PlannerProvider> {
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

    fn sample_item(source: &str, snippet: &str, url: &str) -> Candidate {
        Candidate {
            item: NewItem {
                source: source.to_string(),
                external_id: "test".to_string(),
                title: "一条用于测试的行业新闻标题".to_string(),
                url: url.to_string(),
                url_norm: url.to_string(),
                title_fp: providers::fingerprint("一条用于测试的行业新闻标题"),
                author: "tester".to_string(),
                published_at: "2026-11-22T08:00:00Z".to_string(),
                snippet: snippet.to_string(),
            },
            id: 1,
            score: 0.5,
            detail: json!({}),
            enriched_text: None,
        }
    }

    #[test]
    fn planner_prompt_enforces_anti_bubble_rules() {
        assert!(PLANNER_PROMPT.contains("【反茧房】"), "缺少反茧房核心规则");
        assert!(
            PLANNER_PROMPT.contains("广度视角") && PLANNER_PROMPT.contains("至少保留 1 路"),
            "缺少查询广度保底规则"
        );
        assert!(
            PLANNER_PROMPT.contains("禁止因为 userProfile"),
            "缺少禁止因画像掰偏跨领域任务的规则"
        );
        assert!(
            PLANNER_PROMPT.contains("【少推/避开】") && PLANNER_PROMPT.contains("绝不为它们生成"),
            "缺少禁止为少推/红线规划检索词的规则"
        );
        // 多视角覆盖与历史防重
        assert!(
            PLANNER_PROMPT.contains("4 到 6 组") && PLANNER_PROMPT.contains("angle"),
            "缺少 4-6 路多视角查询与 angle 标注规则"
        );
        assert!(
            PLANNER_PROMPT.contains("recentBriefTitles") && PLANNER_PROMPT.contains("today")
                && PLANNER_PROMPT.contains("避免重复检索"),
            "缺少参考当前日期与上期标题的历史防重规则"
        );
    }

    #[test]
    fn parse_plan_accepts_fences_and_surrounding_text() {
        let raw = r#"以下是规划结果：
```json
{"rationale":"覆盖中英文来源","queries":[{"providerId":"tavily","query":"大模型 发布","domains":["openai.com"],"reason":"中文源"}]}
```
希望有帮助。"#;
        let plan = parse_plan(raw).unwrap();
        assert_eq!(plan.rationale, "覆盖中英文来源");
        assert_eq!(plan.queries.len(), 1);
        assert_eq!(plan.queries[0].provider_id, "tavily");
        assert_eq!(plan.queries[0].domains, vec!["openai.com"]);
    }

    #[test]
    fn parse_plan_tolerates_missing_and_wrong_typed_fields() {
        let raw = r#"{"queries":[{"providerId":"tavily","query":null,"domains":false,"reason":123},{"query":"只剩查询词"}]}"#;
        let plan = parse_plan(raw).unwrap();
        assert_eq!(plan.rationale, "");
        assert_eq!(plan.queries.len(), 2);
        assert_eq!(plan.queries[0].query, "");
        assert!(plan.queries[0].domains.is_empty());
        assert_eq!(plan.queries[0].reason, "123");
        assert_eq!(plan.queries[1].query, "只剩查询词");
    }

    #[test]
    fn normalize_plan_filters_illegal_providers() {
        let raw = r#"{"rationale":"测试","queries":[
            {"providerId":"tavily","query":"a"},
            {"providerId":"unknown_source","query":"b"},
            {"providerId":"exa","query":"c"},
            {"providerId":"tavily","query":"d"},
            {"providerId":"tavily","query":"e"},
            {"providerId":"tavily","query":"f"},
            {"providerId":"arxiv","query":"GPT-5 release"}
        ]}"#;
        let plan = normalize_plan(parse_plan(raw).unwrap(), &sample_task(), &sample_providers());
        assert_eq!(plan.queries.len(), 5);
        assert!(plan.queries.iter().all(|q| q.provider_id != "unknown_source"));
        assert!(plan.queries.iter().all(|q| q.provider_id != "exa"));
    }

    #[test]
    fn normalize_plan_caps_at_six_queries() {
        let raw = r#"{"rationale":"测试","queries":[
            {"providerId":"tavily","query":"a"},
            {"providerId":"tavily","query":"b"},
            {"providerId":"tavily","query":"c"},
            {"providerId":"tavily","query":"d"},
            {"providerId":"tavily","query":"e"},
            {"providerId":"tavily","query":"f"},
            {"providerId":"tavily","query":"g"}
        ]}"#;
        let plan = normalize_plan(parse_plan(raw).unwrap(), &sample_task(), &sample_providers());
        assert_eq!(plan.queries.len(), 6, "子查询上限应提升到 6 路");
    }

    fn domain_providers() -> Vec<PlannerProvider> {
        vec![
            PlannerProvider {
                id: "tavily".to_string(),
                name: "Tavily".to_string(),
                languages: vec!["zh".to_string(), "en".to_string()],
                supports_domain_filter: true,
            },
            PlannerProvider {
                id: "zhihu_global".to_string(),
                name: "知乎全网".to_string(),
                languages: vec!["zh".to_string()],
                supports_domain_filter: true,
            },
        ]
    }

    #[test]
    fn normalize_plan_clears_zhihu_global_domains() {
        let raw = r#"{"rationale":"测试","queries":[
            {"providerId":"zhihu_global","query":"存储芯片","domains":["zhihu.com","evil.com"]}
        ]}"#;
        let plan = normalize_plan(parse_plan(raw).unwrap(), &sample_task(), &domain_providers());
        assert!(
            plan.queries[0].domains.is_empty(),
            "zhihu_global 必须清空模型编造的 domains，执行时仅用用户自配域名"
        );
    }

    #[test]
    fn normalize_plan_keeps_valid_tavily_domains_at_most_three() {
        let raw = r#"{"rationale":"测试","queries":[
            {"providerId":"tavily","query":"存储芯片","domains":["a.com","b.com","c.com","d.com","https://bad.com","bad domain.com","no-dot"]}
        ]}"#;
        let plan = normalize_plan(parse_plan(raw).unwrap(), &sample_task(), &domain_providers());
        assert_eq!(
            plan.queries[0].domains,
            vec!["a.com", "b.com", "c.com"],
            "只保留合法域名且每路最多 3 个"
        );
    }

    fn arxiv_query_of(plan: &SearchPlan) -> Option<&str> {
        plan.queries
            .iter()
            .find(|q| q.provider_id == "arxiv")
            .map(|q| q.query.as_str())
    }

    #[test]
    fn arxiv_english_phrases_keeps_full_phrases_and_drops_chinese() {
        let phrases = arxiv_english_phrases("large language model");
        assert_eq!(phrases, vec!["large language model"]);

        let phrases = arxiv_english_phrases("large language model, machine learning OR deep neural networks");
        assert_eq!(
            phrases,
            vec!["large language model", "machine learning", "deep neural networks"]
        );

        let phrases = arxiv_english_phrases("大模型 large language model 研究");
        assert_eq!(phrases, vec!["large language model"]);
    }

    #[test]
    fn normalize_plan_arxiv_keeps_phrase_not_split_by_space() {
        let raw = r#"{"rationale":"测试","queries":[
            {"providerId":"arxiv","query":"large language model"}
        ]}"#;
        let plan = normalize_plan(parse_plan(raw).unwrap(), &sample_task(), &sample_providers());
        let q = arxiv_query_of(&plan).unwrap();
        assert_eq!(q, "all:\"large language model\"");
        assert!(!q.contains("all:\"large\""));
        assert!(!q.contains("all:\"language\""));
    }

    #[test]
    fn normalize_plan_arxiv_only_english_or_fallback() {
        let raw = r#"{"rationale":"测试","queries":[
            {"providerId":"arxiv","query":"固态电池 2026 量产 GPT-5 release"}
        ]}"#;
        let plan = normalize_plan(parse_plan(raw).unwrap(), &sample_task(), &sample_providers());
        let q = arxiv_query_of(&plan).unwrap();
        assert_eq!(q, "all:\"GPT-5 release\"");
        assert!(!q.contains("固态电池"));

        let chinese_only = r#"{"rationale":"测试","queries":[
            {"providerId":"arxiv","query":"固态电池 量产"}
        ]}"#;
        let plan =
            normalize_plan(parse_plan(chinese_only).unwrap(), &sample_task(), &sample_providers());
        let q = arxiv_query_of(&plan).unwrap();
        assert!(q.contains("open source model"));

        let no_english_task = TaskConfig {
            keywords: vec!["固态电池".to_string(), "量产".to_string()],
            ..sample_task()
        };
        let plan = normalize_plan(
            parse_plan(chinese_only).unwrap(),
            &no_english_task,
            &sample_providers(),
        );
        assert!(arxiv_query_of(&plan).is_none(), "无英文关键词时不应产生 arXiv 查询");
    }

    #[test]
    fn normalize_plan_filters_empty_queries() {
        let raw = r#"{"rationale":"测试","queries":[
            {"providerId":"tavily","query":"   "},
            {"providerId":"exa","query":""}
        ]}"#;
        let available = vec![PlannerProvider {
            id: "tavily".to_string(),
            name: "Tavily".to_string(),
            languages: vec!["zh".to_string()],
            supports_domain_filter: true,
        }];
        let plan = normalize_plan(parse_plan(raw).unwrap(), &sample_task(), &available);
        assert!(plan.queries.is_empty(), "空查询应被丢弃");

        // RSS 允许空串（本地关键词匹配，拉全部后本地过滤）
        let rss_raw = r#"{"rationale":"测试","queries":[{"providerId":"rss","query":""}]}"#;
        let rss_available = vec![PlannerProvider {
            id: "rss".to_string(),
            name: "RSS".to_string(),
            languages: vec!["zh".to_string()],
            supports_domain_filter: false,
        }];
        let rss_plan = normalize_plan(parse_plan(rss_raw).unwrap(), &sample_task(), &rss_available);
        assert_eq!(rss_plan.queries.len(), 1);
    }

    #[test]
    fn normalize_plan_backfills_missing_available_source() {
        let raw = r#"{"rationale":"测试","queries":[
            {"providerId":"tavily","query":"大模型 发布"}
        ]}"#;
        let plan = normalize_plan(parse_plan(raw).unwrap(), &sample_task(), &sample_providers());
        assert_eq!(plan.queries.len(), 2);
        assert!(arxiv_query_of(&plan).is_some(), "漏掉的 arXiv 应被自动补全");
        let arxiv = arxiv_query_of(&plan).unwrap();
        assert!(arxiv.contains("all:\"GPT-5\"") || arxiv.contains("open source model"));
    }

    #[test]
    fn normalize_plan_clears_domains_for_unsupported_provider() {
        let raw = r#"{"rationale":"测试","queries":[
            {"providerId":"arxiv","query":"GPT-5","domains":["openai.com"]}
        ]}"#;
        let plan = normalize_plan(parse_plan(raw).unwrap(), &sample_task(), &sample_providers());
        assert!(plan.queries[0].domains.is_empty());
    }

    #[test]
    fn fallback_plan_covers_available_sources() {
        let plan = fallback_plan(&sample_task(), &sample_providers());
        assert_eq!(plan.queries.len(), 2);
        assert_eq!(plan.queries[0].provider_id, "tavily");
        assert_eq!(plan.queries[0].query, "大模型 GPT-5 发布");
        assert!(plan.queries[1].query.contains("all:\""));
    }

    #[test]
    fn pick_enrichment_candidates_filters_by_source_and_snippet() {
        let candidates = vec![
            sample_item("arxiv", "短摘要", "https://arxiv.org/abs/1"),
            sample_item("tavily", "短摘要", "not-a-url"),
            sample_item("tavily", &"完整摘要".repeat(30), "https://example.com/a"),
            sample_item("tavily", "摘要被截断，后面还有更多内容……", "https://example.com/b"),
            sample_item("tavily", "短摘要", "https://example.com/c"),
        ];
        let picked = pick_enrichment_candidates(&candidates, 3);
        assert_eq!(picked, vec![3, 4]);
    }

    #[test]
    fn pick_enrichment_candidates_respects_max_and_top_ten() {
        let long = "完整摘要".repeat(30);
        let mut candidates: Vec<Candidate> = (0..10)
            .map(|i| sample_item("tavily", &long, &format!("https://example.com/{i}")))
            .collect();
        candidates.push(sample_item("tavily", "短摘要", "https://example.com/beyond-ten"));
        let picked = pick_enrichment_candidates(&candidates, 3);
        assert!(picked.is_empty(), "超过前 10 条的候选不应被选中");
    }

    #[test]
    fn normalize_plan_limits_google_news_routes_and_compacts_query() {
        let raw = r#"{"rationale":"测试","queries":[
            {"providerId":"google_news","query":"\"HBM4\" AND 三星 OR 海力士 量产 扩产 价格 趋势"},
            {"providerId":"google_news","query":"存储芯片 涨价 DDR5"},
            {"providerId":"google_news","query":"AI 服务器 内存"},
            {"providerId":"google_news","query":"第四路应当被截断"}
        ]}"#;
        let available = vec![PlannerProvider {
            id: "google_news".to_string(),
            name: "Google 新闻".to_string(),
            languages: vec!["zh".to_string(), "en".to_string()],
            supports_domain_filter: false,
        }];
        let plan = normalize_plan(parse_plan(raw).unwrap(), &sample_task(), &available);
        assert_eq!(plan.queries.len(), 3, "google_news 单次任务最多 3 路");
        assert_eq!(plan.queries[0].query, "HBM4 三星 海力士 量产");
    }
}
