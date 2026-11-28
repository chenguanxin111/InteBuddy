// 节点事件追踪（1.3B）：单条智能核验。
// 流程：取证（官网正文 → 模型判定是否需联网补查 → 差异化搜索）→ 模型结构化 → 代码校验。
// 本模块不直接写库，由调用方把校验后的字段交给 store 与状态机。

use std::collections::HashMap;

use chrono::{Datelike, NaiveDate};
use serde_json::Value;

use super::state_machine::{DATE_FMT, parse_date};
use super::store::WatchlistItemRow;
use crate::llm;
use crate::providers::{self, ProviderConfig, SearchRequest};
use crate::settings::LlmConfig;
use crate::tools::web_fetch;

/// 可用的联网搜索源优先级（arxiv / rss 不适合赛事核验，不参与）
const SEARCH_ORDER: [&str; 4] = ["tavily", "exa", "zhihu_global", "zhihu_site"];

/// 官网直抓适用的状态：临近、已锁定、即将截止
const FETCH_STATES: [&str; 3] = ["APPROACHING", "CONFIRMED", "URGENT"];

/// 核验后经代码校验的字段。None 表示本次没查到，写库时保留旧值。
#[derive(Debug, Clone, Default)]
pub struct ProbeFields {
    pub estimated_window: Option<String>,
    pub estimated_month: Option<i32>,
    pub exact_start_at: Option<String>,
    pub exact_deadline: Option<String>,
    pub verified_url: Option<String>,
    pub latest_update: Option<String>,
    /// 仅当证据明确说明本年度停办/取消才为 true
    pub cancelled_this_year: bool,
}

/// 当前已启用且配置好密钥的联网搜索源
pub fn available_search_sources(configs: &HashMap<String, ProviderConfig>) -> Vec<&'static str> {
    SEARCH_ORDER
        .iter()
        .copied()
        .filter(|id| {
            configs
                .get(*id)
                .map(|cfg| cfg.enabled && !cfg.api_key.trim().is_empty())
                .unwrap_or(false)
        })
        .collect()
}

/// 无任何搜索源时给用户的明确提示
pub fn no_source_message() -> String {
    "当前没有启用可用的联网搜索源（arXiv / RSS 不适合赛事核验）。请到「设置 · 情报源」启用并配置 Tavily、Exa 或知乎搜索后再试。".to_string()
}

