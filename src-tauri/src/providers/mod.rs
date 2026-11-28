// 可插拔情报源供应商中心
// 设计：runner.rs 只负责编排，所有“怎么检索”的差异收敛在 providers/*。

pub mod arxiv;
pub mod brightdata;
pub mod exa;
pub mod google_news;
pub mod quota;
pub mod rss;
pub mod tavily;
pub mod zhihu;

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use rusqlite::Connection;
use serde::Serialize;

use crate::items::NewItem;
use crate::settings;

/// 供应商类型。CustomCli 是架构扩展槽：
/// 未来可接入本地 CLI 或 MCP 情报源（如 Grok CLI），本阶段只保留类型与元数据，不执行子进程。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    Arxiv,
    BrightData,
    GoogleNews,
    Rss,
    ZhihuSite,
    ZhihuGlobal,
    Tavily,
    Exa,
    /// 预留扩展槽：未来接入外部 CLI / MCP 情报源（如 Grok CLI），本阶段不实现真实子进程
    #[allow(dead_code)]
    CustomCli,
}

impl ProviderKind {
    /// 前端展示用的能力类型：search / feed / deep_qa / custom_cli
    pub fn as_str(self) -> &'static str {
        match self {
            ProviderKind::Arxiv
            | ProviderKind::BrightData
            | ProviderKind::GoogleNews
            | ProviderKind::ZhihuSite
            | ProviderKind::ZhihuGlobal => "search",
            ProviderKind::Rss => "feed",
            ProviderKind::Tavily | ProviderKind::Exa => "search",
            ProviderKind::CustomCli => "custom_cli",
        }
    }
}

/// 供应商能力标签，前端据此展示「时间过滤 / 域名白名单 / 中英文」等
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub supports_time_filter: bool,
    pub supports_domain_filter: bool,
    pub languages: Vec<String>,
    pub daily_quota: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderMeta {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub builtin: bool,
    pub requires_key: bool,
    pub configured: bool,
    pub enabled: bool,
    pub capabilities: Capabilities,
    pub description: String,
    pub key_hint: String,
    pub domains: String,
    pub search_db: String,
    pub search_depth: String,
    pub zone: String,
    pub search_mode: String,
    pub monthly_quota: u32,
    pub daily_quota_limit: u32,
    pub per_task_limit: u32,
    pub daily_search_used: u32,
    pub monthly_search_used: u32,
    pub daily_used: Option<u32>,
}

/// 供 LLM 与任务草稿使用的最小情报源信息
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderOption {
    pub id: String,
    pub name: String,
    pub languages: Vec<String>,
}

/// 统一检索入参：所有适配器都从这里取参数
#[derive(Debug, Clone, Default)]
pub struct SearchRequest {
    pub query: String,
    pub limit: u32,
    pub since_secs: Option<i64>,
    pub domains: Vec<String>,
    /// 排除域名列表（如任务已勾选 arXiv 时，避免 Tavily/Exa 越界搜回大量论文页）
    pub exclude_domains: Vec<String>,
    pub search_db: Option<String>,
    /// 可选检索模式覆写（如时刻表核验调用 Bright Data 时强制走 "web" 网页模式而非 "news"）
    pub search_mode: Option<String>,
}

/// 单个供应商的运行期配置（在进入 async 前从数据库读出，避免跨 await 持锁）
#[derive(Debug, Clone, Default)]
pub struct ProviderConfig {
    pub enabled: bool,
    pub api_key: String,
    pub domains: Vec<String>,
    pub search_db: String,
    pub search_depth: String,
    pub zone: String,
    pub search_mode: String,
}

struct Definition {
    id: &'static str,
    name: &'static str,
    kind: ProviderKind,
    builtin: bool,
    requires_key: bool,
    default_enabled: bool,
    supports_time_filter: bool,
    supports_domain_filter: bool,
    languages: &'static [&'static str],
    daily_quota: Option<u32>,
    description: &'static str,
}

