// 节点事件追踪引擎（1.3）：追踪清单的 AI 抽取、预分级与增删改查。
// 拆分为 extract（抽取/分块/JSON 容错）与 store（数据库读写）。

pub mod extract;
pub mod probe;
pub mod state_machine;
pub mod store;

use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

/// 抽取预览条目（前端可编辑）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewItem {
    pub name: String,
    pub category: Option<String>,
    pub level: Option<String>,
    pub organizer: Option<String>,
    pub notes: Option<String>,
    pub estimated_window: Option<String>,
    pub estimated_month: Option<i32>,
    /// focus（重点关注）/ normal（普通追踪）
    pub priority: String,
    /// true=按年循环的周期性事件，false=一次性节点
    #[serde(default = "default_true")]
    pub recurring: bool,
    pub triage_reason: Option<String>,
}

/// parse_watchlist_input 的返回结果
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParseResult {
    pub items: Vec<PreviewItem>,
    /// Agent 为这份清单推荐绑定的 RSS 源 ID 列表（可为空）
    #[serde(default)]
    pub recommended_rss_ids: Vec<i64>,
    /// 成功抽取的批次数
    pub batches_ok: usize,
    /// 失败的批次数
    pub batches_failed: usize,
    /// 是否使用了视觉模型（图片输入）
    pub used_vision: bool,
    /// 解析出的有效行数
    pub total_lines: usize,
}

/// 创建清单时的条目载荷（前端确认导入后提交）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemDraft {
    pub name: String,
    pub category: Option<String>,
    pub level: Option<String>,
    pub organizer: Option<String>,
    pub notes: Option<String>,
    pub priority: Option<String>,
    #[serde(default)]
    pub recurring: Option<bool>,
    pub triage_reason: Option<String>,
    pub estimated_window: Option<String>,
    pub estimated_month: Option<i32>,
    pub exact_start_at: Option<String>,
    pub exact_deadline: Option<String>,
    pub verified_url: Option<String>,
}

impl From<PreviewItem> for ItemDraft {
    fn from(p: PreviewItem) -> Self {
        Self {
            name: p.name,
            category: p.category,
            level: p.level,
            organizer: p.organizer,
            notes: p.notes,
            priority: Some(p.priority),
            recurring: Some(p.recurring),
            triage_reason: p.triage_reason,
            estimated_window: p.estimated_window,
            estimated_month: p.estimated_month,
            exact_start_at: None,
            exact_deadline: None,
            verified_url: None,
        }
    }
}

/// 对话历史中的一轮纯文本消息（去掉草稿体，避免 token 爆炸）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatTurn {
    pub role: String,
    pub text: String,
}

/// refine_watchlist_draft 的局部修改项
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftUpdate {
    pub index: usize,
    /// 可选：新分级；不填表示只改其它字段、保留原分级
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default)]
    pub triage_reason: Option<String>,
    /// 可选：修改备注
    #[serde(default)]
    pub notes: Option<String>,
    /// 可选：修改预计报名窗口
    #[serde(default)]
    pub estimated_window: Option<String>,
}

/// refine_watchlist_draft 返回：模型回复 + 局部补丁
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefineResult {
    pub reply: String,
    #[serde(default)]
    pub updates: Vec<DraftUpdate>,
    #[serde(default)]
    pub remove_indices: Vec<usize>,
}

// ---------- 1.3B 核验编排 ----------

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use chrono::{Datelike, Duration, Local, NaiveDate};
use rusqlite::Connection;

use crate::providers::ProviderConfig;
use crate::settings::LlmConfig;
use state_machine::{TimeInfo, parse_date};

/// 单条核验结果（返回给前端展示）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeOutcome {
    pub item_id: i64,
    pub state: String,
    pub next_check_at: Option<String>,
    pub estimated_month: Option<i32>,
    pub exact_deadline: Option<String>,
    pub verified_url: Option<String>,
    pub latest_update: Option<String>,
}

