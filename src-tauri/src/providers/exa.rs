// Exa 适配器：语义搜索，擅长官网、英文深度报道与技术博客
// 需要用户在设置中配置 API Key。

use serde_json::Value;

use super::{fingerprint, is_recent, normalize_date, normalize_url};
use crate::items::NewItem;
use crate::tools::web_fetch::strip_html;

const ENDPOINT: &str = "https://api.exa.ai/search";

pub async fn search(
    query: &str,
    limit: u32,
    since_secs: Option<i64>,
    domains: &[String],
    exclude_domains: &[String],
    api_key: &str,
) -> Result<Vec<NewItem>, String> {
    if api_key.trim().is_empty() {
        return Err("未配置 Exa API Key，请在设置中填写".to_string());
    }
    if query.trim().is_empty() {
        return Err("Exa 检索词为空".to_string());
    }

    let mut body = serde_json::json!({
        "query": query,
        "numResults": limit.clamp(1, 20),
        "type": "auto",
        "contents": { "text": { "maxCharacters": 800 } }
    });

    if let Some(since) = since_secs {
        if let Some(dt) = chrono::DateTime::<chrono::Utc>::from_timestamp(since, 0) {
            body["startPublishedDate"] = serde_json::json!(dt.to_rfc3339());
        }
    }
    if !domains.is_empty() {
        body["includeDomains"] = serde_json::json!(domains);
    }
    let clean_exclude: Vec<String> = exclude_domains
        .iter()
        .map(|d| d.trim().to_ascii_lowercase())
        .filter(|d| !d.is_empty() && !domains.iter().any(|w| w.trim().eq_ignore_ascii_case(d)))
        .collect();
    if !clean_exclude.is_empty() {
        body["excludeDomains"] = serde_json::json!(clean_exclude);
    }

    let client = reqwest::Client::builder()
        .user_agent("InteBuddy/0.1 (local personal agent)")
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| format!("创建请求客户端失败: {e}"))?;

    let res = client
        .post(ENDPOINT)
        .header("x-api-key", api_key.trim())
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("请求 Exa 失败: {e}"))?;

    let status = res.status();
    let text = res
        .text()
        .await
        .map_err(|e| format!("读取 Exa 响应失败: {e}"))?;
    if !status.is_success() {
        return Err(format!("Exa 返回 {}：{}", status, truncate(&text, 160)));
    }

    let json: Value = serde_json::from_str(&text).map_err(|e| format!("Exa 响应不是 JSON: {e}"))?;

    let empty = Vec::new();
    let results = json
        .get("results")
        .and_then(|value| value.as_array())
        .unwrap_or(&empty);

    let mut items: Vec<NewItem> = results.iter().filter_map(to_item).collect();
    // 与服务端 startPublishedDate 配合，再做一层本地时间窗兜底
    if let Some(since) = since_secs {
        items.retain(|item| is_recent(&item.published_at, since));
    }
    Ok(items)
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

    // Exa 的正文可能很长，这里只取前 400 字作为简报摘要
    let body = raw
        .get("text")
        .and_then(|value| value.as_str())
        .or_else(|| raw.get("summary").and_then(|value| value.as_str()))
        .unwrap_or("");
    let snippet = truncate(&strip_html(body), 400);
    let author = raw
        .get("author")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let published_at = raw
        .get("publishedDate")
        .and_then(|value| value.as_str())
        .unwrap_or("");

    Some(NewItem {
        source: "exa".to_string(),
        external_id: url.clone(),
        title_fp: fingerprint(&title),
        url_norm: normalize_url(&url),
        title,
        url,
        author,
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
    fn maps_exa_result_to_item() {
        let raw = serde_json::json!({
            "title": "Sparse Attention for Long Context",
            "url": "https://example.com/paper",
            "text": "This paper studies sparse attention and reports strong results.",
            "author": "Alice",
            "publishedDate": "2026-11-20T00:00:00Z"
        });
        let item = to_item(&raw).expect("应能转换");
        assert_eq!(item.source, "exa");
        assert_eq!(item.author, "Alice");
        assert_eq!(item.published_at, "2026-11-20T00:00:00+00:00");
        assert!(item.snippet.contains("sparse attention"));
    }

    #[test]
    fn skips_results_without_title_or_url() {
        assert!(to_item(&serde_json::json!({"title": "", "url": "https://a.com"})).is_none());
        assert!(to_item(&serde_json::json!({"title": "标题", "url": ""})).is_none());
    }
}
