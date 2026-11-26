// Bright Data SERP 适配器：通过 Bright Data Request API 获取 Google News / Google Search 一手资讯
// 请求格式对齐已实测契约：POST https://api.brightdata.com/request
// Body: {"zone": "serp_api1", "url": "...", "format": "json", "data_format": "parsed"}

use std::collections::HashSet;
use std::time::Duration;

use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Utc};
use serde_json::Value;

use super::{fingerprint, is_recent, normalize_date, normalize_url};
use crate::items::NewItem;
use crate::tools::web_fetch::strip_html;

const ENDPOINT: &str = "https://api.brightdata.com/request";
pub const DEFAULT_ZONE: &str = "serp_api1";
pub const DEFAULT_SEARCH_MODE: &str = "news";

const CONNECT_TIMEOUT_SECS: u64 = 10;
const REQUEST_TIMEOUT_SECS: u64 = 30;

fn contains_cjk(text: &str) -> bool {
    text.chars()
        .any(|c| matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF))
}

/// 构造目标 Google Search / Google News URL（纯函数，供单元测试）
pub fn build_google_url(
    query: &str,
    limit: u32,
    since_secs: Option<i64>,
    domains: &[String],
    search_mode: &str,
    now_secs: i64,
) -> Result<String, String> {
    let cleaned = query.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        return Err("Bright Data 检索词为空".to_string());
    }

    let clean_domains: Vec<String> = domains
        .iter()
        .map(|d| d.trim().trim_start_matches("site:").to_ascii_lowercase())
        .filter(|d| !d.is_empty() && !d.chars().any(char::is_whitespace) && d.contains('.'))
        .collect();

    let full_query = if clean_domains.is_empty() {
        cleaned.clone()
    } else {
        let sites = clean_domains
            .iter()
            .map(|d| format!("site:{d}"))
            .collect::<Vec<_>>()
            .join(" OR ");
        format!("{cleaned} ({sites})")
    };

    let mut url = reqwest::Url::parse("https://www.google.com/search")
        .map_err(|e| format!("构造 Google URL 失败: {e}"))?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("q", &full_query);

        if contains_cjk(&cleaned) {
            pairs.append_pair("hl", "zh-CN");
            pairs.append_pair("gl", "cn");
        } else {
            pairs.append_pair("hl", "en");
            pairs.append_pair("gl", "us");
        }

        // 默认走 Google 新闻一手报道（tbm=nws），仅当显式选择 web 时走常规网页检索
        if !search_mode.trim().eq_ignore_ascii_case("web") {
            pairs.append_pair("tbm", "nws");
        }

        if let Some(since) = since_secs {
            let diff_secs = (now_secs - since).max(0);
            let days = (diff_secs + 86_399) / 86_400;
            let tbs = match days {
                0..=1 => Some("qdr:d"),
                2..=7 => Some("qdr:w"),
                8..=30 => Some("qdr:m"),
                _ => None,
            };
            if let Some(tbs_val) = tbs {
                pairs.append_pair("tbs", tbs_val);
            }
        }

        pairs.append_pair("num", &limit.clamp(10, 30).to_string());
    }

    Ok(url.to_string())
}

