// RSS / Atom 适配器：拉取订阅源、解析条目、按关键词与时间窗做本地筛选
// 内置零密钥源；订阅源存 rss_feeds 表。

use std::time::Duration;

use quick_xml::Reader;
use quick_xml::events::Event;
use rusqlite::{Connection, params};
use serde::Serialize;

use super::{SearchRequest, fingerprint, is_recent, normalize_date, normalize_url};
use crate::items::NewItem;
use crate::tools::web_fetch::strip_html;

const USER_AGENT: &str = "InteBuddy/0.1 (RSS reader; local personal agent)";

/// 单次请求超时；连接阶段单独限制，避免不可达源把重试预算全部耗在 TCP 握手。
const FETCH_TIMEOUT_SECS: u64 = 20;
const CONNECT_TIMEOUT_SECS: u64 = 10;
/// 连接失败/超时/429/5xx 的最大重试次数（不含首次请求）。
const MAX_RETRIES: u32 = 3;
/// 指数退避基数：400ms → 800ms → 1600ms。
const RETRY_BASE_DELAY_MS: u64 = 400;
/// 单个订阅源的总重试预算：超过后立即放弃，避免拖住后续语义审校与撰稿阶段。
const RETRY_BUDGET_SECS: u64 = 45;

const PRESET_SEEDED_V1_KEY: &str = "rss.preset_seeded_v1";
const PRESET_SEEDED_V2_KEY: &str = "rss.preset_seeded_v2";

/// 开箱预置的多领域公开 RSS/Atom 订阅源（覆盖科技 / 体育 / 游戏 / 政经 / 娱乐，均已实测可用；
/// 仅初始化或从 v1 升级时按 URL 去重写入一次，用户删除后不复活）
const PRESET_FEEDS: &[(&str, &str, &[&str])] = &[
    // 1. 科技（全球 + 中国大陆）
    (
        "The Verge",
        "https://www.theverge.com/rss/index.xml",
        &["科技", "全球"],
    ),
    (
        "Ars Technica",
        "https://feeds.arstechnica.com/arstechnica/index",
        &["科技", "全球"],
    ),
    (
        "TechCrunch",
        "https://techcrunch.com/feed/",
        &["科技", "全球", "创投"],
    ),
    ("Wired", "https://www.wired.com/feed/rss", &["科技", "全球"]),
    (
        "Hacker News",
        "https://news.ycombinator.com/rss",
        &["科技", "全球", "极客"],
    ),
    (
        "BBC Technology",
        "https://feeds.bbci.co.uk/news/technology/rss.xml",
        &["科技", "全球"],
    ),
    (
        "Bloomberg Technology",
        "https://www.bloomberg.com/feeds/technology/news.rss",
        &["科技", "全球", "商业"],
    ),
    (
        "OpenAI News",
        "https://openai.com/news/rss.xml",
        &["科技", "全球", "AI"],
    ),
    (
        "36氪",
        "https://www.36kr.com/feed",
        &["科技", "中国大陆", "创投"],
    ),
    (
        "虎嗅",
        "https://rsshub.rssforever.com/huxiu/article",
        &["科技", "中国大陆", "商业"],
    ),
    (
        "量子位",
        "https://www.qbitai.com/feed",
        &["科技", "中国大陆", "AI"],
    ),
    (
        "爱范儿",
        "https://www.ifanr.com/feed",
        &["科技", "中国大陆", "消费电子"],
    ),
    (
        "钛媒体",
        "https://www.tmtpost.com/rss",
        &["科技", "中国大陆", "商业"],
    ),
    // 2. 体育（全球 + 中国大陆）
    (
        "BBC Sport",
        "https://feeds.bbci.co.uk/sport/rss.xml",
        &["体育", "全球"],
    ),
    (
        "BBC Football",
        "https://feeds.bbci.co.uk/sport/football/rss.xml",
        &["体育", "全球", "足球"],
    ),
    (
        "The Athletic",
        "https://theathletic.com/rss-feed/",
        &["体育", "全球"],
    ),
    (
        "Yahoo Sports",
        "https://sports.yahoo.com/general/news/rss/",
        &["体育", "全球"],
    ),
    (
        "Sky Sports",
        "https://www.skysports.com/rss/12040",
        &["体育", "全球"],
    ),
    (
        "中新网体育",
        "https://www.chinanews.com.cn/rss/sports.xml",
        &["体育", "中国大陆"],
    ),
    // 3. 游戏（全球 + 中国大陆）
    ("Kotaku", "https://kotaku.com/rss", &["游戏", "全球"]),
    (
        "Polygon",
        "https://www.polygon.com/rss/index.xml",
        &["游戏", "全球"],
    ),
    (
        "PC Gamer",
        "https://www.pcgamer.com/rss/",
        &["游戏", "全球"],
    ),
    (
        "Rock, Paper, Shotgun",
        "https://www.rockpapershotgun.com/feed/",
        &["游戏", "全球"],
    ),
    (
        "Eurogamer",
        "https://www.eurogamer.net/feed",
        &["游戏", "全球"],
    ),
    (
        "IGN",
        "https://www.ign.com/rss/v2/articles/feed",
        &["游戏", "全球"],
    ),
    (
        "3DM 新闻中心",
        "https://rsshub.rssforever.com/3dmgame/news",
        &["游戏", "中国大陆"],
    ),
    // 4. 政经（全球 + 中国大陆）
    (
        "BBC Politics",
        "https://feeds.bbci.co.uk/news/politics/rss.xml",
        &["政经", "全球", "政治"],
    ),
    (
        "BBC Business",
        "https://feeds.bbci.co.uk/news/business/rss.xml",
        &["政经", "全球", "商业"],
    ),
    (
        "New York Times - Business",
        "https://rss.nytimes.com/services/xml/rss/nyt/Business.xml",
        &["政经", "全球", "商业"],
    ),
    (
        "Bloomberg Politics",
        "https://www.bloomberg.com/feeds/politics/news.rss",
        &["政经", "全球", "政治"],
    ),
    (
        "Bloomberg Markets",
        "https://www.bloomberg.com/feeds/markets/news.rss",
        &["政经", "全球", "金融"],
    ),
    (
        "Politico",
        "https://rss.politico.com/politics-news.xml",
        &["政经", "全球", "政治"],
    ),
    (
        "The Economist - Business",
        "http://www.economist.com/rss/business_rss.xml",
        &["政经", "全球", "商业"],
    ),
    (
        "华尔街见闻",
        "https://feed.wallstreetcn.com/wallstreetcn/news/global",
        &["政经", "中国大陆", "金融"],
    ),
    (
        "第一财经",
        "https://rsshub.rssforever.com/yicai/latest",
        &["政经", "中国大陆", "财经"],
    ),
    // 5. 娱乐（全球）
    (
        "BBC Entertainment & Arts",
        "https://feeds.bbci.co.uk/news/entertainment_and_arts/rss.xml",
        &["娱乐", "全球"],
    ),
    (
        "The Hollywood Reporter",
        "https://www.hollywoodreporter.com/feed/",
        &["娱乐", "全球", "影视"],
    ),
    ("TMZ", "https://www.tmz.com/rss.xml", &["娱乐", "全球"]),
    (
        "Variety",
        "https://variety.com/feed/",
        &["娱乐", "全球", "影视"],
    ),
];