const DEFINITIONS: &[Definition] = &[
    Definition {
        id: "arxiv",
        name: "arXiv",
        kind: ProviderKind::Arxiv,
        builtin: true,
        requires_key: false,
        default_enabled: true,
        supports_time_filter: true,
        supports_domain_filter: false,
        languages: &["en"],
        daily_quota: None,
        description: "学术论文源，零密钥；自动只用英文检索词",
    },
    Definition {
        id: "google_news",
        name: "Google 新闻",
        kind: ProviderKind::GoogleNews,
        builtin: true,
        requires_key: false,
        default_enabled: true,
        supports_time_filter: true,
        supports_domain_filter: false,
        languages: &["zh", "en"],
        daily_quota: None,
        description: "零密钥实时新闻源，自动识别中英文并标注一手媒体；连接异常时自动快速退出",
    },
    Definition {
        id: "rss",
        name: "RSS / Atom",
        kind: ProviderKind::Rss,
        builtin: true,
        requires_key: false,
        default_enabled: true,
        supports_time_filter: true,
        supports_domain_filter: false,
        languages: &["zh", "en"],
        daily_quota: None,
        description: "订阅标准 RSS 2.0 / Atom 源，零密钥；可维护多个订阅地址",
    },
    Definition {
        id: "zhihu_site",
        name: "知乎站内",
        kind: ProviderKind::ZhihuSite,
        builtin: false,
        requires_key: true,
        default_enabled: true,
        supports_time_filter: true,
        supports_domain_filter: false,
        languages: &["zh"],
        daily_quota: Some(100),
        description: "知乎站内搜索（每天 5000 次额度）；接口不支持时间参数，改为本地时间窗过滤；直答深挖单独每天 100 次",
    },
    Definition {
        id: "zhihu_global",
        name: "知乎全网",
        kind: ProviderKind::ZhihuGlobal,
        builtin: false,
        requires_key: true,
        default_enabled: true,
        supports_time_filter: true,
        supports_domain_filter: true,
        languages: &["zh"],
        daily_quota: None,
        description: "知乎全网搜索（每天 5000 次额度）；支持域名白名单与实时/全库检索",
    },
    Definition {
        id: "brightdata",
        name: "Bright Data SERP",
        kind: ProviderKind::BrightData,
        builtin: false,
        requires_key: true,
        default_enabled: false,
        supports_time_filter: true,
        supports_domain_filter: true,
        languages: &["zh", "en"],
        daily_quota: None,
        description: "通过 SERP API 获取 Google 新闻与网页一手资讯，需配置 API Key 与 Zone",
    },
    Definition {
        id: "tavily",
        name: "Tavily",
        kind: ProviderKind::Tavily,
        builtin: false,
        requires_key: true,
        default_enabled: false,
        supports_time_filter: true,
        supports_domain_filter: true,
        languages: &["zh", "en"],
        daily_quota: None,
        description: "面向 Agent 的联网搜索，自带干净正文摘要与域名过滤",
    },
    Definition {
        id: "exa",
        name: "Exa",
        kind: ProviderKind::Exa,
        builtin: false,
        requires_key: true,
        default_enabled: false,
        supports_time_filter: true,
        supports_domain_filter: true,
        languages: &["en", "zh"],
        daily_quota: None,
        description: "语义搜索，擅长定位官网、英文深度报道与技术博客",
    },
];

/// 知乎开放平台的密钥与直答额度键
pub const ZHIHU_SECRET_KEY: &str = "zhihu.accessSecret";
pub const ZHIHU_DIVE_DAY_KEY: &str = "zhihu.diveDay";
pub const ZHIHU_DIVE_COUNT_KEY: &str = "zhihu.diveCount";
pub const ZHIHU_DIVE_LIMIT: u32 = 100;

fn enabled_key(id: &str) -> String {
    format!("provider.{id}.enabled")
}

fn api_key_key(id: &str) -> String {
    format!("provider.{id}.apiKey")
}

/// 数据库未填密钥时回退到环境变量 / .env.local
fn env_secret(id: &str) -> Option<String> {
    match id {
        "brightdata" => crate::config::secret("BRIGHTDATA_API_KEY"),
        "tavily" => crate::config::secret("TAVILY_API_KEY"),
        "exa" => crate::config::secret("EXA_API_KEY"),
        _ => None,
    }
}

