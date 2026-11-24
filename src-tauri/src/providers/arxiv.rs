// arXiv 适配器：检索、解析 Atom、规范化字段
// 内置零密钥源；只接受英文检索词。

use serde::Deserialize;

use super::{fingerprint, is_recent, normalize_url};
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

/// 任务关键词转 arXiv 查询：只挑含 ASCII 字母的词，最多 5 个，用 OR 连接。
pub fn build_query(keywords: &[String]) -> Option<String> {
    let terms: Vec<String> = keywords
        .iter()
        .map(|keyword| keyword.trim().to_string())
        .filter(|keyword| keyword.chars().any(|c| c.is_ascii_alphabetic()))
        .take(5)
        .map(|keyword| format!("all:\"{}\"", keyword.replace('"', "")))
        .collect();

    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" OR "))
    }
}

pub async fn search(
    query: &str,
    limit: u32,
    since_secs: Option<i64>,
) -> Result<Vec<NewItem>, String> {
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

    let mut items: Vec<NewItem> = feed.entries.into_iter().map(to_item).collect();
    if let Some(since) = since_secs {
        items.retain(|item| is_recent(&item.published_at, since));
    }
    Ok(items)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_plain_query_once() {
        assert_eq!(
            search_query("large language model"),
            "all:\"large language model\""
        );
        assert_eq!(search_query("  transformer  "), "all:\"transformer\"");
    }

    #[test]
    fn keeps_existing_field_syntax() {
        let built = "all:\"large language model\" OR all:\"LLM\"";
        assert_eq!(search_query(built), built);
        assert_eq!(
            search_query("ti:attention AND abs:sparse"),
            "ti:attention AND abs:sparse"
        );
        assert_eq!(search_query("cat:cs.CL"), "cat:cs.CL");
    }

    #[test]
    fn unknown_colon_word_is_not_field_syntax() {
        assert_eq!(search_query("call: graph"), "all:\"call: graph\"");
    }

    #[test]
    fn build_query_uses_english_keywords_only() {
        let keywords = vec![
            "人工智能".to_string(),
            "large language model".to_string(),
            "大模型".to_string(),
            "LLM".to_string(),
        ];
        assert_eq!(
            build_query(&keywords).unwrap(),
            "all:\"large language model\" OR all:\"LLM\""
        );

        let chinese_only = vec!["人工智能".to_string(), "大模型".to_string()];
        assert!(build_query(&chinese_only).is_none());
    }

    #[test]
    fn build_query_takes_at_most_five_terms() {
        let keywords: Vec<String> = (1..=7).map(|index| format!("term{index}")).collect();
        let query = build_query(&keywords).unwrap();
        assert_eq!(query.matches("all:").count(), 5);
    }

    #[tokio::test]
    #[ignore = "需要访问 arXiv，手动执行：cargo test --lib -- --ignored"]
    async fn fetch_real_items_from_arxiv() {
        let items = search("large language model", 3, None)
            .await
            .expect("arXiv 抓取应成功");
        assert!(!items.is_empty(), "应至少返回一条结果");
        assert!(items[0].url.starts_with("http"));
        assert!(!items[0].title.is_empty());
        assert!(!items[0].published_at.is_empty());
    }
}