/// 修正历史预置源中已失效的地址（幂等，每次启动执行）。
pub fn migrate_legacy_urls(conn: &Connection) -> rusqlite::Result<()> {
    const OLD_36KR: &str = "https://36kr.com/feed";
    const NEW_36KR: &str = "https://www.36kr.com/feed";

    // v1 的 36 氪地址不带 www，会返回 HTML 挑战页；规范到 www 域名。
    conn.execute(
        "UPDATE rss_feeds SET url = ?1 WHERE url = ?2 AND NOT EXISTS (SELECT 1 FROM rss_feeds WHERE url = ?1)",
        params![NEW_36KR, OLD_36KR],
    )?;
    conn.execute(
        "DELETE FROM rss_feeds WHERE url = ?1 AND EXISTS (SELECT 1 FROM rss_feeds WHERE url = ?2)",
        params![OLD_36KR, NEW_36KR],
    )?;
    Ok(())
}

/// 首次初始化或从 v1 预置升级时写入五分类预置 RSS 源；
/// 通过 settings 标记保证每版本只执行一次，用户删除后不会复活。
pub fn seed_preset_feeds_once(conn: &Connection) -> rusqlite::Result<usize> {
    if crate::settings::get(conn, PRESET_SEEDED_V2_KEY).as_deref() == Some("1") {
        return Ok(0);
    }

    let from_v1 = crate::settings::get(conn, PRESET_SEEDED_V1_KEY).as_deref() == Some("1");
    let existing_count: i64 =
        conn.query_row("SELECT COUNT(*) FROM rss_feeds", [], |row| row.get(0))?;
    if existing_count > 0 && !from_v1 {
        crate::settings::set(conn, PRESET_SEEDED_V1_KEY, "1")?;
        crate::settings::set(conn, PRESET_SEEDED_V2_KEY, "1")?;
        return Ok(0);
    }

    let mut inserted = 0usize;
    for (name, url, tags) in PRESET_FEEDS {
        let tags_json = serde_json::to_string(tags).unwrap_or_else(|_| "[]".to_string());
        let affected = conn.execute(
            "INSERT OR IGNORE INTO rss_feeds (name, url, tags, enabled) VALUES (?1, ?2, ?3, 1)",
            params![name, url, tags_json],
        )?;
        inserted += affected;
    }
    crate::settings::set(conn, PRESET_SEEDED_V1_KEY, "1")?;
    crate::settings::set(conn, PRESET_SEEDED_V2_KEY, "1")?;
    Ok(inserted)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RssFeed {
    pub id: i64,
    pub name: String,
    pub url: String,
    pub tags: Vec<String>,
    pub enabled: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Default)]
pub struct ParsedEntry {
    pub title: String,
    pub link: String,
    pub summary: String,
    pub published_at: String,
    pub author: String,
    pub guid: String,
}

#[derive(Debug, Default)]
struct EntryBuilder {
    title: String,
    link: String,
    /// Atom 可能存在多个 link（alternate / self / enclosure），先全部收集再挑选
    links: Vec<(String, String)>,
    summary: String,
    published: String,
    author: String,
    guid: String,
}

pub fn list(conn: &Connection) -> rusqlite::Result<Vec<RssFeed>> {
    let mut stmt =
        conn.prepare("SELECT id, name, url, tags, enabled, created_at FROM rss_feeds ORDER BY id")?;
    let rows = stmt.query_map([], row_to_feed)?;
    rows.collect()
}

pub fn list_enabled(conn: &Connection) -> rusqlite::Result<Vec<RssFeed>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, url, tags, enabled, created_at FROM rss_feeds
          WHERE enabled = 1 ORDER BY id",
    )?;
    let rows = stmt.query_map([], row_to_feed)?;
    rows.collect()
}

fn is_preset_url(url: &str) -> bool {
    let norm = url.trim().trim_end_matches('/').to_ascii_lowercase();
    PRESET_FEEDS
        .iter()
        .any(|(_, preset_url, _)| preset_url.trim().trim_end_matches('/').to_ascii_lowercase() == norm)
}

