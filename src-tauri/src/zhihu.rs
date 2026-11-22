// 知乎开放平台适配器：站内搜索与全网搜索
// 鉴权：Authorization: Bearer <secret> + X-Request-Timestamp（秒级）

use serde_json::Value;

use crate::items::NewItem;

const SITE: &str = "https://developer.zhihu.com/api/v1/content/zhihu_search";
const GLOBAL: &str = "https://developer.zhihu.com/api/v1/content/global_search";

pub async fn search_site(query: &str, count: u32) -> Result<Vec<NewItem>, String> {
    let mut params = vec![("Query", query.to_string()), ("Count", count.min(10).to_string())];
    request(SITE, &mut params, "zhihu_site").await
}

pub async fn search_global(
    query: &str,
    count: u32,
    since_secs: Option<i64>,
) -> Result<Vec<NewItem>, String> {
    let mut params = vec![
        ("Query", query.to_string()),
        ("Count", count.min(20).to_string()),
    ];
    if let Some(since) = since_secs {
        params.push(("Filter", format!("publish_time>={since}")));
    }
    request(GLOBAL, &mut params, "zhihu_global").await
}

async fn request(
    url: &str,
    params: &mut Vec<(&str, String)>,
    source: &str,
) -> Result<Vec<NewItem>, String> {
    let secret = crate::config::secret("ZHIHU_ACCESS_SECRET")
        .ok_or_else(|| "未配置知乎 Access Secret，请写入 .env.local".to_string())?;

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(25))
        .build()
        .map_err(|e| format!("创建请求客户端失败: {e}"))?;

    let res = client
        .get(url)
        .query(params)
        .bearer_auth(secret)
        .header(
            "X-Request-Timestamp",
            chrono::Utc::now().timestamp().to_string(),
        )
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| format!("请求知乎失败: {e}"))?;

    let status = res.status();
    let text = res.text().await.map_err(|e| format!("读取知乎响应失败: {e}"))?;
    if !status.is_success() {
        return Err(format!("知乎返回 {}：{}", status, truncate(&text, 160)));
    }

    let json: Value = serde_json::from_str(&text).map_err(|e| format!("知乎响应不是 JSON: {e}"))?;
    let code = json
        .get("Code")
        .or_else(|| json.get("code"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    if code != 0 {
        let msg = json
            .get("Message")
            .or_else(|| json.get("message"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        return Err(format!("知乎业务错误 {code}：{msg}"));
    }

    let empty = Vec::new();
    let items = json
        .get("Data")
        .or_else(|| json.get("data"))
        .and_then(|d| d.get("Items").or_else(|| d.get("items")))
        .and_then(|v| v.as_array())
        .unwrap_or(&empty);

    Ok(items
        .iter()
        .filter_map(|item| to_item(item, source))
        .collect())
}

fn to_item(raw: &Value, source: &str) -> Option<NewItem> {
    let title = strip(&text(raw, &["Title", "Headline", "title"]));
    let url = text(raw, &["Url", "url"]);
    if title.is_empty() || url.is_empty() {
        return None;
    }

    let author = strip(&text(raw, &["AuthorName", "author"]));
    let snippet = strip(&text(raw, &["ContentText", "Headline", "Summary", "snippet"]));
    let content_id = text(raw, &["ContentID", "ContentId", "contentId"]);

    let edit_secs = raw
        .get("EditTime")
        .or_else(|| raw.get("CreateTime"))
        .and_then(|v| v.as_i64());
    let published_at = edit_secs
        .and_then(|secs| chrono::DateTime::<chrono::Utc>::from_timestamp(secs, 0))
        .map(|d| d.to_rfc3339())
        .unwrap_or_default();

    let votes = raw
        .get("VoteUpCount")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let comments = raw
        .get("CommentCount")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);

    Some(NewItem {
        source: source.to_string(),
        external_id: if content_id.is_empty() {
            url.clone()
        } else {
            format!("{content_id}·{votes}·{comments}")
        },
        title_fp: crate::arxiv::fingerprint(&title),
        url_norm: crate::arxiv::normalize_url(&url),
        title,
        url,
        author,
        published_at,
        snippet: truncate(&snippet, 400),
    })
}

fn text(value: &Value, keys: &[&str]) -> String {
    for key in keys {
        if let Some(v) = value.get(*key) {
            if let Some(s) = v.as_str() {
                return s.to_string();
            }
        }
    }
    String::new()
}

/// 去掉 <em> 等标签并压缩空白
fn strip(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        s.to_string()
    } else {
        format!("{}…", chars[..max].iter().collect::<String>())
    }
}
