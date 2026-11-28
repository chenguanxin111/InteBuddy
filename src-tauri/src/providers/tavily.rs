// Tavily 适配器：面向 Agent 的联网搜索，自带干净正文摘要
// 需要用户在设置中配置 API Key。

use serde_json::Value;

use super::{fingerprint, is_recent, normalize_date, normalize_url};
use crate::items::NewItem;
use crate::tools::web_fetch::strip_html;

const ENDPOINT: &str = "https://api.tavily.com/search";

/// 默认排除的低质聚合页与招聘站域名，避免污染行业情报结果
const DEFAULT_EXCLUDE_DOMAINS: &[&str] =
    &["tavily.com", "jobleads.com", "indeed.com", "glassdoor.com"];

pub async fn search(
    query: &str,
    limit: u32,
    since_secs: Option<i64>,
    domains: &[String],
    exclude_domains: &[String],
    api_key: &str,
    search_depth: &str,
) -> Result<Vec<NewItem>, String> {
    if api_key.trim().is_empty() {
        return Err("未配置 Tavily API Key，请在设置中填写".to_string());
    }
    if query.trim().is_empty() {
        return Err("Tavily 检索词为空".to_string());
    }

    let body = build_body(
        query,
        limit,
        since_secs,
        domains,
        exclude_domains,
        search_depth,
    );

    let client = reqwest::Client::builder()
        .user_agent("InteBuddy/0.1 (local personal agent)")
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| format!("创建请求客户端失败: {e}"))?;

    let res = client
        .post(ENDPOINT)
        .bearer_auth(api_key.trim())
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("请求 Tavily 失败: {e}"))?;

    let status = res.status();
    let text = res
        .text()
        .await
        .map_err(|e| format!("读取 Tavily 响应失败: {e}"))?;
    if !status.is_success() {
        return Err(format!("Tavily 返回 {}：{}", status, truncate(&text, 160)));
    }

    let json: Value =
        serde_json::from_str(&text).map_err(|e| format!("Tavily 响应不是 JSON: {e}"))?;

    let empty = Vec::new();
    let results = json
        .get("results")
        .and_then(|value| value.as_array())
        .unwrap_or(&empty);

    let mut items: Vec<NewItem> = results.iter().filter_map(to_item).collect();
    // 接口时间过滤可能被忽略，抓回后再按本地时间窗兜底一次
    if let Some(since) = since_secs {
        items.retain(|item| is_recent(&item.published_at, since));
    }
    Ok(items)
}

fn build_body(
    query: &str,
    limit: u32,
    since_secs: Option<i64>,
    domains: &[String],
    exclude_domains: &[String],
    search_depth: &str,
) -> Value {
    build_body_at(
        query,
        limit,
        since_secs,
        domains,
        exclude_domains,
        search_depth,
        chrono::Utc::now().timestamp(),
    )
}

fn build_body_at(
    query: &str,
    limit: u32,
    since_secs: Option<i64>,
    domains: &[String],
    exclude_domains: &[String],
    search_depth: &str,
    now_secs: i64,
) -> Value {
    let mut body = serde_json::json!({
        "query": query,
        "max_results": limit.clamp(1, 20),
        "search_depth": if search_depth.trim() == "advanced" { "advanced" } else { "basic" },
        "include_answer": false,
    });

    if let Some(since) = since_secs {
        // 14 天以内启用 Tavily news 模式 + days（兼容 Round 2 放宽 2 倍时间窗），
        // 保证返回一线行业新闻而非招聘页/PDF；超过 14 天沿用普通检索 + start_date。
        let diff_secs = (now_secs - since).max(0);
        let window_days = ((diff_secs + 86_399) / 86_400).max(1);
        if window_days <= 14 {
            body["topic"] = serde_json::json!("news");
            body["days"] = serde_json::json!(window_days);
        } else if let Some(dt) = chrono::DateTime::<chrono::Utc>::from_timestamp(since, 0) {
            body["start_date"] = serde_json::json!(dt.format("%Y-%m-%d").to_string());
        }
    }
    if !domains.is_empty() {
        body["include_domains"] = serde_json::json!(domains);
    }

    // 合并默认噪音排除域名与调用方排除域名（若用户显式放进 domains 白名单则不排除）
    let mut merged_exclude: Vec<String> = Vec::new();
    for raw in DEFAULT_EXCLUDE_DOMAINS
        .iter()
        .copied()
        .chain(exclude_domains.iter().map(String::as_str))
    {
        let d = raw.trim().to_ascii_lowercase();
        if d.is_empty() {
            continue;
        }
        let in_whitelist = domains.iter().any(|w| w.trim().eq_ignore_ascii_case(&d));
        if !in_whitelist && !merged_exclude.contains(&d) {
            merged_exclude.push(d);
        }
    }
    if !merged_exclude.is_empty() {
        body["exclude_domains"] = serde_json::json!(merged_exclude);
    }
    body
}

