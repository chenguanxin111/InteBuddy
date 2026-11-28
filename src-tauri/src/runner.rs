// 单次任务执行：抓取 → 去重 → 过滤 → 排序 → 生成简报

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::agent::planner::SubQuery;
use crate::items::{self, NewItem};
use crate::llm::{self, BriefDigest};
use crate::providers::{self, ProviderConfig, SearchRequest, rss};
use crate::settings::LlmConfig;
use crate::tasks;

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

/// 典型二手综述/社区讨论标题特征：不硬杀，仅轻量降分，避免挤压一手快讯进入审校前 20 名
const SECONDARY_TITLE_PATTERNS: &[&str] = &[
    "如何评价",
    "一文看懂",
    "一文读懂",
    "盘点",
    "合集",
    "汇总",
    "怎么看",
    "全解析",
    "整理",
];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelatedLink {
    pub title: String,
    pub url: String,
    pub source: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BriefItemView {
    pub id: i64,
    pub title: String,
    pub url: String,
    pub source: String,
    pub author: String,
    pub published_at: String,
    pub summary: String,
    pub relation: String,
    pub score_detail: serde_json::Value,
    pub related_links: Vec<RelatedLink>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BriefSummary {
    pub id: i64,
    pub task_id: Option<i64>,
    pub task_name: String,
    pub status: String,
    pub created_at: String,
    pub item_count: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FilteredItemView {
    pub id: i64,
    pub title: String,
    pub url: String,
    pub source: String,
    pub published_at: String,
    pub reason: String,
    pub score_detail: serde_json::Value,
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
    /// 本期对应的 Agent 执行轨迹（历史老数据无轨迹时为空数组）
    #[serde(default)]
    pub run_trace: Vec<crate::agent::RunProgress>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSummary {
    pub brief: BriefView,
    pub fetched: usize,
    pub included: usize,
    pub filtered: usize,
}

/// Round 2 补搜触发判定（纯函数，便于单测）：
/// - 首轮审校降级或无可用有额信源时不触发；
/// - 满足以下任一条件则触发补搜：
///   1) 入选不足 6 条；
///   2) 缺失 >= 2 个关注维度（即使已凑满 10 条，也应补搜空白维度做优胜劣汰）；
///   3) 缺失 1 个关注维度且未满 10 条（或入选里社区源超过 2 席，可被一手维度替换）；
///   4) 需要对社区二手线索向上溯源一手新闻。
fn should_trigger_round2(
    rerank_degraded: bool,
    no_available_source: bool,
    selected_len: usize,
    missing_angles_len: usize,
    community_count: usize,
    needs_primary_trace: bool,
) -> bool {
    if rerank_degraded || no_available_source {
        return false;
    }
    let has_angle_gap = missing_angles_len >= 2
        || (missing_angles_len > 0 && (selected_len < 10 || community_count > 2));
    selected_len < 6 || has_angle_gap || needs_primary_trace
}

/// 汇总本轮子查询在各信源上的分配路数，例如 "brightdata(2) / tavily(2) / rss(1)"
fn format_query_source_counts(queries: &[SubQuery]) -> String {
    let mut order: Vec<String> = Vec::new();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for q in queries {
        if !counts.contains_key(&q.provider_id) {
            order.push(q.provider_id.clone());
        }
        *counts.entry(q.provider_id.clone()).or_insert(0) += 1;
    }
    order
        .into_iter()
        .map(|id| format!("{}({})", id, counts[&id]))
        .collect::<Vec<_>>()
        .join(" / ")
}

/// 截断用于轨迹面板展示的文本，避免单行过长撑破时间线
fn clip_trace_text(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    let mut iter = trimmed.chars();
    let head: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// 汇总候选集合中各信源占比，用于轨迹面板明细
fn format_candidate_source_counts(candidates: &[crate::agent::Candidate]) -> String {
    let mut order: Vec<String> = Vec::new();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for c in candidates {
        if !counts.contains_key(&c.item.source) {
            order.push(c.item.source.clone());
        }
        *counts.entry(c.item.source.clone()).or_insert(0) += 1;
    }
    order
        .into_iter()
        .map(|src| format!("{src} {}", counts[&src]))
        .collect::<Vec<_>>()
        .join(" / ")
}

/// 任务已启用 arXiv 时，给通用搜索引擎（Tavily / Exa）排除学术论文库，确保各司其职
const ACADEMIC_EXCLUDE_DOMAINS: &[&str] = &[
    "arxiv.org",
    "researchgate.net",
    "mdpi.com",
    "semanticscholar.org",
];

/// 并发执行一组子查询（带三级配额二次核对与用量落库，每路完成实时推送轨迹）；
/// 返回 (抓回条目, 每个源的 (成功, 失败) 计数, 本批结构化轨迹项)
#[allow(clippy::too_many_arguments)]
async fn fetch_queries(
    db: &Mutex<Connection>,
    today: &str,
    task_used: &mut HashMap<String, u32>,
    queries: &[SubQuery],
    provider_configs: &HashMap<String, ProviderConfig>,
    rss_feeds: &[rss::RssFeed],
    since: i64,
    limit: u32,
    exclude_academic_for_web: bool,
    tracer: &mut crate::agent::RunTracer<'_>,
    step_key: &str,
    stage_label: &str,
    cancel: &Arc<AtomicBool>,
) -> (
    Vec<NewItem>,
    HashMap<String, (usize, usize)>,
    Vec<crate::agent::RunTraceItem>,
) {
    use crate::agent::{RunTraceItem, status};

    let mut fetched: Vec<NewItem> = Vec::new();
    let mut source_results: HashMap<String, (usize, usize)> = HashMap::new();
    if is_cancelled(cancel) {
        return (fetched, source_results, Vec::new());
    }
    let mut join_set = tokio::task::JoinSet::new();
    // JoinSet 要求 'static，克隆出 owned 的订阅源列表供各任务共享
    let feeds_owned: Vec<rss::RssFeed> = rss_feeds.to_vec();

    // 发射前集中核对剩余配额（日/月/单任务三者最小值），并做并发占座，防止两轮或同批并发超额
    let mut trace_items: Vec<RunTraceItem> = Vec::with_capacity(queries.len());
    let mut allowed_queries: Vec<(usize, SubQuery)> = Vec::new();
    {
        let conn = db.lock().ok();
        for (idx, sub) in queries.iter().enumerate() {
            let source = &sub.provider_id;
            if !provider_configs.contains_key(source) {
                trace_items.push(RunTraceItem::new(
                    Some(source),
                    clip_trace_text(&sub.query, 68),
                    Some("信源未配置，跳过"),
                    Some("warn"),
                ));
                continue;
            }
            if let Some(ref conn) = conn {
                let used = task_used.get(source).copied().unwrap_or(0);
                if providers::quota::remaining_for_task(conn, source, today, used) == Some(0) {
                    crate::logging::info(&format!(
                        "信源 {source} 已达到单任务或日/月配额上限，跳过子查询「{}」",
                        sub.query
                    ));
                    trace_items.push(RunTraceItem::new(
                        Some(source),
                        clip_trace_text(&sub.query, 68),
                        Some("配额已满，跳过"),
                        Some("warn"),
                    ));
                    continue;
                }
            }
            *task_used.entry(source.clone()).or_insert(0) += 1;
            trace_items.push(RunTraceItem::new(
                Some(source),
                clip_trace_text(&sub.query, 68),
                Some("检索中…"),
                Some("muted"),
            ));
            allowed_queries.push((idx, sub.clone()));
        }
    }

    let total_allowed = allowed_queries.len();
    if total_allowed > 0 {
        tracer.emit_rich(
            step_key,
            status::RUNNING,
            &format!("{stage_label}：并发启动 {total_allowed} 路子查询"),
            None,
            trace_items.clone(),
        );
    }

    for (idx, sub) in &allowed_queries {
        let idx = *idx;
        let source = sub.provider_id.clone();
        let Some(pcfg) = provider_configs.get(&source).cloned() else {
            continue;
        };
        let domains = if sub.domains.is_empty() {
            pcfg.domains.clone()
        } else {
            sub.domains.clone()
        };
        let exclude_domains =
            if exclude_academic_for_web && matches!(source.as_str(), "tavily" | "exa") {
                ACADEMIC_EXCLUDE_DOMAINS
                    .iter()
                    .map(|d| (*d).to_string())
                    .collect()
            } else {
                Vec::new()
            };
        let request = SearchRequest {
            query: sub.query.clone(),
            limit,
            since_secs: Some(since),
            domains,
            exclude_domains,
            search_db: if pcfg.search_db.is_empty() {
                None
            } else {
                Some(pcfg.search_db.clone())
            },
            search_mode: None,
        };
        let feeds = feeds_owned.clone();
        join_set.spawn(async move {
            let started = std::time::Instant::now();
            let result = providers::search(&source, &request, &pcfg, &feeds).await;
            (idx, source, started.elapsed().as_secs_f64(), result)
        });
    }

    let mut completed = 0usize;
    loop {
        let next = tokio::select! {
            biased;
            _ = wait_cancelled(cancel) => {
                join_set.abort_all();
                break;
            }
            res = join_set.join_next() => res,
        };
        let Some(joined) = next else {
            break;
        };
        completed += 1;
        match joined {
            Ok((idx, source, secs, Ok(mut list))) => {
                // brightdata 仅 HTTP 2xx 成功返回记 1 次用量；tavily/exa 同样在有效响应时记 1 次
                if providers::quota::is_metered(&source) {
                    if let Ok(conn) = db.lock() {
                        let _ = providers::quota::record_usage(&conn, &source, today, 1);
                    }
                }
                let hit_count = list.len();
                source_results.entry(source.clone()).or_insert((0, 0)).0 += 1;
                fetched.append(&mut list);
                if let Some(item) = trace_items.get_mut(idx) {
                    item.sub = Some(format!("+{hit_count} 条 · {secs:.1}s"));
                    item.tone = Some(if hit_count > 0 { "ok" } else { "muted" }.to_string());
                }
            }
            Ok((idx, source, secs, Err(e))) => {
                // 失败请求不扣减配额，回收本次占座计数
                if let Some(used) = task_used.get_mut(&source) {
                    *used = used.saturating_sub(1);
                }
                crate::logging::warn(&format!("信源 {source} 失败: {e}"));
                source_results.entry(source.clone()).or_insert((0, 0)).1 += 1;
                if let Some(item) = trace_items.get_mut(idx) {
                    item.sub = Some(format!("失败 · {secs:.1}s · {}", clip_trace_text(&e, 44)));
                    item.tone = Some("warn".to_string());
                }
            }
            Err(e) => crate::logging::warn(&format!("检索任务异常: {e}")),
        }
        tracer.emit_rich(
            step_key,
            status::RUNNING,
            &format!(
                "{stage_label}：已完成 {completed}/{total_allowed} 路，累计抓回 {} 条",
                fetched.len()
            ),
            None,
            trace_items.clone(),
        );
    }
    (fetched, source_results, trace_items)
}

/// 从 Planner 子查询中提取用于规则打分的扩展匹配词：
/// 按非字母数字/中文的分隔切词、丢弃单字符噪音与 arXiv 字段前缀，并保序去重。
fn plan_search_terms(queries: &[SubQuery]) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    for query in queries {
        let cleaned = query
            .query
            .replace("all:", " ")
            .replace("ti:", " ")
            .replace("abs:", " ")
            .replace("au:", " ")
            .replace("cat:", " ");
        for token in cleaned.split(|c: char| !c.is_alphanumeric() && c != '-' && c != '+') {
            let token = token.trim_matches(|c: char| c == '-' || c == '+').trim();
            if token.chars().count() < 2 {
                continue;
            }
            if matches!(token.to_ascii_lowercase().as_str(), "or" | "and") {
                continue;
            }
            if !terms.iter().any(|existing| existing == token) {
                terms.push(token.to_string());
            }
        }
    }
    terms
}

/// 合并 topic / angles / 规划词作为扩展匹配词，排除已在原始 keywords 中出现的词，
/// 保证原始关键词权重略高于扩展词且不被重复计分。
fn extended_match_terms(task: &tasks::TaskConfig, plan_terms: &[String]) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    for term in task
        .topics
        .iter()
        .chain(task.angles.iter())
        .chain(plan_terms.iter())
    {
        let term = term.trim();
        if term.chars().count() < 2 {
            continue;
        }
        if task.keywords.iter().any(|keyword| keyword.trim() == term) {
            continue;
        }
        if !terms.iter().any(|existing| existing == term) {
            terms.push(term.to_string());
        }
    }
    terms
}

/// 条目入库 + 跨期去重 + 硬过滤 + 规则初打分；seen_ids 跨轮累计避免重复条目回流
fn ingest_and_score(
    conn: &Connection,
    run_id: i64,
    task: &tasks::TaskConfig,
    prefs: &[crate::preferences::ActivePreference],
    fetched: &[NewItem],
    plan_terms: &[String],
    seen_ids: &mut HashSet<i64>,
) -> Result<(Vec<crate::agent::Candidate>, usize), String> {
    let mut with_ids: Vec<(NewItem, i64)> = Vec::new();
    for item in fetched {
        if items::id_by_url_norm(conn, &item.url_norm)
            .map_err(|e| e.to_string())?
            .is_none()
        {
            items::insert_many(conn, std::slice::from_ref(item))
                .map_err(|e| format!("入库失败: {e}"))?;
        }
        if let Some(id) = items::id_by_url_norm(conn, &item.url_norm).map_err(|e| e.to_string())? {
            if seen_ids.insert(id) {
                with_ids.push(((*item).clone(), id));
            }
        }
    }

    let mut filtered_count = 0usize;
    let mut scored: Vec<crate::agent::Candidate> = Vec::new();
    let task_id = conn
        .query_row(
            "SELECT task_id FROM runs WHERE id = ?1",
            params![run_id],
            |row| row.get::<_, Option<i64>>(0),
        )
        .map_err(|e| format!("读取执行记录所属任务失败: {e}"))?;
    let extended = extended_match_terms(task, plan_terms);
    for (item, id) in with_ids {
        let already_pushed = match task_id {
            Some(task_id) => items::pushed_within_days_for_task(
                conn,
                task_id,
                &item.url_norm,
                &item.title_fp,
                DEDUP_DAYS,
            ),
            None => items::pushed_within_days(conn, &item.url_norm, &item.title_fp, DEDUP_DAYS),
        }
        .map_err(|e| format!("检查历史推送失败: {e}"))?;
        if already_pushed {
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
        let (score, detail) = score_item(&item, &task.keywords, &extended, prefs);
        scored.push(crate::agent::Candidate {
            item,
            id,
            score,
            detail,
            enriched_text: None,
        });
    }
    scored.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok((scored, filtered_count))
}

/// 撰稿前精准精读：优先并发抓取 deep_read_ids 指定条目正文（每篇 2500 字上限），
/// 不足 5 篇时再用「摘要偏短/截断」规则从其余非 arXiv 的 selected 条目补足。
async fn deep_read_selected(
    selected: &mut [crate::agent::Candidate],
    deep_read_ids: &[i64],
    tracer: &mut crate::agent::RunTracer<'_>,
    cancel: &Arc<AtomicBool>,
) {
    use crate::agent::{RunTraceItem, status, step};

    if is_cancelled(cancel) {
        return;
    }

    let mut indices: Vec<usize> = Vec::new();
    for id in deep_read_ids {
        if indices.len() >= 5 {
            break;
        }
        if let Some(index) = selected.iter().position(|candidate| candidate.id == *id) {
            if !indices.contains(&index) {
                indices.push(index);
            }
        }
    }
    if indices.len() < 5 {
        // 传入 5 而非剩余名额：与 deep_read_ids 重叠时也能继续收集到满 5 篇
        for index in crate::agent::planner::pick_enrichment_candidates(selected, 5) {
            if indices.len() >= 5 {
                break;
            }
            if !indices.contains(&index) {
                indices.push(index);
            }
        }
    }
    if indices.is_empty() {
        return;
    }

    let target = indices.len();
    let mut trace_items: Vec<RunTraceItem> = indices
        .iter()
        .map(|&index| {
            let item = &selected[index].item;
            RunTraceItem::new(
                Some(item.source.as_str()),
                clip_trace_text(&item.title, 54),
                Some("抓取原文中…"),
                Some("muted"),
            )
        })
        .collect();
    tracer.emit_rich(
        step::FETCH,
        status::RUNNING,
        &format!("正在并发精读 {target} 篇重点原文补充关键细节"),
        None,
        trace_items.clone(),
    );

    let mut fetch_set = tokio::task::JoinSet::new();
    for (pos, index) in indices.into_iter().enumerate() {
        let url = selected[index].item.url.clone();
        fetch_set.spawn(async move {
            let started = std::time::Instant::now();
            let resolved = crate::providers::google_news::resolve_google_news_url(&url).await;
            if resolved != url {
                crate::logging::info(&format!("Google 新闻跳转链接已解析: {resolved}"));
            }
            let result = if resolved
                .to_ascii_lowercase()
                .contains("://news.google.com/")
            {
                Err("Google 新闻原站链接解析失败".to_string())
            } else {
                crate::tools::web_fetch::fetch_webpage(&resolved, 2500).await
            };
            (pos, index, started.elapsed().as_secs_f64(), result)
        });
    }
    let mut enriched = 0usize;
    let mut failed = 0usize;
    let mut completed = 0usize;
    let mut aborted = false;
    loop {
        let next = tokio::select! {
            biased;
            _ = wait_cancelled(cancel) => {
                fetch_set.abort_all();
                aborted = true;
                break;
            }
            res = fetch_set.join_next() => res,
        };
        let Some(joined) = next else {
            break;
        };
        completed += 1;
        match joined {
            Ok((pos, index, secs, Ok(page))) if !page.text.trim().is_empty() => {
                let char_count = page.text.chars().count();
                selected[index].detail["webFetched"] = serde_json::json!(true);
                selected[index].enriched_text = Some(page.text);
                enriched += 1;
                if let Some(entry) = trace_items.get_mut(pos) {
                    entry.sub = Some(format!("已提炼 {char_count} 字 · {secs:.1}s"));
                    entry.tone = Some("ok".to_string());
                }
            }
            Ok((pos, _index, secs, Ok(_page))) => {
                crate::logging::warn("精读抓取返回空正文，保留原摘要");
                failed += 1;
                if let Some(entry) = trace_items.get_mut(pos) {
                    entry.sub = Some(format!("正文为空，回退原摘要 · {secs:.1}s"));
                    entry.tone = Some("warn".to_string());
                }
            }
            Ok((pos, _index, secs, Err(e))) => {
                crate::logging::warn(&format!("精读抓取失败: {e}，保留原摘要"));
                failed += 1;
                if let Some(entry) = trace_items.get_mut(pos) {
                    entry.sub = Some(format!(
                        "回退原摘要 · {secs:.1}s · {}",
                        clip_trace_text(&e, 36)
                    ));
                    entry.tone = Some("warn".to_string());
                }
            }
            Err(e) => {
                crate::logging::warn(&format!("精读抓取任务异常: {e}"));
                failed += 1;
            }
        }
        if completed < target {
            tracer.emit_rich(
                step::FETCH,
                status::RUNNING,
                &format!("正在精读原文：已完成 {completed}/{target} 篇（成功 {enriched} 篇）"),
                None,
                trace_items.clone(),
            );
        }
    }
    if aborted {
        return;
    }
    if enriched == 0 {
        tracer.emit_rich(
            step::FETCH,
            status::WARN,
            &format!("精读 {target} 篇原文全部失败，已回退原摘要"),
            None,
            trace_items,
        );
    } else if failed > 0 {
        tracer.emit_rich(
            step::FETCH,
            status::DONE,
            &format!("精读成功 {enriched} 篇，{failed} 篇失败已回退原摘要"),
            None,
            trace_items,
        );
    } else {
        tracer.emit_rich(
            step::FETCH,
            status::DONE,
            &format!("已精读 {enriched} 篇原文补充关键细节"),
            None,
            trace_items,
        );
    }
}

/// 把重排结果写入 run_items：入选带合并字段，淘汰带中文原因，其余标"超出本期条数"；返回过滤计数增量
fn write_rerank_run_items(
    conn: &Connection,
    run_id: i64,
    all_scored: &[crate::agent::Candidate],
    outcome: &crate::agent::rerank::RerankOutcome,
) -> usize {
    let selected_ids: HashSet<i64> = outcome.selected.iter().map(|c| c.id).collect();
    let filtered_map: HashMap<i64, String> = outcome.filtered.iter().cloned().collect();

    for c in &outcome.selected {
        conn.execute(
            "INSERT OR REPLACE INTO run_items (run_id, item_id, score, score_detail, state)
             VALUES (?1, ?2, ?3, ?4, 'included')",
            params![run_id, c.id, c.score, c.detail.to_string()],
        )
        .ok();
    }
    for (id, reason) in &outcome.filtered {
        // 保留原有规则分，方便已过滤列表按分数从高到低展示
        let (score, detail) = all_scored
            .iter()
            .find(|c| c.id == *id)
            .map(|c| (c.score, c.detail.to_string()))
            .unwrap_or((0.0, "{}".to_string()));
        conn.execute(
            "INSERT OR REPLACE INTO run_items (run_id, item_id, score, score_detail, state, filter_reason)
             VALUES (?1, ?2, ?3, ?4, 'filtered', ?5)",
            params![run_id, id, score, detail, reason],
        )
        .ok();
    }
    let mut extra_filtered = 0usize;
    for c in all_scored {
        if selected_ids.contains(&c.id) || filtered_map.contains_key(&c.id) {
            continue;
        }
        extra_filtered += 1;
        conn.execute(
            "INSERT OR REPLACE INTO run_items (run_id, item_id, score, score_detail, state, filter_reason)
             VALUES (?1, ?2, ?3, ?4, 'filtered', '超出本期条数')",
            params![run_id, c.id, c.score, c.detail.to_string()],
        )
        .ok();
    }
    extra_filtered + outcome.filtered.len()
}

/// 按 score_detail.mergedIds 查出同事件其他信源报道
fn related_links_for(
    conn: &Connection,
    detail: &serde_json::Value,
) -> Result<Vec<RelatedLink>, String> {
    let ids: Vec<i64> = detail
        .get("mergedIds")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| v.as_i64()).collect())
        .unwrap_or_default();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = items::get_by_ids(conn, &ids).map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .map(|row| RelatedLink {
            title: row.title,
            url: row.url,
            source: row.source,
        })
        .collect())
}

/// 把生效偏好压成带极性的摘要：【多推/偏好】目标词；【少推/避开】目标词。
/// 极性绝对不能丢，否则“少推”主题会被规划器误当成搜索主线。
fn format_prefs_summary(prefs: &[crate::preferences::ActivePreference]) -> String {
    prefs
        .iter()
        .filter(|p| !p.target.trim().is_empty())
        .map(|p| {
            if p.weight > 0.0 {
                format!("【多推/偏好|权重{:+.2}】{}", p.weight, p.target.trim())
            } else if p.weight < 0.0 {
                format!("【少推/避开|权重{:+.2}】{}", p.weight, p.target.trim())
            } else {
                p.target.trim().to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("；")
}

/// 首轮淘汰原因简要统计，供反思模型避开同类噪音。
fn summarize_rejections(filtered: &[(i64, String)]) -> String {
    if filtered.is_empty() {
        return "（无）".to_string();
    }
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for (_, reason) in filtered {
        *counts.entry(reason.as_str()).or_insert(0) += 1;
    }
    let mut items: Vec<(&str, usize)> = counts.into_iter().collect();
    items.sort_by(|a, b| b.1.cmp(&a.1));
    items
        .iter()
        .take(5)
        .map(|(reason, count)| format!("{reason}（{count} 条）"))
        .collect::<Vec<_>>()
        .join("；")
}

/// 读取当前任务最近 2 期简报中最多 12 条已推送标题，供规划器避免重复检索旧事件。
fn recent_brief_titles_for_task(conn: &Connection, task_id: i64) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT i.title
           FROM brief_items bi
           JOIN items i ON i.id = bi.item_id
          WHERE bi.brief_id IN (
                SELECT id FROM briefs WHERE task_id = ?1 ORDER BY id DESC LIMIT 2
          )
          ORDER BY bi.brief_id DESC, bi.rank ASC
          LIMIT 12",
    )?;
    let rows = stmt.query_map(params![task_id], |row| row.get::<_, String>(0))?;
    let titles = rows.collect::<rusqlite::Result<Vec<String>>>()?;
    // 标题去重，避免同一事件在主候选与合并项里重复出现
    let mut seen: HashSet<String> = HashSet::new();
    Ok(titles
        .into_iter()
        .filter(|title| seen.insert(title.clone()))
        .collect())
}

/// 进程级按 task_id 互斥映射（附带中止信号），防止同一任务并发执行并支持手动中止
static RUNNING_TASKS: OnceLock<Mutex<HashMap<i64, Arc<AtomicBool>>>> = OnceLock::new();
/// 正在执行中的任务最新实时轨迹快照（用于前端窗口打开/重载时恢复正在跑的定时/托盘任务进度）
static LIVE_TRACES: OnceLock<Mutex<HashMap<i64, Vec<crate::agent::RunProgress>>>> = OnceLock::new();

pub(crate) const TASK_ALREADY_RUNNING_MSG: &str = "该任务正在执行中，请等待本轮完成后再试";
pub const TASK_CANCELLED_MSG: &str = "任务已手动中止";

fn running_tasks() -> &'static Mutex<HashMap<i64, Arc<AtomicBool>>> {
    RUNNING_TASKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn live_traces() -> &'static Mutex<HashMap<i64, Vec<crate::agent::RunProgress>>> {
    LIVE_TRACES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 更新正在执行任务的内存轨迹快照
pub fn update_live_trace(task_id: i64, entries: &[crate::agent::RunProgress]) {
    if let Ok(mut map) = live_traces().lock() {
        map.insert(task_id, entries.to_vec());
    }
}

/// 获取当前所有正在运行任务的实时轨迹快照
pub fn active_run_traces() -> HashMap<i64, Vec<crate::agent::RunProgress>> {
    let running_ids: HashSet<i64> = running_tasks()
        .lock()
        .map(|map| map.keys().copied().collect())
        .unwrap_or_default();
    if running_ids.is_empty() {
        return HashMap::new();
    }
    let traces = live_traces()
        .lock()
        .map(|map| map.clone())
        .unwrap_or_default();
    running_ids
        .into_iter()
        .map(|id| {
            let steps = traces.get(&id).cloned().unwrap_or_default();
            (id, steps)
        })
        .collect()
}

/// 任务执行互斥守卫：任何正常返回、提前报错或异常退出路径均通过 Drop 释放锁
pub struct RunningTaskGuard {
    task_id: i64,
    cancel: Arc<AtomicBool>,
}

impl RunningTaskGuard {
    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel)
    }
}

