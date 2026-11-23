// 单次任务执行：抓取 → 去重 → 过滤 → 排序 → 生成简报

use std::collections::HashMap;
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::items::{self, NewItem};
use crate::llm::{self, BriefDigest};
use crate::settings::LlmConfig;
use crate::{arxiv, tasks, zhihu};

/// 强导流话术：出现即判定为营销内容
const MARKETING: &[&str] = &[
    "加微信",
    "加v",
    "扫码领",
    "免费领取",
    "代写",
    "私信我",
    "点击领取",
    "限时优惠",
];

/// 弱营销词：可能是正常新闻（如"OpenAI 推出广告业务""高校 AI 课程"），只做质量扣分
const SOFT_MARKETING: &[&str] = &["课程", "推广", "广告", "限时", "优惠"];

const DEDUP_DAYS: i64 = 30;

const CLICKBAIT: &[&str] = &["震惊", "必看", "速看", "惊了", "太可怕", "万万没想到"];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BriefItemView {
    pub id: i64,
    pub title: String,
    pub url: String,
    pub source: String,
    pub published_at: String,
    pub summary: String,
    pub relation: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BriefSectionView {
    pub topic: String,
    pub items: Vec<BriefItemView>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BriefView {
    pub id: i64,
    pub task_id: Option<i64>,
    pub task_name: String,
    pub status: String,
    pub created_at: String,
    pub key_points: Vec<String>,
    pub sections: Vec<BriefSectionView>,
    pub missing_sources: Vec<String>,
    pub degraded: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSummary {
    pub brief: BriefView,
    pub fetched: usize,
    pub included: usize,
    pub filtered: usize,
}

pub async fn run_task(
    db: &Mutex<Connection>,
    cfg: &LlmConfig,
    task_id: i64,
) -> Result<RunSummary, String> {
    let task = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        tasks::load_config(&conn, task_id)
            .map_err(|e| format!("读取任务失败: {e}"))?
            .ok_or_else(|| format!("任务 #{task_id} 不存在"))?
    };

    let zhihu_query = task
        .keywords
        .iter()
        .take(2)
        .cloned()
        .collect::<Vec<_>>()
        .join(" ");
    let arxiv_query = build_arxiv_query(&task.keywords);
    let since = chrono::Utc::now().timestamp() - task.window_days.max(1) * 86400;

    let mut fetched: Vec<NewItem> = Vec::new();
    let mut missing: Vec<String> = Vec::new();

    for source in &task.sources {
        if source == "arxiv" && arxiv_query.is_none() {
            crate::logging::warn("任务关键词不含英文，跳过 arXiv 检索");
            missing.push(source.clone());
            continue;
        }

        let result = match source.as_str() {
            "arxiv" => {
                arxiv::search(
                    arxiv_query.as_deref().unwrap_or_default(),
                    task.max_per_source.min(20),
                )
                .await
            }
            "zhihu_site" => zhihu::search_site(&zhihu_query, task.max_per_source).await,
            "zhihu_global" => {
                zhihu::search_global(&zhihu_query, task.max_per_source, Some(since)).await
            }
            other => Err(format!("未知信源 {other}")),
        };
        match result {
            Ok(mut list) => fetched.append(&mut list),
            Err(e) => {
                crate::logging::warn(&format!("信源 {source} 失败: {e}"));
                missing.push(source.clone());
            }
        }
    }

    let fetched_count = fetched.len();

    let (run_id, selected, filtered_count) = {
        let conn = db.lock().map_err(|e| e.to_string())?;

        conn.execute(
            "INSERT INTO runs (task_id, trigger, status) VALUES (?1, 'manual', 'running')",
            params![task_id],
        )
        .map_err(|e| format!("创建执行记录失败: {e}"))?;
        let run_id = conn.last_insert_rowid();

        // 入库并取得条目 id
        let mut with_ids: Vec<(NewItem, i64)> = Vec::new();
        for item in &fetched {
            if items::id_by_url_norm(&conn, &item.url_norm)
                .map_err(|e| e.to_string())?
                .is_none()
            {
                items::insert_many(&conn, std::slice::from_ref(item))
                    .map_err(|e| format!("入库失败: {e}"))?;
            }
            if let Some(id) =
                items::id_by_url_norm(&conn, &item.url_norm).map_err(|e| e.to_string())?
            {
                with_ids.push(((*item).clone(), id));
            }
        }

        // 过滤 + 打分
        let mut filtered_count = 0;
        let prefs = crate::preferences::active_weighted(&conn).unwrap_or_default();
        let mut scored: Vec<(NewItem, i64, f64, serde_json::Value)> = Vec::new();
        for (item, id) in with_ids {
            // 跨期去重：近 30 天已经进过简报的内容，本轮不再推送
            if items::pushed_within_days(&conn, &item.url_norm, &item.title_fp, DEDUP_DAYS)
                .map_err(|e| format!("检查历史推送失败: {e}"))?
            {
                filtered_count += 1;
                conn.execute(
                    "INSERT OR REPLACE INTO run_items (run_id, item_id, score, score_detail, state, filter_reason)
                     VALUES (?1, ?2, 0, '{}', 'filtered', ?3)",
                    params![run_id, id, "近30天已推送，自动去重"],
                )
                .ok();
                continue;
            }

            if let Some(reason) = filter_reason(&item, &task.blocks) {
                filtered_count += 1;
                conn.execute(
                    "INSERT OR REPLACE INTO run_items (run_id, item_id, score, score_detail, state, filter_reason)
                     VALUES (?1, ?2, 0, '{}', 'filtered', ?3)",
                    params![run_id, id, reason],
                )
                .ok();
                continue;
            }
            let (score, detail) = score_item(&item, &task.keywords, &prefs);
            scored.push((item, id, score, detail));
        }
        scored.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));

        let total_keep = 8.min(scored.len());
        let base_keep = if scored.len() > 3 {
            total_keep.saturating_sub(1)
        } else {
            total_keep
        };
        let mut keep_flags = vec![false; scored.len()];
        for flag in keep_flags.iter_mut().take(base_keep) {
            *flag = true;
        }

        // 探索位：优先选不含检索词但排序靠前的条目，避免信息茧房
        let mut explore_index = None;
        for index in base_keep..scored.len() {
            let title_hits = scored[index]
                .3
                .get("titleHits")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            if title_hits == 0 {
                explore_index = Some(index);
                break;
            }
        }
        if let Some(index) = explore_index {
            keep_flags[index] = true;
        } else if base_keep < scored.len() {
            keep_flags[base_keep] = true;
        }

        let mut selected = Vec::new();
        for (index, (item, id, score, mut detail)) in scored.into_iter().enumerate() {
            if keep_flags[index] {
                if Some(index) == explore_index {
                    detail["exploration"] = serde_json::json!(true);
                }
                conn.execute(
                    "INSERT OR REPLACE INTO run_items (run_id, item_id, score, score_detail, state)
                     VALUES (?1, ?2, ?3, ?4, 'included')",
                    params![run_id, id, score, detail.to_string()],
                )
                .ok();
                selected.push((item, id, detail));
            } else {
                filtered_count += 1;
                conn.execute(
                    "INSERT OR REPLACE INTO run_items (run_id, item_id, score, score_detail, state, filter_reason)
                     VALUES (?1, ?2, ?3, ?4, 'filtered', '超出本期条数')",
                    params![run_id, id, score, detail.to_string()],
                )
                .ok();
            }
        }

        (run_id, selected, filtered_count)
    };

    let payload = serde_json::json!(
        selected
            .iter()
            .map(|(item, id, _)| serde_json::json!({
                "id": id,
                "title": item.title,
                "snippet": item.snippet,
                "source": item.source,
                "publishedAt": item.published_at,
            }))
            .collect::<Vec<_>>()
    );

    let (digest, degraded) = match llm::generate_brief(cfg, &task.name, &payload).await {
        Ok(digest) => (digest, false),
        Err(e) => {
            crate::logging::warn(&format!("简报生成失败，降级为原始列表: {e}"));
            (fallback_digest(&task.name, &selected), true)
        }
    };

    let view = {
        let conn = db.lock().map_err(|e| e.to_string())?;

        let status = if degraded { "degraded" } else { "ready" };
        let digest_json =
            serde_json::to_string(&digest).map_err(|e| format!("序列化简报失败: {e}"))?;
        conn.execute(
            "INSERT INTO briefs (trigger, task_id, status, digest, missing_sources)
             VALUES ('manual', ?1, ?2, ?3, ?4)",
            params![
                task_id,
                status,
                digest_json,
                serde_json::to_string(&missing).unwrap_or_else(|_| "[]".to_string())
            ],
        )
        .map_err(|e| format!("保存简报失败: {e}"))?;
        let brief_id = conn.last_insert_rowid();

        let mut all_ids: Vec<i64> = Vec::new();
        for section in &digest.sections {
            for item in &section.items {
                all_ids.push(item.id);
                conn.execute(
                    "INSERT OR IGNORE INTO brief_items (brief_id, item_id, section, rank)
                     VALUES (?1, ?2, ?3, 0)",
                    params![brief_id, item.id, section.topic],
                )
                .ok();
            }
        }

        conn.execute(
            "UPDATE runs SET status = ?2, finished_at = datetime('now') WHERE id = ?1",
            params![run_id, if missing.is_empty() { "success" } else { "partial" }],
        )
        .ok();

        let rows = items::get_by_ids(&conn, &all_ids).map_err(|e| e.to_string())?;
        let by_id: HashMap<i64, items::ItemRow> =
            rows.into_iter().map(|row| (row.id, row)).collect();

        let sections = digest
            .sections
            .iter()
            .map(|section| BriefSectionView {
                topic: section.topic.clone(),
                items: section
                    .items
                    .iter()
                    .filter_map(|ref_item| {
                        let row = by_id.get(&ref_item.id)?;
                        Some(BriefItemView {
                            id: row.id,
                            title: row.title.clone(),
                            url: row.url.clone(),
                            source: row.source.clone(),
                            published_at: row.published_at.clone(),
                            summary: ref_item.summary.clone(),
                            relation: ref_item.relation.clone(),
                        })
                    })
                    .collect(),
            })
            .filter(|section| !section.items.is_empty())
            .collect::<Vec<_>>();

        BriefView {
            id: brief_id,
            task_id: Some(task_id),
            task_name: task.name.clone(),
            status: status.to_string(),
            created_at: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
            key_points: digest.key_points.clone(),
            sections,
            missing_sources: missing.clone(),
            degraded,
        }
    };

    let included = selected.len();
    Ok(RunSummary {
        brief: view,
        fetched: fetched_count,
        included,
        filtered: filtered_count,
    })
}

