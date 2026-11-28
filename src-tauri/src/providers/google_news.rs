// Google 新闻 RSS 适配器：零密钥实时新闻源
// 支持中英文自动路由、时间窗参数 + 本地兜底、提取真实媒体名（<source>）、
// 离线解包经典 Google News 跳转链接、在线解析新版跳转链接，以及严格的连接/读流超时与有限重试机制。

use std::collections::HashSet;
use std::time::{Duration, Instant};

use base64::Engine;
use quick_xml::Reader;
use quick_xml::events::Event;

use super::{fingerprint, is_recent, normalize_date, normalize_url};
use crate::items::NewItem;
use crate::tools::web_fetch::strip_html;

/// 建立 TCP/TLS 连接的硬超时（秒）：Google 不可达或丢包时快速退出
const CONNECT_TIMEOUT_SECS: u64 = 5;

/// 整次请求（含响应头与读流）的硬超时（秒）：防止半开连接或中途断流拖慢整轮任务
const REQUEST_TIMEOUT_SECS: u64 = 10;

/// 单次失败后的最大重试次数（不含首次请求）。
const MAX_RETRIES: u32 = 2;
/// 重试退避基数：300ms → 600ms。
const RETRY_BASE_DELAY_MS: u64 = 300;
/// 单次检索的总重试预算：3 次 10s 尝试 + 退避约 31s，封顶避免拖住后续阶段。
const RETRY_BUDGET_SECS: u64 = 32;

/// 单次 RSS 响应体上限 2MB
const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;

/// 新版 Google News 跳转链接在线解析超时（秒）
const RESOLVE_TIMEOUT_SECS: u64 = 8;
const RESOLVE_CONNECT_TIMEOUT_SECS: u64 = 5;
const BATCHEXECUTE_URL: &str = "https://news.google.com/_/DotsSplashUi/data/batchexecute";

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
/// 绕过欧盟/代理节点可能触发的 Google Consent 拦截页
const GOOGLE_CONSENT_COOKIE: &str = "SOCS=CAESHAgBEhJnd3NfMjAyNDA4MTUtMF9SQzEaAmVuIAEaBgiA_LyaBg";

enum GoogleNewsError {
    Retryable(String),
    Fatal(String),
}

fn retry_delay(attempt: u32) -> Duration {
    Duration::from_millis(RETRY_BASE_DELAY_MS.saturating_mul(1u64 << attempt.min(6)))
}

pub async fn search(
    query: &str,
    limit: u32,
    since_secs: Option<i64>,
) -> Result<Vec<NewItem>, String> {
    let query = query.trim();
    if query.is_empty() {
        return Err("Google 新闻检索词为空".to_string());
    }

    let now_secs = chrono::Utc::now().timestamp();
    let url = build_search_url(query, since_secs, now_secs);
    let client = build_client()?;
    let deadline = Instant::now() + Duration::from_secs(RETRY_BUDGET_SECS);
    let mut last_error = String::new();
    let mut attempts_done = 0u32;

    for attempt in 0..=MAX_RETRIES {
        if attempt > 0 {
            let delay = retry_delay(attempt - 1);
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            tokio::time::sleep(delay.min(remaining)).await;
        }

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        attempts_done += 1;

        let result =
            match tokio::time::timeout(remaining, fetch_once(&client, &url, limit, since_secs))
                .await
            {
                Ok(result) => result,
                Err(_) => {
                    last_error = format!(
                        "Google 新闻请求超过 {}s 重试预算，已放弃",
                        RETRY_BUDGET_SECS
                    );
                    break;
                }
            };

        match result {
            Ok(items) => return Ok(items),
            Err(GoogleNewsError::Fatal(message)) => return Err(message),
            Err(GoogleNewsError::Retryable(message)) => {
                last_error = message;
                if attempt < MAX_RETRIES {
                    crate::logging::warn(&format!(
                        "Google 新闻抓取失败（第 {}/{} 次），{}ms 后重试: {}",
                        attempt + 1,
                        MAX_RETRIES + 1,
                        retry_delay(attempt).as_millis(),
                        last_error
                    ));
                }
            }
        }
    }

    if last_error.is_empty() {
        last_error = "Google 新闻请求失败：重试预算已用尽".to_string();
    }
    Err(format!("{last_error}（已尝试 {attempts_done} 次）"))
}