/// 按情报任务主题/关键词智能筛选相关 RSS 源，避免每次执行拉全量五分类 39 路预置源。
/// 规则：
/// - 启用源总数不超过 `max_feeds` 时直接全量返回；
/// - 始终保留用户自定义订阅源（非预置 URL），并按任务领域关键词匹配预置分类与标签；
/// - 若任务主题未命中任何预置分类且无自定义源，回退返回前 `max_feeds` 个源，确保不会静默为空。
pub fn select_feeds_for_task(
    feeds: &[RssFeed],
    task: &crate::tasks::TaskConfig,
    max_feeds: usize,
) -> Vec<RssFeed> {
    if feeds.len() <= max_feeds || max_feeds == 0 {
        return feeds.to_vec();
    }

    let mut parts: Vec<&str> = Vec::new();
    parts.push(task.name.as_str());
    parts.push(task.goal.as_str());
    parts.extend(task.topics.iter().map(|s| s.as_str()));
    parts.extend(task.keywords.iter().map(|s| s.as_str()));
    parts.extend(task.angles.iter().map(|s| s.as_str()));
    let haystack = parts.join(" ").to_ascii_lowercase();

    const CATEGORY_CUES: &[(&str, &[&str])] = &[
        (
            "科技",
            &[
                "科技", "ai", "人工智能", "大模型", "llm", "agent", "芯片", "半导体", "gpu",
                "开源", "算法", "软件", "编程", "开发者", "云计算", "机器人", "具身", "硬件",
                "数码", "手机", "消费电子", "互联网", "saas", "tech", "software", "model",
                "openai", "anthropic", "claude", "gemini", "gpt", "deepseek", "github", "arxiv",
                "科研", "技术", "自动驾驶", "量子", "算力", "科技行业",
            ],
        ),
        (
            "政经",
            &[
                "政经", "经济", "金融", "财经", "股市", "股票", "a股", "美股", "港股", "基金",
                "宏观", "央行", "美联储", "利率", "通胀", "汇率", "关税", "政策", "地缘", "政治",
                "选举", "商业", "并购", "融资", "ipo", "财报", "创投", "创业", "企业", "地产",
                "能源", "market", "finance", "economy", "business", "policy", "trade", "tariff",
                "fed",
            ],
        ),
        (
            "体育",
            &[
                "体育", "足球", "篮球", "nba", "cba", "英超", "欧冠", "西甲", "意甲", "德甲",
                "中超", "世界杯", "网球", "f1", "赛车", "奥运", "马拉松", "羽毛球", "乒乓球",
                "田径", "排球", "sport", "football", "soccer", "basketball", "tennis",
            ],
        ),
        (
            "游戏",
            &[
                "游戏", "电竞", "steam", "ps5", "switch", "xbox", "任天堂", "索尼", "手游",
                "端游", "独立游戏", "二次元", "主机", "显卡", "lol", "英雄联盟", "王者", "原神",
                "黑神话", "game", "gaming", "esports", "rpg", "fps",
            ],
        ),
        (
            "娱乐",
            &[
                "娱乐", "影视", "电影", "剧集", "电视剧", "综艺", "音乐", "明星", "动漫", "动画",
                "番剧", "票房", "奥斯卡", "好莱坞", "演出", "演唱会", "文化", "传媒", "movie",
                "film", "music", "entertainment", "hollywood", "anime",
            ],
        ),
    ];

    let matched_categories: Vec<&str> = CATEGORY_CUES
        .iter()
        .filter(|(_, cues)| cues.iter().any(|cue| haystack.contains(cue)))
        .map(|(cat, _)| *cat)
        .collect();

    const AI_CUES: &[&str] = &[
        "ai", "人工智能", "大模型", "llm", "agent", "openai", "anthropic", "claude", "gemini",
        "gpt", "deepseek", "智能体", "多模态", "机器学习", "深度学习",
    ];
    let is_ai_task = AI_CUES.iter().any(|cue| haystack.contains(cue));

    const CN_CUES: &[&str] = &[
        "中国", "国内", "国产", "a股", "大陆", "中文", "政策", "中超", "出海", "北京", "上海",
        "深圳", "杭州",
    ];
    let prefer_cn = CN_CUES.iter().any(|cue| haystack.contains(cue));

    let mut scored: Vec<(usize, i32, &RssFeed)> = feeds
        .iter()
        .enumerate()
        .map(|(idx, feed)| {
            let mut score = 0i32;
            let is_custom = !is_preset_url(&feed.url);
            if is_custom {
                // 用户手动订阅的自定义源始终高于泛分类预置源，避免被大分类预置源挤出配额
                score += 5;
            }
            let feed_name_lower = feed.name.to_ascii_lowercase();
            if feed_name_lower.chars().count() >= 2 && haystack.contains(&feed_name_lower) {
                score += 6;
            }
            for tag in &feed.tags {
                let tag_trim = tag.trim();
                if tag_trim.is_empty() || matches!(tag_trim, "全球" | "中国大陆") {
                    continue;
                }
                let tag_lower = tag_trim.to_ascii_lowercase();
                if haystack.contains(&tag_lower) {
                    score += 5;
                }
                if matched_categories.iter().any(|cat| *cat == tag_trim) {
                    score += 4;
                }
                if is_ai_task && tag_lower == "ai" {
                    score += 3;
                }
            }
            if prefer_cn && score > 0 && feed.tags.iter().any(|t| t.trim() == "中国大陆") {
                score += 1;
            }
            (idx, score, feed)
        })
        .collect();

    scored.retain(|(_, score, _)| *score > 0);
    if scored.is_empty() {
        return feeds.iter().take(max_feeds).cloned().collect();
    }
    scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    scored
        .into_iter()
        .take(max_feeds)
        .map(|(_, _, feed)| feed.clone())
        .collect()
}

fn row_to_feed(row: &rusqlite::Row<'_>) -> rusqlite::Result<RssFeed> {
    let tags_text: Option<String> = row.get(3)?;
    Ok(RssFeed {
        id: row.get(0)?,
        name: row.get(1)?,
        url: row.get(2)?,
        tags: tags_text
            .and_then(|text| serde_json::from_str::<Vec<String>>(&text).ok())
            .unwrap_or_default(),
        enabled: row.get::<_, i64>(4)? != 0,
        created_at: row.get(5)?,
    })
}