/// 读取某清单绑定的、且当前处于启用状态的 RSS 订阅源列表
pub fn bound_rss_feeds_for_watchlist(
    conn: &Connection,
    watchlist_id: i64,
) -> Vec<crate::providers::rss::RssFeed> {
    let ids = store::get_rss_feed_ids(conn, watchlist_id).unwrap_or_default();
    if ids.is_empty() {
        return Vec::new();
    }
    let enabled = crate::providers::rss::list_enabled(conn).unwrap_or_default();
    enabled
        .into_iter()
        .filter(|feed| ids.contains(&feed.id))
        .collect()
}

/// 批量摸底前一次性并发预拉该清单绑定的 RSS 源，批内 5 条共享内存匹配，避免重复请求
pub async fn prefetch_rss_pool(
    feeds: &[crate::providers::rss::RssFeed],
) -> Vec<crate::items::NewItem> {
    if feeds.is_empty() {
        return Vec::new();
    }
    let mut set = tokio::task::JoinSet::new();
    for feed in feeds.iter().cloned() {
        set.spawn(async move {
            crate::providers::rss::fetch_feed(&feed, &[], 30, None).await
        });
    }
    let mut pool = Vec::new();
    while let Some(joined) = set.join_next().await {
        if let Ok(Ok(mut list)) = joined {
            pool.append(&mut list);
        }
    }
    pool
}

/// 核验单条并落库：探测 → 状态机 → 非空覆盖写库。
pub async fn probe_and_persist(
    db: &Arc<Mutex<Connection>>,
    cfg: &LlmConfig,
    configs: &HashMap<String, ProviderConfig>,
    item: store::WatchlistItemRow,
) -> Result<ProbeOutcome, String> {
    probe_and_persist_with_rss_pool(db, cfg, configs, item, None).await
}

/// 支持批内共享 RSS 缓存的核验落库入口
pub async fn probe_and_persist_with_rss_pool(
    db: &Arc<Mutex<Connection>>,
    cfg: &LlmConfig,
    configs: &HashMap<String, ProviderConfig>,
    item: store::WatchlistItemRow,
    rss_pool: Option<&[crate::items::NewItem]>,
) -> Result<ProbeOutcome, String> {
    let today = Local::now().date_naive();
    let bound_feeds = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        bound_rss_feeds_for_watchlist(&conn, item.watchlist_id)
    };
    let fields =
        probe::probe_item(Some(db), cfg, configs, &bound_feeds, rss_pool, &item, today).await?;

    let old_month = parse_date(item.exact_deadline.as_deref()).map(|d| d.month() as i32);
    let estimated_month = fields.estimated_month.or(item.estimated_month);
    // 探测未返回新截止日时沿用旧值；UNLOCATED/DORMANT/APPROACHING 的往年旧截止日一律视为脏数据
    let old_deadline_is_stale = fields.exact_deadline.is_none()
        && matches!(item.state.as_str(), "UNLOCATED" | "DORMANT" | "APPROACHING")
        && parse_date(item.exact_deadline.as_deref())
            .map(|d| d < today)
            .unwrap_or(false);
    let effective_deadline = fields.exact_deadline.clone().or_else(|| {
        if old_deadline_is_stale {
            None
        } else {
            item.exact_deadline.clone()
        }
    });

    let info = TimeInfo {
        estimated_month,
        exact_deadline: effective_deadline.clone(),
        old_deadline_month: old_month,
        cancelled_this_year: fields.cancelled_this_year,
        just_probed: true,
        recurring: item.recurring,
    };
    let (new_state, next_check_at) =
        state_machine::next_state(today, &item.priority, &item.state, &info);

    // 官方延期使截止日回到 7 天外时重置提醒阶梯
    let new_deadline = parse_date(effective_deadline.as_deref());
    let reminded =
        state_machine::stage_after_new_deadline(today, new_deadline, item.reminded_stage);

    let checked_at = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    {
        let conn = db.lock().map_err(|e| e.to_string())?;
        store::apply_probe(
            &conn,
            item.id,
            fields.estimated_window.as_deref(),
            fields.estimated_month,
            fields.exact_start_at.as_deref(),
            fields.exact_deadline.as_deref(),
            fields.verified_url.as_deref(),
            fields.latest_update.as_deref(),
            &new_state,
            next_check_at.as_deref(),
            reminded,
            &checked_at,
            old_deadline_is_stale,
        )
        .map_err(|e| e.to_string())?;
    }

    Ok(ProbeOutcome {
        item_id: item.id,
        state: new_state,
        next_check_at,
        estimated_month,
        exact_deadline: effective_deadline,
        verified_url: fields.verified_url.or(item.verified_url),
        latest_update: fields.latest_update,
    })
}