fn build_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .redirect(reqwest::redirect::Policy::limited(3))
        .build()
        .map_err(|e| format!("创建 Google 新闻请求客户端失败: {e}"))
}

async fn fetch_once(
    client: &reqwest::Client,
    url: &str,
    limit: u32,
    since_secs: Option<i64>,
) -> Result<Vec<NewItem>, GoogleNewsError> {
    let send_result = tokio::time::timeout(
        Duration::from_secs(REQUEST_TIMEOUT_SECS),
        client
            .get(url)
            .header(
                reqwest::header::ACCEPT,
                "application/rss+xml, application/xml, text/xml;q=0.9, */*;q=0.5",
            )
            .send(),
    )
    .await;

    let mut res = match send_result {
        Ok(Ok(res)) => res,
        Ok(Err(e)) => return Err(classify_network_error(&e)),
        Err(_) => {
            return Err(GoogleNewsError::Retryable(format!(
                "Google 新闻连接超时（>{REQUEST_TIMEOUT_SECS}s）"
            )));
        }
    };

    let status = res.status();
    if !status.is_success() {
        let message = format!("Google 新闻返回 HTTP {}", status.as_u16());
        let retryable = matches!(status.as_u16(), 408 | 425 | 429) || status.is_server_error();
        return Err(if retryable {
            GoogleNewsError::Retryable(message)
        } else {
            GoogleNewsError::Fatal(message)
        });
    }

    // 显式带总超时与体积上限分块读取响应体，防止 Google 中途断连或卡死
    let read_result = tokio::time::timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS), async {
        let mut buf: Vec<u8> = Vec::with_capacity(64 * 1024);
        while let Some(chunk) = res.chunk().await.map_err(|e| classify_network_error(&e))? {
            if buf.len().saturating_add(chunk.len()) > MAX_BODY_BYTES {
                let remain = MAX_BODY_BYTES.saturating_sub(buf.len());
                buf.extend_from_slice(&chunk[..remain]);
                break;
            }
            buf.extend_from_slice(&chunk);
        }
        Ok::<Vec<u8>, GoogleNewsError>(buf)
    })
    .await;

    let bytes = match read_result {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(err)) => return Err(err),
        Err(_) => {
            return Err(GoogleNewsError::Retryable(format!(
                "Google 新闻响应读取超时（>{REQUEST_TIMEOUT_SECS}s）"
            )));
        }
    };

    let xml = String::from_utf8_lossy(&bytes);
    parse_rss(&xml, limit.clamp(1, 50), since_secs).map_err(GoogleNewsError::Fatal)
}

fn classify_network_error(e: &reqwest::Error) -> GoogleNewsError {
    if e.is_timeout() {
        GoogleNewsError::Retryable(format!("Google 新闻连接超时: {e}"))
    } else if e.is_connect() {
        GoogleNewsError::Retryable(format!("Google 新闻连接失败或被重置: {e}"))
    } else if e.is_request() || e.is_body() || e.is_decode() {
        GoogleNewsError::Retryable(format!("Google 新闻请求异常断开: {e}"))
    } else {
        GoogleNewsError::Fatal(format!("Google 新闻请求异常: {e}"))
    }
}

/// 判断字符串是否包含中文字符（CJK 统一表意文字）
pub fn contains_cjk(text: &str) -> bool {
    text.chars()
        .any(|c| matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF))
}

fn when_clause(since_secs: Option<i64>, now_secs: i64) -> Option<&'static str> {
    let since = since_secs?;
    let diff = (now_secs - since).max(0);
    let days = (diff + 86_399) / 86_400;
    match days {
        0..=1 => Some("when:1d"),
        2..=3 => Some("when:3d"),
        4..=7 => Some("when:7d"),
        8..=14 => Some("when:14d"),
        15..=30 => Some("when:30d"),
        _ => None,
    }
}

/// 构造 Google News RSS 搜索 URL：含中文自动走 zh-CN，纯英文走 en-US，并附加时间窗指令
pub fn build_search_url(query: &str, since_secs: Option<i64>, now_secs: i64) -> String {
    let cleaned = query.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut full_query = cleaned.clone();
    if !full_query.to_ascii_lowercase().contains("when:") {
        if let Some(when) = when_clause(since_secs, now_secs) {
            full_query.push(' ');
            full_query.push_str(when);
        }
    }

    let mut url = reqwest::Url::parse("https://news.google.com/rss/search")
        .expect("Google News RSS 基础 URL 合法");
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("q", &full_query);
        if contains_cjk(&cleaned) {
            pairs.append_pair("hl", "zh-CN");
            pairs.append_pair("gl", "CN");
            pairs.append_pair("ceid", "CN:zh-Hans");
        } else {
            pairs.append_pair("hl", "en-US");
            pairs.append_pair("gl", "US");
            pairs.append_pair("ceid", "US:en");
        }
    }
    url.to_string()
}