/// 将 Bright Data 常见的相对时间（如 "2 hours ago"、"30 minutes ago"、"1 day ago"、"2小时前"、"昨天"）
/// 与英文月日格式（如 "Nov 26, 2026"）换算为标准 RFC3339；无法识别时回退到 providers::normalize_date。
pub fn parse_relative_or_date(raw: &str, now: DateTime<Utc>) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower == "just now" || lower == "now" || trimmed == "刚刚" || trimmed == "刚才" {
        return now.to_rfc3339();
    }
    if lower == "today" || trimmed == "今天" {
        return now.to_rfc3339();
    }
    if lower == "yesterday" || trimmed == "昨天" || trimmed == "昨日" {
        return (now - chrono::Duration::days(1)).to_rfc3339();
    }
    if trimmed == "前天" {
        return (now - chrono::Duration::days(2)).to_rfc3339();
    }

    // 英文相对时间："<N> <unit> ago"（支持 live / updated 前缀或 "a/an hour ago"）
    if let Some(before_ago) = lower.strip_suffix("ago") {
        let tokens: Vec<&str> = before_ago.split_whitespace().collect();
        if tokens.len() >= 2 {
            let unit = tokens[tokens.len() - 1];
            let num_token = tokens[tokens.len() - 2];
            let amount: Option<i64> = if num_token == "a" || num_token == "an" {
                Some(1)
            } else {
                num_token.parse::<i64>().ok()
            };
            if let Some(n) = amount.filter(|v| *v >= 0) {
                let dur = match unit {
                    "sec" | "secs" | "second" | "seconds" => Some(chrono::Duration::seconds(n)),
                    "min" | "mins" | "minute" | "minutes" => Some(chrono::Duration::minutes(n)),
                    "hr" | "hrs" | "hour" | "hours" => Some(chrono::Duration::hours(n)),
                    "day" | "days" => Some(chrono::Duration::days(n)),
                    "wk" | "wks" | "week" | "weeks" => Some(chrono::Duration::days(n * 7)),
                    "mo" | "mos" | "month" | "months" => Some(chrono::Duration::days(n * 30)),
                    "yr" | "yrs" | "year" | "years" => Some(chrono::Duration::days(n * 365)),
                    _ => None,
                };
                if let Some(d) = dur {
                    return (now - d).to_rfc3339();
                }
            }
        }
    }

    // 中文相对时间："2小时前"、"30 分钟前"、"1天前"、"2周前"、"1个月前"
    if let Some(prefix) = trimmed.strip_suffix('前') {
        let compact: String = prefix.chars().filter(|c| !c.is_whitespace()).collect();
        let digits: String = compact.chars().take_while(|c| c.is_ascii_digit()).collect();
        let unit = &compact[digits.len()..];
        if let Ok(n) = digits.parse::<i64>() {
            let dur = match unit {
                "秒" | "秒钟" => Some(chrono::Duration::seconds(n)),
                "分" | "分钟" => Some(chrono::Duration::minutes(n)),
                "小时" | "时" | "个小时" => Some(chrono::Duration::hours(n)),
                "天" | "日" => Some(chrono::Duration::days(n)),
                "周" | "星期" => Some(chrono::Duration::days(n * 7)),
                "月" | "个月" => Some(chrono::Duration::days(n * 30)),
                "年" => Some(chrono::Duration::days(n * 365)),
                _ => None,
            };
            if let Some(d) = dur {
                return (now - d).to_rfc3339();
            }
        }
    }

    // 英文月日格式：Nov 26, 2026 / November 26, 2026 / 26 Nov 2026 / Nov 26 (补当前年)
    for fmt in ["%b %d, %Y", "%B %d, %Y", "%d %b %Y", "%d %B %Y"] {
        if let Ok(date) = NaiveDate::parse_from_str(trimmed, fmt) {
            if let Some(dt) = date.and_hms_opt(0, 0, 0) {
                return Utc.from_utc_datetime(&dt).to_rfc3339();
            }
        }
    }
    let with_year = format!("{trimmed}, {}", now.year());
    for fmt in ["%b %d, %Y", "%B %d, %Y"] {
        if let Ok(date) = NaiveDate::parse_from_str(&with_year, fmt) {
            if let Some(dt) = date.and_hms_opt(0, 0, 0) {
                return Utc.from_utc_datetime(&dt).to_rfc3339();
            }
        }
    }

    // 中文年月日：2026年11月26日
    if let Ok(date) = NaiveDate::parse_from_str(trimmed, "%Y年%m月%d日") {
        if let Some(dt) = date.and_hms_opt(0, 0, 0) {
            return Utc.from_utc_datetime(&dt).to_rfc3339();
        }
    }

    normalize_date(trimmed)
}

fn str_field<'a>(obj: &'a Value, keys: &[&str]) -> &'a str {
    for key in keys {
        if let Some(s) = obj.get(*key).and_then(|v| v.as_str()) {
            let s = s.trim();
            if !s.is_empty() {
                return s;
            }
        }
    }
    ""
}

fn extract_author(obj: &Value) -> String {
    if let Some(src) = obj.get("source") {
        if let Some(s) = src.as_str() {
            let s = s.trim();
            if !s.is_empty() {
                return s.to_string();
            }
        } else if let Some(s) = src
            .get("name")
            .or_else(|| src.get("title"))
            .and_then(|v| v.as_str())
        {
            let s = s.trim();
            if !s.is_empty() {
                return s.to_string();
            }
        }
    }
    for key in ["publisher", "site_name", "displayed_link", "display_link"] {
        if let Some(raw) = obj.get(key).and_then(|v| v.as_str()) {
            let raw = raw.trim();
            if raw.is_empty() {
                continue;
            }
            // displayed_link 常见形式为 "https://www.reuters.com › technology" 或 "reuters.com"
            let head = raw.split(['›', ' ']).next().unwrap_or(raw).trim();
            if let Ok(parsed) = reqwest::Url::parse(head) {
                if let Some(host) = parsed.host_str() {
                    return host.trim_start_matches("www.").to_string();
                }
            }
            let cleaned = head
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .trim_start_matches("www.")
                .split('/')
                .next()
                .unwrap_or(head)
                .trim();
            if !cleaned.is_empty() {
                return cleaned.to_string();
            }
        }
    }
    String::new()
}