fn to_item(raw: &Value) -> Option<NewItem> {
    let title = raw
        .get("title")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let url = raw
        .get("url")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if title.is_empty() || url.is_empty() {
        return None;
    }
    // 防御性过滤 Tavily 自身知识卡片页
    if url.to_ascii_lowercase().contains("tavily.com/knowledge/") {
        return None;
    }

    let content = raw
        .get("content")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    let snippet = truncate(&strip_html(content), 400);
    let published_at = raw
        .get("published_date")
        .and_then(|value| value.as_str())
        .unwrap_or("");

    Some(NewItem {
        source: "tavily".to_string(),
        external_id: url.clone(),
        title_fp: fingerprint(&title),
        url_norm: normalize_url(&url),
        title,
        url,
        author: String::new(),
        published_at: normalize_date(published_at),
        snippet,
    })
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
    fn maps_tavily_result_to_item() {
        let raw = serde_json::json!({
            "title": "OpenAI 发布新模型",
            "url": "https://example.com/post?utm_source=tavily",
            "content": "<p>正文摘要内容足够长，用于展示。</p>",
            "published_date": "2026-11-24"
        });
        let item = to_item(&raw).expect("应能转换");
        assert_eq!(item.source, "tavily");
        assert_eq!(item.url_norm, "https://example.com/post");
        assert_eq!(item.published_at, "2026-11-24T00:00:00+00:00");
        assert!(!item.snippet.contains('<'));
    }

    #[test]
    fn short_window_uses_news_topic_and_days() {
        let now = 1_764_200_000_i64;
        let body = build_body_at(
            "AI",
            10,
            Some(now - 10 * 86_400),
            &["example.com".to_string()],
            &["arxiv.org".to_string()],
            "advanced",
            now,
        );
        assert_eq!(body["topic"], "news");
        assert_eq!(body["days"], 10);
        assert!(
            body.get("start_date").is_none(),
            "短窗 news 模式使用 days，不混用 start_date"
        );
        assert_eq!(body["include_domains"][0], "example.com");
        assert_eq!(body["search_depth"], "advanced");
        let excludes: Vec<&str> = body["exclude_domains"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(excludes.contains(&"tavily.com"));
        assert!(excludes.contains(&"arxiv.org"));
    }

    #[test]
    fn long_window_uses_start_date_not_news_only_days() {
        let now = 1_764_200_000_i64;
        let body = build_body_at(
            "AI",
            10,
            Some(1_700_000_000),
            &["example.com".to_string()],
            &[],
            "advanced",
            now,
        );
        assert_eq!(body["start_date"], "2023-11-14");
        assert!(body.get("days").is_none(), "长窗普通模式不应使用 days");
        assert!(body.get("topic").is_none());
        assert_eq!(body["include_domains"][0], "example.com");
        assert_eq!(body["search_depth"], "advanced");
    }

    #[test]
    fn skips_results_without_title_or_url() {
        assert!(to_item(&serde_json::json!({"title": "", "url": "https://a.com"})).is_none());
        assert!(to_item(&serde_json::json!({"title": "标题", "url": ""})).is_none());
    }
}