/// 核验单条。无搜索源且无官网链接时返回清晰错误，供手动核验提示、后台批次跳过。
pub async fn probe_item(
    cfg: &LlmConfig,
    configs: &HashMap<String, ProviderConfig>,
    item: &WatchlistItemRow,
    today: NaiveDate,
) -> Result<ProbeFields, String> {
    let sources = available_search_sources(configs);
    if sources.is_empty() && item.verified_url.is_none() {
        return Err(no_source_message());
    }

    let mut evidence = String::new();
    let mut trusted_url: Option<String> = None;
    let has_url = item
        .verified_url
        .as_deref()
        .map(|url| url.starts_with("http"))
        .unwrap_or(false);

    // 1) 官网正文优先：状态适用的条目先直抓，再让模型判断本页是否含最新周期信息
    if has_url && FETCH_STATES.contains(&item.state.as_str()) {
        let url = item.verified_url.clone().unwrap_or_default();
        match web_fetch::fetch_webpage(&url, 3000).await {
            Ok(page) => {
                trusted_url = Some(page.final_url.clone());
                evidence.push_str(&format!(
                    "【官网正文 {}\n标题：{}\n{}】\n\n",
                    page.final_url, page.title, page.text
                ));
                if !sources.is_empty() {
                    if let Ok(raw) = structured_extract(cfg, item, today, &evidence, true).await {
                        if !raw.need_search {
                            return Ok(validate(raw.fields, item, today, &evidence, &url));
                        }
                    }
                } else {
                    // 没有搜索源时，直接解析官网正文
                    let raw = structured_extract(cfg, item, today, &evidence, false).await?;
                    return Ok(validate(raw.fields, item, today, &evidence, &url));
                }
            }
            Err(e) => {
                crate::logging::warn(&format!("核验官网抓取失败 {}: {e}", item.name));
            }
        }
    }

    if sources.is_empty() {
        return Err(no_source_message());
    }

    // 2) 联网补查：按状态差异化构造检索词（带主办方防重名、覆盖跨年届次）
    let query = build_query(item, today);
    let mut search_hits = 0usize;
    let mut fetched_official = false;

    for source in sources.iter().take(2) {
        let Some(pcfg) = configs.get(*source) else {
            continue;
        };
        let request = SearchRequest {
            query: query.clone(),
            limit: 5,
            // 必须清空域名白名单与时间窗，避免日报配置把官网全过滤掉
            since_secs: None,
            domains: Vec::new(),
            exclude_domains: Vec::new(),
            // 知乎全网显式走全库，不用 realtime
            search_db: Some("all".to_string()),
        };
        match providers::search(source, &request, pcfg, &[]).await {
            Ok(list) => {
                search_hits += list.len();
                for it in list.iter() {
                    evidence.push_str(&format!("- {} | {}\n  {}\n", it.title, it.url, it.snippet));
                }
                // 对高可信官网结果最多补抓 1 条正文
                if !fetched_official {
                    if let Some(pick) = list.iter().find(|it| looks_official(&it.url, item)) {
                        if trusted_url.is_none()
                            || trusted_url.as_deref() != Some(pick.url.as_str())
                        {
                            if let Ok(page) = web_fetch::fetch_webpage(&pick.url, 2500).await {
                                trusted_url = Some(page.final_url.clone());
                                evidence.push_str(&format!(
                                    "\n【官网正文 {}】\n{}\n",
                                    page.final_url, page.text
                                ));
                                fetched_official = true;
                            }
                        }
                    }
                }
            }
            Err(e) => crate::logging::warn(&format!("核验搜索 {source} 失败: {e}")),
        }
        // 只有本次联网真的命中才停；否则继续尝试下一个搜索源
        if search_hits > 0 {
            break;
        }
    }

    // 所有搜索源都没命中：不再用已判定无新信息的旧正文重复抽取
    if search_hits == 0 {
        return Err(format!(
            "未检索到「{}」的有效信息（已尝试 {} 个搜索源）",
            item.name,
            sources.len().min(2)
        ));
    }

    // 3) 结构化 + 代码校验
    let raw = structured_extract(cfg, item, today, &evidence, false).await?;
    let base_url = trusted_url.as_deref().or(item.verified_url.as_deref());
    Ok(validate(
        raw.fields,
        item,
        today,
        &evidence,
        base_url.unwrap_or(""),
    ))
}

// ---------- 检索词 ----------

/// 按状态差异化构造搜索词；含主办方防重名；跨年时覆盖今年与次年届次。
pub fn build_query(item: &WatchlistItemRow, today: NaiveDate) -> String {
    let organizer = item.organizer.as_deref().unwrap_or("").trim().to_string();
    let years = query_years(item, today);
    let year_token = years
        .iter()
        .map(|y| y.to_string())
        .collect::<Vec<_>>()
        .join(" ");
    let name = item.name.trim();

    let mut parts = vec![name.to_string()];
    if !organizer.is_empty() {
        parts.push(organizer);
    }

    if item.state == "UNLOCATED" {
        // 摸底：定位官网入口与往年常规月份，即使今年没发也要摸出规律
        parts.push("官网".to_string());
        parts.push("报名时间".to_string());
        parts.push("往年".to_string());
        parts.push("历年".to_string());
        parts.push("月份".to_string());
        // 有跨年/次年线索时才补年份，避免用当年年份把往年规律搜没了
        if years.len() > 1 || years.first() != Some(&today.year()) {
            parts.push(year_token);
        }
    } else {
        // 盯防：最新公告与截止变动
        parts.push(year_token);
        parts.push("报名通知".to_string());
        parts.push("截止时间".to_string());
        parts.push("最新".to_string());
    }
    parts.join(" ")
}