pub fn latest_brief(conn: &Connection) -> Result<Option<BriefView>, String> {
    let row: Option<(i64, Option<i64>, String, String, Option<String>)> = conn
        .query_row(
            "SELECT b.id, b.task_id, b.status, b.digest, b.missing_sources
               FROM briefs b ORDER BY b.id DESC LIMIT 1",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()
        .map_err(|e| e.to_string())?;

    let Some((id, task_id, status, digest_text, missing_text)) = row else {
        return Ok(None);
    };

    build_brief_view(conn, id, task_id, status, digest_text, missing_text).map(Some)
}

/// 按 ID 读取指定简报，用于通知点击后跳转到对应那一份
pub fn get_brief(conn: &Connection, id: i64) -> Result<Option<BriefView>, String> {
    let row: Option<(Option<i64>, String, String, Option<String>)> = conn
        .query_row(
            "SELECT task_id, status, digest, missing_sources FROM briefs WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    let Some((task_id, status, digest_text, missing_text)) = row else {
        return Ok(None);
    };

    build_brief_view(conn, id, task_id, status, digest_text, missing_text).map(Some)
}

fn build_brief_view(
    conn: &Connection,
    id: i64,
    task_id: Option<i64>,
    status: String,
    digest_text: String,
    missing_text: Option<String>,
) -> Result<BriefView, String> {

    let digest: BriefDigest = serde_json::from_str(&digest_text).unwrap_or(BriefDigest {
        key_points: Vec::new(),
        sections: Vec::new(),
    });
    let missing: Vec<String> = missing_text
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();

    let task_name = task_id
        .and_then(|tid| {
            conn.query_row(
                "SELECT name FROM tasks WHERE id = ?1",
                params![tid],
                |row| row.get::<_, String>(0),
            )
            .ok()
        })
        .unwrap_or_else(|| "情报简报".to_string());

    let mut all_ids = Vec::new();
    for section in &digest.sections {
        for item in &section.items {
            all_ids.push(item.id);
        }
    }
    let rows = items::get_by_ids(conn, &all_ids).map_err(|e| e.to_string())?;
    let by_id: HashMap<i64, items::ItemRow> = rows.into_iter().map(|r| (r.id, r)).collect();

    let sections = digest
        .sections
        .iter()
        .map(|section| BriefSectionView {
            topic: section.topic.clone(),
            items: section
                .items
                .iter()
                .filter_map(|ref_item| {
                    let row = by_id.get(&ref_item.id)?;
                    Some(BriefItemView {
                        id: row.id,
                        title: row.title.clone(),
                        url: row.url.clone(),
                        source: row.source.clone(),
                        published_at: row.published_at.clone(),
                        summary: ref_item.summary.clone(),
                        relation: ref_item.relation.clone(),
                    })
                })
                .collect(),
        })
        .filter(|s| !s.items.is_empty())
        .collect::<Vec<_>>();

    let created_at = conn
        .query_row(
            "SELECT created_at FROM briefs WHERE id = ?1",
            params![id],
            |row| row.get::<_, String>(0),
        )
        .unwrap_or_default();

    Ok(BriefView {
        id,
        task_id,
        task_name,
        status: status.clone(),
        created_at,
        key_points: digest.key_points,
        sections,
        missing_sources: missing,
        degraded: status == "degraded",
    })
}

fn filter_reason(item: &NewItem, blocks: &[String]) -> Option<String> {
    if item.title.chars().count() < 6 {
        return Some("标题过短".to_string());
    }
    if item.url.trim().is_empty() {
        return Some("缺少原文链接".to_string());
    }

    let text = format!("{} {}", item.title, item.snippet).to_lowercase();
    for block in blocks {
        let block = block.trim().to_lowercase();
        if !block.is_empty() && text.contains(&block) {
            return Some(format!("命中屏蔽词：{block}"));
        }
    }
    for word in MARKETING {
        if text.contains(word) {
            return Some("含营销或导流话术".to_string());
        }
    }
    for word in CLICKBAIT {
        if item.title.contains(word) {
            return Some("标题党特征".to_string());
        }
    }
    if item.source == "zhihu_global" && item.author.is_empty() && item.published_at.is_empty() {
        return Some("缺少作者与时间，无法核验".to_string());
    }
    if is_homepage(&item.url) {
        return Some("疑似站点首页，非具体内容".to_string());
    }
    if item.snippet.chars().count() < 10 {
        return Some("缺少正文摘要".to_string());
    }
    None
}

fn is_homepage(url: &str) -> bool {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let path = rest.splitn(2, '/').nth(1).unwrap_or("");
    let path = path.split(['?', '#']).next().unwrap_or("");
    path.trim_matches('/').is_empty()
}

/// arXiv 只接受英文检索词：挑出含 ASCII 字母的关键词，最多 5 个，用 OR 连接。
fn build_arxiv_query(keywords: &[String]) -> Option<String> {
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

fn score_item(
    item: &NewItem,
    keywords: &[String],
    prefs: &[crate::preferences::ActivePreference],
) -> (f64, serde_json::Value) {
    let authority = match item.source.as_str() {
        "arxiv" => 1.0,
        "zhihu_site" => 0.85,
        _ => 0.7,
    };

    let freshness = match chrono::DateTime::parse_from_rfc3339(&item.published_at) {
        Ok(dt) => {
            let days = (chrono::Utc::now() - dt.with_timezone(&chrono::Utc))
                .num_days()
                .max(0) as f64;
            (-days / 7.0).exp()
        }
        Err(_) => 0.3,
    };

    let title_lower = item.title.to_lowercase();
    let text_lower = format!("{} {}", item.title, item.snippet).to_lowercase();
    let title_hits = keywords
        .iter()
        .filter(|k| !k.is_empty() && title_lower.contains(&k.to_lowercase()))
        .count();
    let all_hits = keywords
        .iter()
        .filter(|k| !k.is_empty() && text_lower.contains(&k.to_lowercase()))
        .count();

    let relevance = (all_hits as f64 / 3.0).min(1.0);
    let title_bonus = (title_hits as f64 / 2.0).min(1.0) * 0.3;
    let quality = if item.snippet.chars().count() < 40 {
        -0.1
    } else {
        0.0
    };

    // 弱营销词不硬杀，只扣分，避免误杀"OpenAI 广告业务""高校 AI 课程"这类新闻
    let soft_penalty = if SOFT_MARKETING.iter().any(|word| text_lower.contains(word)) {
        -0.15
    } else {
        0.0
    };

    let mut preference = 0.0;
    for pref in prefs {
        match pref.kind.as_str() {
            "keyword" => {
                if !pref.target.is_empty() && text_lower.contains(&pref.target.to_lowercase()) {
                    preference += pref.weight;
                }
            }
            "source" => {
                if item.source == pref.target {
                    preference += pref.weight;
                }
            }
            _ => {}
        }
    }

    let score = authority * 0.25
        + freshness * 0.25
        + relevance * 0.3
        + title_bonus
        + quality
        + soft_penalty
        + preference;

    (
        score,
        serde_json::json!({
            "authority": authority,
            "freshness": freshness,
            "relevance": relevance,
            "titleBonus": title_bonus,
            "titleHits": title_hits,
            "quality": quality,
            "softPenalty": soft_penalty,
            "preference": preference,
        }),
    )
}

fn fallback_digest(task_name: &str, selected: &[(NewItem, i64, serde_json::Value)]) -> BriefDigest {
    let items = selected
        .iter()
        .map(|(item, id, _)| llm::BriefItemRef {
            id: *id,
            summary: {
                let chars: Vec<char> = item.title.chars().collect();
                chars.iter().take(60).collect()
            },
            relation: String::new(),
        })
        .collect::<Vec<_>>();

    BriefDigest {
        key_points: vec!["本期按规则筛选，模型摘要不可用，以下为原始条目".to_string()],
        sections: vec![llm::BriefSection {
            topic: task_name.to_string(),
            items,
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(title: &str, snippet: &str) -> NewItem {
        NewItem {
            source: "zhihu_site".to_string(),
            external_id: "test".to_string(),
            title: title.to_string(),
            url: "https://www.zhihu.com/question/1".to_string(),
            url_norm: "https://www.zhihu.com/question/1".to_string(),
            title_fp: crate::arxiv::fingerprint(title),
            author: "tester".to_string(),
            published_at: "2026-11-22T08:00:00Z".to_string(),
            snippet: snippet.to_string(),
        }
    }

    #[test]
    fn marketing_words_do_not_hard_filter_normal_news() {
        let news = sample(
            "OpenAI 推出广告业务，高校 AI 课程受关注",
            "广告与课程业务成为新的增长点，行业讨论持续升温，开发者关注后续开放节奏。",
        );
        assert!(
            filter_reason(&news, &[]).is_none(),
            "广告/课程属于正常新闻用词，不应被硬过滤"
        );

        let promo = sample(
            "限时优惠：扫码领资料",
            "加微信 免费领取 课程资料，名额有限，私信我。",
        );
        assert!(filter_reason(&promo, &[]).is_some(), "强导流话术应被过滤");
    }

    #[test]
    fn soft_marketing_lowers_score_by_015() {
        let plain = sample(
            "OpenAI 推出新业务模式",
            "多家公司公布新进展，行业讨论持续升温，开发者更关注成本与可用性变化，以及后续的开放节奏。",
        );
        let promo = sample(
            "OpenAI 推出广告业务",
            "多家公司公布新进展，行业讨论持续升温，开发者更关注广告推广与成本变化，以及后续的开放节奏。",
        );

        let (plain_score, _) = score_item(&plain, &[], &[]);
        let (promo_score, _) = score_item(&promo, &[], &[]);
        assert!(
            (plain_score - promo_score - 0.15).abs() < 1e-9,
            "弱营销词应只扣 0.15 分，实际差值 {}",
            plain_score - promo_score
        );
    }

    #[test]
    fn arxiv_query_uses_english_keywords_only() {
        let keywords = vec![
            "人工智能".to_string(),
            "large language model".to_string(),
            "大模型".to_string(),
            "LLM".to_string(),
        ];
        assert_eq!(
            build_arxiv_query(&keywords).unwrap(),
            "all:\"large language model\" OR all:\"LLM\""
        );

        let chinese_only = vec!["人工智能".to_string(), "大模型".to_string()];
        assert!(build_arxiv_query(&chinese_only).is_none());
    }

    #[test]
    fn arxiv_query_takes_at_most_five_terms() {
        let keywords: Vec<String> = (1..=7).map(|index| format!("term{index}")).collect();
        let query = build_arxiv_query(&keywords).unwrap();
        assert_eq!(query.matches("all:").count(), 5);
    }
}
