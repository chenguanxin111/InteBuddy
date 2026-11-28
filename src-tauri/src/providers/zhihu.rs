// 知乎开放平台适配器：站内搜索、全网搜索与直答
// 鉴权：Authorization: Bearer <secret> + X-Request-Timestamp（秒级）

use serde_json::Value;

use super::{fingerprint, is_recent, normalize_url};
use crate::items::NewItem;

const SITE: &str = "https://developer.zhihu.com/api/v1/content/zhihu_search";
const GLOBAL: &str = "https://developer.zhihu.com/api/v1/content/global_search";
const CHAT: &str = "https://developer.zhihu.com/v1/chat/completions";

/// 直答模型固定使用快速版，额度 100 次/天，只在用户主动深挖时调用
pub const DIVE_MODEL: &str = "zhida-fast-1p5";

/// 站内搜索接口不支持时间参数，抓回后按 published_at 做本地时间窗过滤。
pub async fn search_site(
    query: &str,
    count: u32,
    since_secs: Option<i64>,
    secret: &str,
) -> Result<Vec<NewItem>, String> {
    let mut params = vec![
        ("Query", query.to_string()),
        ("Count", count.min(10).to_string()),
    ];
    let items = request(SITE, &mut params, "zhihu_site", secret).await?;
    Ok(keep_recent(items, since_secs))
}

/// 全网搜索：时间窗 + 域名白名单拼进 Filter，search_db 选择实时库或全库。
pub async fn search_global(
    query: &str,
    count: u32,
    since_secs: Option<i64>,
    domains: &[String],
    search_db: Option<&str>,
    secret: &str,
) -> Result<Vec<NewItem>, String> {
    let mut params = vec![
        ("Query", query.to_string()),
        ("Count", count.min(20).to_string()),
    ];

    if let Some(filter) = global_filter(since_secs, domains) {
        params.push(("Filter", filter));
    }
    if let Some(db) = search_db {
        let db = db.trim();
        if db == "realtime" || db == "all" {
            params.push(("SearchDB", db.to_string()));
        }
    }

    request(GLOBAL, &mut params, "zhihu_global", secret).await
}

/// 把时间窗与域名白名单拼成接口的 Filter 表达式；为空时返回 None。
pub fn global_filter(since_secs: Option<i64>, domains: &[String]) -> Option<String> {
    let mut clauses = Vec::new();

    if let Some(since) = since_secs {
        clauses.push(format!("publish_time>={since}"));
    }

    let hosts: Vec<String> = domains
        .iter()
        .map(|domain| domain.trim())
        .filter(|domain| !domain.is_empty())
        .map(|domain| format!("host:\"{domain}\""))
        .collect();
    if !hosts.is_empty() {
        clauses.push(format!("({})", hosts.join(" OR ")));
    }

    if clauses.is_empty() {
        None
    } else {
        Some(clauses.join(" AND "))
    }
}

fn keep_recent(items: Vec<NewItem>, since_secs: Option<i64>) -> Vec<NewItem> {
    match since_secs {
        Some(since) => items
            .into_iter()
            .filter(|item| is_recent(&item.published_at, since))
            .collect(),
        None => items,
    }
}

/// 连通性测试：用最小查询确认密钥可用
pub async fn ping(secret: &str) -> Result<usize, String> {
    let items = search_site("大模型", 1, None, secret).await?;
    Ok(items.len())
}

async fn request(
    url: &str,
    params: &mut Vec<(&str, String)>,
    source: &str,
    secret: &str,
) -> Result<Vec<NewItem>, String> {
    if secret.trim().is_empty() {
        return Err("未配置知乎 Access Secret，请在设置中填写".to_string());
    }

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
    let text = res
        .text()
        .await
        .map_err(|e| format!("读取知乎响应失败: {e}"))?;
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

/// 调用知乎直答展开解读一条情报。返回（正文，模型名）。
/// 注意：直答额度 100 次/天，调用方必须先查缓存再决定是否真正请求。
pub async fn deep_dive(
    title: &str,
    snippet: &str,
    url: &str,
    question: &str,
    secret: &str,
) -> Result<(String, String), String> {
    if secret.trim().is_empty() {
        return Err("未配置知乎 Access Secret，请在设置中填写".to_string());
    }

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|e| format!("创建请求客户端失败: {e}"))?;

    let user = format!(
        "请就下面这条内容展开解读，回答用户的问题。\n\n标题：{title}\n摘要：{snippet}\n链接：{url}\n\n用户问题：{question}\n\n要求：\n1. 先给结论，再给依据；\n2. 区分「原文所述」与「你的推断」；\n3. 不编造数字、人名与时间，不确定就明说；\n4. 控制在 400 字以内，可用短段落或列表。"
    );
    let body = serde_json::json!({
        "model": DIVE_MODEL,
        "messages": [
            {
                "role": "system",
                "content": "你是 InteBuddy 的情报分析助手，负责把一条情报展开讲清楚。只输出正文，不要复述指令。"
            },
            { "role": "user", "content": user }
        ],
        "stream": false
    });

    let res = client
        .post(CHAT)
        .bearer_auth(secret)
        .header(
            "X-Request-Timestamp",
            chrono::Utc::now().timestamp().to_string(),
        )
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("请求知乎直答失败: {e}"))?;

    let status = res.status();
    let text = res
        .text()
        .await
        .map_err(|e| format!("读取知乎直答响应失败: {e}"))?;
    if !status.is_success() {
        return Err(format!("知乎直答返回 {}：{}", status, truncate(&text, 160)));
    }

    let json: Value =
        serde_json::from_str(&text).map_err(|e| format!("知乎直答响应不是 JSON: {e}"))?;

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
        return Err(format!("知乎直答业务错误 {code}：{msg}"));
    }

    let content = json
        .get("choices")
        .and_then(|v| v.as_array())
        .and_then(|list| list.first())
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();

    if content.is_empty() {
        return Err(format!("知乎直答未返回内容：{}", truncate(&text, 160)));
    }

    let model = json
        .get("model")
        .and_then(|v| v.as_str())
        .unwrap_or(DIVE_MODEL)
        .to_string();

    Ok((content, model))
}