/// 检索目标年份，可能有多个（年底需要同时覆盖今年与次年）。
/// 优先级：未过期截止日 → 预计月份 → 年底兜底。
fn query_years(item: &WatchlistItemRow, today: NaiveDate) -> Vec<i32> {
    // 已有当前有效周期的截止日：直接以截止日所在年份为准
    if let Some(deadline) = parse_date(item.exact_deadline.as_deref()) {
        if deadline >= today {
            return vec![deadline.year()];
        }
    }
    // 预计月份：本月及以后仍是今年，早于本月才是明年
    if let Some(month) = item.estimated_month.filter(|m| (1..=12).contains(m)) {
        let year = if (month as u32) >= today.month() {
            today.year()
        } else {
            today.year() + 1
        };
        return vec![year];
    }
    // 都没有且处于 10-12 月：同时带今年与明年，避免漏掉年底本年度赛事或跨年新届次
    if today.month() >= 10 {
        return vec![today.year(), today.year() + 1];
    }
    vec![today.year()]
}

/// 粗略判断是否为官方/教育网域名，用于补抓正文
fn looks_official(url: &str, item: &WatchlistItemRow) -> bool {
    let url = url.to_lowercase();
    if item
        .verified_url
        .as_deref()
        .map(|v| providers::normalize_url(v) == providers::normalize_url(&url))
        .unwrap_or(false)
    {
        return true;
    }
    url.contains(".edu.cn")
        || url.contains(".gov.cn")
        || url.contains(".org.cn")
        || url.contains("competition")
        || url.contains(".org")
}

// ---------- 模型结构化 ----------

struct RawExtract {
    fields: ProbeFields,
    need_search: bool,
}

async fn structured_extract(
    cfg: &LlmConfig,
    item: &WatchlistItemRow,
    today: NaiveDate,
    evidence: &str,
    allow_need_search: bool,
) -> Result<RawExtract, String> {
    let state_hint = match item.state.as_str() {
        "UNLOCATED" => {
            "尚在摸底：重点定位官网入口与往年常规月份窗口；若只有往年已过期通知，只提取月份规律，exactDeadline 必须留空。"
        }
        "DORMANT" => "远期休眠：只关注是否出现新一年度报名窗口。",
        _ => "已在窗口期：重点关注最新公告、报名开始与截止是否变动、是否延期或停办。",
    };
    let need_search_rule = if allow_need_search {
        "若该页面明显不是本年度/最新周期的报名通知（如只是首页、旧新闻、往年通知），needSearch 置 true；否则 false。"
    } else {
        "needSearch 固定 false。"
    };
    let system = format!(
        r#"你是赛事报名信息核验助手。只依据「证据」作答，严禁编造。
只输出 JSON：
{{"estimatedWindow":"每年3-4月或null","estimatedMonth":3或null,"exactStartAt":"YYYY-MM-DD或null","exactDeadline":"YYYY-MM-DD或null","verifiedUrl":"http(s)链接或null","latestUpdate":"一句话中文进展","isCancelledThisYear":false,"needSearch":false}}
铁律：
1. 证据没写明的日期、年份、链接一律 null，不得猜测，严禁编造。
2. isCancelledThisYear 仅当证据明确说明本年度停办/取消才为 true；「通知尚未发布 / 还未公布」必须为 false。
3. 若证据只有往年已过期的报名通知，不得把旧截止日填入 exactDeadline，应提取 estimatedMonth 作为每年规律并让 exactDeadline 留空。
4. verifiedUrl 必须是证据中真实出现的链接。
5. {state_hint}
6. {need_search_rule}
只输出 JSON，不要解释。"#
    );
    let user = format!(
        "今天日期：{}\n赛事：{}（主办方：{}）\n证据：\n{}",
        today.format(DATE_FMT),
        item.name,
        item.organizer.as_deref().unwrap_or("未知"),
        evidence
    );
    let content = llm::json_completion(cfg, &system, &user).await?;
    Ok(parse_extract(&content))
}