impl Drop for RunningTaskGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = running_tasks().lock() {
            map.remove(&self.task_id);
        }
        if let Ok(mut traces) = live_traces().lock() {
            traces.remove(&self.task_id);
        }
    }
}

/// 查询指定任务当前是否正在执行
pub fn is_task_running(task_id: i64) -> bool {
    running_tasks()
        .lock()
        .map(|map| map.contains_key(&task_id))
        .unwrap_or(false)
}

/// 向正在运行的指定任务发送中止信号；返回是否命中运行中任务
pub fn cancel_task(task_id: i64) -> bool {
    running_tasks()
        .lock()
        .ok()
        .and_then(|map| map.get(&task_id).cloned())
        .map(|flag| {
            flag.store(true, Ordering::SeqCst);
            true
        })
        .unwrap_or(false)
}

/// 尝试获取指定任务的进程级互斥锁；若该任务已在运行则返回 None
pub fn try_acquire_task(task_id: i64) -> Option<RunningTaskGuard> {
    let mut map = running_tasks().lock().ok()?;
    if map.contains_key(&task_id) {
        return None;
    }
    let cancel = Arc::new(AtomicBool::new(false));
    map.insert(task_id, Arc::clone(&cancel));
    Some(RunningTaskGuard { task_id, cancel })
}

fn is_cancelled(flag: &Arc<AtomicBool>) -> bool {
    flag.load(Ordering::SeqCst)
}