fn to_item(raw: &Value, source: &str) -> Option<NewItem> {
    let title = strip(&text(raw, &["Title", "Headline", "title"]));
    let url = text(raw, &["Url", "url"]);
    if title.is_empty() || url.is_empty() {
        return None;
    }

    let author = strip(&text(raw, &["AuthorName", "author"]));
    let snippet = strip(&text(
        raw,
        &["ContentText", "Headline", "Summary", "snippet"],
    ));
    let content_id = text(raw, &["ContentID", "ContentId", "contentId"]);

    let edit_secs = raw
        .get("EditTime")
        .or_else(|| raw.get("CreateTime"))
        .and_then(|v| v.as_i64());
    let published_at = edit_secs
        .and_then(|secs| chrono::DateTime::<chrono::Utc>::from_timestamp(secs, 0))
        .map(|d| d.to_rfc3339())
        .unwrap_or_default();

    let votes = raw.get("VoteUpCount").and_then(|v| v.as_i64()).unwrap_or(0);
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
        title_fp: fingerprint(&title),
        url_norm: normalize_url(&url),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn item(title: &str, published_at: &str) -> NewItem {
        NewItem {
            source: "zhihu_site".to_string(),
            external_id: title.to_string(),
            title: title.to_string(),
            url: "https://www.zhihu.com/question/1".to_string(),
            url_norm: normalize_url("https://www.zhihu.com/question/1"),
            title_fp: fingerprint(title),
            author: "tester".to_string(),
            published_at: published_at.to_string(),
            snippet: "摘要内容".to_string(),
        }
    }

    #[test]
    fn strip_removes_markup_and_whitespace() {
        assert_eq!(strip("<em>大模型</em>   推理\n成本"), "大模型 推理 成本");
    }

    #[test]
    fn global_filter_combines_time_and_hosts() {
        assert_eq!(
            global_filter(Some(100), &["a.com".to_string(), "b.com".to_string()]).unwrap(),
            "publish_time>=100 AND (host:\"a.com\" OR host:\"b.com\")"
        );
        assert_eq!(global_filter(None, &[]), None);
        assert_eq!(
            global_filter(None, &["a.com".to_string()]).unwrap(),
            "(host:\"a.com\")"
        );
    }

    #[test]
    fn site_search_drops_old_items_locally() {
        let items = vec![
            item("新内容", "2026-11-24T00:00:00Z"),
            item("旧内容", "2020-01-01T00:00:00Z"),
            item("无时间", ""),
        ];
        let since = chrono::DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
            .unwrap()
            .timestamp();
        let kept = keep_recent(items, Some(since));
        let titles: Vec<&str> = kept.iter().map(|item| item.title.as_str()).collect();
        assert_eq!(titles, vec!["新内容", "无时间"]);
    }

    /// 真实调用知乎直答会消耗每日额度（100 次/天），默认不跑
    #[tokio::test]
    #[ignore = "调用真实知乎直答，消耗每日额度"]
    async fn deep_dive_returns_content() {
        let secret =
            crate::config::secret("ZHIHU_ACCESS_SECRET").expect("测试需要 ZHIHU_ACCESS_SECRET");
        let (content, model) = deep_dive(
            "大模型推理成本持续下降",
            "近期多家厂商下调推理服务价格，行业竞争加剧。",
            "https://www.zhihu.com/question/000000",
            "这对开发者意味着什么？",
            &secret,
        )
        .await
        .expect("直答调用失败");

        assert!(!content.trim().is_empty(), "直答返回为空");
        assert!(!model.is_empty(), "缺少模型名");
    }
}