fn unwrap_payload_root(root: Value) -> Value {
    if let Some(body) = root.get("body") {
        match body {
            Value::Object(_) => return body.clone(),
            Value::String(s) => {
                if let Ok(parsed) = serde_json::from_str::<Value>(s) {
                    if parsed.is_object() {
                        return parsed;
                    }
                }
            }
            _ => {}
        }
    }
    root
}

/// 容错解析 Bright Data SERP 响应（纯函数，供单元测试）
pub fn parse_response(
    raw_json: &str,
    limit: u32,
    since_secs: Option<i64>,
    search_mode: &str,
    now: DateTime<Utc>,
) -> Result<Vec<NewItem>, String> {
    let parsed: Value =
        serde_json::from_str(raw_json).map_err(|e| format!("Bright Data 响应不是合法 JSON: {e}"))?;
    let root = unwrap_payload_root(parsed);

    let is_web = search_mode.trim().eq_ignore_ascii_case("web");
    let array_keys: &[&str] = if is_web {
        &["organic", "news", "top_stories"]
    } else {
        &["news", "top_stories", "organic"]
    };

    let mut items: Vec<NewItem> = Vec::new();
    let mut seen_urls: HashSet<String> = HashSet::new();
    let cap = limit.clamp(1, 50) as usize;

    for key in array_keys {
        // 新闻模式下，若 news / top_stories 已有结果，则不再混入 organic 兜底
        if !is_web && *key == "organic" && !items.is_empty() {
            break;
        }
        let Some(entries) = root.get(*key).and_then(|v| v.as_array()) else {
            continue;
        };
        for entry in entries {
            let title = str_field(entry, &["title", "headline"]).to_string();
            let link = str_field(entry, &["link", "url"]).to_string();
            if title.is_empty()
                || !(link.starts_with("http://") || link.starts_with("https://"))
            {
                continue;
            }
            let url_norm = normalize_url(&link);
            if !seen_urls.insert(url_norm.clone()) {
                continue;
            }

            let raw_desc = str_field(entry, &["description", "snippet"]);
            let cleaned_desc = truncate(&strip_html(raw_desc), 400);
            let author = extract_author(entry);
            let raw_date = str_field(
                entry,
                &["date", "published_at", "publishedAt", "date_utc", "time"],
            );
            let published_at = parse_relative_or_date(raw_date, now);

            if let Some(since) = since_secs {
                if !is_recent(&published_at, since) {
                    continue;
                }
            }

            let snippet = if cleaned_desc.chars().count() >= 10 {
                cleaned_desc
            } else if !author.is_empty() {
                format!("{title}（来源：{author}）")
            } else {
                title.clone()
            };

            items.push(NewItem {
                source: "brightdata".to_string(),
                external_id: link.clone(),
                title_fp: fingerprint(&title),
                url_norm,
                title,
                url: link,
                author,
                published_at,
                snippet,
            });
            if items.len() >= cap {
                return Ok(items);
            }
        }
    }

    Ok(items)
}

pub async fn search(
    query: &str,
    limit: u32,
    since_secs: Option<i64>,
    domains: &[String],
    api_key: &str,
    zone: &str,
    search_mode: &str,
) -> Result<Vec<NewItem>, String> {
    if api_key.trim().is_empty() {
        return Err("未配置 Bright Data API Key，请在设置中填写".to_string());
    }
    let zone = if zone.trim().is_empty() {
        DEFAULT_ZONE
    } else {
        zone.trim()
    };
    let mode = if search_mode.trim().is_empty() {
        DEFAULT_SEARCH_MODE
    } else {
        search_mode.trim()
    };

    let now = Utc::now();
    let target_url = build_google_url(query, limit, since_secs, domains, mode, now.timestamp())?;

    let payload = serde_json::json!({
        "zone": zone,
        "url": target_url,
        "format": "json",
        "data_format": "parsed",
    });

    let client = reqwest::Client::builder()
        .user_agent("InteBuddy/0.1 (local personal agent)")
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .build()
        .map_err(|e| format!("创建 Bright Data 请求客户端失败: {e}"))?;

    let res = client
        .post(ENDPOINT)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .bearer_auth(api_key.trim())
        .json(&payload)
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                "请求 Bright Data 超时，请检查网络或代理设置".to_string()
            } else {
                format!("请求 Bright Data 失败: {e}")
            }
        })?;

    let status = res.status();
    let text = res
        .text()
        .await
        .map_err(|e| format!("读取 Bright Data 响应失败: {e}"))?;

    if !status.is_success() {
        return Err(match status.as_u16() {
            401 | 403 => "Bright Data 认证失败（401/403），请检查 API Key 是否有效".to_string(),
            400 => format!(
                "Bright Data 请求参数错误（400），请检查 Zone「{zone}」名称是否正确：{}",
                truncate(&text, 160)
            ),
            429 => "Bright Data 触发额度或频率限制（429），请稍后重试或调整配额".to_string(),
            code => format!("Bright Data 返回 HTTP {code}：{}", truncate(&text, 160)),
        });
    }

    parse_response(&text, limit, since_secs, mode, now)
}