/// 离线尝试解包经典 Google News RSS 跳转链接（Base64 protobuf 编码的 CBMi...），
/// 还原真实一手媒体文章 URL；新版加密 token 无法离线解包时安全保留原链接，绝不发起额外网络请求。
pub fn decode_google_news_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let Ok(parsed) = reqwest::Url::parse(trimmed) else {
        return trimmed.to_string();
    };
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    if !host.ends_with("news.google.com") {
        return trimmed.to_string();
    }

    let path = parsed.path();
    let token = path
        .split('/')
        .rev()
        .find(|seg| !seg.is_empty() && !matches!(*seg, "articles" | "read" | "rss"))
        .unwrap_or("");
    if token.len() < 12 {
        return trimmed.to_string();
    }

    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(token.trim_end_matches('='))
        .or_else(|_| {
            base64::engine::general_purpose::STANDARD_NO_PAD.decode(token.trim_end_matches('='))
        });
    let Ok(bytes) = decoded else {
        return trimmed.to_string();
    };

    // 扫描解码字节中的首个合法外部 http(s) URL（经典格式为 0x08 0x13 0x22 <len> <url>）
    if let Some(extracted) = extract_embedded_http_url(&bytes) {
        return extracted;
    }
    trimmed.to_string()
}

fn extract_embedded_http_url(bytes: &[u8]) -> Option<String> {
    for needle in [b"https://".as_slice(), b"http://".as_slice()] {
        let mut start = 0;
        while start + needle.len() <= bytes.len() {
            let Some(rel) = bytes[start..]
                .windows(needle.len())
                .position(|w| w == needle)
            else {
                break;
            };
            let pos = start + rel;
            let mut end = pos + needle.len();
            while end < bytes.len() {
                let b = bytes[end];
                // URL 合法 ASCII 可打印字符，遇到控制字符、非 ASCII、空格或 protobuf 终止符即停
                if b <= 0x20 || b >= 0x7F || matches!(b, b'"' | b'\'' | b'<' | b'>' | b'\\') {
                    break;
                }
                end += 1;
            }
            if let Ok(candidate) = std::str::from_utf8(&bytes[pos..end]) {
                if let Ok(parsed) = reqwest::Url::parse(candidate) {
                    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
                    if !host.is_empty() && !host.ends_with("google.com") {
                        return Some(candidate.to_string());
                    }
                }
            }
            start = pos + 1;
        }
    }
    None
}

/// 将 Google News 跳转链接解析成真实媒体 URL。
/// 经典 token 可离线解包；新版 `AU_yqL` token 需要先取签名，再调用 Google 的
/// batchexecute 接口。任何一步失败都回退原链接，避免拖垮精读流程。
pub async fn resolve_google_news_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    let offline = decode_google_news_url(trimmed);
    if offline != trimmed {
        return offline;
    }

    let Some(article_id) = google_news_article_id(trimmed) else {
        return trimmed.to_string();
    };

    match resolve_google_news_online(trimmed, &article_id).await {
        Ok(url) => url,
        Err(err) => {
            crate::logging::warn(&format!("Google 新闻链接解析失败: {err}"));
            trimmed.to_string()
        }
    }
}

fn google_news_article_id(raw: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(raw).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if !host.ends_with("news.google.com") {
        return None;
    }

    let segments: Vec<&str> = parsed
        .path_segments()?
        .filter(|segment| !segment.is_empty())
        .collect();
    let id = *segments.last()?;
    let parent = *segments.get(segments.len().checked_sub(2)?)?;
    if matches!(parent, "articles" | "read") && !id.is_empty() {
        Some(id.to_string())
    } else {
        None
    }
}