/// 新增或更新订阅源；id 为 None 时新增。
pub fn save(
    conn: &Connection,
    id: Option<i64>,
    name: &str,
    url: &str,
    tags: &[String],
    enabled: bool,
) -> Result<RssFeed, String> {
    let name = name.trim();
    let url = url.trim();
    if name.is_empty() {
        return Err("订阅源名称不能为空".to_string());
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("订阅源地址必须以 http:// 或 https:// 开头".to_string());
    }

    let mut clean_tags: Vec<String> = Vec::new();
    for tag in tags {
        let tag = tag.trim();
        if !tag.is_empty() && !clean_tags.iter().any(|existing| existing == tag) {
            clean_tags.push(tag.to_string());
        }
    }
    let tags_json = serde_json::to_string(&clean_tags).unwrap_or_else(|_| "[]".to_string());

    match id {
        Some(id) => {
            let affected = conn
                .execute(
                    "UPDATE rss_feeds SET name = ?2, url = ?3, tags = ?4, enabled = ?5
                      WHERE id = ?1",
                    params![id, name, url, tags_json, if enabled { 1 } else { 0 }],
                )
                .map_err(|e| format!("更新订阅源失败: {e}"))?;
            if affected == 0 {
                return Err(format!("订阅源 #{id} 不存在"));
            }
            load(conn, id)
        }
        None => {
            let exists: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM rss_feeds WHERE url = ?1)",
                    params![url],
                    |row| row.get(0),
                )
                .map_err(|e| format!("检查订阅源失败: {e}"))?;
            if exists {
                return Err("该订阅地址已经存在".to_string());
            }
            conn.execute(
                "INSERT INTO rss_feeds (name, url, tags, enabled) VALUES (?1, ?2, ?3, ?4)",
                params![name, url, tags_json, if enabled { 1 } else { 0 }],
            )
            .map_err(|e| format!("保存订阅源失败: {e}"))?;
            load(conn, conn.last_insert_rowid())
        }
    }
}

fn load(conn: &Connection, id: i64) -> Result<RssFeed, String> {
    conn.query_row(
        "SELECT id, name, url, tags, enabled, created_at FROM rss_feeds WHERE id = ?1",
        params![id],
        row_to_feed,
    )
    .map_err(|e| format!("读取订阅源失败: {e}"))
}

pub fn delete(conn: &Connection, id: i64) -> Result<bool, String> {
    let affected = conn
        .execute("DELETE FROM rss_feeds WHERE id = ?1", params![id])
        .map_err(|e| format!("删除订阅源失败: {e}"))?;
    Ok(affected > 0)
}

/// 并发拉取启用中的订阅源；单源失败只记日志，至少一源成功即返回结果。
pub async fn search(feeds: &[RssFeed], req: &SearchRequest) -> Result<Vec<NewItem>, String> {
    if feeds.is_empty() {
        return Err("还没有启用的 RSS 订阅源".to_string());
    }

    let terms = super::split_list(&req.query);
    let limit = req.limit;
    let since = req.since_secs;
    let mut join_set = tokio::task::JoinSet::new();
    for feed in feeds {
        let feed = feed.clone();
        let terms = terms.clone();
        join_set.spawn(async move {
            fetch_feed(&feed, &terms, limit, since)
                .await
                .map_err(|e| format!("「{}」{e}", feed.name))
        });
    }

    let mut outcomes = Vec::with_capacity(feeds.len());
    while let Some(joined) = join_set.join_next().await {
        match joined {
            Ok(outcome) => outcomes.push(outcome),
            Err(e) => outcomes.push(Err(format!("RSS 抓取任务异常: {e}"))),
        }
    }
    merge_feed_results(outcomes)
}

/// 汇总各订阅源结果：至少一个源成功才算成功；全部失败时返回最后一个错误。
fn merge_feed_results(outcomes: Vec<Result<Vec<NewItem>, String>>) -> Result<Vec<NewItem>, String> {
    let mut merged = Vec::new();
    let mut ok_count = 0usize;
    let mut last_error: Option<String> = None;

    for outcome in outcomes {
        match outcome {
            Ok(mut items) => {
                ok_count += 1;
                merged.append(&mut items);
            }
            Err(e) => {
                crate::logging::warn(&format!("RSS 源抓取失败: {e}"));
                last_error = Some(e);
            }
        }
    }

    if ok_count == 0 {
        return Err(last_error.unwrap_or_else(|| "所有 RSS 订阅源均抓取失败".to_string()));
    }
    Ok(merged)
}

/// 可重试错误与致命错误分开：403/404/HTML 挑战页/解析失败不应反复重试。
enum FeedFetchError {
    Retryable(String),
    Fatal(String),
}

fn build_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(FETCH_TIMEOUT_SECS))
        .build()
        .map_err(|e| format!("创建请求客户端失败: {e}"))
}

fn retry_delay(attempt: u32) -> Duration {
    Duration::from_millis(RETRY_BASE_DELAY_MS.saturating_mul(1u64 << attempt.min(6)))
}

