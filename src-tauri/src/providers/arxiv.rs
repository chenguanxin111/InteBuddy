// arXiv 适配器：检索、事件流解析 Atom、规范化字段
// 内置零密钥源；只接受英文检索词。

use quick_xml::Reader;
use quick_xml::events::Event;

use super::{fingerprint, is_recent, normalize_url};
use crate::items::NewItem;

const API: &str = "https://export.arxiv.org/api/query";

#[derive(Debug, Default)]
struct RawEntry {
    id: String,
    title: String,
    summary: String,
    published: String,
    authors: Vec<String>,
    links: Vec<(String, String)>, // (rel, href)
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

/// 使用事件流解析 arXiv Atom XML：
/// 避免 quick-xml serde 反序列化在 `<link>` 被 `<arxiv:doi>` / `<arxiv:comment>` 隔开时报 `duplicate field 'link'`。
pub fn parse_atom_entries(xml: &str) -> Result<Vec<NewItem>, String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let mut entries: Vec<RawEntry> = Vec::new();
    let mut current: Option<RawEntry> = None;
    let mut in_author = false;
    let mut active_tag = String::new();
    let mut text_buf = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let local = local_name(e.name().as_ref());
                if local == "entry" {
                    current = Some(RawEntry::default());
                    in_author = false;
                    active_tag.clear();
                    text_buf.clear();
                } else if let Some(entry) = current.as_mut() {
                    if local == "author" {
                        in_author = true;
                    } else if local == "link" {
                        if let Some(pair) = extract_link_attrs(&e) {
                            entry.links.push(pair);
                        }
                    } else if matches!(
                        local.as_str(),
                        "id" | "title" | "summary" | "published" | "name"
                    ) {
                        active_tag = local;
                        text_buf.clear();
                    }
                }
            }
            Ok(Event::Empty(e)) => {
                if let Some(entry) = current.as_mut() {
                    if local_name(e.name().as_ref()) == "link" {
                        if let Some(pair) = extract_link_attrs(&e) {
                            entry.links.push(pair);
                        }
                    }
                }
            }
            Ok(Event::Text(e)) => {
                if current.is_some() && !active_tag.is_empty() {
                    if let Ok(decoded) = e.unescape() {
                        text_buf.push_str(&decoded);
                    }
                }
            }
            Ok(Event::CData(e)) => {
                if current.is_some() && !active_tag.is_empty() {
                    text_buf.push_str(&String::from_utf8_lossy(e.as_ref()));
                }
            }
            Ok(Event::End(e)) => {
                let local = local_name(e.name().as_ref());
                if local == "entry" {
                    if let Some(entry) = current.take() {
                        entries.push(entry);
                    }
                    in_author = false;
                    active_tag.clear();
                    text_buf.clear();
                } else if let Some(entry) = current.as_mut() {
                    if local == "author" {
                        in_author = false;
                    } else if local == active_tag {
                        let value = std::mem::take(&mut text_buf);
                        match local.as_str() {
                            "id" if !in_author => entry.id = value,
                            "title" if !in_author => entry.title = value,
                            "summary" if !in_author => entry.summary = value,
                            "published" if !in_author => entry.published = value,
                            "name" if in_author => {
                                let name = collapse(&value);
                                if !name.is_empty() {
                                    entry.authors.push(name);
                                }
                            }
                            _ => {}
                        }
                        active_tag.clear();
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("解析 Atom 失败: {e}")),
            _ => {}
        }
    }

    Ok(entries
        .into_iter()
        .filter(|e| !e.title.trim().is_empty())
        .map(to_item)
        .collect())
}

fn local_name(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    text.rsplit(':')
        .next()
        .unwrap_or(&text)
        .to_ascii_lowercase()
}

fn extract_link_attrs(e: &quick_xml::events::BytesStart<'_>) -> Option<(String, String)> {
    let mut href = String::new();
    let mut rel = String::new();
    for attr in e.attributes().flatten() {
        let key = local_name(attr.key.as_ref());
        let val = attr
            .unescape_value()
            .map(|v| v.into_owned())
            .unwrap_or_else(|_| String::from_utf8_lossy(&attr.value).into_owned());
        match key.as_str() {
            "href" => href = val.trim().to_string(),
            "rel" => rel = val.trim().to_ascii_lowercase(),
            _ => {}
        }
    }
    if href.is_empty() {
        None
    } else {
        Some((rel, href))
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
    let mut items = parse_atom_entries(&xml)?;
    if let Some(since) = since_secs {
        items.retain(|item| is_recent(&item.published_at, since));
    }
    Ok(items)
}

fn to_item(entry: RawEntry) -> NewItem {
    let title = collapse(&entry.title);
    let url = entry
        .links
        .iter()
        .find(|(rel, _)| rel == "alternate")
        .or_else(|| entry.links.first())
        .map(|(_, href)| href.clone())
        .unwrap_or_else(|| entry.id.trim().to_string());

    let author = if entry.authors.is_empty() {
        String::new()
    } else {
        let names: Vec<String> = entry.authors.iter().take(3).cloned().collect();
        if entry.authors.len() > 3 {
            format!("{} 等", names.join("、"))
        } else {
            names.join("、")
        }
    };

    let summary = collapse(&entry.summary);
    let snippet = truncate(&summary, 200);

    NewItem {
        source: "arxiv".to_string(),
        external_id: extract_id(entry.id.trim()),
        title_fp: fingerprint(&title),
        url_norm: normalize_url(&url),
        title,
        url,
        author,
        published_at: entry.published.trim().to_string(),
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

    #[test]
    fn parse_atom_handles_interleaved_links_without_duplicate_field_error() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom" xmlns:arxiv="http://arxiv.org/schemas/atom">
  <link href="http://arxiv.org/api/query" rel="self" type="application/atom+xml"/>
  <entry>
    <id>http://arxiv.org/abs/2611.30438v1</id>
    <published>2026-11-25T10:00:00Z</published>
    <title>ROSE-Drive: Runtime Orchestration
      for Autonomous Driving</title>
    <summary>We propose a runtime orchestration framework for end-to-end autonomous driving.</summary>
    <author><name>Alice Zhang</name></author>
    <arxiv:comment>12 pages, 6 figures</arxiv:comment>
    <link href="http://arxiv.org/abs/2611.30438v1" rel="alternate" type="text/html"/>
    <arxiv:doi>10.1000/test</arxiv:doi>
    <link title="pdf" href="http://arxiv.org/pdf/2611.30438v1" rel="related" type="application/pdf"/>
    <author><name>Bob Li</name></author>
  </entry>
</feed>"#;

        let items =
            parse_atom_entries(xml).expect("非连续 link/author 不应触发 duplicate field 错误");
        assert_eq!(items.len(), 1);
        assert_eq!(
            items[0].title,
            "ROSE-Drive: Runtime Orchestration for Autonomous Driving"
        );
        assert_eq!(items[0].url, "http://arxiv.org/abs/2611.30438v1");
        assert_eq!(items[0].author, "Alice Zhang、Bob Li");
        assert_eq!(items[0].external_id, "2611.30438v1");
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