fn zone_key(id: &str) -> String {
    format!("provider.{id}.zone")
}

fn search_mode_key(id: &str) -> String {
    format!("provider.{id}.searchMode")
}

fn domains_key(id: &str) -> String {
    format!("provider.{id}.domains")
}

fn search_db_key(id: &str) -> String {
    format!("provider.{id}.searchDb")
}

fn search_depth_key(id: &str) -> String {
    format!("provider.{id}.searchDepth")
}

pub fn exists(id: &str) -> bool {
    DEFINITIONS.iter().any(|definition| definition.id == id)
}

/// 读取所有供应商的运行期配置
pub fn load_configs(conn: &Connection) -> HashMap<String, ProviderConfig> {
    let zhihu_secret = settings::zhihu_secret(conn).unwrap_or_default();
    let mut map = HashMap::new();

    for definition in DEFINITIONS {
        let enabled = settings::get(conn, &enabled_key(definition.id))
            .map(|value| value == "true" || value == "1")
            .unwrap_or(definition.default_enabled);
        let api_key = match definition.id {
            "zhihu_site" | "zhihu_global" => zhihu_secret.clone(),
            _ => settings::get(conn, &api_key_key(definition.id))
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .or_else(|| env_secret(definition.id))
                .unwrap_or_default(),
        };

        let zone = if definition.id == "brightdata" {
            settings::get(conn, &zone_key(definition.id))
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .or_else(|| crate::config::secret("BRIGHTDATA_ZONE"))
                .unwrap_or_else(|| brightdata::DEFAULT_ZONE.to_string())
        } else {
            String::new()
        };
        let search_mode = if definition.id == "brightdata" {
            settings::get(conn, &search_mode_key(definition.id))
                .map(|value| value.trim().to_ascii_lowercase())
                .filter(|value| matches!(value.as_str(), "news" | "web"))
                .unwrap_or_else(|| brightdata::DEFAULT_SEARCH_MODE.to_string())
        } else {
            String::new()
        };

        map.insert(
            definition.id.to_string(),
            ProviderConfig {
                enabled,
                api_key,
                domains: split_list(
                    &settings::get(conn, &domains_key(definition.id)).unwrap_or_default(),
                ),
                search_db: settings::get(conn, &search_db_key(definition.id)).unwrap_or_default(),
                search_depth: settings::get(conn, &search_depth_key(definition.id))
                    .unwrap_or_default(),
                zone,
                search_mode,
            },
        );
    }

    map
}

pub fn load_config(conn: &Connection, id: &str) -> Result<ProviderConfig, String> {
    load_configs(conn)
        .remove(id)
        .ok_or_else(|| format!("未知情报源 {id}"))
}

/// 当前真正可用的情报源：已启用，且可配密钥的源已经配置好密钥。
/// 用于对话生成任务草稿时提醒模型并做兜底过滤。
pub fn available(conn: &Connection) -> Vec<ProviderOption> {
    let configs = load_configs(conn);

    DEFINITIONS
        .iter()
        .filter_map(|definition| {
            let cfg = configs.get(definition.id)?;
            let configured = !definition.requires_key || !cfg.api_key.trim().is_empty();
            if !cfg.enabled || !configured {
                return None;
            }
            // RSS 是聚合源：只有用户至少添加并启用了 1 个订阅源才算真正可用
            if definition.id == "rss" {
                let has_enabled_feed = rss::list_enabled(conn)
                    .map(|feeds| !feeds.is_empty())
                    .unwrap_or(false);
                if !has_enabled_feed {
                    return None;
                }
            }

            Some(ProviderOption {
                id: definition.id.to_string(),
                name: definition.name.to_string(),
                languages: definition
                    .languages
                    .iter()
                    .map(|language| language.to_string())
                    .collect(),
            })
        })
        .collect()
}