async fn wait_cancelled(flag: &Arc<AtomicBool>) {
    while !flag.load(Ordering::SeqCst) {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

fn mark_run_failed(db: &Mutex<Connection>, run_id: i64, error: &str, trace_json: &str) {
    if let Ok(conn) = db.lock() {
        let _ = conn.execute(
            "UPDATE runs SET status = 'failed', finished_at = datetime('now'), error = ?2, trace_json = ?3 WHERE id = ?1",
            params![run_id, error, trace_json],
        );
    }
}

pub async fn run_task(
    db: &Mutex<Connection>,
    cfg: &LlmConfig,
    task_id: i64,
    app: Option<&tauri::AppHandle>,
    trigger: &str,
) -> Result<RunSummary, String> {
    use crate::agent::planner::{self, PlannerProvider};
    use crate::agent::{RunTraceItem, RunTracer, status, step};

    let _running_guard =
        try_acquire_task(task_id).ok_or_else(|| TASK_ALREADY_RUNNING_MSG.to_string())?;
    let cancel = _running_guard.cancel_flag();
    let mut tracer = RunTracer::new(app, task_id);

    let (
        task,
        provider_configs,
        rss_feeds,
        metas,
        prefs,
        prefs_summary,
        profile,
        planner_profile,
        exploration_enabled,
    ) = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        let task = tasks::load_config(&conn, task_id)
            .map_err(|e| format!("读取任务失败: {e}"))?
            .ok_or_else(|| format!("任务 #{task_id} 不存在"))?;
        let configs = providers::load_configs(&conn);
        let all_feeds = rss::list_enabled(&conn).unwrap_or_default();
        let total_enabled_rss = all_feeds.len();
        let feeds = rss::select_feeds_for_task(&all_feeds, &task, 12);
        if total_enabled_rss > feeds.len() {
            crate::logging::info(&format!(
                "任务「{}」按主题筛选 {}/{} 个相关 RSS 订阅源",
                task.name,
                feeds.len(),
                total_enabled_rss
            ));
        }
        let metas = providers::metas(&conn);
        // 只取当前任务真正生效的偏好（全局 + 本任务专属），任务级规则严格隔离不串味
        let prefs = crate::preferences::active_for_task(&conn, task_id).unwrap_or_default();
        let exploration_enabled = crate::settings::brief_exploration_enabled(&conn);
        let profile = crate::settings::get_user_profile(&conn);
        // 反茧房：balanced 模式只把阅读风格与噪音红线交给规划器，不硬塞身份/兴趣，
        // 避免跨领域任务被个人画像强行掰偏；focused 才允许完整画像参与。
        let planner_profile = if profile.is_focused() {
            profile.full_text()
        } else {
            profile.filter_text()
        };
        // 偏好摘要必须显式带出正负极性，否则模型会把“少推/避开”的主题当成搜索主线
        let prefs_summary = format_prefs_summary(&prefs);
        (
            task,
            configs,
            feeds,
            metas,
            prefs,
            prefs_summary,
            profile,
            planner_profile,
            exploration_enabled,
        )
    };

    let since = chrono::Utc::now().timestamp() - task.window_days.max(1) * 86400;
    let today = providers::quota::local_today();

    // 构造当前任务真实可用的情报源清单：区分配置缺失（missing）与配额已满（quota_exhausted，温和切换不报错）
    let mut available: Vec<PlannerProvider> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let mut quota_exhausted: Vec<String> = Vec::new();
    let mut remaining_map: HashMap<String, Option<u32>> = HashMap::new();
    {
        let conn = db.lock().map_err(|e| e.to_string())?;
        for source in &task.sources {
            let Some(pcfg) = provider_configs.get(source) else {
                crate::logging::warn(&format!("任务引用了未知情报源 {source}"));
                missing.push(source.clone());
                continue;
            };
            if !pcfg.enabled {
                crate::logging::warn(&format!("情报源 {source} 未启用，跳过"));
                missing.push(source.clone());
                continue;
            }
            // arXiv 不在这里提前跳过：即使任务关键词是纯中文，也要交给规划器生成英文检索词；
            // 只有规划与降级后仍无有效 arXiv 查询时，才在下方记入 missing。
            if matches!(
                source.as_str(),
                "zhihu_site" | "zhihu_global" | "tavily" | "exa" | "brightdata"
            ) && pcfg.api_key.trim().is_empty()
            {
                crate::logging::warn(&format!("未配置 {source} 密钥，跳过检索"));
                missing.push(source.clone());
                continue;
            }
            if source == "rss" && rss_feeds.is_empty() {
                crate::logging::warn("还没有启用的 RSS 订阅源，跳过");
                missing.push(source.clone());
                continue;
            }
            let Some(meta) = metas.iter().find(|m| &m.id == source) else {
                continue;
            };
            let rem = providers::quota::remaining_for_task(&conn, source, &today, 0);
            if rem == Some(0) {
                crate::logging::info(&format!(
                    "信源 {} 今日或本月配额已满，本轮自动切换至其余可用源",
                    meta.name
                ));
                quota_exhausted.push(meta.name.clone());
                continue;
            }
            remaining_map.insert(source.clone(), rem);
            available.push(PlannerProvider {
                id: meta.id.clone(),
                name: meta.name.clone(),
                languages: meta.capabilities.languages.clone(),
                supports_domain_filter: meta.capabilities.supports_domain_filter,
            });
        }
    }

    if !quota_exhausted.is_empty() {
        let quota_items: Vec<RunTraceItem> = quota_exhausted
            .iter()
            .map(|name| {
                RunTraceItem::new(
                    Some("配额"),
                    name.clone(),
                    Some("今日或本月配额已满，本轮自动跳过"),
                    Some("warn"),
                )
            })
            .collect();
        tracer.emit_rich(
            step::QUOTA,
            status::WARN,
            &format!(
                "{} 今日/本月配额已满，本轮已自动切换至其余可用源",
                quota_exhausted.join("、")
            ),
            None,
            quota_items,
        );
    }

    // Step 1 · 查询策略规划
    tracer.emit(step::PLAN, status::RUNNING, "正在规划多路检索策略");
    if available.is_empty() {
        let empty_msg = if !quota_exhausted.is_empty() {
            format!(
                "任务所选情报源（{}）今日或本月配额均已用满，请明日再试或在设置页调整配额上限",
                quota_exhausted.join("、")
            )
        } else {
            "任务没有可用的情报源，请检查信源开关与密钥配置".to_string()
        };
        tracer.emit(step::PLAN, status::WARN, &empty_msg);
    }
    let recent_titles = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        recent_brief_titles_for_task(&conn, task_id).unwrap_or_default()
    };
    let plan_started = std::time::Instant::now();
    let plan_res = tokio::select! {
        biased;
        _ = wait_cancelled(&cancel) => None,
        res = planner::plan_queries(
            cfg,
            &task,
            &available,
            &remaining_map,
            &planner_profile,
            &prefs_summary,
            &today,
            &recent_titles,
        ) => Some(res),
    };
    let Some((mut plan, degraded)) = plan_res else {
        tracer.emit(step::DONE, status::WARN, TASK_CANCELLED_MSG);
        return Err(TASK_CANCELLED_MSG.to_string());
    };
    crate::logging::info(&format!(
        "[耗时] 查询规划 {:.2}s",
        plan_started.elapsed().as_secs_f64()
    ));
    let plan_terms = plan_search_terms(&plan.queries);

    // arXiv 延迟判定：规划与降级后若仍无有效的 arXiv 英文查询，才记入 missing
    if available.iter().any(|p| p.id == "arxiv")
        && !plan.queries.iter().any(|q| q.provider_id == "arxiv")
    {
        crate::logging::warn("规划后仍无有效的 arXiv 英文检索词，跳过 arXiv 检索");
        if !missing.iter().any(|s| s == "arxiv") {
            missing.push("arxiv".to_string());
        }
    }

    let plan_items: Vec<RunTraceItem> = plan
        .queries
        .iter()
        .map(|q| {
            let sub = if !q.angle.trim().is_empty() && !q.reason.trim().is_empty() {
                Some(format!(
                    "{} · {}",
                    q.angle.trim(),
                    clip_trace_text(&q.reason, 42)
                ))
            } else if !q.angle.trim().is_empty() {
                Some(q.angle.trim().to_string())
            } else if !q.reason.trim().is_empty() {
                Some(clip_trace_text(&q.reason, 48))
            } else {
                None
            };
            RunTraceItem::new(
                Some(q.provider_id.as_str()),
                clip_trace_text(&q.query, 72),
                sub,
                Some("ok"),
            )
        })
        .collect();

    if degraded {
        tracer.emit_rich(
            step::PLAN,
            status::WARN,
            "模型规划不可用，已降级为规则拆词检索",
            None,
            plan_items,
        );
    } else if !available.is_empty() {
        let source_summary = format_query_source_counts(&plan.queries);
        tracer.emit_rich(
            step::PLAN,
            status::DONE,
            &format!(
                "规划 {} 路检索，覆盖信源：{}",
                plan.queries.len(),
                source_summary
            ),
            Some(plan.rationale.clone()),
            plan_items,
        );
    }

    // 若规划产出了针对已记入 missing 的源的查询，移除该查询避免无效抓取
    plan.queries.retain(|q| !missing.contains(&q.provider_id));

    // Step 2 · 多源并发抓取：每路子查询独立容错与配额守门，单源全部失败才记入 missing
    let exclude_academic_for_web = task.sources.iter().any(|s| s == "arxiv");
    let mut task_used: HashMap<String, u32> = HashMap::new();
    let first_queries: Vec<String> = plan.queries.iter().map(|q| q.query.clone()).collect();
    let (fetched, source_results, search_items) = fetch_queries(
        db,
        &today,
        &mut task_used,
        &plan.queries,
        &provider_configs,
        &rss_feeds,
        since,
        task.max_per_source,
        exclude_academic_for_web,
        &mut tracer,
        step::SEARCH,
        "首轮并发检索",
        &cancel,
    )
    .await;
    if is_cancelled(&cancel) {
        tracer.emit(step::DONE, status::WARN, TASK_CANCELLED_MSG);
        return Err(TASK_CANCELLED_MSG.to_string());
    }
    for (source, (ok, fail)) in &source_results {
        if *ok == 0 && *fail > 0 && !missing.contains(source) {
            missing.push(source.clone());
        }
    }
    let mut fetched_count = fetched.len();

    // Step 3 · 跨期去重 + 硬过滤 + 基础规则打分
    let failed_routes: usize = source_results.values().map(|(_, fail)| *fail).sum();
    let search_detail = if failed_routes > 0 {
        format!(
            "并发抓回 {} 条（{} 路失败已容错跳过）",
            fetched_count, failed_routes
        )
    } else {
        format!("并发抓回 {} 条", fetched_count)
    };
    tracer.emit_rich(
        step::SEARCH,
        if fetched_count == 0 && !plan.queries.is_empty() {
            status::WARN
        } else {
            status::DONE
        },
        &search_detail,
        None,
        search_items,
    );
    tracer.emit(step::DEDUPE, status::RUNNING, "正在跨期去重与基础过滤");
    let run_id = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO runs (task_id, trigger, status) VALUES (?1, ?2, 'running')",
            params![task_id, trigger],
        )
        .map_err(|e| format!("创建执行记录失败: {e}"))?;
        conn.last_insert_rowid()
    };
    let result: Result<RunSummary, String> = async {
    let mut seen_ids: HashSet<i64> = HashSet::new();
    let (scored, mut filtered_count) = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        ingest_and_score(&conn, run_id, &task, &prefs, &fetched, &plan_terms, &mut seen_ids)?
    };

    // 初打分后的标题近重复聚类：合并同事件转载，避免挤占后续语义审校名额
    let (clustered, merged_away) = cluster_near_duplicates(scored);
    if !merged_away.is_empty() {
        let conn = db.lock().map_err(|e| e.to_string())?;
        filtered_count += mark_merged_duplicates(&conn, run_id, &merged_away);
    }
    // 多源均衡配额：先按信源轮询保底，再按全局分数补齐到 24 条（为 10 条精选留足新闻池）
    let batch = select_balanced_batch(clustered.clone(), 24);
    let mut dedupe_items: Vec<RunTraceItem> = Vec::new();
    {
        let mut raw_by_src: HashMap<String, usize> = HashMap::new();
        for c in &clustered {
            *raw_by_src.entry(c.item.source.clone()).or_insert(0) += 1;
        }
        let mut batch_order: Vec<String> = Vec::new();
        let mut batch_by_src: HashMap<String, usize> = HashMap::new();
        for c in &batch {
            if !batch_by_src.contains_key(&c.item.source) {
                batch_order.push(c.item.source.clone());
            }
            *batch_by_src.entry(c.item.source.clone()).or_insert(0) += 1;
        }
        for src in batch_order {
            let entered = batch_by_src[&src];
            let pool = raw_by_src.get(&src).copied().unwrap_or(entered);
            let sub = if pool > entered {
                Some(format!("聚类池共 {pool} 条"))
            } else {
                None
            };
            dedupe_items.push(RunTraceItem::new(
                Some(src),
                format!("进入审校 {entered} 条"),
                sub,
                Some("ok"),
            ));
        }
        if filtered_count > 0 || !merged_away.is_empty() {
            dedupe_items.push(RunTraceItem::new(
                Some("过滤"),
                format!(
                    "近重复归并 {} 条 · 跨期去重/硬过滤累计 {} 条",
                    merged_away.len(),
                    filtered_count
                ),
                None::<String>,
                Some("muted"),
            ));
        }
    }
    tracer.emit_rich(
        step::DEDUPE,
        status::DONE,
        &format!(
            "近重复归并 {} 条，{} 条均衡候选进入语义审校（聚类后共 {} 条）",
            merged_away.len(),
            batch.len(),
            clustered.len()
        ),
        None,
        dedupe_items,
    );

    // Step 3 · Round 1 语义审校 + 缺口诊断（selected / filtered / missingAngles / followUpQueries / deepReadIds）
    tracer.emit(
        step::RERANK,
        status::RUNNING,
        if batch.len() > 10 {
            "正在分批语义审校与缺口诊断（2 批初审 → 全局终审）"
        } else {
            "正在语义审校与缺口诊断"
        },
    );
    let redlines_text = profile.redlines.join("、");
    // focused 模式把兴趣方向交给重排参考；balanced 传空，与 Step 1 的行为语义保持一致
    let interests_text = if profile.is_focused() {
        profile.interests.join("、")
    } else {
        String::new()
    };
    let rerank_started = std::time::Instant::now();
    let (outcome, rerank_degraded) = if batch.is_empty() {
        (crate::agent::rerank::RerankOutcome::default(), false)
    } else {
        let rerank_res = tokio::select! {
            biased;
            _ = wait_cancelled(&cancel) => None,
            res = crate::agent::rerank::rerank_candidates_with_progress(
                cfg,
                &task,
                &prefs_summary,
                &profile.reading_style,
                &redlines_text,
                &interests_text,
                &batch,
                exploration_enabled,
                &today,
                &available,
                |msg, items| {
                    tracer.emit_rich(step::RERANK, status::RUNNING, msg, None, items);
                },
            ) => Some(res),
        };
        let Some(res) = rerank_res else {
            tracer.emit(step::DONE, status::WARN, TASK_CANCELLED_MSG);
            return Err(TASK_CANCELLED_MSG.to_string());
        };
        res
    };
    crate::logging::info(&format!(
        "[耗时] 首轮语义审校 {:.2}s（{} 条候选）",
        rerank_started.elapsed().as_secs_f64(),
        batch.len()
    ));
    if rerank_degraded {
        let reason = outcome
            .degrade_reason
            .clone()
            .unwrap_or_else(|| "未知原因".to_string());
        tracer.emit(
            step::RERANK,
            status::WARN,
            &format!("语义重排不可用，已降级为规则排序：{reason}"),
        );
    } else {
        let missing_text = if outcome.missing_angles.is_empty() {
            "无".to_string()
        } else {
            outcome.missing_angles.join("、")
        };
        let mut rerank_items: Vec<RunTraceItem> = Vec::new();
        if !outcome.selected.is_empty() {
            rerank_items.push(RunTraceItem::new(
                Some("入选"),
                format!(
                    "{} 条（{}）",
                    outcome.selected.len(),
                    format_candidate_source_counts(&outcome.selected)
                ),
                None::<String>,
                Some("ok"),
            ));
        }
        if !outcome.missing_angles.is_empty() {
            rerank_items.push(RunTraceItem::new(
                Some("缺口"),
                outcome.missing_angles.join("、"),
                Some("首轮尚未覆盖的关注维度"),
                Some("warn"),
            ));
        }
        if !outcome.deep_read_ids.is_empty() {
            rerank_items.push(RunTraceItem::new(
                Some("精读"),
                format!("标出 {} 篇重点条目待原文精读", outcome.deep_read_ids.len()),
                None::<String>,
                Some("muted"),
            ));
        }
        if !outcome.filtered.is_empty() {
            rerank_items.push(RunTraceItem::new(
                Some("淘汰"),
                summarize_rejections(&outcome.filtered),
                Some(format!("共 {} 条", outcome.filtered.len())),
                Some("muted"),
            ));
        }
        tracer.emit_rich(
            step::RERANK,
            status::DONE,
            &format!(
                "语义审校完成：入选 {} 条，淘汰 {} 条，缺失维度 {}",
                outcome.selected.len(),
                outcome.filtered.len(),
                missing_text
            ),
            None,
            rerank_items,
        );
    }
    {
        let conn = db.lock().map_err(|e| e.to_string())?;
        filtered_count += write_rerank_run_items(&conn, run_id, &clustered, &outcome);
    }
    let mut selected: Vec<crate::agent::Candidate> = outcome.selected.clone();
    let mut final_deep_read_ids: Vec<i64> = outcome.deep_read_ids.clone();

    // Step 4 · 缺口驱动的 Round 2 迭代补搜（最多 1 轮，硬上限共 2 轮搜索）
    // 首轮审校已降级时不再追搜；Round 1 已全部失败/断连的信源或配额已满的信源从 Round 2 排除。
    let reflect_available: Vec<PlannerProvider> = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        available
            .iter()
            .filter(|p| {
                if missing.contains(&p.id) {
                    return false;
                }
                let used = task_used.get(&p.id).copied().unwrap_or(0);
                providers::quota::remaining_for_task(&conn, &p.id, &today, used) != Some(0)
            })
            .cloned()
            .collect()
    };
    let all_sources_failed = reflect_available.is_empty();
    let community_only_titles: Vec<String> = selected
        .iter()
        .filter(|c| matches!(c.item.source.as_str(), "zhihu_site" | "zhihu_global"))
        .map(|c| c.item.title.clone())
        .take(4)
        .collect();
    let community_count = selected
        .iter()
        .filter(|c| matches!(c.item.source.as_str(), "zhihu_site" | "zhihu_global"))
        .count();
    let primary_or_news_count = selected
        .iter()
        .filter(|c| {
            let tier = c
                .detail
                .get("sourceTier")
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| crate::agent::rerank::default_source_tier(&c.item.source));
            matches!(tier, "primary" | "news")
        })
        .count();
    let has_primary_news_provider = reflect_available
        .iter()
        .any(|p| matches!(p.id.as_str(), "brightdata" | "google_news" | "tavily" | "exa"));
    // 首轮入选社区源占比 >= 50%（或 >= 3 席）或一手/新闻条数为 0，且有一手新闻源仍有剩余配额时，触发向上溯源
    let needs_primary_trace = !selected.is_empty()
        && has_primary_news_provider
        && (community_count * 2 >= selected.len()
            || community_count >= 3
            || primary_or_news_count == 0);

    let need_round2 = should_trigger_round2(
        rerank_degraded,
        all_sources_failed || available.is_empty(),
        selected.len(),
        outcome.missing_angles.len(),
        community_count,
        needs_primary_trace,
    );
    if need_round2 {
        // 主审校已减负，不再生成追搜词；补搜统一由轻量的独立反思调用生成
        let missing_label = if !outcome.missing_angles.is_empty() {
            outcome.missing_angles.join("、")
        } else if needs_primary_trace {
            "社区线索向上溯源一手报道".to_string()
        } else {
            "入选不足 6 条".to_string()
        };
        tracer.emit_rich(
            step::REFLECT,
            status::RUNNING,
            &format!("首轮存在缺口（{missing_label}），正在反思生成补搜策略"),
            Some(format!("触发原因：{missing_label}")),
            Vec::new(),
        );
        let mut situation = format!(
            "首轮并行检索 {} 路、抓回 {} 条，去重过滤与语义审校后仅 {} 条入选，缺失维度：{}",
            first_queries.len(),
            fetched_count,
            selected.len(),
            if outcome.missing_angles.is_empty() {
                "无".to_string()
            } else {
                outcome.missing_angles.join("、")
            }
        );
        if needs_primary_trace {
            if !community_only_titles.is_empty() {
                situation.push_str(&format!(
                    "；以下热点首轮仅命中社区讨论，请优先向一手新闻/官方/论文源溯源首发：{}",
                    community_only_titles.join("；")
                ));
            } else {
                situation.push_str("；首轮入选缺少一手发布与一线新闻报道，请优先向一手新闻源补充最新事实");
            }
        }
        let rejected_summary = summarize_rejections(&outcome.filtered);
        let reflect_res = tokio::select! {
            biased;
            _ = wait_cancelled(&cancel) => None,
            res = crate::agent::rerank::reflect_queries(
                cfg,
                &task,
                &first_queries,
                &situation,
                &reflect_available,
                &prefs_summary,
                &outcome.missing_angles,
                &rejected_summary,
                &today,
            ) => Some(res),
        };
        let Some(reflect_out) = reflect_res else {
            tracer.emit(step::DONE, status::WARN, TASK_CANCELLED_MSG);
            return Err(TASK_CANCELLED_MSG.to_string());
        };
        let supplementary: Vec<crate::agent::rerank::ReflectionQuery> =
            reflect_out.unwrap_or_default();

        if supplementary.is_empty() {
            tracer.emit_rich(
                step::REFLECT,
                status::DONE,
                "未产出有效的补搜查询，沿用首轮结果",
                Some(format!("触发原因：{missing_label}")),
                Vec::new(),
            );
        } else {
            let round2_started = std::time::Instant::now();
            let reflect_route_count = supplementary.len();
            // 时间窗按需放宽到 2 倍，最长 30 天
            let reflect_days = (task.window_days.max(1) * 2).min(30);
            let reflect_since = chrono::Utc::now().timestamp() - reflect_days * 86400;
            let reflect_subqueries: Vec<SubQuery> = supplementary
                .iter()
                .map(|q| SubQuery {
                    provider_id: q.provider_id.clone(),
                    query: q.query.clone(),
                    angle: String::new(),
                    domains: Vec::new(),
                    reason: q.reason.clone(),
                })
                .collect();
            let mut reflect_terms = plan_terms.clone();
            reflect_terms.extend(plan_search_terms(&reflect_subqueries));
            let (fetched2, results2, reflect_items) = fetch_queries(
                db,
                &today,
                &mut task_used,
                &reflect_subqueries,
                &provider_configs,
                &rss_feeds,
                reflect_since,
                task.max_per_source,
                exclude_academic_for_web,
                &mut tracer,
                step::REFLECT,
                "Round 2 缺口补搜",
                &cancel,
            )
            .await;
            if is_cancelled(&cancel) {
                tracer.emit(step::DONE, status::WARN, TASK_CANCELLED_MSG);
                return Err(TASK_CANCELLED_MSG.to_string());
            }
            // 抓回条数累加，避免汇报里出现"抓回 < 入选"的穿帮
            fetched_count += fetched2.len();
            for (source, (ok, fail)) in &results2 {
                // 第一轮已成功抓到过该源的不再因第二轮失败误报 missing
                let succeeded_in_round1 = source_results
                    .get(source)
                    .map(|(first_ok, _)| *first_ok > 0)
                    .unwrap_or(false);
                if *ok == 0 && *fail > 0 && !succeeded_in_round1 && !missing.contains(source) {
                    missing.push(source.clone());
                }
            }
            let (scored2, filtered2) = {
                let conn = db.lock().map_err(|e| e.to_string())?;
                ingest_and_score(&conn, run_id, &task, &prefs, &fetched2, &reflect_terms, &mut seen_ids)?
            };
            filtered_count += filtered2;

            // 第二轮新候选同样先做近重复聚类，避免重复转载挤占补搜重排名额
            let (scored2, merged_away2) = cluster_near_duplicates(scored2);
            if !merged_away2.is_empty() {
                let conn = db.lock().map_err(|e| e.to_string())?;
                filtered_count += mark_merged_duplicates(&conn, run_id, &merged_away2);
            }
            crate::logging::info(&format!(
                "[耗时] Round 2 补搜 {:.2}s（{} 路，新抓回 {} 条，聚类后 {} 条）",
                round2_started.elapsed().as_secs_f64(),
                reflect_route_count,
                fetched2.len(),
                scored2.len()
            ));

            if scored2.is_empty() {
                // 补搜没有带回任何新候选：不再对同一批首轮结果重复调用模型
                tracer.emit_rich(
                    step::REFLECT,
                    status::DONE,
                    &format!(
                        "Round 2 补搜（{} 路）新抓回 {} 条，去重后无新候选，沿用首轮结果",
                        reflect_route_count,
                        fetched2.len()
                    ),
                    Some(format!("补搜目标：{missing_label}")),
                    reflect_items,
                );
            } else {
                tracer.emit_rich(
                    step::REFLECT,
                    status::DONE,
                    &format!(
                        "Round 2 补搜完成：{} 路新抓回 {} 条，去重聚类后新增 {} 条候选",
                        reflect_route_count,
                        fetched2.len(),
                        scored2.len()
                    ),
                    Some(format!("补搜目标：{missing_label}")),
                    reflect_items,
                );

                // 合并候选：第一轮已入选条目 + 第二轮新候选（seen_ids 已排除第一轮出现过的 id）
                let first_kept: Vec<crate::agent::Candidate> = selected.clone();
                let first_kept_ids: HashSet<i64> = first_kept.iter().map(|c| c.id).collect();
                let mut combined: Vec<crate::agent::Candidate> = first_kept.clone();
                for c in &scored2 {
                    if !first_kept_ids.contains(&c.id) {
                        combined.push(c.clone());
                    }
                }
                combined.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));

                // 定稿审校：首轮已入选条目全部保底进入 batch2，剩余名额从新候选中均衡补齐（上限 18）
                let remaining = 18usize.saturating_sub(first_kept.len());
                let mut batch2: Vec<crate::agent::Candidate> = first_kept.clone();
                batch2.extend(select_balanced_batch(scored2, remaining));
                batch2.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));

                tracer.emit(
                    step::RERANK_FINAL,
                    status::RUNNING,
                    &format!(
                        "正在将首轮精选与补搜新候选合并定稿（共 {} 条参与终审）",
                        batch2.len()
                    ),
                );
                let final_rerank_started = std::time::Instant::now();
                let final_rerank_res = tokio::select! {
                    biased;
                    _ = wait_cancelled(&cancel) => None,
                    res = crate::agent::rerank::rerank_candidates_with_progress(
                        cfg,
                        &task,
                        &prefs_summary,
                        &profile.reading_style,
                        &redlines_text,
                        &interests_text,
                        &batch2,
                        exploration_enabled,
                        &today,
                        &available,
                        |msg, items| {
                            tracer.emit_rich(
                                step::RERANK_FINAL,
                                status::RUNNING,
                                msg,
                                None,
                                items,
                            );
                        },
                    ) => Some(res),
                };
                let Some((outcome2, rerank2_degraded)) = final_rerank_res else {
                    tracer.emit(step::DONE, status::WARN, TASK_CANCELLED_MSG);
                    return Err(TASK_CANCELLED_MSG.to_string());
                };
                crate::logging::info(&format!(
                    "[耗时] Round 2 定稿审校 {:.2}s（{} 条候选）",
                    final_rerank_started.elapsed().as_secs_f64(),
                    batch2.len()
                ));
                {
                    let conn = db.lock().map_err(|e| e.to_string())?;
                    filtered_count += write_rerank_run_items(&conn, run_id, &combined, &outcome2);
                }
                selected = outcome2.selected;
                final_deep_read_ids = outcome2.deep_read_ids.clone();
                if rerank2_degraded {
                    let reason = outcome2
                        .degrade_reason
                        .clone()
                        .unwrap_or_else(|| "未知原因".to_string());
                    tracer.emit(
                        step::RERANK_FINAL,
                        status::WARN,
                        &format!("补搜后定稿审校不可用，已保留合并后的规则精选：{reason}"),
                    );
                } else {
                    let mut final_items: Vec<RunTraceItem> = Vec::new();
                    if !selected.is_empty() {
                        final_items.push(RunTraceItem::new(
                            Some("定稿"),
                            format!(
                                "{} 条（{}）",
                                selected.len(),
                                format_candidate_source_counts(&selected)
                            ),
                            None::<String>,
                            Some("ok"),
                        ));
                    }
                    if !outcome2.deep_read_ids.is_empty() {
                        final_items.push(RunTraceItem::new(
                            Some("精读"),
                            format!("标出 {} 篇重点原文", outcome2.deep_read_ids.len()),
                            None::<String>,
                            Some("muted"),
                        ));
                    }
                    if !outcome2.filtered.is_empty() {
                        final_items.push(RunTraceItem::new(
                            Some("淘汰"),
                            summarize_rejections(&outcome2.filtered),
                            Some(format!("共 {} 条", outcome2.filtered.len())),
                            Some("muted"),
                        ));
                    }
                    tracer.emit_rich(
                        step::RERANK_FINAL,
                        status::DONE,
                        &format!(
                            "定稿审校完成：最终入选 {} 条，计划精读 {} 篇",
                            selected.len(),
                            outcome2.deep_read_ids.len()
                        ),
                        None,
                        final_items,
                    );
                }
            }
        }
    } else if rerank_degraded {
        tracer.emit(step::REFLECT, status::WARN, "语义审校已降级，跳过缺口补搜");
    } else if available.is_empty() || all_sources_failed {
        tracer.emit(
            step::REFLECT,
            status::WARN,
            "可用信源异常（未配置或全部抓取失败），已跳过缺口补搜",
        );
    } else if outcome.missing_angles.is_empty() {
        tracer.emit(
            step::REFLECT,
            status::DONE,
            &format!(
                "首轮覆盖充分（入选 {} 条，无缺失维度），无需缺口补搜",
                selected.len()
            ),
        );
    } else {
        tracer.emit(
            step::REFLECT,
            status::DONE,
            &format!(
                "首轮已入选 {} 条（略缺维度：{}），无需补搜",
                selected.len(),
                outcome.missing_angles.join("、")
            ),
        );
    }

    // Step 5 · 撰稿前精准原文精读（最多 5 篇，失败静默回退原摘要）
    let fetch_started = std::time::Instant::now();
    deep_read_selected(&mut selected, &final_deep_read_ids, &mut tracer, &cancel).await;
    if is_cancelled(&cancel) {
        tracer.emit(step::DONE, status::WARN, TASK_CANCELLED_MSG);
        return Err(TASK_CANCELLED_MSG.to_string());
    }
    let enriched_count = selected
        .iter()
        .filter(|candidate| {
            candidate
                .detail
                .get("webFetched")
                .and_then(|value| value.as_bool())
                .unwrap_or(false)
        })
        .count();
    crate::logging::info(&format!(
        "[耗时] 原文精读 {:.2}s（成功 {} 篇）",
        fetch_started.elapsed().as_secs_f64(),
        enriched_count
    ));

    // 精读结果回写 run_items.score_detail，保证重新打开简报时原文核验标记不丢失
    {
        let conn = db.lock().map_err(|e| e.to_string())?;
        for candidate in &selected {
            if candidate
                .detail
                .get("webFetched")
                .and_then(|value| value.as_bool())
                .unwrap_or(false)
            {
                conn.execute(
                    "UPDATE run_items SET score_detail = ?3 WHERE run_id = ?1 AND item_id = ?2",
                    params![run_id, candidate.id, candidate.detail.to_string()],
                )
                .ok();
            }
        }
    }

    let (digest, degraded) = if selected.is_empty() {
        // 全部被过滤或近 30 天去重时不调模型，避免空数组触发幻觉
        (
            BriefDigest {
                key_points: vec![
                    "本期无新增通过筛选的内容，可在下方「已过滤」查看原因或恢复。".to_string(),
                ],
                sections: Vec::new(),
            },
            false,
        )
    } else {
        tracer.emit(
            step::BRIEF,
            status::RUNNING,
            if selected.len() > 4 {
                "正在分批撰写深度简报（2 批并行撰稿 → 总编汇总）"
            } else {
                "正在生成决策级深度简报"
            },
        );
        let payload = serde_json::json!(
            selected
                .iter()
                .map(|candidate| serde_json::json!({
                    "id": candidate.id,
                    "title": candidate.item.title,
                    "snippet": candidate.brief_snippet(),
                    "source": candidate.item.source,
                    "publishedAt": candidate.item.published_at,
                    "eventGroup": candidate.detail.get("eventGroup").cloned().unwrap_or(serde_json::Value::Null),
                    "recommendReason": candidate.detail.get("recommendReason").cloned().unwrap_or(serde_json::Value::Null),
                    "webFetched": candidate.detail.get("webFetched").cloned().unwrap_or(serde_json::Value::Bool(false)),
                }))
                .collect::<Vec<_>>()
        );

        let brief_started = std::time::Instant::now();
        let brief_res = tokio::select! {
            biased;
            _ = wait_cancelled(&cancel) => None,
            res = llm::generate_brief_with_progress(
                cfg,
                &task.name,
                &today,
                &task.goal,
                &task.angles,
                &payload,
                &profile.identity,
                &profile.reading_style,
                |msg, items| {
                    tracer.emit_rich(step::BRIEF, status::RUNNING, msg, None, items);
                },
            ) => Some(res),
        };
        let Some(brief_out) = brief_res else {
            tracer.emit(step::DONE, status::WARN, TASK_CANCELLED_MSG);
            return Err(TASK_CANCELLED_MSG.to_string());
        };
        let (raw_digest, degraded) = match brief_out
        {
            Ok(digest) => (digest, false),
            Err(e) => {
                crate::logging::warn(&format!("简报生成失败，降级为原始列表: {e}"));
                (fallback_digest(&task.name, &selected), true)
            }
        };
        crate::logging::info(&format!(
            "[耗时] 简报生成 {:.2}s（{} 条精选条目）",
            brief_started.elapsed().as_secs_f64(),
            selected.len()
        ));
        // 代码级防漏条：假 id/重复剔除 + 遗漏条目自动补回，确保 100% 覆盖
        let digest = reconcile_brief_digest(raw_digest, &selected, "其他动态");
        if degraded {
            tracer.emit(step::BRIEF, status::WARN, "简报生成失败，已降级为原始列表");
        } else {
            let mut brief_items: Vec<RunTraceItem> = digest
                .sections
                .iter()
                .map(|s| {
                    RunTraceItem::new(
                        Some("分组"),
                        s.topic.clone(),
                        Some(format!("{} 条", s.items.len())),
                        Some("ok"),
                    )
                })
                .collect();
            if !digest.key_points.is_empty() {
                brief_items.push(RunTraceItem::new(
                    Some("要点"),
                    format!("提炼 {} 条核心判断", digest.key_points.len()),
                    None::<String>,
                    Some("muted"),
                ));
            }
            tracer.emit_rich(
                step::BRIEF,
                status::DONE,
                &format!(
                    "深度简报综编完成：{} 个主题分组，{} 条精选条目全部纳入",
                    digest.sections.len(),
                    selected.len()
                ),
                None,
                brief_items,
            );
        }
        (digest, degraded)
    };

    if is_cancelled(&cancel) {
        tracer.emit(step::DONE, status::WARN, TASK_CANCELLED_MSG);
        return Err(TASK_CANCELLED_MSG.to_string());
    }

    let (brief_id, brief_status, sections) = {
        let conn = db.lock().map_err(|e| e.to_string())?;

        let brief_status = if degraded { "degraded" } else { "ready" };
        let digest_json =
            serde_json::to_string(&digest).map_err(|e| format!("序列化简报失败: {e}"))?;
        conn.execute(
            "INSERT INTO briefs (trigger, task_id, run_id, status, digest, missing_sources)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                trigger,
                task_id,
                run_id,
                brief_status,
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

        let rows = items::get_by_ids(&conn, &all_ids).map_err(|e| e.to_string())?;
        let by_id: HashMap<i64, items::ItemRow> =
            rows.into_iter().map(|row| (row.id, row)).collect();
        let details: HashMap<i64, serde_json::Value> = selected
            .iter()
            .map(|candidate| (candidate.id, candidate.detail.clone()))
            .collect();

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
                        let detail = details
                            .get(&row.id)
                            .cloned()
                            .unwrap_or(serde_json::json!({}));
                        let related_links = related_links_for(&conn, &detail).unwrap_or_default();
                        Some(BriefItemView {
                            id: row.id,
                            title: row.title.clone(),
                            url: row.url.clone(),
                            source: row.source.clone(),
                            author: row.author.clone(),
                            published_at: row.published_at.clone(),
                            summary: ref_item.summary.clone(),
                            relation: ref_item.relation.clone(),
                            score_detail: detail,
                            related_links,
                        })
                    })
                    .collect(),
            })
            .filter(|section| !section.items.is_empty())
            .collect::<Vec<_>>();

        (brief_id, brief_status, sections)
    };

    let included = selected.len();
    tracer.emit(
        step::DONE,
        status::DONE,
        &format!(
            "执行完成：抓取 {}，入选 {}，过滤 {}（总耗时 {:.1}s）",
            fetched_count,
            included,
            filtered_count,
            tracer.elapsed_secs()
        ),
    );
    let trace_json = tracer.to_json();
    {
        let conn = db.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "UPDATE runs SET status = ?2, finished_at = datetime('now'), trace_json = ?3 WHERE id = ?1",
            params![run_id, "success", trace_json],
        )
        .ok();
    }

    let view = BriefView {
        id: brief_id,
        task_id: Some(task_id),
        task_name: task.name.clone(),
        status: brief_status.to_string(),
        created_at: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
        key_points: digest.key_points.clone(),
        sections,
        missing_sources: missing.clone(),
        degraded,
        run_trace: tracer.entries().to_vec(),
    };

    Ok(RunSummary {
        brief: view,
        fetched: fetched_count,
        included,
        filtered: filtered_count,
    })
    }
    .await;

    if let Err(ref err) = result {
        if !tracer.has_done() {
            tracer.emit(step::DONE, status::WARN, &format!("执行失败：{err}"));
        }
        mark_run_failed(db, run_id, err, &tracer.to_json());
    }
    result
}