async fn resolve_google_news_online(source_url: &str, article_id: &str) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(RESOLVE_CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(RESOLVE_TIMEOUT_SECS))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .map_err(|e| format!("创建 Google 新闻解析客户端失败: {e}"))?;

    // 先试 /articles/（Web 标准页），再回退 /rss/articles/，避免部分节点 /rss/articles/ 不输出签名属性
    let candidate_pages = [
        params_page_url(source_url, article_id, "https://news.google.com/articles/")?,
        params_page_url(source_url, article_id, "https://news.google.com/rss/articles/")?,
    ];

    let mut sig_pair: Option<(String, String)> = None;
    let mut last_err = String::new();
    for page_url in candidate_pages {
        let page = match client
            .get(&page_url)
            .header(
                reqwest::header::ACCEPT,
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .header(reqwest::header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
            .header(reqwest::header::COOKIE, GOOGLE_CONSENT_COOKIE)
            .send()
            .await
        {
            Ok(res) => res,
            Err(e) => {
                last_err = format!("请求 Google 新闻文章页失败: {e}");
                continue;
            }
        };

        // 如果 Google 直接 HTTP 302 跳转到了原媒体站，直接返回最终 URL
        let final_url = page.url().to_string();
        if let Some(host) = page.url().host_str() {
            if !host.to_ascii_lowercase().ends_with("google.com") {
                return Ok(final_url);
            }
        }

        if !page.status().is_success() {
            last_err = format!("Google 新闻文章页返回 HTTP {}", page.status().as_u16());
            continue;
        }

        let html = match page.text().await {
            Ok(text) => text,
            Err(e) => {
                last_err = format!("读取 Google 新闻文章页失败: {e}");
                continue;
            }
        };

        if let (Some(ts), Some(sg)) = (
            extract_attr(&html, "data-n-a-ts"),
            extract_attr(&html, "data-n-a-sg"),
        ) {
            sig_pair = Some((ts, sg));
            break;
        }
        last_err = "Google 新闻文章页缺少 data-n-a-ts / data-n-a-sg".to_string();
    }

    let (timestamp, signature) = sig_pair.ok_or(last_err)?;
    let payload = build_resolve_payload(article_id, &timestamp, &signature)?;

    let response = client
        .post(BATCHEXECUTE_URL)
        .header(reqwest::header::REFERER, "https://news.google.com/")
        .header(reqwest::header::ORIGIN, "https://news.google.com")
        .header(reqwest::header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en;q=0.8")
        .header(reqwest::header::COOKIE, GOOGLE_CONSENT_COOKIE)
        .form(&[("f.req", payload)])
        .send()
        .await
        .map_err(|e| format!("请求 Google 新闻解析接口失败: {e}"))?;
    if !response.status().is_success() {
        return Err(format!(
            "Google 新闻解析接口返回 HTTP {}",
            response.status().as_u16()
        ));
    }

    let text = response
        .text()
        .await
        .map_err(|e| format!("读取 Google 新闻解析结果失败: {e}"))?;
    parse_batchexecute_response(&text)
        .ok_or_else(|| "Google 新闻解析结果中没有真实链接".to_string())
}

fn params_page_url(source_url: &str, article_id: &str, base: &str) -> Result<String, String> {
    let (hl, gl, ceid) = locale_from_source(source_url);
    let mut url = reqwest::Url::parse(base)
        .map_err(|e| format!("构造 Google 新闻文章页 URL 失败: {e}"))?;
    url.path_segments_mut()
        .map_err(|_| "构造 Google 新闻文章页 URL 失败".to_string())?
        .push(article_id);
    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("hl", &hl);
        pairs.append_pair("gl", &gl);
        pairs.append_pair("ceid", &ceid);
    }
    Ok(url.to_string())
}

fn locale_from_source(source_url: &str) -> (String, String, String) {
    let mut hl = "en-US".to_string();
    let mut gl = "US".to_string();
    let mut ceid = "US:en".to_string();
    if let Ok(url) = reqwest::Url::parse(source_url) {
        for (key, value) in url.query_pairs() {
            match key.as_ref() {
                "hl" => hl = value.into_owned(),
                "gl" => gl = value.into_owned(),
                "ceid" => ceid = value.into_owned(),
                _ => {}
            }
        }
    }
    (hl, gl, ceid)
}

fn extract_attr(html: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=\"");
    let start = html.find(&needle)? + needle.len();
    let end = html[start..].find('"')?;
    Some(html[start..start + end].to_string())
}