fn parse_extract(content: &str) -> RawExtract {
    let value = parse_json_object(content);
    let month = value.get("estimatedMonth").and_then(as_month);
    RawExtract {
        fields: ProbeFields {
            estimated_window: opt_string(value.get("estimatedWindow")),
            estimated_month: month,
            exact_start_at: valid_date(value.get("exactStartAt")),
            exact_deadline: valid_date(value.get("exactDeadline")),
            verified_url: opt_string(value.get("verifiedUrl"))
                .filter(|u| u.starts_with("http://") || u.starts_with("https://")),
            latest_update: opt_string(value.get("latestUpdate")),
            cancelled_this_year: value
                .get("isCancelledThisYear")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        },
        need_search: value
            .get("needSearch")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    }
}

fn parse_json_object(content: &str) -> Value {
    let mut text = content.trim();
    if let Some(rest) = text.strip_prefix("```json") {
        text = rest.trim();
    } else if let Some(rest) = text.strip_prefix("```") {
        text = rest.trim();
    }
    if let Some(rest) = text.strip_suffix("```") {
        text = rest.trim();
    }
    if let Ok(v) = serde_json::from_str::<Value>(text) {
        return v;
    }
    match (text.find('{'), text.rfind('}')) {
        (Some(s), Some(e)) if e > s => serde_json::from_str(&text[s..=e]).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

fn opt_string(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?.trim().to_string();
    if text.is_empty() || text.eq_ignore_ascii_case("null") {
        None
    } else {
        Some(text)
    }
}

fn as_month(value: &Value) -> Option<i32> {
    let m = value
        .as_i64()
        .or_else(|| value.as_str().and_then(|s| s.trim().parse::<i64>().ok()))?;
    if (1..=12).contains(&m) {
        Some(m as i32)
    } else {
        None
    }
}

/// 只接受合法的 YYYY-MM-DD（允许带时分秒，取前 10 位）
fn valid_date(value: Option<&Value>) -> Option<String> {
    let raw = opt_string(value)?;
    parse_date(Some(&raw)).map(|d| d.format(DATE_FMT).to_string())
}

// ---------- 代码校验 ----------

/// 校验模型输出：链接须出现在证据中；往年旧截止日不得直接落为 exactDeadline。
fn validate(
    mut fields: ProbeFields,
    item: &WatchlistItemRow,
    today: NaiveDate,
    evidence: &str,
    trusted_url: &str,
) -> ProbeFields {
    // verifiedUrl 必须真实出现在证据或原官网链接中
    let url_ok = fields
        .verified_url
        .as_deref()
        .map(|u| {
            evidence.contains(u)
                || providers::normalize_url(u) == providers::normalize_url(trusted_url)
                || item
                    .verified_url
                    .as_deref()
                    .map(|old| providers::normalize_url(old) == providers::normalize_url(u))
                    .unwrap_or(false)
        })
        .unwrap_or(false);
    if !url_ok {
        fields.verified_url = None;
    }
    if fields.verified_url.is_none() && trusted_url.starts_with("http") {
        fields.verified_url = Some(trusted_url.to_string());
    }

    // 往年旧截止日防误判：尚未锁定当前周期截止日 + 已过去的截止日 → 只留月份规律。
    // 覆盖 UNLOCATED / DORMANT / APPROACHING，避免模型误填去年日期直接判 EXPIRED。
    let has_current_deadline = item
        .exact_deadline
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    if !has_current_deadline {
        if let Some(deadline) = parse_date(fields.exact_deadline.as_deref()) {
            if deadline < today {
                if fields.estimated_month.is_none() {
                    fields.estimated_month = Some(deadline.month() as i32);
                }
                fields.exact_deadline = None;
                fields.exact_start_at = None;
            }
        }
    }

    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(state: &str, month: Option<i32>) -> WatchlistItemRow {
        WatchlistItemRow {
            id: 1,
            watchlist_id: 1,
            name: "蓝桥杯".into(),
            category: None,
            level: None,
            organizer: Some("工信部".into()),
            notes: None,
            priority: "P0".into(),
            triage_reason: None,
            state: state.into(),
            estimated_window: None,
            estimated_month: month,
            exact_start_at: None,
            exact_deadline: None,
            verified_url: None,
            latest_update: None,
            last_checked_at: None,
            next_check_at: None,
            reminded_stage: 0,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 24).unwrap()
    }

    #[test]
    fn unlocated_query_covers_history_and_organizer() {
        let q = build_query(&item("UNLOCATED", None), today());
        assert!(q.contains("蓝桥杯"));
        assert!(q.contains("工信部"));
        assert!(q.contains("往年"));
        // 11 月无月份线索：同时覆盖今年与次年
        assert!(q.contains("2026"));
        assert!(q.contains("2027"));
    }

    #[test]
    fn approaching_query_targets_latest_notice() {
        let q = build_query(&item("APPROACHING", None), today());
        assert!(q.contains("2026"));
        assert!(q.contains("2027"));
        assert!(q.contains("报名通知"));
        assert!(q.contains("截止时间"));
    }

    #[test]
    fn november_uses_current_year_for_december_event() {
        // 11 月查预计 12 月的赛事：应仍搜今年，而不是一刀切跳到明年
        let q = build_query(&item("APPROACHING", Some(12)), today());
        assert!(q.contains("2026"));
        assert!(!q.contains("2027"));
    }

    #[test]
    fn deadline_year_wins_over_month_hint() {
        let mut it = item("CONFIRMED", Some(3));
        it.exact_deadline = Some("2026-12-20".into());
        let q = build_query(&it, today());
        assert!(q.contains("2026"));
        assert!(!q.contains("2027"));
    }

    #[test]
    fn old_deadline_becomes_month_in_unlocated() {
        let evidence = "2025年报名截止 2025-03-15";
        let fields = ProbeFields {
            exact_deadline: Some("2025-03-15".into()),
            ..Default::default()
        };
        let out = validate(fields, &item("UNLOCATED", None), today(), evidence, "");
        assert_eq!(out.exact_deadline, None);
        assert_eq!(out.estimated_month, Some(3));
    }

    #[test]
    fn fabricated_url_dropped() {
        let fields = ProbeFields {
            verified_url: Some("https://fake.example.com".into()),
            ..Default::default()
        };
        let out = validate(fields, &item("CONFIRMED", None), today(), "无关证据", "");
        assert_eq!(out.verified_url, None);
    }

    #[test]
    fn old_deadline_blocked_for_dormant_and_approaching() {
        // DORMANT / APPROACHING 尚未锁定当前周期，模型误填往年旧日期必须被拦下
        for state in ["DORMANT", "APPROACHING"] {
            let fields = ProbeFields {
                exact_deadline: Some("2025-03-15".into()),
                exact_start_at: Some("2025-01-10".into()),
                ..Default::default()
            };
            let out = validate(fields, &item(state, None), today(), "", "");
            assert_eq!(out.exact_deadline, None, "{state} 不应保留往年截止日");
            assert_eq!(out.exact_start_at, None, "{state} 不应保留往年开始日");
            assert_eq!(out.estimated_month, Some(3), "{state} 应提取月份规律");
        }
    }

    #[test]
    fn future_deadline_kept_in_unlocated() {
        let fields = ProbeFields {
            exact_deadline: Some("2027-03-15".into()),
            ..Default::default()
        };
        let out = validate(fields, &item("UNLOCATED", None), today(), "", "");
        assert_eq!(out.exact_deadline.as_deref(), Some("2027-03-15"));
    }

    #[test]
    fn parse_extract_handles_fences_and_null() {
        let raw = parse_extract(
            "```json\n{\"estimatedMonth\":3,\"exactDeadline\":null,\"needSearch\":true}\n```",
        );
        assert_eq!(raw.fields.estimated_month, Some(3));
        assert_eq!(raw.fields.exact_deadline, None);
        assert!(raw.need_search);
    }
}