pub fn latest_brief(conn: &Connection) -> Result<Option<BriefView>, String> {
    let row: Option<(
        i64,
        Option<i64>,
        Option<i64>,
        String,
        String,
        Option<String>,
    )> = conn
        .query_row(
            "SELECT b.id, b.task_id, b.run_id, b.status, b.digest, b.missing_sources
               FROM briefs b ORDER BY b.id DESC LIMIT 1",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .optional()
        .map_err(|e| e.to_string())?;

    let Some((id, task_id, run_id, status, digest_text, missing_text)) = row else {
        return Ok(None);
    };

    build_brief_view(conn, id, task_id, run_id, status, digest_text, missing_text).map(Some)
}

/// 按 ID 读取指定简报，用于通知点击与历史期数切换
pub fn get_brief(conn: &Connection, id: i64) -> Result<Option<BriefView>, String> {
    let row: Option<(Option<i64>, Option<i64>, String, String, Option<String>)> = conn
        .query_row(
            "SELECT task_id, run_id, status, digest, missing_sources FROM briefs WHERE id = ?1",
            params![id],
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

    let Some((task_id, run_id, status, digest_text, missing_text)) = row else {
        return Ok(None);
    };

    build_brief_view(conn, id, task_id, run_id, status, digest_text, missing_text).map(Some)
}

/// 执行日志行：聚合 run_items 统计与关联简报信息
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunLogRow {
    pub id: i64,
    pub task_id: Option<i64>,
    pub task_name: String,
    pub trigger: String,
    pub status: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub duration_secs: Option<i64>,
    pub error: Option<String>,
    pub brief_id: Option<i64>,
    pub fetched_count: i64,
    pub included_count: i64,
    pub filtered_count: i64,
    pub missing_sources: Vec<String>,
}

fn run_duration_secs(started: &str, finished: Option<&str>) -> Option<i64> {
    let finished = finished?;
    let start = chrono::NaiveDateTime::parse_from_str(started, "%Y-%m-%d %H:%M:%S").ok()?;
    let end = chrono::NaiveDateTime::parse_from_str(finished, "%Y-%m-%d %H:%M:%S").ok()?;
    Some((end - start).num_seconds().max(0))
}

fn parse_missing_sources(raw: Option<String>) -> Vec<String> {
    raw.as_deref()
        .and_then(|text| serde_json::from_str::<Vec<String>>(text).ok())
        .unwrap_or_default()
}

/// 最近执行记录（含抓取/入选/过滤统计、关联简报与缺失信源）
pub fn list_recent_runs(conn: &Connection, limit: i64) -> rusqlite::Result<Vec<RunLogRow>> {
    let limit = limit.clamp(1, 50);
    let mut stmt = conn.prepare(
        "SELECT r.id, r.task_id, COALESCE(t.name, '已删除任务'), r.trigger, r.status,
                r.started_at, r.finished_at, r.error,
                (SELECT b.id FROM briefs b WHERE b.run_id = r.id ORDER BY b.id DESC LIMIT 1),
                (SELECT COUNT(*) FROM run_items ri WHERE ri.run_id = r.id),
                (SELECT COUNT(*) FROM run_items ri WHERE ri.run_id = r.id AND ri.state = 'included'),
                (SELECT COUNT(*) FROM run_items ri WHERE ri.run_id = r.id AND ri.state = 'filtered'),
                (SELECT b.missing_sources FROM briefs b WHERE b.run_id = r.id ORDER BY b.id DESC LIMIT 1)
           FROM runs r LEFT JOIN tasks t ON t.id = r.task_id
          ORDER BY r.id DESC LIMIT ?1",
    )?;
    let rows = stmt.query_map(params![limit], |row| {
        let started_raw: String = row.get(5)?;
        let finished_raw: Option<String> = row.get(6)?;
        let duration_secs = run_duration_secs(&started_raw, finished_raw.as_deref());
        let missing_raw: Option<String> = row.get(12)?;
        Ok(RunLogRow {
            id: row.get(0)?,
            task_id: row.get(1)?,
            task_name: row.get(2)?,
            trigger: row.get(3)?,
            status: row.get(4)?,
            duration_secs,
            started_at: db_utc_to_local(&started_raw),
            finished_at: finished_raw.as_deref().map(db_utc_to_local),
            error: row.get(7)?,
            brief_id: row.get(8)?,
            fetched_count: row.get(9)?,
            included_count: row.get(10)?,
            filtered_count: row.get(11)?,
            missing_sources: parse_missing_sources(missing_raw),
        })
    })?;
    rows.collect()
}

/// 简报时间以 UTC 存储（SQLite datetime('now')），展示前统一转换为系统本地时间（东八区即北京时间）
fn db_utc_to_local(raw: &str) -> String {
    use chrono::TimeZone;
    chrono::NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S")
        .ok()
        .map(|naive| {
            chrono::Utc
                .from_utc_datetime(&naive)
                .with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|| raw.to_string())
}

/// 简报历史期数
pub fn list_briefs(
    conn: &Connection,
    task_id: Option<i64>,
    limit: u32,
) -> Result<Vec<BriefSummary>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT b.id, b.task_id, COALESCE(t.name, '情报简报'), b.status, b.created_at,
                    (SELECT COUNT(*) FROM brief_items bi WHERE bi.brief_id = b.id)
               FROM briefs b LEFT JOIN tasks t ON t.id = b.task_id
              WHERE (?1 IS NULL OR b.task_id = ?1)
              ORDER BY b.id DESC LIMIT ?2",
        )
        .map_err(|e| e.to_string())?;

    let rows = stmt
        .query_map(params![task_id, limit.clamp(1, 200) as i64], |row| {
            Ok(BriefSummary {
                id: row.get(0)?,
                task_id: row.get(1)?,
                task_name: row.get(2)?,
                status: row.get(3)?,
                created_at: db_utc_to_local(&row.get::<_, String>(4)?),
                item_count: row.get(5)?,
            })
        })
        .map_err(|e| e.to_string())?;

    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// 今日所有任务的合并简报（id 用 0 表示虚拟视图）
pub fn today_merged_brief(conn: &Connection) -> Result<Option<BriefView>, String> {
    let rows: Vec<(
        i64,
        Option<i64>,
        Option<i64>,
        String,
        String,
        Option<String>,
    )> = {
        let mut stmt = conn
            .prepare(
                "SELECT id, task_id, run_id, status, digest, missing_sources
                   FROM briefs
                  WHERE date(created_at, 'localtime') = date('now', 'localtime')
                  ORDER BY id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?
    };

    if rows.is_empty() {
        return Ok(None);
    }

    let multiple = rows.len() > 1;
    let mut key_points: Vec<String> = Vec::new();
    let mut sections: Vec<BriefSectionView> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let mut degraded = false;

    for (id, task_id, run_id, status, digest_text, missing_text) in rows {
        let view = build_brief_view(conn, id, task_id, run_id, status, digest_text, missing_text)?;
        for point in view.key_points {
            if !key_points.contains(&point) {
                key_points.push(point);
            }
        }
        for mut section in view.sections {
            if multiple {
                section.topic = format!("{} · {}", view.task_name, section.topic);
            }
            sections.push(section);
        }
        for source in view.missing_sources {
            if !missing.contains(&source) {
                missing.push(source);
            }
        }
        degraded |= view.degraded;
    }

    key_points.truncate(8);

    Ok(Some(BriefView {
        id: 0,
        task_id: None,
        task_name: "今日总览".to_string(),
        status: "ready".to_string(),
        created_at: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
        key_points,
        sections,
        missing_sources: missing,
        degraded,
        run_trace: Vec::new(),
    }))
}

fn load_run_trace(conn: &Connection, run_id: Option<i64>) -> Vec<crate::agent::RunProgress> {
    let Some(run_id) = run_id else {
        return Vec::new();
    };
    let raw: Option<String> = conn
        .query_row(
            "SELECT trace_json FROM runs WHERE id = ?1",
            params![run_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .ok()
        .flatten();
    raw.and_then(|text| serde_json::from_str::<Vec<crate::agent::RunProgress>>(&text).ok())
        .unwrap_or_default()
}

fn load_score_details(
    conn: &Connection,
    run_id: Option<i64>,
) -> Result<HashMap<i64, serde_json::Value>, String> {
    let Some(run_id) = run_id else {
        return Ok(HashMap::new());
    };
    let mut stmt = conn
        .prepare("SELECT item_id, score_detail FROM run_items WHERE run_id = ?1")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![run_id], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?))
        })
        .map_err(|e| e.to_string())?;

    let mut details = HashMap::new();
    for row in rows {
        let (item_id, detail) = row.map_err(|e| e.to_string())?;
        let value = detail
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .unwrap_or_else(|| serde_json::json!({}));
        details.insert(item_id, value);
    }
    Ok(details)
}

fn build_brief_view(
    conn: &Connection,
    id: i64,
    task_id: Option<i64>,
    run_id: Option<i64>,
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

    let details = load_score_details(conn, run_id)?;

    let mut all_ids = Vec::new();
    for section in &digest.sections {
        for item in &section.items {
            all_ids.push(item.id);
        }
    }
    let rows = items::get_by_ids(conn, &all_ids).map_err(|e| e.to_string())?;
    let by_id: HashMap<i64, items::ItemRow> = rows.into_iter().map(|r| (r.id, r)).collect();

    let mut sections = digest
        .sections
        .iter()
        .map(|section| BriefSectionView {
            topic: section.topic.clone(),
            items: section
                .items
                .iter()
                .filter_map(|ref_item| {
                    let row = by_id.get(&ref_item.id)?;
                    let detail = details
                        .get(&row.id)
                        .cloned()
                        .unwrap_or_else(|| serde_json::json!({}));
                    let related_links = related_links_for(conn, &detail).unwrap_or_default();
                    Some(BriefItemView {
                        id: row.id,
                        title: row.title.clone(),
                        url: row.url.clone(),
                        source: row.source.clone(),
                        author: row.author.clone(),
                        published_at: row.published_at.clone(),
                        summary: ref_item.summary.clone(),
                        relation: ref_item.relation.clone(),
                        score_detail: detail,
                        related_links,
                    })
                })
                .collect(),
        })
        .filter(|s| !s.items.is_empty())
        .collect::<Vec<_>>();

    // 手动恢复到本期的条目单独置顶展示
    let restored_ids: Vec<i64> = {
        let mut stmt = conn
            .prepare(
                "SELECT item_id FROM brief_items
                  WHERE brief_id = ?1 AND section = '手动恢复' ORDER BY item_id",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![id], |row| row.get::<_, i64>(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?
    };
    if !restored_ids.is_empty() {
        let restored_rows = items::get_by_ids(conn, &restored_ids).map_err(|e| e.to_string())?;
        let restored_map: HashMap<i64, items::ItemRow> =
            restored_rows.into_iter().map(|row| (row.id, row)).collect();
        let items = restored_ids
            .iter()
            .filter_map(|item_id| {
                let row = restored_map.get(item_id)?;
                let detail = details
                    .get(&row.id)
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                let related_links = related_links_for(conn, &detail).unwrap_or_default();
                Some(BriefItemView {
                    id: row.id,
                    title: row.title.clone(),
                    url: row.url.clone(),
                    source: row.source.clone(),
                    author: row.author.clone(),
                    published_at: row.published_at.clone(),
                    summary: row.snippet.clone(),
                    relation: "手动恢复到本期".to_string(),
                    score_detail: detail,
                    related_links,
                })
            })
            .collect::<Vec<_>>();
        if !items.is_empty() {
            sections.insert(
                0,
                BriefSectionView {
                    topic: "手动恢复".to_string(),
                    items,
                },
            );
        }
    }

    let created_at = conn
        .query_row(
            "SELECT created_at FROM briefs WHERE id = ?1",
            params![id],
            |row| row.get::<_, String>(0),
        )
        .map(|raw| db_utc_to_local(&raw))
        .unwrap_or_default();

    let run_trace = load_run_trace(conn, run_id);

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
        run_trace,
    })
}

