// 查询策略规划与补抓候选筛选：把“怎么搜、补抓哪些”从 runner 中剥离出来。

use std::collections::{HashMap, HashSet};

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

/// 单个信源在本轮检索规划中的预算与角色分工
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderBudget {
    pub provider_id: String,
    pub target_queries: usize,
    pub max_queries: usize,
    pub role: String,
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
7. 中文源（zhihu_site / zhihu_global）用中文检索词；brightdata、google_news、tavily、exa 均支持中英文，但给 brightdata 与 google_news 的检索词必须保持 2 到 4 个核心短语（空格分隔，不要用冗长逗号串、长串 AND/OR 或复杂语法）；rss 用简短关键词。
8. 【信源专长各司其职】严格参考输入中的 providerBudgets（各源建议路数 targetQueries、硬上限 maxQueries 与角色 role），按各源专长分工互补，绝不越界乱配：
   - arxiv：唯一专攻英文学术论文与预印本（算法架构、端到端模型、学术基准）；
   - brightdata / google_news：专攻一手实时行业新闻、商业化落地、车展/发布会、财报与融资动态；
   - tavily / exa：专攻行业深度报道、厂商官网公告、工程架构分析与供应链调研——严禁把学术论文/预印本检索词（如 arXiv、paper）或 arxiv.org 等论文库域名分配给 tavily / exa / brightdata / google_news；
   - rss：一手垂直媒体与官方工程博客；
   - zhihu_site / zhihu_global：中文社区实战拆解与行业观点补充（严控占席）。
   不要把全部路数堆到单一信源上，也不要超出任何源的 maxQueries。
9. domains 只有在 provider 的 supportsDomainFilter 为 true 时才有意义，否则留空数组；不要编造域名。
10. 每组 query 都不能为空字符串。
11. rationale 和每条 reason 用简短中文说明，方便用户看懂 Agent 为什么这么搜。
12. 严禁为 taskPreferences 中标注【少推/避开】的主题、以及 blocks（屏蔽词）中的主题规划任何检索词；标注【多推/偏好】的主题可以适当倾斜。
13. 【反茧房】必须以当前任务自身的 topics、angles 与 keywords 为核心展开检索，禁止因为 userProfile 里的个人身份、专业或兴趣，把跨领域任务强行掰偏成个人偏好方向。
14. 【广度保底】4 到 6 路查询中至少保留 1 路覆盖该任务领域的广度视角或重要行业进展，不要把全部查询都缩窄成极窄细分词，确保能捕捉该领域真正重大的变化。
15. userProfile 只用于理解阅读深度与噪音过滤，不构成对任务主题的收窄；taskPreferences 里的【少推/避开】红线只用于排除，绝不为它们生成任何检索词。
16. 只输出 JSON，不要解释或代码块标记。"#;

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
    let cleaned = raw.replace(
        [
            '"', '\'', '“', '”', '(', ')', '（', '）', ',', '，', '、', ';', '；',
        ],
        " ",
    );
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

        if query.provider_id == "brightdata" {
            let compact = sanitize_google_news_query(&query.query);
            if compact.is_empty() {
                continue;
            }
            query.query = compact;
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

        // 域名护栏：避免模型编造域名把搜索结果打成 0 条，并阻止通用新闻/搜索源越界去搜学术论文库。
        // zhihu_global 一律清空，执行时只用用户在设置里配置的 domains。
        let has_arxiv_available = allowed.contains("arxiv");
        if query.provider_id == "zhihu_global" {
            query.domains.clear();
        } else if matches!(query.provider_id.as_str(), "tavily" | "exa" | "brightdata") {
            let mut cleaned: Vec<String> = Vec::new();
            for domain in query.domains.drain(..) {
                let domain = domain.trim().to_lowercase();
                if has_arxiv_available && is_academic_repo_domain(&domain) {
                    continue;
                }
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
                terms.iter().take(3).cloned().collect::<Vec<_>>().join(" ")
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

/// 学术论文预印本/文献库域名：当任务启用了 arXiv 时，禁止通用搜索引擎越界限定这些域名
fn is_academic_repo_domain(domain: &str) -> bool {
    const ACADEMIC_REPOS: &[&str] = &[
        "arxiv.org",
        "researchgate.net",
        "mdpi.com",
        "semanticscholar.org",
        "springer.com",
        "ieeexplore.ieee.org",
        "sciencedirect.com",
    ];
    ACADEMIC_REPOS
        .iter()
        .any(|repo| domain == *repo || domain.ends_with(&format!(".{repo}")))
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

fn is_primary_engine(id: &str) -> bool {
    matches!(id, "brightdata" | "tavily" | "exa" | "google_news")
}

fn is_community_source(id: &str) -> bool {
    matches!(id, "zhihu_site" | "zhihu_global")
}

fn provider_role_label(id: &str) -> &'static str {
    match id {
        "brightdata" | "google_news" => "一手实时新闻主力",
        "tavily" | "exa" => "深度检索主力",
        "rss" => "一手订阅源",
        "arxiv" => "英文学术论文",
        "zhihu_site" | "zhihu_global" => "社区观点补充",
        _ => "通用检索",
    }
}

/// 配额感知的多源预算计算：
/// - 在 total_slots（上限 6 路）内优先让多个搜索主力源均衡分摊，受剩余配额裁剪；
/// - 只要存在至少一个一手或实时新闻源，社区源合计预算上限严格控制在 1-2 路；
/// - rss 与 arxiv 各自保留合理席位（各 1 路），不挤占实时新闻主力。
pub fn compute_provider_budgets(
    available: &[PlannerProvider],
    remaining_map: &HashMap<String, Option<u32>>,
    total_slots: usize,
) -> Vec<ProviderBudget> {
    let slots = total_slots.min(6);
    if available.is_empty() || slots == 0 {
        return available
            .iter()
            .map(|p| ProviderBudget {
                provider_id: p.id.clone(),
                target_queries: 0,
                max_queries: 0,
                role: provider_role_label(&p.id).to_string(),
            })
            .collect();
    }

    let hard_caps: HashMap<&str, usize> = available
        .iter()
        .map(|p| {
            let mut cap = remaining_map
                .get(&p.id)
                .copied()
                .flatten()
                .map(|v| v as usize)
                .unwrap_or(slots)
                .min(slots);
            if p.id == "google_news" {
                cap = cap.min(3);
            }
            (p.id.as_str(), cap)
        })
        .collect();

    let active_primary: Vec<&str> = available
        .iter()
        .filter(|p| is_primary_engine(&p.id) && hard_caps[p.id.as_str()] > 0)
        .map(|p| p.id.as_str())
        .collect();
    let active_fixed: Vec<&str> = available
        .iter()
        .filter(|p| matches!(p.id.as_str(), "rss" | "arxiv") && hard_caps[p.id.as_str()] > 0)
        .map(|p| p.id.as_str())
        .collect();
    let active_community: Vec<&str> = available
        .iter()
        .filter(|p| is_community_source(&p.id) && hard_caps[p.id.as_str()] > 0)
        .map(|p| p.id.as_str())
        .collect();
    let has_non_community = !active_primary.is_empty() || !active_fixed.is_empty();

    let mut targets: HashMap<&str, usize> = available.iter().map(|p| (p.id.as_str(), 0)).collect();
    let mut maxes: HashMap<&str, usize> = available.iter().map(|p| (p.id.as_str(), 0)).collect();
    let mut used = 0usize;

    // 1. 固定席位：rss 与 arxiv 各保留 1 路（不挤占新闻主力）
    for &id in &active_fixed {
        let cap = hard_caps[id].min(1);
        maxes.insert(id, cap);
        if used < slots && cap > 0 {
            targets.insert(id, 1);
            used += 1;
        }
    }

    // 2. 社区源席位：只要存在一手/实时新闻/学术源，社区源合计上限严格控制在 1-2 路
    if !active_community.is_empty() {
        if has_non_community {
            let combined_cap = if active_community.len() == 1 && active_primary.len() >= 2 {
                1
            } else {
                2
            };
            let mut comm_max_left = combined_cap;
            for &id in &active_community {
                let per_cap = if active_community.len() >= 2 {
                    1
                } else {
                    comm_max_left
                };
                let cap = hard_caps[id].min(per_cap).min(comm_max_left);
                maxes.insert(id, cap);
                comm_max_left = comm_max_left.saturating_sub(cap);
            }
            // 为主力源先预留至少 1 路/源，再给社区源分 target
            let reserve_for_primary = active_primary.len().min(slots.saturating_sub(used));
            let mut comm_target_budget = slots
                .saturating_sub(used + reserve_for_primary)
                .min(combined_cap);
            for &id in &active_community {
                if comm_target_budget == 0 {
                    break;
                }
                let cap = maxes[id];
                if cap > 0 {
                    targets.insert(id, 1);
                    used += 1;
                    comm_target_budget -= 1;
                }
            }
        } else {
            // 仅社区源可用时，在社区源之间均衡分摊全部路数
            let mut rem = slots.saturating_sub(used);
            let mut progress = true;
            while rem > 0 && progress {
                progress = false;
                for &id in &active_community {
                    if rem == 0 {
                        break;
                    }
                    let cur = targets[id];
                    if cur < hard_caps[id] {
                        targets.insert(id, cur + 1);
                        used += 1;
                        rem -= 1;
                        progress = true;
                    }
                }
            }
            for &id in &active_community {
                maxes.insert(id, targets[id].max(1).min(hard_caps[id]));
            }
        }
    }

    // 3. 主力搜索源之间均衡分摊剩余名额，并受剩余配额硬上限裁剪
    if !active_primary.is_empty() {
        let mut rem = slots.saturating_sub(used);
        let mut progress = true;
        while rem > 0 && progress {
            progress = false;
            for &id in &active_primary {
                if rem == 0 {
                    break;
                }
                let cur = targets[id];
                if cur < hard_caps[id] {
                    targets.insert(id, cur + 1);
                    used += 1;
                    rem -= 1;
                    progress = true;
                }
            }
        }
        for &id in &active_primary {
            // 多主力源共存时将 max_queries 锚定到均衡分摊后的 target_queries（受硬上限裁剪），
            // 防止单个主力源吃满 6 路挤垮其余源的配额与覆盖面。
            let cap = if active_primary.len() == 1 {
                slots.min(hard_caps[id])
            } else {
                targets[id].min(hard_caps[id])
            };
            maxes.insert(id, cap);
        }

        // 若主力源因配额紧张仍留有空余路数，温和补回给仍有余量的社区源（合计仍不超 2）
        let mut leftover = slots.saturating_sub(used);
        if leftover > 0 && !active_community.is_empty() && has_non_community {
            let mut comm_total: usize = active_community.iter().map(|id| targets[id]).sum();
            for &id in &active_community {
                if leftover == 0 || comm_total >= 2 {
                    break;
                }
                let cur = targets[id];
                let cap = maxes[id].min(hard_caps[id]);
                if cur < cap {
                    targets.insert(id, cur + 1);
                    comm_total += 1;
                    leftover -= 1;
                }
            }
        }
    }

    // 4. 兜底其他未分类源（防御性兼容未来扩展）
    for p in available {
        let id = p.id.as_str();
        if !is_primary_engine(id) && !matches!(id, "rss" | "arxiv") && !is_community_source(id) {
            let cap = hard_caps[id];
            maxes.insert(id, cap);
            if used < slots && cap > 0 {
                targets.insert(id, 1);
                used += 1;
            }
        }
    }

    available
        .iter()
        .map(|p| ProviderBudget {
            provider_id: p.id.clone(),
            target_queries: targets[p.id.as_str()],
            max_queries: maxes[p.id.as_str()],
            role: provider_role_label(&p.id).to_string(),
        })
        .collect()
}

fn contains_cjk(text: &str) -> bool {
    text.chars()
        .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c) || ('\u{3400}'..='\u{4dbf}').contains(&c))
}

/// 检查一条查询是否适合重分配到目标信源：
/// - 绝不把纯中文查询分给 arxiv；
/// - 仅中文源（知乎）不承接纯英文无中文查询（除非目标支持英文）。
fn is_reassign_compatible(target: &PlannerProvider, query: &str) -> bool {
    if target.id == "arxiv" {
        let phrases = arxiv_english_phrases(query);
        return providers::arxiv::build_query(&phrases).is_some();
    }
    if target.id == "rss" {
        return true;
    }
    let supports_en = target.languages.iter().any(|l| l == "en");
    let supports_zh = target.languages.iter().any(|l| l == "zh");
    let has_cjk = contains_cjk(query);
    if has_cjk && !supports_zh {
        return false;
    }
    if !has_cjk && !supports_en {
        return false;
    }
    true
}

/// 代码级确定性重平衡：在 parse_plan + normalize_plan 之后执行，防止模型偏科或超额。
/// - 超出某源 budget.max_queries（或社区源合计超 2 路）的查询按轮转重分配给仍有余量且语言兼容的源；
/// - 重分配时按目标能力清空不支持的 domains、对 brightdata/google_news 精简短语、对 arxiv 转为合法英文语法；
/// - 若所有可用源均无剩余预算，则直接丢弃溢出查询。
pub fn rebalance_plan_queries(
    queries: Vec<SubQuery>,
    available: &[PlannerProvider],
    budgets: &[ProviderBudget],
) -> Vec<SubQuery> {
    if queries.is_empty() || budgets.is_empty() {
        return Vec::new();
    }

    let max_map: HashMap<&str, usize> = budgets
        .iter()
        .map(|b| (b.provider_id.as_str(), b.max_queries))
        .collect();
    let provider_map: HashMap<&str, &PlannerProvider> =
        available.iter().map(|p| (p.id.as_str(), p)).collect();
    let has_non_community_budget = budgets
        .iter()
        .any(|b| !is_community_source(&b.provider_id) && b.max_queries > 0);

    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut comm_total = 0usize;
    let mut kept: Vec<SubQuery> = Vec::new();
    let mut overflow: Vec<SubQuery> = Vec::new();

    for q in queries {
        let max_q = max_map.get(q.provider_id.as_str()).copied().unwrap_or(0);
        let cur = counts.get(&q.provider_id).copied().unwrap_or(0);
        let comm_blocked =
            has_non_community_budget && is_community_source(&q.provider_id) && comm_total >= 2;
        if cur < max_q && !comm_blocked {
            *counts.entry(q.provider_id.clone()).or_insert(0) += 1;
            if is_community_source(&q.provider_id) {
                comm_total += 1;
            }
            kept.push(q);
        } else {
            overflow.push(q);
        }
    }

    // 轮转顺序：优先把溢出查询分配给仍有余量的主力搜索源，再考虑其余可用源
    let mut candidate_order: Vec<&str> = budgets
        .iter()
        .filter(|b| is_primary_engine(&b.provider_id) && b.max_queries > 0)
        .map(|b| b.provider_id.as_str())
        .collect();
    for b in budgets {
        if !is_primary_engine(&b.provider_id) && b.max_queries > 0 {
            candidate_order.push(b.provider_id.as_str());
        }
    }

    let mut cursor = 0usize;
    for mut q in overflow {
        if kept.len() >= 6 || candidate_order.is_empty() {
            break;
        }
        // 信源专长隔离：超出配额的 arXiv 学术论文查询不重分配给通用新闻/搜索源，避免 Tavily 越界搜论文
        if q.provider_id == "arxiv" {
            continue;
        }
        let n = candidate_order.len();
        let mut reassigned = false;
        for step in 0..n {
            let idx = (cursor + step) % n;
            let target_id = candidate_order[idx];
            let max_q = max_map.get(target_id).copied().unwrap_or(0);
            let cur = counts.get(target_id).copied().unwrap_or(0);
            if cur >= max_q {
                continue;
            }
            if has_non_community_budget && is_community_source(target_id) && comm_total >= 2 {
                continue;
            }
            let Some(target) = provider_map.get(target_id).copied() else {
                continue;
            };
            if !is_reassign_compatible(target, &q.query) {
                continue;
            }

            // 按目标信源契约清洗查询词与域名
            let mut next_query = q.query.clone();
            if target.id == "arxiv" {
                let phrases = arxiv_english_phrases(&next_query);
                let Some(valid) = providers::arxiv::build_query(&phrases) else {
                    continue;
                };
                next_query = valid;
            } else if matches!(target.id.as_str(), "google_news" | "brightdata") {
                let compact = sanitize_google_news_query(&next_query);
                if compact.is_empty() {
                    continue;
                }
                next_query = compact;
            }

            q.provider_id = target.id.clone();
            q.query = next_query;
            if !target.supports_domain_filter || target.id == "zhihu_global" {
                q.domains.clear();
            } else if matches!(target.id.as_str(), "tavily" | "exa" | "brightdata") {
                q.domains.retain(|d| is_valid_domain(d));
                q.domains.truncate(3);
            }
            if q.reason.trim().is_empty() {
                q.reason = "按配额均衡重分配".to_string();
            } else if !q.reason.contains("均衡重分配") {
                q.reason.push_str("（按配额均衡重分配）");
            }

            *counts.entry(target.id.clone()).or_insert(0) += 1;
            if is_community_source(&target.id) {
                comm_total += 1;
            }
            kept.push(q);
            cursor = (idx + 1) % n;
            reassigned = true;
            break;
        }
        let _ = reassigned;
    }

    kept.truncate(6);
    kept
}

/// 调用模型生成检索计划；任何失败都降级为规则规划，返回 (计划, 是否降级)。
/// today 为当前本地日期（YYYY-MM-DD），recent_brief_titles 为该任务最近 1-2 期已推送标题。
#[allow(clippy::too_many_arguments)]
pub async fn plan_queries(
    cfg: &LlmConfig,
    task: &TaskConfig,
    available: &[PlannerProvider],
    remaining_map: &HashMap<String, Option<u32>>,
    user_profile: &str,
    task_preferences: &str,
    today: &str,
    recent_brief_titles: &[String],
) -> (SearchPlan, bool) {
    if available.is_empty() {
        return (fallback_plan(task, available), false);
    }

    let budgets = compute_provider_budgets(available, remaining_map, 6);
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
        "providerBudgets": budgets,
        "userProfile": user_profile,
        "taskPreferences": task_preferences,
    })
    .to_string();

    let fallback = || {
        let mut plan = fallback_plan(task, available);
        plan.queries = rebalance_plan_queries(plan.queries, available, &budgets);
        plan
    };
    match crate::llm::json_completion(cfg, PLANNER_PROMPT, &user).await {
        Ok(content) => match parse_plan(&content) {
            Ok(plan) => {
                let mut normalized = normalize_plan(plan, task, available);
                normalized.queries =
                    rebalance_plan_queries(normalized.queries, available, &budgets);
                if normalized.queries.is_empty() {
                    crate::logging::warn(
                        "查询规划降级：模型返回合法 JSON 但校验后没有任何有效子查询（全为假 id 或不合法信源）",
                    );
                    (fallback(), true)
                } else {
                    (normalized, false)
                }
            }
            Err(e) => {
                crate::logging::warn(&format!(
                    "查询规划降级：模型输出 JSON 解析失败 - {e}；原始输出片段：{}",
                    truncate_plan(&content, 500)
                ));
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
            PLANNER_PROMPT.contains("recentBriefTitles")
                && PLANNER_PROMPT.contains("today")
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
        let plan = normalize_plan(
            parse_plan(raw).unwrap(),
            &sample_task(),
            &sample_providers(),
        );
        assert_eq!(plan.queries.len(), 5);
        assert!(
            plan.queries
                .iter()
                .all(|q| q.provider_id != "unknown_source")
        );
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
        let plan = normalize_plan(
            parse_plan(raw).unwrap(),
            &sample_task(),
            &sample_providers(),
        );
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
        let plan = normalize_plan(
            parse_plan(raw).unwrap(),
            &sample_task(),
            &domain_providers(),
        );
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
        let plan = normalize_plan(
            parse_plan(raw).unwrap(),
            &sample_task(),
            &domain_providers(),
        );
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

        let phrases =
            arxiv_english_phrases("large language model, machine learning OR deep neural networks");
        assert_eq!(
            phrases,
            vec![
                "large language model",
                "machine learning",
                "deep neural networks"
            ]
        );

        let phrases = arxiv_english_phrases("大模型 large language model 研究");
        assert_eq!(phrases, vec!["large language model"]);
    }

    #[test]
    fn normalize_plan_arxiv_keeps_phrase_not_split_by_space() {
        let raw = r#"{"rationale":"测试","queries":[
            {"providerId":"arxiv","query":"large language model"}
        ]}"#;
        let plan = normalize_plan(
            parse_plan(raw).unwrap(),
            &sample_task(),
            &sample_providers(),
        );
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
        let plan = normalize_plan(
            parse_plan(raw).unwrap(),
            &sample_task(),
            &sample_providers(),
        );
        let q = arxiv_query_of(&plan).unwrap();
        assert_eq!(q, "all:\"GPT-5 release\"");
        assert!(!q.contains("固态电池"));

        let chinese_only = r#"{"rationale":"测试","queries":[
            {"providerId":"arxiv","query":"固态电池 量产"}
        ]}"#;
        let plan = normalize_plan(
            parse_plan(chinese_only).unwrap(),
            &sample_task(),
            &sample_providers(),
        );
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
        assert!(
            arxiv_query_of(&plan).is_none(),
            "无英文关键词时不应产生 arXiv 查询"
        );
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
        let plan = normalize_plan(
            parse_plan(raw).unwrap(),
            &sample_task(),
            &sample_providers(),
        );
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
        let plan = normalize_plan(
            parse_plan(raw).unwrap(),
            &sample_task(),
            &sample_providers(),
        );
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
            sample_item(
                "tavily",
                "摘要被截断，后面还有更多内容……",
                "https://example.com/b",
            ),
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
        candidates.push(sample_item(
            "tavily",
            "短摘要",
            "https://example.com/beyond-ten",
        ));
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

    fn make_provider(id: &str, langs: &[&str], supports_domain_filter: bool) -> PlannerProvider {
        PlannerProvider {
            id: id.to_string(),
            name: id.to_string(),
            languages: langs.iter().map(|s| s.to_string()).collect(),
            supports_domain_filter,
        }
    }

    #[test]
    fn compute_provider_budgets_balances_primary_engines_and_caps_community() {
        // 仅 tavily + exa -> 各分 3 路
        let two = vec![
            make_provider("tavily", &["zh", "en"], true),
            make_provider("exa", &["zh", "en"], true),
        ];
        let budgets = compute_provider_budgets(&two, &HashMap::new(), 6);
        assert_eq!(budgets[0].target_queries, 3);
        assert_eq!(budgets[1].target_queries, 3);

        // brightdata + tavily + exa -> 各分 2 路
        let three = vec![
            make_provider("brightdata", &["zh", "en"], true),
            make_provider("tavily", &["zh", "en"], true),
            make_provider("exa", &["zh", "en"], true),
        ];
        let budgets = compute_provider_budgets(&three, &HashMap::new(), 6);
        assert_eq!(budgets[0].target_queries, 2);
        assert_eq!(budgets[1].target_queries, 2);
        assert_eq!(budgets[2].target_queries, 2);

        // 主力源 + RSS + 知乎双源：社区源合计上限 <= 2，受配额裁剪
        let mixed = vec![
            make_provider("brightdata", &["zh", "en"], true),
            make_provider("tavily", &["zh", "en"], true),
            make_provider("rss", &["zh", "en"], false),
            make_provider("zhihu_site", &["zh"], false),
            make_provider("zhihu_global", &["zh"], true),
        ];
        let mut rem = HashMap::new();
        rem.insert("brightdata".to_string(), Some(1));
        rem.insert("tavily".to_string(), Some(3));
        let budgets = compute_provider_budgets(&mixed, &rem, 6);
        let by_id: HashMap<&str, &ProviderBudget> = budgets
            .iter()
            .map(|b| (b.provider_id.as_str(), b))
            .collect();
        assert_eq!(by_id["brightdata"].max_queries, 1, "应受剩余配额 1 裁剪");
        assert!(by_id["tavily"].max_queries <= 3);
        assert_eq!(by_id["rss"].max_queries, 1);
        assert!(
            by_id["zhihu_site"].max_queries + by_id["zhihu_global"].max_queries <= 2,
            "存在一手新闻源时社区源合计预算不得超过 2 路"
        );
    }

    #[test]
    fn rebalance_plan_queries_redistributes_excess_and_protects_arxiv_language() {
        let available = vec![
            make_provider("brightdata", &["zh", "en"], true),
            make_provider("tavily", &["zh", "en"], true),
            make_provider("arxiv", &["en"], false),
            make_provider("zhihu_global", &["zh"], true),
        ];
        let budgets = vec![
            ProviderBudget {
                provider_id: "brightdata".to_string(),
                target_queries: 2,
                max_queries: 2,
                role: "一手实时新闻主力".to_string(),
            },
            ProviderBudget {
                provider_id: "tavily".to_string(),
                target_queries: 2,
                max_queries: 2,
                role: "深度检索主力".to_string(),
            },
            ProviderBudget {
                provider_id: "arxiv".to_string(),
                target_queries: 1,
                max_queries: 1,
                role: "英文学术论文".to_string(),
            },
            ProviderBudget {
                provider_id: "zhihu_global".to_string(),
                target_queries: 1,
                max_queries: 1,
                role: "社区观点补充".to_string(),
            },
        ];

        // 模型严重偏科：把 5 路中文查询全塞给 tavily
        let skewed: Vec<SubQuery> = (1..=5)
            .map(|i| SubQuery {
                provider_id: "tavily".to_string(),
                query: format!("无人驾驶 商业化 进展 {i}"),
                angle: "商业化".to_string(),
                domains: vec!["reuters.com".to_string()],
                reason: "原计划".to_string(),
            })
            .collect();

        let balanced = rebalance_plan_queries(skewed, &available, &budgets);
        let count_of = |id: &str| balanced.iter().filter(|q| q.provider_id == id).count();
        assert_eq!(count_of("tavily"), 2, "tavily 不得超出 max_queries=2");
        assert_eq!(
            count_of("brightdata"),
            2,
            "溢出查询应优先均衡分摊到 brightdata"
        );
        assert_eq!(count_of("zhihu_global"), 1, "剩余 1 路可落到中文兼容源");
        assert_eq!(count_of("arxiv"), 0, "绝不把纯中文查询重分配给 arxiv");
        let zhihu_q = balanced
            .iter()
            .find(|q| q.provider_id == "zhihu_global")
            .unwrap();
        assert!(
            zhihu_q.domains.is_empty(),
            "重分配到 zhihu_global 时必须清空 domains"
        );
    }

    #[test]
    fn specialty_guard_strips_arxiv_domains_from_tavily_and_drops_arxiv_overflow() {
        let available = vec![
            make_provider("tavily", &["zh", "en"], true),
            make_provider("arxiv", &["en"], false),
        ];
        let raw = r#"{"rationale":"测试专长隔离","queries":[
            {"providerId":"tavily","query":"Robotaxi 商业化","domains":["arxiv.org","researchgate.net","reuters.com"]},
            {"providerId":"arxiv","query":"end-to-end autonomous driving"},
            {"providerId":"arxiv","query":"world model autonomous driving"}
        ]}"#;
        let normalized = normalize_plan(parse_plan(raw).unwrap(), &sample_task(), &available);
        assert_eq!(
            normalized.queries[0].domains,
            vec!["reuters.com"],
            "启用 arXiv 时应从 tavily 的 domains 中剔除学术论文库域名"
        );

        let budgets = compute_provider_budgets(&available, &HashMap::new(), 6);
        let balanced = rebalance_plan_queries(normalized.queries, &available, &budgets);
        assert_eq!(
            balanced.iter().filter(|q| q.provider_id == "arxiv").count(),
            1
        );
        assert_eq!(
            balanced
                .iter()
                .filter(|q| q.provider_id == "tavily")
                .count(),
            1,
            "溢出的 arXiv 论文查询不得被重分配给 tavily"
        );
    }
}