fn build_resolve_payload(
    article_id: &str,
    timestamp: &str,
    signature: &str,
) -> Result<String, String> {
    let context = serde_json::json!([
        [
            "X",
            "X",
            ["X", "X"],
            null,
            null,
            1,
            1,
            "US:en",
            null,
            1,
            null,
            null,
            null,
            null,
            null,
            0,
            1
        ],
        "X",
        "X",
        1,
        [1, 1, 1],
        1,
        1,
        null,
        0,
        0,
        null,
        0
    ]);
    let timestamp = match timestamp.parse::<i64>() {
        Ok(value) => serde_json::Value::from(value),
        Err(_) => serde_json::Value::String(timestamp.to_string()),
    };
    let inner = serde_json::json!(["garturlreq", context, article_id, timestamp, signature]);
    let inner_json = serde_json::to_string(&inner)
        .map_err(|e| format!("序列化 Google 新闻解析请求失败: {e}"))?;
    let request = serde_json::json!([[["Fbv4je", inner_json, null, "0"]]]);
    serde_json::to_string(&request).map_err(|e| format!("序列化 Google 新闻解析请求失败: {e}"))
}

fn parse_batchexecute_response(text: &str) -> Option<String> {
    let body = match text.find(")]}'") {
        Some(index) => &text[index + 4..],
        None => text,
    };

    // Google batchexecute 真实响应是带字节长度前缀的多行分段 JSON 帧：
    //   1234
    //   [["wrb.fr","Fbv4je","[\"garturlres\",\"https://...\",1]",...]]
    //   54
    //   [["di",31]]
    // 逐行尝试解析每帧 JSON；同时保留整段 JSON 兼容。
    for line in body.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('[') {
            continue;
        }
        if let Ok(rows) = serde_json::from_str::<serde_json::Value>(trimmed) {
            if let Some(url) = extract_url_from_batch_rows(&rows) {
                return Some(url);
            }
        }
    }

    let trimmed = body.trim_start();
    let rows: serde_json::Value = serde_json::from_str(trimmed).ok()?;
    extract_url_from_batch_rows(&rows)
}

fn extract_url_from_batch_rows(rows: &serde_json::Value) -> Option<String> {
    for row in rows.as_array()? {
        let Some(row) = row.as_array() else {
            continue;
        };
        if row.len() < 3 {
            continue;
        }
        if row[0].as_str() != Some("wrb.fr") && row[1].as_str() != Some("Fbv4je") {
            continue;
        }
        let Some(payload) = row[2].as_str() else {
            continue;
        };
        let Ok(payload) = serde_json::from_str::<serde_json::Value>(payload) else {
            continue;
        };
        let Some(parts) = payload.as_array() else {
            continue;
        };
        if parts.first().and_then(|value| value.as_str()) != Some("garturlres") {
            continue;
        }
        let Some(url) = parts.get(1).and_then(|value| value.as_str()) else {
            continue;
        };
        if reqwest::Url::parse(url).is_ok() {
            return Some(url.to_string());
        }
    }
    None
}

/// 清理 Google News 标题尾部附带的 " - 媒体名"，若 <source> 为空也尝试回退提取媒体名
fn clean_title_and_source(raw_title: &str, raw_source: &str) -> (String, String) {
    let title = raw_title.trim();
    let source = raw_source.trim();
    if !source.is_empty() {
        for sep in [" - ", " — ", " | "] {
            let suffix = format!("{sep}{source}");
            if let Some(stripped) = title.strip_suffix(&suffix) {
                let stripped = stripped.trim();
                if stripped.chars().count() >= 6 {
                    return (stripped.to_string(), source.to_string());
                }
            }
        }
        return (title.to_string(), source.to_string());
    }

    // <source> 缺失时，尝试从末尾 " - 媒体名" 提取简短媒体名
    if let Some((head, tail)) = title.rsplit_once(" - ") {
        let head = head.trim();
        let tail = tail.trim();
        if head.chars().count() >= 6 && !tail.is_empty() && tail.chars().count() <= 24 {
            return (head.to_string(), tail.to_string());
        }
    }
    (title.to_string(), String::new())
}