/// 前端「情报源中心」的卡片数据
pub fn metas(conn: &Connection) -> Vec<ProviderMeta> {
    let configs = load_configs(conn);
    let daily_used = zhihu_dive_used(conn);
    let today = quota::local_today();

    DEFINITIONS
        .iter()
        .map(|definition| {
            let cfg = configs
                .get(definition.id)
                .cloned()
                .unwrap_or_else(|| ProviderConfig {
                    enabled: definition.default_enabled,
                    ..ProviderConfig::default()
                });
            let policy = quota::load_policy(conn, definition.id);
            let usage = quota::usage_on_day(conn, definition.id, &today);

            ProviderMeta {
                id: definition.id.to_string(),
                name: definition.name.to_string(),
                kind: definition.kind.as_str().to_string(),
                builtin: definition.builtin,
                requires_key: definition.requires_key,
                configured: !definition.requires_key || !cfg.api_key.trim().is_empty(),
                enabled: cfg.enabled,
                capabilities: Capabilities {
                    supports_time_filter: definition.supports_time_filter,
                    supports_domain_filter: definition.supports_domain_filter,
                    languages: definition
                        .languages
                        .iter()
                        .map(|language| language.to_string())
                        .collect(),
                    daily_quota: definition.daily_quota,
                },
                description: definition.description.to_string(),
                key_hint: key_hint(&cfg.api_key),
                domains: cfg.domains.join(", "),
                search_db: cfg.search_db,
                search_depth: cfg.search_depth,
                zone: cfg.zone,
                search_mode: cfg.search_mode,
                monthly_quota: policy.monthly_quota,
                daily_quota_limit: policy.daily_quota,
                per_task_limit: policy.per_task_limit,
                daily_search_used: usage.daily_used,
                monthly_search_used: usage.monthly_used,
                daily_used: definition.daily_quota.map(|_| daily_used),
            }
        })
        .collect()
}

pub fn meta(conn: &Connection, id: &str) -> Option<ProviderMeta> {
    metas(conn).into_iter().find(|meta| meta.id == id)
}

/// 保存供应商配置。`api_key` 为空表示不修改；其余字段传 None 表示保持原值。
#[allow(clippy::too_many_arguments)]
pub fn save_config(
    conn: &Connection,
    id: &str,
    enabled: bool,
    api_key: Option<&str>,
    domains: Option<&str>,
    search_db: Option<&str>,
    search_depth: Option<&str>,
    zone: Option<&str>,
    search_mode: Option<&str>,
    monthly_quota: Option<u32>,
    daily_quota_limit: Option<u32>,
    per_task_limit: Option<u32>,
) -> rusqlite::Result<()> {
    settings::set(
        conn,
        &enabled_key(id),
        if enabled { "true" } else { "false" },
    )?;

    if let Some(key) = api_key {
        let key = key.trim();
        if !key.is_empty() {
            match id {
                "zhihu_site" | "zhihu_global" => settings::set(conn, ZHIHU_SECRET_KEY, key)?,
                "brightdata" | "tavily" | "exa" => settings::set(conn, &api_key_key(id), key)?,
                _ => {}
            }
        }
    }

    if let Some(value) = domains {
        settings::set(conn, &domains_key(id), value.trim())?;
    }

    if let Some(value) = search_db {
        if id == "zhihu_global" {
            let value = value.trim();
            let value = if value == "all" { "all" } else { "realtime" };
            settings::set(conn, &search_db_key(id), value)?;
        }
    }

    if let Some(value) = search_depth {
        if id == "tavily" {
            let value = if value.trim() == "advanced" {
                "advanced"
            } else {
                "basic"
            };
            settings::set(conn, &search_depth_key(id), value)?;
        }
    }

    if let Some(value) = zone {
        if id == "brightdata" {
            let trimmed = value.trim();
            let zone_val = if trimmed.is_empty() {
                brightdata::DEFAULT_ZONE
            } else {
                trimmed
            };
            settings::set(conn, &zone_key(id), zone_val)?;
        }
    }

    if let Some(value) = search_mode {
        if id == "brightdata" {
            let mode_val = if value.trim().eq_ignore_ascii_case("web") {
                "web"
            } else {
                "news"
            };
            settings::set(conn, &search_mode_key(id), mode_val)?;
        }
    }

    quota::save_policy(conn, id, monthly_quota, daily_quota_limit, per_task_limit)?;

    Ok(())
}

