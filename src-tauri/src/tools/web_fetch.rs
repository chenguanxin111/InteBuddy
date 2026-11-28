// Agent 自主网页抓取工具：拉取正文、清洗 HTML、截取干净文本
// 工程护栏：仅 http/https、15 秒超时、失败返回清晰错误，绝不 panic。

use serde::Serialize;

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// 单页最多读取 2MB，防止大文件把内存撑爆
const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchedPage {
    pub title: String,
    pub text: String,
    pub final_url: String,
}

pub async fn fetch_webpage(url: &str, max_chars: usize) -> Result<FetchedPage, String> {
    let url = url.trim();
    ensure_http(url)?;

    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(std::time::Duration::from_secs(6))
        .timeout(std::time::Duration::from_secs(12))
        .build()
        .map_err(|e| format!("创建请求客户端失败: {e}"))?;

    let mut res = client
        .get(url)
        .header(
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,text/plain;q=0.8,*/*;q=0.5",
        )
        .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8")
        .send()
        .await
        .map_err(|e| format!("抓取网页失败: {e}"))?;

    let status = res.status();
    let final_url = res.url().to_string();
    if !status.is_success() {
        return Err(format!("网页返回状态码 {status}"));
    }

    let content_type = res
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    if !is_supported_content_type(&content_type) {
        return Err(format!(
            "不支持抓取该内容类型：{content_type}（只处理 HTML / XML / 纯文本 / JSON）"
        ));
    }

    let mut body = Vec::new();
    while let Some(chunk) = res
        .chunk()
        .await
        .map_err(|e| format!("读取网页内容失败: {e}"))?
    {
        if append_limited(&mut body, &chunk, MAX_BODY_BYTES) {
            break;
        }
    }

    if has_binary_marker(&body) {
        return Err("网页返回的是二进制内容，已停止解析".to_string());
    }

    let html = String::from_utf8_lossy(&body).to_string();
    let title = extract_title(&html);
    let text = extract_main_text(&html, max_chars.max(200));

    Ok(FetchedPage {
        title,
        text,
        final_url,
    })
}

/// 只处理可读文本类内容；PDF、图片与二进制流直接拒绝
fn is_supported_content_type(content_type: &str) -> bool {
    let content_type = content_type.trim().to_ascii_lowercase();
    !content_type.is_empty()
        && (content_type.contains("text/html")
            || content_type.contains("application/xhtml")
            || content_type.contains("text/plain")
            || content_type.contains("text/xml")
            || content_type.contains("application/xml")
            || content_type.contains("application/json")
            || content_type.contains("+xml")
            || content_type.contains("+json"))
}

/// 往缓冲区追加字节，返回是否已经达到上限
fn append_limited(body: &mut Vec<u8>, chunk: &[u8], limit: usize) -> bool {
    let remaining = limit.saturating_sub(body.len());
    if remaining == 0 {
        return true;
    }
    if chunk.len() > remaining {
        body.extend_from_slice(&chunk[..remaining]);
        return true;
    }
    body.extend_from_slice(chunk);
    body.len() >= limit
}

fn has_binary_marker(bytes: &[u8]) -> bool {
    bytes.iter().take(1024).any(|byte| *byte == 0)
}

fn ensure_http(url: &str) -> Result<(), String> {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        Ok(())
    } else {
        Err("只支持 http:// 或 https:// 链接".to_string())
    }
}

/// 提取 <title> 并清掉标签与实体
pub fn extract_title(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let Some(start) = lower.find("<title") else {
        return String::new();
    };
    let Some(open_rel) = lower[start..].find('>') else {
        return String::new();
    };
    let content_start = start + open_rel + 1;
    let Some(close_rel) = lower[content_start..].find("</title>") else {
        return String::new();
    };

    strip_html(&html[content_start..content_start + close_rel])
}

/// 清洗 HTML：去掉 script/style/nav/footer/head/svg/noscript 与
/// header/aside/form 等非正文容器，再移除所有标签并压缩空白。
pub fn strip_html(html: &str) -> String {
    strip_html_inner(html, false)
}

/// 清洗主内容区块：保留 header 内的标题与时间信息，避免误删文章正文块自带的 h1。
fn strip_main_block(html: &str) -> String {
    strip_html_inner(html, true)
}

fn strip_html_inner(html: &str, keep_header: bool) -> String {
    let mut cleaned = html.to_string();
    for tag in [
        "script", "style", "nav", "footer", "head", "svg", "noscript", "aside", "form",
    ] {
        cleaned = remove_block(&cleaned, tag);
    }
    if !keep_header {
        cleaned = remove_block(&cleaned, "header");
    }

    let mut out = String::with_capacity(cleaned.len());
    let mut in_tag = false;
    let mut tag_buf = String::new();

    for ch in cleaned.chars() {
        if in_tag {
            if ch == '>' {
                // 只取标签名本身，忽略 class / style 等属性，避免 <p class="x"> 匹配不到
                let name = tag_buf
                    .trim()
                    .trim_start_matches('/')
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if is_block_tag(&name) {
                    out.push(' ');
                }
                in_tag = false;
                tag_buf.clear();
            } else if tag_buf.len() < 24 {
                tag_buf.push(ch);
            }
            continue;
        }

        if ch == '<' {
            in_tag = true;
        } else {
            out.push(ch);
        }
    }

    let decoded = decode_entities(&out);
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 主内容区优先提取：扫描页面内所有 <article>（其次所有 <main>）块，
/// 选清洗后字数最长且不少于 200 字的一块，避免顶部广告/短摘要 article 遮蔽真正正文；
/// 都不满足时回退整页清洗结果。
pub fn extract_main_text(html: &str, max_chars: usize) -> String {
    for tag in ["article", "main"] {
        let best = extract_block_texts(html, tag)
            .into_iter()
            .map(|block| strip_main_block(&block))
            .filter(|text| text.chars().count() >= 200)
            .max_by_key(|text| text.chars().count());
        if let Some(text) = best {
            return truncate(&text, max_chars);
        }
    }
    truncate(&strip_html(html), max_chars)
}

/// 提取指定标签的所有同级内部 HTML 块（不做清洗）
fn extract_block_texts(html: &str, tag: &str) -> Vec<String> {
    let lower = html.to_ascii_lowercase();
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut blocks = Vec::new();
    let mut cursor = 0usize;

    while let Some(rel) = lower[cursor..].find(&open) {
        let begin = cursor + rel;
        let after_open = &lower[begin + open.len()..];
        // 守住标签边界，避免 <articleX> 这类误匹配
        let boundary_ok = after_open
            .chars()
            .next()
            .map(|ch| ch.is_whitespace() || ch == '>')
            .unwrap_or(false);
        if !boundary_ok {
            cursor = begin + open.len();
            continue;
        }
        let Some(open_rel) = after_open.find('>') else {
            break;
        };
        let content_start = begin + open.len() + open_rel + 1;
        let Some(close_rel) = lower[content_start..].find(&close) else {
            break;
        };
        blocks.push(html[content_start..content_start + close_rel].to_string());
        cursor = content_start + close_rel + close.len();
    }
    blocks
}

fn remove_block(html: &str, tag: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = String::with_capacity(html.len());
    let mut cursor = 0usize;

    while let Some(rel) = lower[cursor..].find(&open) {
        let begin = cursor + rel;
        // 避免把 <scripting> 之类误判成 <script>
        let boundary_ok = lower[begin + open.len()..]
            .chars()
            .next()
            .map(|ch| ch.is_whitespace() || ch == '>' || ch == '/')
            .unwrap_or(false);
        if !boundary_ok {
            out.push_str(&html[cursor..begin + open.len()]);
            cursor = begin + open.len();
            continue;
        }

        out.push_str(&html[cursor..begin]);
        match lower[begin..].find(&close) {
            Some(rel_close) => cursor = begin + rel_close + close.len(),
            None => cursor = html.len(),
        }
    }

    out.push_str(&html[cursor..]);
    out
}

fn is_block_tag(name: &str) -> bool {
    matches!(
        name,
        "p" | "div"
            | "br"
            | "li"
            | "tr"
            | "td"
            | "th"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "section"
            | "article"
            | "header"
            | "blockquote"
    )
}

fn decode_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;

    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let tail = &rest[pos..];

        let semi = tail.find(';').filter(|index| *index <= 10);
        if let Some(end) = semi {
            let entity = &tail[1..end];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                "ldquo" => Some('“'),
                "rdquo" => Some('”'),
                "lsquo" => Some('‘'),
                "rsquo" => Some('’'),
                "mdash" => Some('—'),
                "ndash" => Some('–'),
                "hellip" => Some('…'),
                "middot" => Some('·'),
                "copy" => Some('©'),
                "reg" => Some('®'),
                _ => entity
                    .strip_prefix("#x")
                    .or_else(|| entity.strip_prefix("#X"))
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .and_then(char::from_u32)
                    .or_else(|| {
                        entity
                            .strip_prefix('#')
                            .and_then(|dec| dec.parse::<u32>().ok())
                            .and_then(char::from_u32)
                    }),
            };

            if let Some(ch) = decoded {
                out.push(ch);
                rest = &tail[end + 1..];
                continue;
            }
        }

        out.push('&');
        rest = &tail[1..];
    }

    out.push_str(rest);
    out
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
    fn strips_tags_scripts_nav_and_footer() {
        let html = r#"<html><head><title>测试页</title>
<script>alert(1)</script><style>.a{color:red}</style></head>
<body><nav>导航链接</nav><h1>大模型情报</h1>
<p>正文&nbsp;内容，包含&ldquo;引号&rdquo;与 &amp; 符号。</p>
<footer>版权信息</footer></body></html>"#;

        assert_eq!(extract_title(html), "测试页");
        let text = strip_html(html);
        assert!(text.contains("大模型情报"), "应保留正文标题: {text}");
        assert!(text.contains("正文 内容"), "应压缩空白并保留正文: {text}");
        assert!(!text.contains("alert"), "应清除 script");
        assert!(!text.contains("color:red"), "应清除 style");
        assert!(!text.contains("导航链接"), "应清除 nav");
        assert!(!text.contains("版权信息"), "应清除 footer");
    }

    #[test]
    fn decodes_numeric_entities() {
        assert_eq!(strip_html("A &#65; &#x42; B"), "A A B B");
    }

    #[test]
    fn decodes_common_quotes_and_dashes() {
        assert_eq!(
            strip_html("&ldquo;中文&rdquo; &mdash; &lsquo;EN&rsquo;"),
            "“中文” — ‘EN’"
        );
        assert_eq!(strip_html("&hellip;"), "…");
    }

    #[test]
    fn block_tags_with_attributes_still_separate_paragraphs() {
        let html = r#"<p class="lead">第一段</p><p style="color:red">第二段</p>"#;
        assert_eq!(strip_html(html), "第一段 第二段");
    }

    #[test]
    fn removes_head_svg_noscript_and_footer() {
        let html = r#"<html><head><title>页面标题</title></head>
<svg><path d="M0 0"/></svg><noscript>请开启 JavaScript</noscript>
<footer>版权</footer><p>正文内容</p></html>"#;

        assert_eq!(extract_title(html), "页面标题");
        assert_eq!(strip_html(html), "正文内容");
    }

    #[test]
    fn accepts_readable_content_types_only() {
        assert!(is_supported_content_type("text/html; charset=utf-8"));
        assert!(is_supported_content_type("application/xhtml+xml"));
        assert!(is_supported_content_type("text/plain"));
        assert!(is_supported_content_type("application/json"));
        assert!(is_supported_content_type("application/atom+xml"));

        assert!(!is_supported_content_type("application/pdf"));
        assert!(!is_supported_content_type("image/png"));
        assert!(!is_supported_content_type("application/octet-stream"));
        assert!(
            !is_supported_content_type(""),
            "缺少 Content-Type 时无法确认类型，应拒绝"
        );
    }

    #[test]
    fn append_limited_stops_at_byte_limit() {
        let mut body = Vec::new();
        assert!(!append_limited(&mut body, b"abc", 5));
        assert!(append_limited(&mut body, b"defgh", 5));
        assert_eq!(body, b"abcde");
        assert!(append_limited(&mut body, b"x", 5));
    }

    #[test]
    fn detects_binary_marker() {
        assert!(has_binary_marker(b"text\0binary"));
        assert!(!has_binary_marker("正常中文文本".as_bytes()));
    }

    #[test]
    fn only_accepts_http_and_https() {
        assert!(ensure_http("https://example.com").is_ok());
        assert!(ensure_http("http://example.com").is_ok());
        assert!(ensure_http("ftp://example.com").is_err());
        assert!(ensure_http("file:///C:/secret.txt").is_err());
    }

    #[test]
    fn truncates_by_character_count() {
        let text = truncate("一二三四五", 3);
        assert_eq!(text, "一二三…");
    }

    #[test]
    fn extract_main_text_prefers_article_and_drops_navigation_noise() {
        let article_body = "这是一段用于测试的正文内容，详细说明了关键数据与结论。".repeat(8);
        let html = format!(
            r#"<html><body>
<header>顶部导航与登录引导</header>
<nav>网站导航链接</nav>
<aside>侧栏热榜</aside>
<article><h1>正文标题</h1><p>{article_body}</p></article>
<footer>版权信息</footer>
</body></html>"#
        );
        let text = extract_main_text(&html, 3000);
        assert!(text.contains("正文标题"), "应提取 article 内正文: {text}");
        assert!(text.contains("关键数据与结论"));
        assert!(!text.contains("顶部导航"), "不应包含 header 噪音");
        assert!(!text.contains("网站导航"), "不应包含 nav 噪音");
        assert!(!text.contains("侧栏热榜"), "不应包含 aside 噪音");
        assert!(!text.contains("版权信息"), "不应包含 footer 噪音");
    }

    #[test]
    fn extract_main_text_falls_back_when_article_too_short() {
        let page_body = "整页正文里包含更完整的行业分析、数据与结论，用于验证回退策略。".repeat(8);
        let html = format!(
            r#"<html><body>
<article><p>短文</p></article>
<section><p>{page_body}</p></section>
</body></html>"#
        );
        let text = extract_main_text(&html, 3000);
        assert!(
            text.contains("回退策略"),
            "article 过短时应回退到整页清洗文本: {text}"
        );
    }

    #[test]
    fn extract_main_text_picks_longest_article_block() {
        let long_body = "真正正文包含大量关键数据和完整分析。".repeat(12);
        let html = format!(
            r#"<html><body>
<article><p>顶部广告卡片短文</p></article>
<article><p>{long_body}</p></article>
</body></html>"#
        );
        let text = extract_main_text(&html, 3000);
        assert!(
            text.contains("关键数据和完整分析"),
            "应选中最长的 article: {text}"
        );
        assert!(!text.contains("顶部广告"), "不应选中短广告 article: {text}");
    }

    #[test]
    fn extract_main_text_keeps_header_inside_article() {
        let body = "正文细节包含关键指标与结论。".repeat(20);
        let html = format!(
            r#"<html><body><article>
<header><h1>文章大标题</h1><time>2026-11-25</time></header>
<p>{body}</p>
</article></body></html>"#
        );
        let text = extract_main_text(&html, 3000);
        assert!(
            text.contains("文章大标题"),
            "article 内 header 标题应保留: {text}"
        );
        assert!(
            text.contains("2026-11-25"),
            "article 内时间信息应保留: {text}"
        );
    }
}