/// 解析 Google News RSS 2.0 XML，提取真实媒体名并做本地时间窗兜底与去重
pub fn parse_rss(xml: &str, limit: u32, since_secs: Option<i64>) -> Result<Vec<NewItem>, String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut in_item = false;
    let mut current_tag = String::new();
    let mut title = String::new();
    let mut link = String::new();
    let mut pub_date = String::new();
    let mut description = String::new();
    let mut source_name = String::new();

    let mut items: Vec<NewItem> = Vec::new();
    let mut seen_urls: HashSet<String> = HashSet::new();
    let mut seen_fps: HashSet<String> = HashSet::new();
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let local = local_name(e.name().as_ref());
                if local == "item" {
                    in_item = true;
                    current_tag.clear();
                    title.clear();
                    link.clear();
                    pub_date.clear();
                    description.clear();
                    source_name.clear();
                } else if in_item {
                    current_tag = local;
                }
            }
            Ok(Event::Text(e)) => {
                if !in_item {
                    buf.clear();
                    continue;
                }
                let text = e.unescape().unwrap_or_default();
                match current_tag.as_str() {
                    "title" => title.push_str(&text),
                    "link" => link.push_str(&text),
                    "pubdate" => pub_date.push_str(&text),
                    "description" => description.push_str(&text),
                    "source" => source_name.push_str(&text),
                    _ => {}
                }
            }
            Ok(Event::CData(e)) => {
                if !in_item {
                    buf.clear();
                    continue;
                }
                let text = String::from_utf8_lossy(e.as_ref());
                match current_tag.as_str() {
                    "title" => title.push_str(&text),
                    "description" => description.push_str(&text),
                    "source" => source_name.push_str(&text),
                    _ => {}
                }
            }
            Ok(Event::End(e)) => {
                let local = local_name(e.name().as_ref());
                if local == "item" && in_item {
                    in_item = false;
                    let (clean_title, author) = clean_title_and_source(&title, &source_name);
                    let final_url = decode_google_news_url(&link);
                    let published_at = normalize_date(&pub_date);

                    let recent_ok = since_secs
                        .map(|since| is_recent(&published_at, since))
                        .unwrap_or(true);

                    if !clean_title.is_empty() && !final_url.is_empty() && recent_ok {
                        let url_norm = normalize_url(&final_url);
                        let title_fp = fingerprint(&clean_title);
                        if seen_urls.insert(url_norm.clone()) && seen_fps.insert(title_fp.clone()) {
                            let cleaned_desc = truncate(&strip_html(&description), 400);
                            let snippet = if cleaned_desc.chars().count() >= 10 {
                                cleaned_desc
                            } else if !author.is_empty() {
                                format!("{clean_title}（来源：{author}）")
                            } else {
                                clean_title.clone()
                            };

                            items.push(NewItem {
                                source: "google_news".to_string(),
                                external_id: final_url.clone(),
                                title_fp,
                                url_norm,
                                title: clean_title,
                                url: final_url,
                                author,
                                published_at,
                                snippet,
                            });
                            if items.len() >= limit as usize {
                                break;
                            }
                        }
                    }
                } else if in_item && current_tag == local {
                    current_tag.clear();
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("解析 Google 新闻 RSS 失败: {e}")),
            _ => {}
        }
        buf.clear();
    }

    Ok(items)
}