/// 本期被过滤的条目
pub fn list_filtered_items(
    conn: &Connection,
    brief_id: i64,
) -> Result<Vec<FilteredItemView>, String> {
    let run_id: Option<Option<i64>> = conn
        .query_row(
            "SELECT run_id FROM briefs WHERE id = ?1",
            params![brief_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    let Some(Some(run_id)) = run_id else {
        return Ok(Vec::new());
    };

    let mut stmt = conn
        .prepare(
            "SELECT i.id, i.title, i.url, i.source, i.published_at,
                    COALESCE(ri.filter_reason, ''), ri.score_detail
               FROM run_items ri
               JOIN items i ON i.id = ri.item_id
              WHERE ri.run_id = ?1 AND ri.state = 'filtered'
              ORDER BY ri.score DESC, i.id",
        )
        .map_err(|e| e.to_string())?;

    let rows = stmt
        .query_map(params![run_id], |row| {
            let detail: Option<String> = row.get(6)?;
            Ok(FilteredItemView {
                id: row.get(0)?,
                title: row.get(1)?,
                url: row.get(2)?,
                source: row.get(3)?,
                published_at: row.get(4)?,
                reason: row.get(5)?,
                score_detail: detail
                    .and_then(|text| serde_json::from_str(&text).ok())
                    .unwrap_or_else(|| serde_json::json!({})),
            })
        })
        .map_err(|e| e.to_string())?;

    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// 把被过滤条目恢复到本期简报，置顶展示
pub fn restore_filtered_item(
    conn: &Connection,
    brief_id: i64,
    item_id: i64,
) -> Result<Option<BriefView>, String> {
    let run_id: Option<Option<i64>> = conn
        .query_row(
            "SELECT run_id FROM briefs WHERE id = ?1",
            params![brief_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if run_id.is_none() {
        return Err(format!("简报 #{brief_id} 不存在"));
    }

    conn.execute(
        "INSERT OR REPLACE INTO brief_items (brief_id, item_id, section, rank)
         VALUES (?1, ?2, '手动恢复', 0)",
        params![brief_id, item_id],
    )
    .map_err(|e| format!("恢复条目失败: {e}"))?;

    if let Some(Some(run_id)) = run_id {
        let _ = conn.execute(
            "UPDATE run_items SET state = 'included' WHERE run_id = ?1 AND item_id = ?2",
            params![run_id, item_id],
        );
    }

    crate::logging::info(&format!("手动恢复条目: brief={brief_id} item={item_id}"));
    get_brief(conn, brief_id)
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

fn score_item(
    item: &NewItem,
    keywords: &[String],
    extended_terms: &[String],
    prefs: &[crate::preferences::ActivePreference],
) -> (f64, serde_json::Value) {
    // 权威度排序：行业一手新闻/订阅源 > 深度搜索 > 学术论文（留 2 席精选，不压新闻） > 社区讨论
    let authority = match item.source.as_str() {
        "rss" => 0.94,
        "brightdata" => 0.93,
        "google_news" => 0.92,
        "tavily" | "exa" => 0.90,
        "arxiv" => 0.80,
        "zhihu_site" => 0.72,
        "zhihu_global" => 0.68,
        _ => 0.70,
    };

    // 按小时计算新鲜度：强化 24-48 小时内的时效优势，超过 3 天后明显衰减
    let freshness = match chrono::DateTime::parse_from_rfc3339(&item.published_at) {
        Ok(dt) => {
            let hours = (chrono::Utc::now() - dt.with_timezone(&chrono::Utc))
                .num_hours()
                .max(0) as f64;
            if hours <= 24.0 {
                1.0 - (hours / 24.0) * 0.08
            } else if hours <= 48.0 {
                0.92 - ((hours - 24.0) / 24.0) * 0.14
            } else {
                0.78 * (-(hours - 48.0) / 96.0).exp()
            }
        }
        Err(_) => 0.3,
    };

    let title_lower = item.title.to_lowercase();
    let text_lower = format!("{} {}", item.title, item.snippet).to_lowercase();
    let keyword_title_hits = keywords
        .iter()
        .filter(|k| !k.is_empty() && title_lower.contains(&k.to_lowercase()))
        .count();
    let keyword_text_hits = keywords
        .iter()
        .filter(|k| !k.is_empty() && text_lower.contains(&k.to_lowercase()))
        .count();
    let extended_title_hits = extended_terms
        .iter()
        .filter(|k| !k.is_empty() && title_lower.contains(&k.to_lowercase()))
        .count();
    let extended_text_hits = extended_terms
        .iter()
        .filter(|k| !k.is_empty() && text_lower.contains(&k.to_lowercase()))
        .count();

    // 原始关键词权重略高于扩展词（0.7），避免规划器拆出的宽泛词反客为主
    let relevance = ((keyword_text_hits as f64 + extended_text_hits as f64 * 0.7) / 3.0).min(1.0);
    let title_bonus =
        (((keyword_title_hits as f64 + extended_title_hits as f64 * 0.7) / 2.0).min(1.0)) * 0.3;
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

    // 二手综述/社区讨论标题轻量降分，不硬杀，防止二手长文把简短一手快讯挤出审校前 20 名
    let secondary_penalty = if SECONDARY_TITLE_PATTERNS
        .iter()
        .any(|pattern| title_lower.contains(pattern))
    {
        if matches!(item.source.as_str(), "zhihu_site" | "zhihu_global") {
            -0.16
        } else {
            -0.12
        }
    } else {
        0.0
    };

    // 知乎站点条目 external_id 为 content_id·votes·comments：点赞量做温和对数加成
    let votes_bonus = zhihu_votes_bonus(item);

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
        + secondary_penalty
        + votes_bonus
        + preference;

    (
        score,
        serde_json::json!({
            "authority": authority,
            "freshness": freshness,
            "relevance": relevance,
            "titleBonus": title_bonus,
            "titleHits": keyword_title_hits + extended_title_hits,
            "keywordHits": keyword_text_hits,
            "extendedHits": extended_text_hits,
            "quality": quality,
            "softPenalty": soft_penalty,
            "secondaryPenalty": secondary_penalty,
            "votesBonus": votes_bonus,
            "preference": preference,
        }),
    )
}

/// 从知乎条目的 external_id（content_id·votes·comments）解析点赞量，
/// 给予上限 0.08 的对数质量加成，不压倒权威度与相关性。
fn zhihu_votes_bonus(item: &NewItem) -> f64 {
    if !matches!(item.source.as_str(), "zhihu_site" | "zhihu_global") {
        return 0.0;
    }
    let Some(votes) = item
        .external_id
        .split('·')
        .nth(1)
        .and_then(|value| value.trim().parse::<f64>().ok())
    else {
        return 0.0;
    };
    if votes <= 0.0 {
        return 0.0;
    }
    ((1.0 + votes).ln() * 0.015).min(0.08)
}

const NEAR_DUP_THRESHOLD: f64 = 0.55;

/// 标题规范化后提取连续 2 字符切分集合（char bigrams）；标点与空白全部剔除。
fn title_bigrams(title: &str) -> HashSet<String> {
    let chars: Vec<char> = title
        .chars()
        .flat_map(|c| c.to_lowercase())
        .filter(|c| c.is_alphanumeric())
        .collect();
    if chars.len() < 2 {
        return chars.into_iter().map(|c| c.to_string()).collect();
    }
    chars.windows(2).map(|pair| pair.iter().collect()).collect()
}

fn jaccard_similarity(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let intersection = a.intersection(b).count() as f64;
    let union = a.union(b).count() as f64;
    if union == 0.0 {
        0.0
    } else {
        intersection / union
    }
}

/// 轻量级标题近重复聚类：输入按分数降序，相似度 ≥ 0.55 的条目归入同一簇，
/// 保留分数最高的一条为主候选，其余条目 id 追加到主候选的 detail["mergedIds"]。
/// 返回 (主候选列表, 被归并的次要条目)。
fn cluster_near_duplicates(
    candidates: Vec<crate::agent::Candidate>,
) -> (Vec<crate::agent::Candidate>, Vec<crate::agent::Candidate>) {
    let mut kept: Vec<crate::agent::Candidate> = Vec::new();
    // 主候选的 bigram 集合随主候选一起缓存，避免内层循环反复分词
    let mut kept_bigrams: Vec<HashSet<String>> = Vec::new();
    let mut merged_away: Vec<crate::agent::Candidate> = Vec::new();

    for candidate in candidates {
        let bigrams = title_bigrams(&candidate.item.title);
        let matched = kept_bigrams
            .iter()
            .position(|main| jaccard_similarity(&bigrams, main) >= NEAR_DUP_THRESHOLD);
        match matched {
            Some(index) => {
                let mut ids: Vec<i64> = kept[index]
                    .detail
                    .get("mergedIds")
                    .and_then(|value| value.as_array())
                    .map(|arr| arr.iter().filter_map(|v| v.as_i64()).collect())
                    .unwrap_or_default();
                if !ids.contains(&candidate.id) {
                    ids.push(candidate.id);
                }
                kept[index].detail["mergedIds"] = serde_json::json!(ids);
                merged_away.push(candidate);
            }
            None => {
                kept_bigrams.push(bigrams);
                kept.push(candidate);
            }
        }
    }

    (kept, merged_away)
}

/// 多源均衡配额采样：先为每个非空信源轮询保底名额（最多 3 轮，
/// 同时不超过 max_total / 信源数），再用剩余未选候选按全局 score 降序补满，
/// 避免弱相关信源平均分走高相关信源的名额，并保证最终批次按分数降序。
fn select_balanced_batch(
    candidates: Vec<crate::agent::Candidate>,
    max_total: usize,
) -> Vec<crate::agent::Candidate> {
    if max_total == 0 || candidates.is_empty() {
        return Vec::new();
    }
    // 组内保持输入顺序（输入已按 score 降序）；BTreeMap 让轮询顺序稳定可复现
    let mut groups: std::collections::BTreeMap<String, Vec<crate::agent::Candidate>> =
        std::collections::BTreeMap::new();
    for candidate in candidates {
        groups
            .entry(candidate.item.source.clone())
            .or_default()
            .push(candidate);
    }
    let sources: Vec<String> = groups.keys().cloned().collect();
    let source_count = sources.len().max(1);
    let quota_rounds = 3.min((max_total / source_count).max(1));

    // 当非论文候选充足（>= 10 条）时，限制 arXiv 最多占 4 个审校候选席位（供终审挑出 2 篇前沿论文），
    // 把绝大多数审校名额留给行业新闻与一手消息。
    let non_arxiv_total: usize = groups
        .iter()
        .filter(|(source, _)| source.as_str() != "arxiv")
        .map(|(_, list)| list.len())
        .sum();
    let arxiv_batch_cap: usize = if non_arxiv_total >= 10 { 4 } else { max_total };
    let mut arxiv_picked = 0usize;

    let mut selected: Vec<crate::agent::Candidate> = Vec::new();
    'quota: for round in 0..quota_rounds {
        for source in &sources {
            if selected.len() >= max_total {
                break 'quota;
            }
            if source == "arxiv" && arxiv_picked >= arxiv_batch_cap {
                continue;
            }
            if let Some(candidate) = groups.get(source).and_then(|list| list.get(round)) {
                if source == "arxiv" {
                    arxiv_picked += 1;
                }
                selected.push(candidate.clone());
            }
        }
    }

    // 保底名额抽完后，剩余名额按全局分数降序补齐
    if selected.len() < max_total {
        let chosen: HashSet<i64> = selected.iter().map(|c| c.id).collect();
        let mut rest: Vec<crate::agent::Candidate> = groups
            .into_values()
            .flatten()
            .filter(|c| !chosen.contains(&c.id))
            .collect();
        rest.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for candidate in rest {
            if selected.len() >= max_total {
                break;
            }
            if candidate.item.source == "arxiv" {
                if arxiv_picked >= arxiv_batch_cap {
                    continue;
                }
                arxiv_picked += 1;
            }
            selected.push(candidate);
        }
    }

    selected.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    selected
}

/// 把被近重复归并的次要条目写入 run_items 的已过滤列表。
fn mark_merged_duplicates(
    conn: &Connection,
    run_id: i64,
    merged: &[crate::agent::Candidate],
) -> usize {
    for candidate in merged {
        conn.execute(
            "INSERT OR REPLACE INTO run_items (run_id, item_id, score, score_detail, state, filter_reason)
             VALUES (?1, ?2, ?3, ?4, 'filtered', ?5)",
            params![
                run_id,
                candidate.id,
                candidate.score,
                candidate.detail.to_string(),
                "同事件近重复报道，已归并至主条目"
            ],
        )
        .ok();
    }
    merged.len()
}

/// 代码级防漏条校验：剔除模型编造的假 id 与跨分组重复 id（保留首次出现），
/// 补回所有被遗漏的真实 selected 条目（优先放入同 eventGroup 分组，否则「其他动态」），
/// 移除清理后变空的分组，确保精选条目 100% 呈现在简报中。
fn reconcile_brief_digest(
    mut digest: BriefDigest,
    selected: &[crate::agent::Candidate],
    fallback_topic: &str,
) -> BriefDigest {
    let valid: HashMap<i64, &crate::agent::Candidate> = selected
        .iter()
        .map(|candidate| (candidate.id, candidate))
        .collect();
    let catch_all_topic = {
        let topic = fallback_topic.trim();
        if topic.is_empty() {
            "其他动态".to_string()
        } else {
            topic.to_string()
        }
    };

    let mut seen: HashSet<i64> = HashSet::new();
    for section in &mut digest.sections {
        // 假 id 与跨分组重复 id 一并剔除，保留首次出现
        section
            .items
            .retain(|item| valid.contains_key(&item.id) && seen.insert(item.id));
        for item in &mut section.items {
            if let Some(candidate) = valid.get(&item.id).copied() {
                if item.summary.trim().is_empty() {
                    item.summary = brief_fallback_summary(candidate);
                }
                if item.relation.trim().is_empty() {
                    item.relation = brief_fallback_relation(candidate);
                }
            }
        }
    }
    digest.sections.retain(|section| !section.items.is_empty());
    // 非空但标题为空的保留分组统一回退为兜底标题，避免前端出现空分组名
    for section in &mut digest.sections {
        if section.topic.trim().is_empty() {
            section.topic = catch_all_topic.clone();
        }
    }

    for candidate in selected {
        if seen.contains(&candidate.id) {
            continue;
        }
        let event_group = candidate
            .detail
            .get("eventGroup")
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|group| !group.is_empty())
            .map(str::to_string);
        let item = llm::BriefItemRef {
            id: candidate.id,
            summary: brief_fallback_summary(candidate),
            relation: brief_fallback_relation(candidate),
        };
        let target = event_group.and_then(|group| {
            digest
                .sections
                .iter()
                .position(|section| section.topic == group)
        });
        match target {
            Some(index) => digest.sections[index].items.push(item),
            None => {
                if let Some(section) = digest
                    .sections
                    .iter_mut()
                    .find(|section| section.topic == catch_all_topic)
                {
                    section.items.push(item);
                } else {
                    digest.sections.push(llm::BriefSection {
                        topic: catch_all_topic.clone(),
                        items: vec![item],
                    });
                }
            }
        }
        seen.insert(candidate.id);
    }

    digest
}

fn brief_fallback_summary(candidate: &crate::agent::Candidate) -> String {
    let text = candidate.item.snippet.trim();
    if text.is_empty() {
        let chars: Vec<char> = candidate.item.title.chars().collect();
        return chars.iter().take(40).collect();
    }
    let chars: Vec<char> = text.chars().collect();
    if chars.len() > 80 {
        format!("{}…", chars[..80].iter().collect::<String>())
    } else {
        text.to_string()
    }
}

fn brief_fallback_relation(candidate: &crate::agent::Candidate) -> String {
    candidate
        .detail
        .get("recommendReason")
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|reason| !reason.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| "与本期关注重点相关".to_string())
}

fn fallback_digest(task_name: &str, selected: &[crate::agent::Candidate]) -> BriefDigest {
    let items = selected
        .iter()
        .map(|candidate| llm::BriefItemRef {
            id: candidate.id,
            summary: {
                let chars: Vec<char> = candidate.item.title.chars().collect();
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

    #[test]
    fn prefs_summary_keeps_negative_polarity() {
        let prefs = vec![
            crate::preferences::ActivePreference {
                kind: "keyword".to_string(),
                target: "大模型".to_string(),
                weight: 2.0,
            },
            crate::preferences::ActivePreference {
                kind: "keyword".to_string(),
                target: "政策".to_string(),
                weight: -3.0,
            },
            crate::preferences::ActivePreference {
                kind: "keyword".to_string(),
                target: "备案".to_string(),
                weight: -1.0,
            },
        ];
        let summary = format_prefs_summary(&prefs);
        assert!(
            summary.contains("【多推/偏好|权重+2.00】大模型"),
            "多推极性或权重丢失: {summary}"
        );
        assert!(
            summary.contains("【少推/避开|权重-3.00】政策"),
            "少推极性或权重丢失: {summary}"
        );
        assert!(
            summary.contains("【少推/避开|权重-1.00】备案"),
            "少推极性或权重丢失: {summary}"
        );
        // 负权重绝不能退化成光秃秃的关键词，否则规划器会反向理解
        assert!(
            !summary.contains("keyword:政策"),
            "不应再输出无极性格式: {summary}"
        );
    }

    #[test]
    fn prefs_summary_shows_decayed_weight_with_two_decimals() {
        let prefs = vec![
            crate::preferences::ActivePreference {
                kind: "rule".to_string(),
                target: "政策通稿".to_string(),
                weight: -0.08,
            },
            crate::preferences::ActivePreference {
                kind: "rule".to_string(),
                target: "一手基准测试".to_string(),
                weight: 0.2,
            },
        ];
        let summary = format_prefs_summary(&prefs);
        // 必须带两位小数，模型才能判断 |weight| < 0.15 的弱负偏好是否豁免
        assert!(
            summary.contains("【少推/避开|权重-0.08】政策通稿"),
            "{summary}"
        );
        assert!(
            summary.contains("【多推/偏好|权重+0.20】一手基准测试"),
            "{summary}"
        );
    }

    fn sample(title: &str, snippet: &str) -> NewItem {
        NewItem {
            source: "zhihu_site".to_string(),
            external_id: "test".to_string(),
            title: title.to_string(),
            url: "https://www.zhihu.com/question/1".to_string(),
            url_norm: "https://www.zhihu.com/question/1".to_string(),
            title_fp: crate::providers::fingerprint(title),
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

        let (plain_score, _) = score_item(&plain, &[], &[], &[]);
        let (promo_score, _) = score_item(&promo, &[], &[], &[]);
        assert!(
            (plain_score - promo_score - 0.15).abs() < 1e-9,
            "弱营销词应只扣 0.15 分，实际差值 {}",
            plain_score - promo_score
        );
    }

    fn candidate(id: i64, source: &str, title: &str, score: f64) -> crate::agent::Candidate {
        crate::agent::Candidate {
            item: NewItem {
                source: source.to_string(),
                external_id: format!("{id}·0·0"),
                title: title.to_string(),
                url: format!("https://example.com/{id}"),
                url_norm: format!("https://example.com/{id}"),
                title_fp: crate::providers::fingerprint(title),
                author: "tester".to_string(),
                published_at: "2026-11-22T08:00:00Z".to_string(),
                snippet: "用于测试的完整摘要内容，长度足够避免质量扣分，覆盖标题相关信息。"
                    .to_string(),
            },
            id,
            score,
            detail: serde_json::json!({}),
            enriched_text: None,
        }
    }

    #[test]
    fn cluster_near_duplicates_merges_similar_titles() {
        let candidates = vec![
            candidate(
                1,
                "tavily",
                "OpenAI 发布新一代大模型 GPT-5，性能大幅提升",
                0.9,
            ),
            candidate(2, "exa", "OpenAI 发布新一代大模型 GPT-5 性能大幅提升", 0.8),
            candidate(3, "tavily", "存储芯片价格持续上涨带动产业链扩产", 0.7),
        ];
        let (kept, merged) = cluster_near_duplicates(candidates);
        assert_eq!(kept.len(), 2, "两篇同事件报道应聚合成一个主候选");
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].id, 2, "次要条目应被归并");
        assert_eq!(
            kept[0].detail["mergedIds"],
            serde_json::json!([2]),
            "次要条目 id 应写入主候选 mergedIds"
        );
        assert_eq!(kept[0].id, 1, "保留初打分最高的主候选");
    }

    #[test]
    fn select_balanced_batch_reserves_quota_for_minor_sources() {
        let mut candidates: Vec<crate::agent::Candidate> = (0..10)
            .map(|i| {
                candidate(
                    i,
                    "tavily",
                    &format!("强源高分新闻 {i}"),
                    0.9 - i as f64 * 0.01,
                )
            })
            .collect();
        candidates.push(candidate(100, "arxiv", "其他信源的论文", 0.2));
        candidates.push(candidate(101, "rss", "订阅源文章", 0.1));

        let batch = select_balanced_batch(candidates, 5);
        assert_eq!(batch.len(), 5, "总数不得超过上限");
        assert!(
            batch.iter().any(|c| c.item.source == "arxiv"),
            "低分但其他信源的条目也应获得审校名额"
        );
        assert!(batch.iter().any(|c| c.item.source == "rss"));
    }

    #[test]
    fn select_balanced_batch_caps_weak_source_quota_and_sorts_by_score() {
        let mut candidates: Vec<crate::agent::Candidate> = (0..20)
            .map(|i| {
                candidate(
                    i,
                    "tavily",
                    &format!("强源高分新闻 {i}"),
                    0.9 - i as f64 * 0.01,
                )
            })
            .collect();
        for i in 0..20 {
            candidates.push(candidate(
                100 + i,
                "arxiv",
                &format!("弱源低分论文 {i}"),
                0.2 - i as f64 * 0.001,
            ));
        }

        let batch = select_balanced_batch(candidates, 8);
        assert_eq!(batch.len(), 8, "总数不得超过上限");
        let weak = batch.iter().filter(|c| c.item.source == "arxiv").count();
        assert_eq!(weak, 3, "弱源只拿保底轮数名额，不参与均分");
        let strong = batch.iter().filter(|c| c.item.source == "tavily").count();
        assert_eq!(strong, 5, "剩余名额按全局分数归还强源");
        assert!(
            batch.windows(2).all(|w| w[0].score >= w[1].score),
            "返回批次必须按分数降序排列"
        );
    }

    #[test]
    fn reconcile_brief_digest_filters_fake_and_backfills_selected() {
        let mut c1 = candidate(1, "tavily", "条目一", 0.9);
        c1.detail["recommendReason"] = serde_json::json!("覆盖核心扩产信号");
        let mut c3 = candidate(3, "exa", "条目三", 0.7);
        c3.detail["recommendReason"] = serde_json::json!("补充价格趋势");
        let selected = vec![
            c1,
            candidate(2, "rss", "条目二", 0.8),
            c3,
            candidate(4, "arxiv", "条目四", 0.6),
        ];

        let digest = BriefDigest {
            key_points: Vec::new(),
            sections: vec![
                llm::BriefSection {
                    topic: "半导体".to_string(),
                    items: vec![
                        llm::BriefItemRef {
                            id: 1,
                            summary: String::new(),
                            relation: String::new(),
                        },
                        llm::BriefItemRef {
                            id: 2,
                            summary: "模型摘要".to_string(),
                            relation: "模型关系".to_string(),
                        },
                    ],
                },
                llm::BriefSection {
                    topic: "重复分区".to_string(),
                    items: vec![
                        llm::BriefItemRef {
                            id: 2,
                            summary: "重复".to_string(),
                            relation: "重复".to_string(),
                        },
                        llm::BriefItemRef {
                            id: 999,
                            summary: "编造条目".to_string(),
                            relation: "假".to_string(),
                        },
                    ],
                },
            ],
        };

        let out = reconcile_brief_digest(digest, &selected, "其他动态");
        assert_eq!(out.sections.len(), 2, "空分组应被移除");
        assert_eq!(out.sections[0].topic, "半导体");
        assert_eq!(
            out.sections[0]
                .items
                .iter()
                .map(|item| item.id)
                .collect::<Vec<_>>(),
            vec![1, 2],
            "假 id 与跨分组重复 id 应被剔除"
        );
        assert!(
            !out.sections[0].items[0].summary.trim().is_empty(),
            "被遗漏条目的空摘要应回退为精简原摘要"
        );
        assert_eq!(out.sections[0].items[0].relation, "覆盖核心扩产信号");

        let catch_all = out
            .sections
            .iter()
            .find(|section| section.topic == "其他动态")
            .expect("应创建其他动态分组");
        assert_eq!(
            catch_all
                .items
                .iter()
                .map(|item| item.id)
                .collect::<Vec<_>>(),
            vec![3, 4],
            "模型遗漏的真实 selected 条目应自动补回"
        );
        assert_eq!(catch_all.items[0].relation, "补充价格趋势");
        assert_eq!(catch_all.items[1].relation, "与本期关注重点相关");

        let mut ids: Vec<i64> = out
            .sections
            .iter()
            .flat_map(|section| section.items.iter().map(|item| item.id))
            .collect();
        ids.sort_unstable();
        assert_eq!(ids, vec![1, 2, 3, 4], "精选条目必须 100% 覆盖且不重复");
    }

    #[test]
    fn select_balanced_batch_caps_total_when_single_source() {
        let candidates: Vec<crate::agent::Candidate> = (0..10)
            .map(|i| candidate(i, "tavily", &format!("单源新闻 {i}"), 0.9 - i as f64 * 0.01))
            .collect();
        let batch = select_balanced_batch(candidates, 4);
        assert_eq!(batch.len(), 4);
        assert!(batch.iter().all(|c| c.item.source == "tavily"));
    }

    fn memory_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("schema.sql")).unwrap();
        conn
    }

    #[test]
    fn list_recent_runs_aggregates_counts_and_brief() {
        let conn = memory_db();
        conn.execute("INSERT INTO tasks (name) VALUES ('日报A')", [])
            .unwrap();
        let task_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO runs (task_id, trigger, status, started_at, finished_at, error)
             VALUES (?1, 'scheduled', 'partial', '2026-05-01 10:00:00', '2026-05-01 10:00:12', '一个源超时')",
            params![task_id],
        )
        .unwrap();
        let run_id = conn.last_insert_rowid();
        for id in 101..=103 {
            conn.execute(
                "INSERT INTO items (id, source, title, url, url_norm) VALUES (?1, 'rss', ?2, ?3, ?4)",
                params![id, format!("t{id}"), format!("u{id}"), format!("u{id}")],
            )
            .unwrap();
        }
        for (item_id, state) in [(101_i64, "included"), (102, "filtered"), (103, "candidate")] {
            conn.execute(
                "INSERT INTO run_items (run_id, item_id, state) VALUES (?1, ?2, ?3)",
                params![run_id, item_id, state],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO briefs (trigger, task_id, run_id, status, digest, missing_sources)
             VALUES ('scheduled', ?1, ?2, 'ready', '{}', '[\"rss\"]')",
            params![task_id, run_id],
        )
        .unwrap();
        let brief_id = conn.last_insert_rowid();

        // 任务已删除的 run 也应展示为“已删除任务”
        conn.execute(
            "INSERT INTO runs (task_id, trigger, status) VALUES (NULL, 'manual', 'failed')",
            [],
        )
        .unwrap();

        let rows = list_recent_runs(&conn, 30).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].task_name, "已删除任务", "task_id 为空应回退占位名");
        let row = rows.iter().find(|row| row.id == run_id).unwrap();
        assert_eq!(row.task_name, "日报A");
        assert_eq!(row.trigger, "scheduled");
        assert_eq!(row.duration_secs, Some(12));
        assert_eq!(row.started_at, db_utc_to_local("2026-05-01 10:00:00"));
        assert_eq!(
            row.finished_at.as_deref(),
            Some(db_utc_to_local("2026-05-01 10:00:12").as_str())
        );
        assert_eq!(row.brief_id, Some(brief_id));
        assert_eq!(row.fetched_count, 3);
        assert_eq!(row.included_count, 1);
        assert_eq!(row.filtered_count, 1);
        assert_eq!(row.missing_sources, vec!["rss".to_string()]);
        assert_eq!(row.error.as_deref(), Some("一个源超时"));
    }

    #[test]
    fn list_recent_runs_clamps_limit() {
        let conn = memory_db();
        for _ in 0..3 {
            conn.execute(
                "INSERT INTO runs (trigger, status) VALUES ('manual', 'success')",
                [],
            )
            .unwrap();
        }
        assert_eq!(
            list_recent_runs(&conn, 0).unwrap().len(),
            1,
            "limit 至少为 1"
        );
        assert_eq!(list_recent_runs(&conn, 999).unwrap().len(), 3);
    }

    #[test]
    fn mark_run_failed_clears_running_status() {
        let db = Mutex::new(memory_db());
        let run_id = {
            let conn = db.lock().unwrap();
            conn.execute(
                "INSERT INTO runs (trigger, status) VALUES ('manual', 'running')",
                [],
            )
            .unwrap();
            conn.last_insert_rowid()
        };
        mark_run_failed(
            &db,
            run_id,
            "入库失败: 磁盘只读",
            "[{\"taskId\":1,\"step\":\"plan\",\"status\":\"done\",\"detail\":\"规划完成\"}]",
        );
        let conn = db.lock().unwrap();
        let (status, finished_at, error): (String, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT status, finished_at, error FROM runs WHERE id = ?1",
                params![run_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(status, "failed");
        assert!(finished_at.is_some(), "失败后应写入 finished_at");
        assert_eq!(error.as_deref(), Some("入库失败: 磁盘只读"));
        let loaded = load_run_trace(&conn, Some(run_id));
        assert_eq!(loaded.len(), 1, "失败运行也应持久化已记录的执行轨迹");
        assert_eq!(loaded[0].step, "plan");
    }

    fn seed_item(conn: &Connection, snippet: &str) -> i64 {
        let item = sample("一条用于测试的行业新闻标题", snippet);
        items::insert_many(conn, &[item.clone()]).unwrap();
        let _ = item;
        items::id_by_url_norm(conn, "https://www.zhihu.com/question/1")
            .unwrap()
            .unwrap()
    }

    #[test]
    fn restores_filtered_item_into_manual_section() {
        let conn = memory_db();
        let item_id = seed_item(&conn, "测试摘要内容足够长，用于通过基础过滤规则。");

        conn.execute(
            "INSERT INTO runs (task_id, trigger, status) VALUES (NULL, 'manual', 'success')",
            [],
        )
        .unwrap();
        let run_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO briefs (trigger, run_id, status, digest) VALUES ('manual', ?1, 'ready', ?2)",
            params![run_id, r#"{"keyPoints":[],"sections":[]}"#],
        )
        .unwrap();
        let brief_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO run_items (run_id, item_id, score, score_detail, state, filter_reason)
             VALUES (?1, ?2, 0.3, '{}', 'filtered', '标题党特征')",
            params![run_id, item_id],
        )
        .unwrap();

        let filtered = list_filtered_items(&conn, brief_id).unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].reason, "标题党特征");

        let view = restore_filtered_item(&conn, brief_id, item_id)
            .unwrap()
            .expect("简报应存在");
        assert_eq!(view.sections.len(), 1);
        assert_eq!(view.sections[0].topic, "手动恢复");
        assert_eq!(view.sections[0].items.len(), 1);
        assert!(list_filtered_items(&conn, brief_id).unwrap().is_empty());
    }

    #[test]
    fn today_overview_merges_generated_briefs() {
        let conn = memory_db();
        let item_id = seed_item(&conn, "测试摘要内容足够长，用于生成今日总览。");

        conn.execute(
            "INSERT INTO runs (task_id, trigger, status) VALUES (NULL, 'scheduled', 'success')",
            [],
        )
        .unwrap();
        let run_id = conn.last_insert_rowid();
        let digest = format!(
            r#"{{"keyPoints":["要点一"],"sections":[{{"topic":"行业动态","items":[{{"id":{item_id},"summary":"摘要","relation":"相关"}}]}}]}}"#
        );
        conn.execute(
            "INSERT INTO briefs (trigger, run_id, status, digest) VALUES ('scheduled', ?1, 'ready', ?2)",
            params![run_id, digest],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO run_items (run_id, item_id, score, score_detail, state)
             VALUES (?1, ?2, 0.8, '{\"authority\":0.85}', 'included')",
            params![run_id, item_id],
        )
        .unwrap();

        let merged = today_merged_brief(&conn).unwrap().expect("今日应有简报");
        assert_eq!(merged.task_name, "今日总览");
        assert_eq!(merged.key_points, vec!["要点一".to_string()]);
        assert_eq!(merged.sections[0].topic, "行业动态");
        assert!(
            merged.sections[0].items[0]
                .score_detail
                .get("authority")
                .is_some()
        );
    }

    #[test]
    fn running_task_guard_prevents_concurrent_acquire_and_releases_on_drop() {
        let task_a = 900_001;
        let task_b = 900_002;
        assert!(!is_task_running(task_a));
        assert!(!is_task_running(task_b));

        {
            let _guard_a = try_acquire_task(task_a).expect("首次获取 task_a 锁应成功");
            assert!(is_task_running(task_a));
            assert!(
                try_acquire_task(task_a).is_none(),
                "同一 task_id 重复获取应被拒绝"
            );

            let _guard_b = try_acquire_task(task_b).expect("不同 task_id 应允许并行获取");
            assert!(is_task_running(task_b));
        }

        assert!(!is_task_running(task_a), "Drop 后应自动释放 task_a 锁");
        assert!(!is_task_running(task_b), "Drop 后应自动释放 task_b 锁");
        assert!(try_acquire_task(task_a).is_some(), "释放后应可再次获取");
    }

    #[tokio::test]
    async fn run_task_rejects_duplicate_execution_without_creating_run_row() {
        let task_id = 900_003;
        let db = Mutex::new(memory_db());
        let cfg = LlmConfig {
            base_url: String::new(),
            api_key: String::new(),
            model: String::new(),
            fallbacks: Vec::new(),
        };
        let _guard = try_acquire_task(task_id).expect("预占锁应成功");

        let err = run_task(&db, &cfg, task_id, None, "manual")
            .await
            .expect_err("并发重复执行应直接报错拒绝");
        assert!(
            err.contains("正在执行中"),
            "错误信息应明确提示正在执行中: {err}"
        );

        let conn = db.lock().unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM runs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0, "被互斥拦截时不得创建重复 runs 记录");
    }

    #[test]
    fn score_item_prefers_primary_fresh_and_penalizes_secondary_titles() {
        let now = chrono::Utc::now();
        let fresh_ts = (now - chrono::Duration::hours(6)).to_rfc3339();
        let stale_ts = (now - chrono::Duration::days(6)).to_rfc3339();
        let keywords = vec!["HBM4".to_string()];

        let news_item = NewItem {
            source: "google_news".to_string(),
            external_id: "g1".to_string(),
            title: "三星宣布 HBM4 正式进入量产阶段".to_string(),
            url: "https://www.cls.cn/detail/1".to_string(),
            url_norm: "https://www.cls.cn/detail/1".to_string(),
            title_fp: "fp1".to_string(),
            author: "财联社".to_string(),
            published_at: fresh_ts.clone(),
            snippet: "三星电子今日发布公告，第六代高带宽内存 HBM4 良率达标并启动量产。".to_string(),
        };
        let zhihu_secondary = NewItem {
            source: "zhihu_site".to_string(),
            external_id: "z1".to_string(),
            title: "如何评价三星宣布 HBM4 量产？一文看懂存储芯片盘点".to_string(),
            url: "https://www.zhihu.com/question/1".to_string(),
            url_norm: "https://www.zhihu.com/question/1".to_string(),
            title_fp: "fp2".to_string(),
            author: "某答主".to_string(),
            published_at: fresh_ts,
            snippet: "本文汇总了各方对三星 HBM4 量产的观点与行业盘点整理。".to_string(),
        };
        let stale_news = NewItem {
            published_at: stale_ts,
            ..news_item.clone()
        };

        let (news_score, news_detail) = score_item(&news_item, &keywords, &[], &[]);
        let (zhihu_score, zhihu_detail) = score_item(&zhihu_secondary, &keywords, &[], &[]);
        let (stale_score, stale_detail) = score_item(&stale_news, &keywords, &[], &[]);

        assert!(news_score > zhihu_score, "一手新闻应高于二手社区综述");
        assert!(
            zhihu_detail["secondaryPenalty"].as_f64().unwrap() < 0.0,
            "二手综述标题应触发 secondaryPenalty"
        );
        assert_eq!(news_detail["secondaryPenalty"].as_f64().unwrap(), 0.0);
        assert!(
            news_detail["freshness"].as_f64().unwrap()
                > stale_detail["freshness"].as_f64().unwrap() + 0.5,
            "24h 内新鲜度应显著高于 6 天前旧闻"
        );
        assert!(news_score > stale_score);
    }

    #[test]
    fn should_trigger_round2_covers_multi_angle_gaps_even_when_full() {
        // 选满 10 条但缺失 3 个维度 -> 必须触发补搜
        assert!(should_trigger_round2(false, false, 10, 3, 0, false));
        // 选满 10 条且仅缺 1 个维度，社区占比受控（<=2）且无需溯源 -> 不必浪费补搜
        assert!(!should_trigger_round2(false, false, 10, 1, 1, false));
        // 选满 10 条且缺 1 个维度，但社区占 3 席 -> 触发补搜以一手内容替换社区席位
        assert!(should_trigger_round2(false, false, 10, 1, 3, false));
        // 选满 10 条无缺失维度但需要向上溯源 -> 触发补搜
        assert!(should_trigger_round2(false, false, 10, 0, 5, true));
        // 审校已降级或无可用源 -> 绝不触发
        assert!(!should_trigger_round2(true, false, 3, 3, 4, true));
        assert!(!should_trigger_round2(false, true, 3, 3, 4, true));
    }
}