/// 连通性测试用的最小查询
pub fn test_query(id: &str) -> &'static str {
    match id {
        "arxiv" => "large language model",
        "rss" => "",
        _ => "人工智能",
    }
}

/// 统一分发检索。单源失败由调用方记录进 missing_sources。
pub async fn search(
    source: &str,
    req: &SearchRequest,
    cfg: &ProviderConfig,
    feeds: &[rss::RssFeed],
) -> Result<Vec<NewItem>, String> {
    match source {
        "arxiv" => arxiv::search(&req.query, req.limit, req.since_secs).await,
        "brightdata" => {
            let mode = req
                .search_mode
                .as_deref()
                .filter(|m| !m.trim().is_empty())
                .unwrap_or(&cfg.search_mode);
            brightdata::search(
                &req.query,
                req.limit,
                req.since_secs,
                &req.domains,
                &cfg.api_key,
                &cfg.zone,
                mode,
            )
            .await
        }
        "google_news" => google_news::search(&req.query, req.limit, req.since_secs).await,
        "rss" => rss::search(feeds, req).await,
        "zhihu_site" => {
            zhihu::search_site(&req.query, req.limit, req.since_secs, &cfg.api_key).await
        }
        "zhihu_global" => {
            zhihu::search_global(
                &req.query,
                req.limit,
                req.since_secs,
                &req.domains,
                req.search_db.as_deref(),
                &cfg.api_key,
            )
            .await
        }
        "tavily" => {
            tavily::search(
                &req.query,
                req.limit,
                req.since_secs,
                &req.domains,
                &req.exclude_domains,
                &cfg.api_key,
                &cfg.search_depth,
            )
            .await
        }
        "exa" => {
            exa::search(
                &req.query,
                req.limit,
                req.since_secs,
                &req.domains,
                &req.exclude_domains,
                &cfg.api_key,
            )
            .await
        }
        other => Err(format!("未知情报源 {other}")),
    }
}

/// 今日知乎直答已用次数（跨天自动归零）
pub fn zhihu_dive_used(conn: &Connection) -> u32 {
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let (day, count) = zhihu_dive_usage(conn);
    if day == today { count } else { 0 }
}

fn zhihu_dive_usage(conn: &Connection) -> (String, u32) {
    let day = settings::get(conn, ZHIHU_DIVE_DAY_KEY).unwrap_or_default();
    let count = settings::get(conn, ZHIHU_DIVE_COUNT_KEY)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    (day, count)
}

/// 真实调用一次直答后计数 +1
pub fn record_zhihu_dive(conn: &Connection) -> rusqlite::Result<u32> {
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let (day, count) = zhihu_dive_usage(conn);
    let next = if day == today { count + 1 } else { 1 };
    settings::set(conn, ZHIHU_DIVE_DAY_KEY, &today)?;
    settings::set(conn, ZHIHU_DIVE_COUNT_KEY, &next.to_string())?;
    Ok(next)
}

pub fn split_list(raw: &str) -> Vec<String> {
    raw.split(|c: char| c == ',' || c == '，' || c == ';' || c == '；' || c.is_whitespace())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect()
}

fn key_hint(key: &str) -> String {
    let key = key.trim();
    if key.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = key.chars().collect();
    let start = chars.len().saturating_sub(4);
    format!("****{}", chars[start..].iter().collect::<String>())
}

/// 去重用的链接规范化：去掉协议差异、查询参数、片段与结尾斜杠
pub fn normalize_url(url: &str) -> String {
    let base = url.split('#').next().unwrap_or(url);
    let base = base.split('?').next().unwrap_or(base);
    base.trim_end_matches('/')
        .to_lowercase()
        .replace("http://", "https://")
}