fn local_name(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let local = text.rsplit(':').next().unwrap_or(&text);
    local.to_ascii_lowercase()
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
    fn routes_zh_and_en_with_when_window() {
        let now = 1_764_200_000_i64;
        let zh_url = build_search_url("存储芯片 HBM", Some(now - 3 * 86_400), now);
        assert!(zh_url.contains("hl=zh-CN"));
        assert!(zh_url.contains("gl=CN"));
        assert!(zh_url.contains("ceid=CN%3Azh-Hans"));
        assert!(zh_url.contains("when%3A3d"));

        let en_url = build_search_url("NVIDIA Blackwell GPU", Some(now - 86_400), now);
        assert!(en_url.contains("hl=en-US"));
        assert!(en_url.contains("gl=US"));
        assert!(en_url.contains("when%3A1d"));
    }

    #[test]
    fn unwraps_classic_google_news_article_url_and_preserves_opaque() {
        // 模拟经典 protobuf payload: 0x08 0x13 0x22 <len> <url>
        let target = "https://www.reuters.com/technology/ai-chip-launch-2026/";
        let mut payload = vec![0x08u8, 0x13, 0x22, target.len() as u8];
        payload.extend_from_slice(target.as_bytes());
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(payload);
        let wrapped = format!("https://news.google.com/rss/articles/{token}?oc=5");
        assert_eq!(decode_google_news_url(&wrapped), target);

        // 新版无法离线解码的 token 应安全保留原链接
        let opaque = "https://news.google.com/rss/articles/CBMiOpaqueInvalidBase64Token?oc=5";
        assert_eq!(decode_google_news_url(opaque), opaque);
    }

    #[test]
    fn parses_google_news_rss_extracting_source_and_cleaning_title() {
        let target = "https://www.cls.cn/detail/20261126";
        let mut payload = vec![0x08u8, 0x13, 0x22, target.len() as u8];
        payload.extend_from_slice(target.as_bytes());
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(payload);
        let xml = format!(
            r##"<?xml version="1.0" encoding="UTF-8"?>
            <rss version="2.0">
              <channel>
                <title>Google 新闻</title>
                <item>
                  <title>三星量产第六代HBM4存储芯片 - 财联社</title>
                  <link>https://news.google.com/rss/articles/{token}?oc=5</link>
                  <pubDate>Thu, 26 Nov 2026 08:30:00 GMT</pubDate>
                  <description><![CDATA[<a href="https://news.google.com/rss/articles/{token}">三星量产第六代HBM4存储芯片</a>&nbsp;&nbsp;<font color="#6f6f6f">财联社</font>]]></description>
                  <source url="https://www.cls.cn">财联社</source>
                </item>
                <item>
                  <title>十年前的旧闻应当被本地时间窗过滤 - 某网站</title>
                  <link>https://example.com/old-news</link>
                  <pubDate>Mon, 01 Jan 2018 00:00:00 GMT</pubDate>
                  <description>这是一条十年前的旧闻测试摘要</description>
                  <source url="https://example.com">某网站</source>
                </item>
              </channel>
            </rss>"##
        );

        let since = chrono::DateTime::parse_from_rfc3339("2026-11-20T00:00:00Z")
            .unwrap()
            .timestamp();
        let items = parse_rss(&xml, 10, Some(since)).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].source, "google_news");
        assert_eq!(items[0].title, "三星量产第六代HBM4存储芯片");
        assert_eq!(items[0].author, "财联社");
        assert_eq!(items[0].url, target);
        assert_eq!(items[0].url_norm, target);
        assert_eq!(items[0].published_at, "2026-11-26T08:30:00+00:00");
    }

    #[test]
    fn extracts_google_news_article_id_and_signature_attrs() {
        let raw = "https://news.google.com/rss/articles/CBMiabc123?oc=5";
        assert_eq!(google_news_article_id(raw).as_deref(), Some("CBMiabc123"));

        let html = r#"<c-wiz><div data-n-a-ts="1795866069" data-n-a-sg="AdwtSYPPdiZHWlzJuWltBbWw6o3G"></div></c-wiz>"#;
        assert_eq!(
            extract_attr(html, "data-n-a-ts").as_deref(),
            Some("1795866069")
        );
        assert_eq!(
            extract_attr(html, "data-n-a-sg").as_deref(),
            Some("AdwtSYPPdiZHWlzJuWltBbWw6o3G")
        );
    }

    #[test]
    fn builds_batchexecute_payload_with_signature() {
        let payload = build_resolve_payload("CBMiabc123", "1795866069", "sig-value").unwrap();
        assert!(payload.starts_with("[[[\"Fbv4je\",\"[\\\"garturlreq\\\""));
        assert!(payload.contains("CBMiabc123"));
        assert!(payload.contains("1795866069"));
        assert!(payload.contains("sig-value"));
    }

    #[test]
    fn parses_batchexecute_response_for_publisher_url() {
        let body = r#")]}'

[["wrb.fr","Fbv4je","[\"garturlres\",\"https://tech.cnr.cn/techgd/20261127/t20261127_527885591.shtml\",1]",null,null,null,"0"],["di",31]]"#;
        assert_eq!(
            parse_batchexecute_response(body).as_deref(),
            Some("https://tech.cnr.cn/techgd/20261127/t20261127_527885591.shtml")
        );

        // 真实 Google batchexecute 带字节长度前缀的多行分段响应
        let chunked = ")]}'\n\n142\n[[\"wrb.fr\",\"Fbv4je\",\"[\\\"garturlres\\\",\\\"https://www.reuters.com/technology/demo-2026\\\",1]\",null,null,null,\"0\"]]\n25\n[[\"di\",42]]\n";
        assert_eq!(
            parse_batchexecute_response(chunked).as_deref(),
            Some("https://www.reuters.com/technology/demo-2026")
        );
    }
}