pub async fn fetch_feed(
    feed: &RssFeed,
    terms: &[String],
    limit: u32,
    since_secs: Option<i64>,
) -> Result<Vec<NewItem>, String> {
    let client = build_client()?;
    let deadline = std::time::Instant::now() + Duration::from_secs(RETRY_BUDGET_SECS);
    let mut last_error = String::new();

    for attempt in 0..=MAX_RETRIES {
        if attempt > 0 {
            let delay = retry_delay(attempt - 1);
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            tokio::time::sleep(delay.min(remaining)).await;
        }

        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            break;
        }

        let result = match tokio::time::timeout(
            remaining,
            fetch_feed_once(&client, feed, terms, limit, since_secs),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => {
                last_error = format!(
                    "请求 {} 超过 {}s 重试预算，已放弃",
                    feed.url, RETRY_BUDGET_SECS
                );
                break;
            }
        };

        match result {
            Ok(items) => return Ok(items),
            Err(FeedFetchError::Fatal(message)) => return Err(message),
            Err(FeedFetchError::Retryable(message)) => {
                last_error = message;
                if attempt < MAX_RETRIES {
                    crate::logging::warn(&format!(
                        "RSS 源「{}」抓取失败（第 {}/{} 次），{}ms 后重试: {}",
                        feed.name,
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
        last_error = format!("请求 {} 失败：重试预算已用尽", feed.url);
    }
    Err(last_error)
}

async fn fetch_feed_once(
    client: &reqwest::Client,
    feed: &RssFeed,
    terms: &[String],
    limit: u32,
    since_secs: Option<i64>,
) -> Result<Vec<NewItem>, FeedFetchError> {
    let res = client.get(&feed.url).send().await.map_err(|e| {
        let message = format!("请求 {} 失败: {e}", feed.url);
        if e.is_timeout() || e.is_connect() || e.is_request() {
            FeedFetchError::Retryable(message)
        } else {
            FeedFetchError::Fatal(message)
        }
    })?;

    let status = res.status();
    let content_type = res
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("未知")
        .to_string();
    let xml = res.text().await.map_err(|e| {
        let message = format!("读取 {} 响应失败: {e}", feed.url);
        if e.is_timeout() || e.is_connect() || e.is_body() || e.is_decode() || e.is_request() {
            FeedFetchError::Retryable(message)
        } else {
            FeedFetchError::Fatal(message)
        }
    })?;

    if !status.is_success() {
        let preview: String = xml.chars().take(240).collect();
        let message = format!("订阅源返回 {status}（Content-Type: {content_type}）：{preview}");
        let retryable = matches!(status.as_u16(), 408 | 425 | 429) || status.is_server_error();
        return Err(if retryable {
            FeedFetchError::Retryable(message)
        } else {
            FeedFetchError::Fatal(message)
        });
    }

    let entries = parse_entries(&xml).map_err(|e| {
        let preview: String = xml.chars().take(240).collect();
        FeedFetchError::Fatal(format!(
            "解析 RSS/Atom 失败（HTTP {status}，Content-Type: {content_type}）：{e}\n响应开头：{preview}"
        ))
    })?;
    let mut items: Vec<NewItem> = entries
        .into_iter()
        .filter_map(|entry| entry.to_item(&feed.name))
        .collect();

    if let Some(since) = since_secs {
        items.retain(|item| is_recent(&item.published_at, since));
    }
    Ok(filter_by_terms(items, terms, limit))
}

/// 关键词本地筛选：terms 非空时只保留标题/摘要命中任一关键词的条目；
/// 若该源所有条目都不命中则返回空数组，避免把完全无关的文章灌入候选池。
/// terms 为空（连通性测试或用户未给查询词）时保留全部最新条目。
fn filter_by_terms(mut items: Vec<NewItem>, terms: &[String], limit: u32) -> Vec<NewItem> {
    if !terms.is_empty() {
        items.retain(|item| matches_terms(item, terms));
    }
    items.truncate(limit as usize);
    items
}

fn matches_terms(item: &NewItem, terms: &[String]) -> bool {
    let text = format!("{} {}", item.title, item.snippet).to_lowercase();
    terms
        .iter()
        .any(|term| !term.is_empty() && text.contains(&term.to_lowercase()))
}

impl ParsedEntry {
    fn to_item(self, feed_name: &str) -> Option<NewItem> {
        if self.title.is_empty() {
            return None;
        }

        let title = clean_text(&self.title);
        if title.is_empty() {
            return None;
        }

        // 部分 Atom 源没有 alternate link，但 <id> 本身就是文章地址
        let link = if self.link.is_empty() && self.guid.starts_with("http") {
            self.guid.clone()
        } else {
            self.link.clone()
        };
        if link.is_empty() {
            return None;
        }

        let summary = clean_text(&self.summary);
        let author = {
            let author = clean_text(&self.author);
            if author.is_empty() {
                feed_name.to_string()
            } else {
                author
            }
        };

        Some(NewItem {
            source: "rss".to_string(),
            external_id: if self.guid.is_empty() {
                link.clone()
            } else {
                self.guid
            },
            title_fp: fingerprint(&title),
            url_norm: normalize_url(&link),
            title,
            url: link,
            author,
            published_at: self.published_at,
            snippet: truncate(&summary, 400),
        })
    }
}

fn clean_text(raw: &str) -> String {
    strip_html(raw).trim().to_string()
}

fn truncate(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        s.to_string()
    } else {
        format!("{}…", chars[..max].iter().collect::<String>())
    }
}

/// 兼容 RSS 2.0 与 Atom：按标签收集标题、链接、摘要、时间与作者。
pub fn parse_entries(xml: &str) -> Result<Vec<ParsedEntry>, String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let mut entries = Vec::new();
    let mut current: Option<EntryBuilder> = None;
    let mut field: Option<String> = None;
    // 同一标签内部的多个 Text / CData 片段要继续追加，只有“另一个候选标签”已写入时才跳过
    let mut field_accept = true;
    let mut field_first = true;
    let mut in_author = false;
    let mut buf = Vec::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(event)) => {
                let name = local_name(event.name().as_ref());
                match name.as_str() {
                    "item" | "entry" => current = Some(EntryBuilder::default()),
                    "author" => in_author = true,
                    "link" => {
                        if let Some(entry) = current.as_mut() {
                            if let Some(href) = attribute(&event, b"href") {
                                let rel = attribute(&event, b"rel")
                                    .unwrap_or_default()
                                    .to_ascii_lowercase();
                                entry.links.push((rel, href));
                            }
                        }
                        // RSS 2.0 的 <link> 是文本节点，需要继续收集正文
                        if current.is_some() {
                            field = Some("link".to_string());
                            field_accept = true;
                            field_first = true;
                        }
                    }
                    "title" | "description" | "summary" | "content" | "encoded" | "pubdate"
                    | "published" | "updated" | "guid" | "id" | "creator" => {
                        if let Some(entry) = current.as_ref() {
                            let first_wins = matches!(
                                name.as_str(),
                                "description"
                                    | "summary"
                                    | "content"
                                    | "encoded"
                                    | "pubdate"
                                    | "published"
                                    | "updated"
                            );
                            let already = match name.as_str() {
                                "description" | "summary" | "content" | "encoded" => {
                                    !entry.summary.is_empty()
                                }
                                "pubdate" | "published" | "updated" => !entry.published.is_empty(),
                                _ => false,
                            };

                            field_accept = !(first_wins && already);
                            field = Some(name.clone());
                            field_first = true;
                        }
                    }
                    "name" if in_author => {
                        if current.is_some() {
                            field = Some("name".to_string());
                            field_accept = true;
                            field_first = true;
                        }
                    }
                    _ => {
                        // 正文里的 <p> / <br/> 等内嵌标签需要留出分隔，避免段落粘在一起
                        if field_accept {
                            if let (Some(entry), Some(key)) = (current.as_mut(), field.as_deref()) {
                                append(entry, key, " ", false);
                            }
                        }
                    }
                }
            }
            Ok(Event::Empty(event)) => {
                let name = local_name(event.name().as_ref());
                if name == "link" {
                    if let Some(entry) = current.as_mut() {
                        if let Some(href) = attribute(&event, b"href") {
                            let rel = attribute(&event, b"rel")
                                .unwrap_or_default()
                                .to_ascii_lowercase();
                            entry.links.push((rel, href));
                        }
                    }
                } else if field_accept {
                    if let (Some(entry), Some(key)) = (current.as_mut(), field.as_deref()) {
                        append(entry, key, " ", false);
                    }
                }
            }
            Ok(Event::Text(event)) => {
                if field_accept {
                    if let (Some(entry), Some(key)) = (current.as_mut(), field.as_deref()) {
                        let text = event
                            .unescape()
                            .map(|value| value.into_owned())
                            .unwrap_or_default();
                        append(entry, key, &text, field_first);
                        field_first = false;
                    }
                }
            }
            Ok(Event::CData(event)) => {
                if field_accept {
                    if let (Some(entry), Some(key)) = (current.as_mut(), field.as_deref()) {
                        let text = String::from_utf8_lossy(&event).to_string();
                        append(entry, key, &text, field_first);
                        field_first = false;
                    }
                }
            }
            Ok(Event::End(event)) => {
                let name = local_name(event.name().as_ref());
                match name.as_str() {
                    "item" | "entry" => {
                        if let Some(builder) = current.take() {
                            entries.push(builder.into_parsed());
                        }
                    }
                    "author" => in_author = false,
                    _ => {}
                }
                if field.as_deref() == Some(name.as_str()) {
                    field = None;
                    field_accept = true;
                    field_first = true;
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => return Err(format!("解析 RSS/Atom 失败: {e}")),
        }
        buf.clear();
    }

    Ok(entries)
}

fn local_name(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let local = text.rsplit(':').next().unwrap_or(&text);
    local.to_ascii_lowercase()
}

fn attribute(event: &quick_xml::events::BytesStart<'_>, key: &[u8]) -> Option<String> {
    event
        .attributes()
        .flatten()
        .find(|attribute| attribute.key.as_ref() == key)
        .and_then(|attribute| attribute.unescape_value().ok())
        .map(|value| value.into_owned())
}

fn append(entry: &mut EntryBuilder, key: &str, text: &str, separate: bool) {
    let target = match key {
        "title" => &mut entry.title,
        "link" => &mut entry.link,
        "description" | "summary" | "content" | "encoded" => &mut entry.summary,
        "pubdate" | "published" | "updated" => &mut entry.published,
        // dc:creator 与 Atom 的 author/name 都归到作者
        "creator" | "name" => &mut entry.author,
        "guid" | "id" => &mut entry.guid,
        _ => return,
    };

    // 同一标签内部的多个片段直接拼接，保留片段之间的空格；
    // 只有切换到另一个标签时才补一个分隔空格。
    if separate && !target.is_empty() {
        target.push(' ');
    }
    target.push_str(text);
}

/// Atom 的 link 可能同时包含 alternate / self / enclosure，优先取文章正文链接。
fn pick_link(links: &[(String, String)]) -> String {
    if let Some((_, href)) = links.iter().find(|(rel, _)| rel == "alternate") {
        return href.trim().to_string();
    }
    if let Some((_, href)) = links.iter().find(|(rel, _)| rel.is_empty()) {
        return href.trim().to_string();
    }
    if let Some((_, href)) = links
        .iter()
        .find(|(rel, _)| rel != "self" && rel != "enclosure")
    {
        return href.trim().to_string();
    }
    String::new()
}

impl EntryBuilder {
    fn into_parsed(self) -> ParsedEntry {
        let picked = pick_link(&self.links);
        let link = if picked.is_empty() {
            self.link.trim().to_string()
        } else {
            picked
        };

        ParsedEntry {
            title: clean_text(&self.title),
            link,
            summary: self.summary,
            published_at: normalize_date(&self.published),
            author: clean_text(&self.author),
            guid: self.guid.trim().to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rss_2_0_items() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:content="http://purl.org/rss/1.0/modules/content/"
     xmlns:dc="http://purl.org/dc/elements/1.1/">
  <channel>
    <title>示例订阅</title>
    <item>
      <title>大模型新进展</title>
      <link>https://example.com/a</link>
      <description><![CDATA[<p>正文内容在这里</p>]]></description>
      <pubDate>Mon, 24 Nov 2026 08:00:00 +0800</pubDate>
      <guid>a-1</guid>
      <dc:creator>张三</dc:creator>
    </item>
    <item>
      <title>第二条</title>
      <link>https://example.com/b</link>
      <content:encoded><![CDATA[<div>完整正文</div>]]></content:encoded>
      <pubDate>Sun, 23 Nov 2026 08:00:00 +0800</pubDate>
    </item>
  </channel>
</rss>"#;

        let entries = parse_entries(xml).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].title, "大模型新进展");
        assert_eq!(entries[0].link, "https://example.com/a");
        assert!(entries[0].summary.contains("正文内容"));
        assert_eq!(entries[0].author, "张三");
        assert_eq!(entries[0].guid, "a-1");
        assert_eq!(entries[0].published_at, "2026-11-24T00:00:00+00:00");
        assert!(entries[1].summary.contains("完整正文"));
    }

    #[test]
    fn parses_atom_entries() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Atom 示例</title>
  <entry>
    <title>LLM Paper</title>
    <link rel="alternate" href="https://arxiv.org/abs/2411.00001"/>
    <summary>Abstract text</summary>
    <published>2026-11-20T00:00:00Z</published>
    <updated>2026-11-21T00:00:00Z</updated>
    <id>tag:arxiv,2026:1</id>
    <author><name>Alice</name></author>
  </entry>
</feed>"#;

        let entries = parse_entries(xml).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].title, "LLM Paper");
        assert_eq!(entries[0].link, "https://arxiv.org/abs/2411.00001");
        assert_eq!(entries[0].summary, "Abstract text");
        assert_eq!(entries[0].author, "Alice");
        assert_eq!(entries[0].published_at, "2026-11-20T00:00:00+00:00");
    }

    #[test]
    fn matches_terms_case_insensitively() {
        let item = NewItem {
            source: "rss".to_string(),
            external_id: "1".to_string(),
            title: "OpenAI Releases New Model".to_string(),
            url: "https://example.com/1".to_string(),
            url_norm: "https://example.com/1".to_string(),
            title_fp: "fp".to_string(),
            author: String::new(),
            published_at: String::new(),
            snippet: "大模型 推理 成本".to_string(),
        };
        assert!(matches_terms(&item, &["openai".to_string()]));
        assert!(matches_terms(&item, &["大模型".to_string()]));
        assert!(!matches_terms(&item, &["锂电".to_string()]));
    }

    fn rss_item(title: &str, snippet: &str) -> NewItem {
        NewItem {
            source: "rss".to_string(),
            external_id: title.to_string(),
            title: title.to_string(),
            url: format!(
                "https://example.com/{}",
                crate::providers::fingerprint(title)
            ),
            url_norm: format!(
                "https://example.com/{}",
                crate::providers::fingerprint(title)
            ),
            title_fp: crate::providers::fingerprint(title),
            author: String::new(),
            published_at: "2026-11-22T08:00:00Z".to_string(),
            snippet: snippet.to_string(),
        }
    }

    #[test]
    fn filter_by_terms_returns_empty_when_no_item_matches() {
        let items = vec![
            rss_item("新能源车销量创新高", "与半导体无关的内容"),
            rss_item("咖啡市场观察", "另一条无关内容"),
        ];
        let kept = filter_by_terms(items, &["存储芯片".to_string()], 10);
        assert!(kept.is_empty(), "所有条目都不命中时必须返回空数组");
    }

    #[test]
    fn filter_by_terms_keeps_only_matched_items() {
        let items = vec![
            rss_item("存储芯片价格持续上涨", "正文"),
            rss_item("新能源车销量创新高", "正文"),
            rss_item("DRAM 现货行情", "存储芯片供需变化"),
        ];
        let kept = filter_by_terms(items, &["存储芯片".to_string()], 10);
        assert_eq!(kept.len(), 2, "只保留命中关键词的条目");
        assert_eq!(kept[0].title, "存储芯片价格持续上涨");
        assert_eq!(kept[1].title, "DRAM 现货行情");
    }

    #[test]
    fn filter_by_terms_keeps_all_when_terms_empty() {
        let items = vec![
            rss_item("第一条", ""),
            rss_item("第二条", ""),
            rss_item("第三条", ""),
        ];
        let kept = filter_by_terms(items.clone(), &[], 10);
        assert_eq!(kept.len(), 3, "terms 为空时应保留全部条目");

        let limited = filter_by_terms(items, &[], 2);
        assert_eq!(limited.len(), 2, "terms 为空时仍按 limit 截断");
    }

    fn sample_item() -> NewItem {
        NewItem {
            source: "rss".to_string(),
            external_id: "1".to_string(),
            title: "示例条目".to_string(),
            url: "https://example.com/1".to_string(),
            url_norm: "https://example.com/1".to_string(),
            title_fp: "fp".to_string(),
            author: String::new(),
            published_at: String::new(),
            snippet: String::new(),
        }
    }

    #[test]
    fn all_failed_feeds_return_last_error() {
        let err = merge_feed_results(vec![
            Err("「A」404".to_string()),
            Err("「B」超时".to_string()),
        ])
        .unwrap_err();
        assert_eq!(err, "「B」超时");
        assert!(merge_feed_results(Vec::new()).is_err());
    }

    #[test]
    fn partial_success_keeps_items() {
        let merged =
            merge_feed_results(vec![Err("「A」404".to_string()), Ok(vec![sample_item()])]).unwrap();
        assert_eq!(merged.len(), 1);
    }

    #[test]
    fn keeps_all_text_chunks_within_one_tag() {
        let xml = r#"<rss><channel><item>
            <title>第一段<![CDATA[第二段]]>第三段</title>
            <link>https://example.com/a</link>
            <description>前<![CDATA[中]]>后</description>
        </item></channel></rss>"#;

        let entries = parse_entries(xml).unwrap();
        assert_eq!(entries[0].title, "第一段第二段第三段");
        assert!(entries[0].summary.contains("前"));
        assert!(entries[0].summary.contains("中"));
        assert!(entries[0].summary.contains("后"));
    }

    #[test]
    fn separates_nested_paragraphs_in_summary() {
        let xml = r#"<rss><channel><item>
            <title>带 HTML 的摘要</title>
            <link>https://example.com/html</link>
            <description><p>第一段</p><p>第二段<br/>第三段</p></description>
        </item></channel></rss>"#;

        let entries = parse_entries(xml).unwrap();
        assert!(
            entries[0].summary.contains("第一段 第二段"),
            "段落之间应有分隔: {}",
            entries[0].summary
        );
    }

    #[test]
    fn prefers_alternate_link_over_self_and_enclosure() {
        let xml = r#"<feed xmlns="http://www.w3.org/2005/Atom"><entry>
            <title>Article</title>
            <link rel="self" href="https://example.com/self"/>
            <link rel="enclosure" href="https://example.com/img.png"/>
            <link rel="alternate" href="https://example.com/article"/>
            <id>tag:example,2026:1</id>
            <summary>summary</summary>
        </entry></feed>"#;

        let entries = parse_entries(xml).unwrap();
        assert_eq!(entries[0].link, "https://example.com/article");
    }

    #[test]
    fn falls_back_to_link_without_rel() {
        let xml = r#"<feed xmlns="http://www.w3.org/2005/Atom"><entry>
            <title>Article</title>
            <link rel="self" href="https://example.com/self"/>
            <link rel="enclosure" href="https://example.com/img.png"/>
            <link href="https://example.com/plain"/>
            <summary>summary</summary>
        </entry></feed>"#;

        let entries = parse_entries(xml).unwrap();
        assert_eq!(entries[0].link, "https://example.com/plain");
    }

    #[test]
    fn uses_guid_url_when_only_self_link_exists() {
        let xml = r#"<feed xmlns="http://www.w3.org/2005/Atom"><entry>
            <title>Article</title>
            <link rel="self" href="https://example.com/self"/>
            <id>https://example.com/post</id>
            <summary>summary</summary>
        </entry></feed>"#;

        let entries = parse_entries(xml).unwrap();
        let item = entries
            .into_iter()
            .next()
            .unwrap()
            .to_item("测试源")
            .unwrap();
        assert_eq!(item.url, "https://example.com/post");
    }

    #[test]
    fn rejects_non_http_feed_url() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE rss_feeds (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                url TEXT NOT NULL UNIQUE,
                tags TEXT NOT NULL DEFAULT '[]',
                enabled INTEGER NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL DEFAULT (datetime('now'))
            );",
        )
        .unwrap();
        assert!(save(&conn, None, "坏源", "ftp://example.com/rss", &[], true).is_err());
    }

    #[test]
    fn seed_preset_feeds_once_seeds_once_and_respects_user_deletions() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../schema.sql")).unwrap();

        let seeded = seed_preset_feeds_once(&conn).unwrap();
        assert_eq!(seeded, PRESET_FEEDS.len());
        assert_eq!(list(&conn).unwrap().len(), PRESET_FEEDS.len());

        // 用户清空后再次启动，不应复活预置源
        conn.execute("DELETE FROM rss_feeds", []).unwrap();
        let second = seed_preset_feeds_once(&conn).unwrap();
        assert_eq!(second, 0);
        assert!(list(&conn).unwrap().is_empty());

        // 若数据库原本已有用户自定义源且未走过 v1 预置，同样跳过预置
        let conn2 = Connection::open_in_memory().unwrap();
        conn2.execute_batch(include_str!("../schema.sql")).unwrap();
        save(
            &conn2,
            None,
            "自定义源",
            "https://example.com/feed.xml",
            &[],
            true,
        )
        .unwrap();
        assert_eq!(seed_preset_feeds_once(&conn2).unwrap(), 0);
        assert_eq!(list(&conn2).unwrap().len(), 1);

        // 老用户从 v1 升级到 v2：按 URL 去重增量补齐五分类新预置源
        let conn3 = Connection::open_in_memory().unwrap();
        conn3.execute_batch(include_str!("../schema.sql")).unwrap();
        crate::settings::set(&conn3, PRESET_SEEDED_V1_KEY, "1").unwrap();
        save(
            &conn3,
            None,
            "OpenAI News",
            "https://openai.com/news/rss.xml",
            &["AI".to_string()],
            true,
        )
        .unwrap();
        let upgraded = seed_preset_feeds_once(&conn3).unwrap();
        assert_eq!(upgraded, PRESET_FEEDS.len() - 1);
        assert_eq!(seed_preset_feeds_once(&conn3).unwrap(), 0);
    }

    #[test]
    fn select_feeds_for_task_filters_irrelevant_categories_and_keeps_custom() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../schema.sql")).unwrap();
        seed_preset_feeds_once(&conn).unwrap();
        save(
            &conn,
            None,
            "我的小众博客",
            "https://my-custom-blog.example.com/feed.xml",
            &["个人订阅".to_string()],
            true,
        )
        .unwrap();

        let all_feeds = list_enabled(&conn).unwrap();
        assert!(all_feeds.len() > 20);

        let ai_task = crate::tasks::TaskConfig {
            name: "AI 大模型与 Agent 前沿".to_string(),
            goal: "追踪 LLM 与智能体工程落地".to_string(),
            topics: vec!["大模型".to_string(), "AI Agent".to_string()],
            keywords: vec!["OpenAI".to_string(), "DeepSeek".to_string()],
            angles: vec!["模型发布".to_string()],
            blocks: Vec::new(),
            sources: vec!["rss".to_string()],
            window_days: 7,
            max_per_source: 15,
        };

        let picked = select_feeds_for_task(&all_feeds, &ai_task, 12);
        assert_eq!(picked.len(), 12);
        assert!(
            picked.iter().any(|f| f.name == "OpenAI News"),
            "应优先命中 AI 相关科技源"
        );
        assert!(
            picked.iter().any(|f| f.name == "我的小众博客"),
            "应保留用户自定义订阅源"
        );
        assert!(
            !picked
                .iter()
                .any(|f| f.tags.iter().any(|t| matches!(t.as_str(), "体育" | "游戏" | "娱乐"))),
            "科技/AI 任务不应拉取体育/游戏/娱乐预置源"
        );
    }
}