fn truncate(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        s.to_string()
    } else {
        format!("{}…", chars[..max].iter().collect::<String>())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_google_url_handles_lang_mode_domains_and_tbs() {
        let now = 1_764_200_000_i64;
        let zh_news = build_google_url(
            "无人驾驶 萝卜快跑",
            20,
            Some(now - 3 * 86_400),
            &["reuters.com".to_string(), "techcrunch.com".to_string()],
            "news",
            now,
        )
        .unwrap();
        assert!(zh_news.contains("hl=zh-CN"));
        assert!(zh_news.contains("gl=cn"));
        assert!(zh_news.contains("tbm=nws"));
        assert!(zh_news.contains("tbs=qdr%3Aw"));
        assert!(zh_news.contains("num=20"));
        assert!(zh_news.contains("site%3Areuters.com+OR+site%3Atechcrunch.com"));

        let en_web = build_google_url(
            "Waymo Robotaxi",
            5,
            Some(now - 3600),
            &[],
            "web",
            now,
        )
        .unwrap();
        assert!(en_web.contains("hl=en"));
        assert!(en_web.contains("gl=us"));
        assert!(!en_web.contains("tbm=nws"));
        assert!(en_web.contains("tbs=qdr%3Ad"));
        assert!(en_web.contains("num=10"), "num 下限应钳位在 10");

        assert!(build_google_url("   ", 10, None, &[], "news", now).is_err());
    }

    #[test]
    fn parses_relative_and_english_dates() {
        let now = DateTime::parse_from_rfc3339("2026-11-27T08:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(
            parse_relative_or_date("2 hours ago", now),
            "2026-11-27T06:00:00+00:00"
        );
        assert_eq!(
            parse_relative_or_date("30 minutes ago", now),
            "2026-11-27T07:30:00+00:00"
        );
        assert_eq!(
            parse_relative_or_date("3 days ago", now),
            "2026-11-24T08:00:00+00:00"
        );
        assert_eq!(
            parse_relative_or_date("2小时前", now),
            "2026-11-27T06:00:00+00:00"
        );
        assert_eq!(
            parse_relative_or_date("昨天", now),
            "2026-11-26T08:00:00+00:00"
        );
        assert_eq!(
            parse_relative_or_date("Nov 26, 2026", now),
            "2026-11-26T00:00:00+00:00"
        );
    }

    #[test]
    fn parse_response_supports_direct_object_and_stringified_body() {
        let now = DateTime::parse_from_rfc3339("2026-11-27T08:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let since = (now - chrono::Duration::days(7)).timestamp();

        let inner = serde_json::json!({
            "news": [
                {
                    "title": "Waymo Expands Robotaxi Fleet",
                    "link": "https://www.reuters.com/tech/waymo-2026?utm=1",
                    "description": "Waymo announces 2,000 new autonomous vehicles across US cities.",
                    "source": "Reuters",
                    "date": "2 hours ago"
                },
                {
                    "title": "Old News Should Be Filtered",
                    "link": "https://example.com/old",
                    "description": "Old news description text.",
                    "source": "OldSite",
                    "date": "Jan 10, 2020"
                },
                {
                    "title": "Invalid Link",
                    "link": "javascript:void(0)",
                    "description": "Bad link."
                }
            ]
        });

        // 1. 顶层直接返回
        let items = parse_response(&inner.to_string(), 10, Some(since), "news", now).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].source, "brightdata");
        assert_eq!(items[0].author, "Reuters");
        assert_eq!(items[0].url_norm, "https://www.reuters.com/tech/waymo-2026");

        // 2. 包裹在字符串化的 body 中
        let wrapped_str = serde_json::json!({
            "status_code": 200,
            "body": inner.to_string(),
        })
        .to_string();
        let items2 = parse_response(&wrapped_str, 10, Some(since), "news", now).unwrap();
        assert_eq!(items2.len(), 1);
        assert_eq!(items2[0].title, "Waymo Expands Robotaxi Fleet");

        // 3. 新闻为空时兜底 organic
        let organic_only = serde_json::json!({
            "body": {
                "news": [],
                "organic": [
                    {
                        "title": "Tesla FSD Architecture Deep Dive",
                        "link": "https://techcrunch.com/2026/11/26/tesla-fsd",
                        "snippet": "A technical breakdown of end-to-end driving models.",
                        "displayed_link": "https://techcrunch.com › transportation",
                        "date": "Nov 26, 2026"
                    }
                ]
            }
        })
        .to_string();
        let items3 = parse_response(&organic_only, 10, Some(since), "news", now).unwrap();
        assert_eq!(items3.len(), 1);
        assert_eq!(items3[0].author, "techcrunch.com");
    }
}