/// 核验失败：按 now + 6h 退避（保留时分秒），绝不改动已有字段。
pub fn backoff_failed(db: &Arc<Mutex<Connection>>, item_id: i64) {
    let now = Local::now();
    let retry = (now + Duration::hours(6))
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let checked_at = now.format("%Y-%m-%d %H:%M:%S").to_string();
    if let Ok(conn) = db.lock() {
        let _ = store::mark_check_failed(&conn, item_id, &retry, &checked_at);
    }
}

/// 纯本地日历刷新：状态不变则保留原排期；所有关注度均参与。
pub fn refresh_schedule(db: &Arc<Mutex<Connection>>, today: NaiveDate) {
    let Ok(items) = (|| {
        let conn = db.lock().map_err(|e| e.to_string())?;
        store::list_active_items(&conn).map_err(|e| e.to_string())
    })() else {
        return;
    };

    for item in items {
        let deadline = parse_date(item.exact_deadline.as_deref());
        let old_month = deadline.map(|d| d.month() as i32);

        // 周期性事件超期 14 天自动滚动至下一年；一次性事件超期即归档不再滚动
        if item.state == "EXPIRED" && item.recurring {
            if let Some(d) = deadline {
                if (today - d).num_days() > 14 {
                    let month_hint = item.estimated_month.or(old_month);
                    let (state, next) =
                        state_machine::rollover_state(today, &item.priority, month_hint);
                    if let Ok(conn) = db.lock() {
                        let _ = store::rollover_item(
                            &conn,
                            item.id,
                            &state,
                            next.as_deref(),
                            month_hint,
                        );
                    }
                    continue;
                }
            }
        }

        let info = TimeInfo {
            estimated_month: item.estimated_month,
            exact_deadline: item.exact_deadline.clone(),
            old_deadline_month: old_month,
            cancelled_this_year: false,
            just_probed: false,
            recurring: item.recurring,
        };
        let (state, next) = state_machine::next_state(today, &item.priority, &item.state, &info);
        if state != item.state {
            if let Ok(conn) = db.lock() {
                let _ = store::update_schedule(&conn, item.id, &state, next.as_deref());
            }
        }
    }
}

/// 分批摸底结果
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchOutcome {
    pub total: usize,
    pub succeeded: usize,
    pub failed: usize,
    /// 本清单剩余待摸底/到期的条目数
    pub remaining_due: usize,
}

/// 手动改关注度后的排期同步：所有条目都持续追踪，按新关注度重算检查节拍。
pub fn apply_priority_schedule(
    conn: &Connection,
    item: &store::WatchlistItemRow,
    new_priority: &str,
) -> rusqlite::Result<()> {
    let today = Local::now().date_naive();
    let old_month = parse_date(item.exact_deadline.as_deref()).map(|d| d.month() as i32);
    let info = TimeInfo {
        estimated_month: item.estimated_month,
        exact_deadline: item.exact_deadline.clone(),
        old_deadline_month: old_month,
        cancelled_this_year: false,
        just_probed: false,
        recurring: item.recurring,
    };
    let (state, next) = state_machine::next_state(today, new_priority, &item.state, &info);
    store::update_schedule(conn, item.id, &state, next.as_deref())
}