/// 去重用的标题指纹：去掉大小写、标点与空白后哈希
pub fn fingerprint(title: &str) -> String {
    let norm: String = title
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    let mut hasher = DefaultHasher::new();
    norm.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// 把常见时间格式统一成 RFC3339；无法识别时原样返回，交给上层保守处理。
pub fn normalize_date(raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return String::new();
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(raw) {
        return dt.with_timezone(&chrono::Utc).to_rfc3339();
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc2822(raw) {
        return dt.with_timezone(&chrono::Utc).to_rfc3339();
    }
    // 有些订阅源会写错星期几，忽略逗号前的星期再试一次
    if let Some((_, rest)) = raw.split_once(',') {
        if let Ok(dt) = chrono::DateTime::parse_from_str(rest.trim(), "%d %b %Y %H:%M:%S %z") {
            return dt.with_timezone(&chrono::Utc).to_rfc3339();
        }
    }
    for format in ["%Y-%m-%d %H:%M:%S", "%Y/%m/%d %H:%M:%S"] {
        if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(raw, format) {
            return dt.and_utc().to_rfc3339();
        }
    }
    for format in ["%Y-%m-%d", "%Y/%m/%d"] {
        if let Ok(date) = chrono::NaiveDate::parse_from_str(raw, format) {
            if let Some(dt) = date.and_hms_opt(0, 0, 0) {
                return dt.and_utc().to_rfc3339();
            }
        }
    }
    raw.to_string()
}

/// 发布时间是否在 since 之后。缺失或无法解析时返回 true（保守保留，避免误杀）。
pub fn is_recent(published_at: &str, since_secs: i64) -> bool {
    let normalized = normalize_date(published_at);
    match chrono::DateTime::parse_from_rfc3339(&normalized) {
        Ok(dt) => dt.timestamp() >= since_secs,
        Err(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../schema.sql")).unwrap();
        conn
    }

    #[test]
    fn fingerprint_ignores_case_and_punctuation() {
        assert_eq!(fingerprint("Hello, World!"), fingerprint("hello world"));
        assert_ne!(fingerprint("hello world"), fingerprint("hello worlds"));
    }

    #[test]
    fn normalize_url_strips_query_protocol_and_slash() {
        assert_eq!(
            normalize_url("http://arxiv.org/abs/2411.001?utm_source=x#a"),
            "https://arxiv.org/abs/2411.001"
        );
    }

    #[test]
    fn normalize_date_handles_rfc2822_and_date_only() {
        assert_eq!(
            normalize_date("Mon, 24 Nov 2026 08:00:00 +0800"),
            "2026-11-24T00:00:00+00:00"
        );
        assert_eq!(normalize_date("2026-11-24"), "2026-11-24T00:00:00+00:00");
        assert_eq!(normalize_date("不是时间"), "不是时间");
    }

    #[test]
    fn recent_filter_keeps_missing_dates_but_drops_old() {
        let since = 1_700_000_000;
        assert!(is_recent("2026-11-24T00:00:00Z", since));
        assert!(!is_recent("2020-01-01T00:00:00Z", since));
        assert!(is_recent("", since), "时间缺失时保守保留");
    }

    #[test]
    fn provider_metas_report_defaults_and_config() {
        let conn = memory_db();
        let list = metas(&conn);
        assert_eq!(list.len(), 8);

        let arxiv = list.iter().find(|meta| meta.id == "arxiv").unwrap();
        assert!(arxiv.builtin && arxiv.enabled && arxiv.configured);

        let tavily = list.iter().find(|meta| meta.id == "tavily").unwrap();
        assert!(!tavily.enabled && !tavily.configured);
        assert_eq!(tavily.monthly_quota, 1000);
        assert_eq!(tavily.daily_quota_limit, 35);
        assert_eq!(tavily.per_task_limit, 3);

        let bd = list.iter().find(|meta| meta.id == "brightdata").unwrap();
        assert!(!bd.builtin && bd.requires_key);
        assert_eq!(bd.zone, "serp_api1");
        assert_eq!(bd.search_mode, "news");
        assert_eq!(bd.monthly_quota, 5000);
        assert_eq!(bd.daily_quota_limit, 160);
        assert_eq!(bd.per_task_limit, 3);

        save_config(
            &conn,
            "tavily",
            true,
            Some("tvly-test-key"),
            Some("a.com, b.com"),
            None,
            Some("advanced"),
            None,
            None,
            Some(1200),
            Some(40),
            Some(4),
        )
        .unwrap();
        let tavily = meta(&conn, "tavily").unwrap();
        assert!(tavily.enabled && tavily.configured);
        assert_eq!(tavily.domains, "a.com, b.com");
        assert_eq!(tavily.key_hint, "****-key");
        assert_eq!(tavily.monthly_quota, 1200);
        assert_eq!(tavily.daily_quota_limit, 40);
        assert_eq!(tavily.per_task_limit, 4);

        save_config(
            &conn,
            "brightdata",
            true,
            Some("bd-secret-9999"),
            Some("reuters.com"),
            None,
            None,
            Some("my_serp_zone"),
            Some("web"),
            None,
            None,
            None,
        )
        .unwrap();
        let bd = meta(&conn, "brightdata").unwrap();
        assert!(bd.enabled && bd.configured);
        assert_eq!(bd.zone, "my_serp_zone");
        assert_eq!(bd.search_mode, "web");
        assert_eq!(bd.key_hint, "****9999");
    }

    #[test]
    fn available_providers_require_key_and_enabled_state() {
        let conn = memory_db();
        // 测试环境可能通过 .env.local 提供密钥，显式停用非内置源与 google_news，避免环境差异
        settings::set(&conn, &enabled_key("zhihu_site"), "false").unwrap();
        settings::set(&conn, &enabled_key("zhihu_global"), "false").unwrap();
        settings::set(&conn, &enabled_key("google_news"), "false").unwrap();
        settings::set(&conn, &enabled_key("brightdata"), "false").unwrap();

        let ids = |conn: &Connection| {
            available(conn)
                .into_iter()
                .map(|provider| provider.id)
                .collect::<Vec<_>>()
        };

        assert_eq!(ids(&conn), vec!["arxiv".to_string()]);
        assert!(
            !ids(&conn).contains(&"rss".to_string()),
            "没有订阅源时 RSS 不应算可用信源"
        );
        assert!(!ids(&conn).contains(&"tavily".to_string()));

        // 添加并启用一条订阅源后，RSS 才进入可用清单
        conn.execute(
            "INSERT INTO rss_feeds (name, url, enabled) VALUES ('测试订阅', 'https://example.com/feed.xml', 1)",
            [],
        )
        .unwrap();
        assert!(
            ids(&conn).contains(&"rss".to_string()),
            "启用订阅源后 RSS 应可用"
        );

        save_config(
            &conn,
            "tavily",
            true,
            Some("tvly-key"),
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert!(ids(&conn).contains(&"tavily".to_string()));

        settings::set(&conn, &enabled_key("arxiv"), "false").unwrap();
        assert!(!ids(&conn).contains(&"arxiv".to_string()));
    }

    #[test]
    fn zhihu_dive_counter_resets_across_days() {
        let conn = memory_db();
        assert_eq!(zhihu_dive_used(&conn), 0);
        settings::set(
            &conn,
            ZHIHU_DIVE_DAY_KEY,
            &chrono::Local::now().format("%Y-%m-%d").to_string(),
        )
        .unwrap();
        settings::set(&conn, ZHIHU_DIVE_COUNT_KEY, "7").unwrap();
        assert_eq!(zhihu_dive_used(&conn), 7);
        assert_eq!(record_zhihu_dive(&conn).unwrap(), 8);
        settings::set(&conn, ZHIHU_DIVE_DAY_KEY, "2000-01-01").unwrap();
        assert_eq!(zhihu_dive_used(&conn), 0);
    }

    #[test]
    fn split_list_accepts_chinese_and_english_separators() {
        assert_eq!(
            split_list("a.com，b.com; c.com"),
            vec![
                "a.com".to_string(),
                "b.com".to_string(),
                "c.com".to_string()
            ]
        );
    }

    #[test]
    fn key_hint_only_for_non_empty() {
        assert_eq!(key_hint(""), "");
        assert_eq!(key_hint("sk-123456"), "****3456");
    }
}
