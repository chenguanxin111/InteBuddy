// arXiv 适配器：检索、解析 Atom、规范化字段
// 说明：M1 只做抓取与规范化，不涉及模型与排序。

use serde::Deserialize;

use crate::items::NewItem;

const API: &str = "https://export.arxiv.org/api/query";

#[derive(Debug, Deserialize)]
struct Feed {
    #[serde(rename = "entry", default)]
    entries: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
struct Entry {
    id: String,
    title: String,
    summary: String,
    published: String,
    #[serde(default)]
    author: Vec<Author>,
    #[serde(default)]
    link: Vec<Link>,
}

#[derive(Debug, Deserialize)]
struct Author {
    name: String,
}

#[derive(Debug, Deserialize)]
struct Link {
    #[serde(rename = "@href")]
    href: String,
    #[serde(rename = "@rel", default)]
    rel: String,
}

/// 组装 arXiv 的 search_query：已经是字段语法（all:/ti:/abs: 等）就直接用，
/// 否则再包一层 all:"..."，避免出现 all:"all:"kw"" 这种双重引号。
pub fn search_query(query: &str) -> String {
    let trimmed = query.trim();
    let lower = trimmed.to_lowercase();
    let has_field = lower
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')')
        .any(|token| {
            ["all:", "ti:", "abs:", "au:", "cat:"]
                .iter()
                .any(|field| token.starts_with(field))
        });

    if has_field {
        trimmed.to_string()
    } else {
        format!("all:\"{}\"", trimmed.replace('"', ""))
    }
}

pub async fn search(query: &str, limit: u32) -> Result<Vec<NewItem>, String> {
    let query = search_query(query);
    if query == "all:\"\"" {
        return Err("arXiv 检索词为空".to_string());
    }

    let client = reqwest::Client::builder()
        .user_agent("InteBuddy/0.1 (local personal agent)")
        .timeout(std::time::Duration::from_secs(25))
        .build()
        .map_err(|e| format!("创建请求客户端失败: {e}"))?;

    let res = client
        .get(API)
        .query(&[
            ("search_query", query),
            ("start", "0".to_string()),
            ("max_results", limit.min(50).to_string()),
            ("sortBy", "submittedDate".to_string()),
            ("sortOrder", "descending".to_string()),
        ])
        .send()
        .await
        .map_err(|e| format!("请求 arXiv 失败: {e}"))?;

    if !res.status().is_success() {
        return Err(format!("arXiv 返回状态码 {}", res.status()));
    }

    let xml = res.text().await.map_err(|e| format!("读取响应失败: {e}"))?;
    let feed: Feed = quick_xml::de::from_str(&xml).map_err(|e| format!("解析 Atom 失败: {e}"))?;

    Ok(feed.entries.into_iter().map(to_item).collect())
}

fn to_item(entry: Entry) -> NewItem {
    let title = collapse(&entry.title);
    let url = entry
        .link
        .iter()
        .find(|l| l.rel == "alternate")
        .map(|l| l.href.clone())
        .unwrap_or_else(|| entry.id.clone());

    let author = if entry.author.is_empty() {
        String::new()
    } else {
        let names: Vec<String> = entry.author.iter().take(3).map(|a| collapse(&a.name)).collect();
        if entry.author.len() > 3 {
            format!("{} 等", names.join("、"))
        } else {
            names.join("、")
        }
    };

    let summary = collapse(&entry.summary);
    let snippet = truncate(&summary, 200);

    NewItem {
        source: "arxiv".to_string(),
        external_id: extract_id(&entry.id),
        title_fp: fingerprint(&title),
        url_norm: normalize_url(&url),
        title,
        url,
        author,
        published_at: entry.published,
        snippet,
    }
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        s.to_string()
    } else {
        format!("{}…", chars[..max].iter().collect::<String>())
    }
}

fn extract_id(id: &str) -> String {
    id.rsplit('/').next().unwrap_or(id).to_string()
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
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let norm: String = title
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect();
    let mut hasher = DefaultHasher::new();
    norm.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn wraps_plain_query_once() {
        assert_eq!(search_query("large language model"), "all:\"large language model\"");
        assert_eq!(
            search_query("  transformer  "),
            "all:\"transformer\""
        );
    }

    #[test]
    fn keeps_existing_field_syntax() {
        let built = "all:\"large language model\" OR all:\"LLM\"";
        assert_eq!(search_query(built), built);
        assert_eq!(search_query("ti:attention AND abs:sparse"), "ti:attention AND abs:sparse");
        assert_eq!(search_query("cat:cs.CL"), "cat:cs.CL");
    }

    #[test]
    fn unknown_colon_word_is_not_field_syntax() {
        assert_eq!(search_query("call: graph"), "all:\"call: graph\"");
    }

    #[tokio::test]
    #[ignore = "需要访问 arXiv，手动执行：cargo test --lib -- --ignored"]
    async fn fetch_real_items_from_arxiv() {
        let items = search("large language model", 3)
            .await
            .expect("arXiv 抓取应成功");
        assert!(!items.is_empty(), "应至少返回一条结果");
        assert!(items[0].url.starts_with("http"));
        assert!(!items[0].title.is_empty());
        assert!(!items[0].published_at.is_empty());
    }
}
