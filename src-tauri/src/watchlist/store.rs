// 追踪清单数据库读写（1.3）。所有函数接收 &Connection，便于事务与单元测试。

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::state_machine::normalize_priority;
use super::ItemDraft;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchlistRow {
    pub id: i64,
    pub name: String,
    pub source_file: Option<String>,
    pub description: Option<String>,
    pub status: String,
    pub created_at: String,
    /// 该清单绑定的 RSS 订阅源 ID 列表（空数组表示不走 RSS，直接用其他搜索源）
    #[serde(default)]
    pub rss_feed_ids: Vec<i64>,
    /// 该清单的重点关注条目数
    pub focus_count: i64,
    /// 该清单总条目数
    pub item_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchlistItemRow {
    pub id: i64,
    pub watchlist_id: i64,
    pub name: String,
    pub category: Option<String>,
    pub level: Option<String>,
    pub organizer: Option<String>,
    pub notes: Option<String>,
    pub priority: String,
    pub recurring: bool,
    pub triage_reason: Option<String>,
    pub state: String,
    pub estimated_window: Option<String>,
    pub estimated_month: Option<i32>,
    pub exact_start_at: Option<String>,
    pub exact_deadline: Option<String>,
    pub verified_url: Option<String>,
    pub latest_update: Option<String>,
    pub last_checked_at: Option<String>,
    pub next_check_at: Option<String>,
    pub reminded_stage: i32,
    pub created_at: String,
    pub updated_at: String,
}

fn parse_rss_ids(raw: Option<String>) -> Vec<i64> {
    raw.and_then(|s| serde_json::from_str::<Vec<i64>>(&s).ok())
        .unwrap_or_default()
}

fn map_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<WatchlistItemRow> {
    let raw_priority: String = row.get("priority")?;
    Ok(WatchlistItemRow {
        id: row.get("id")?,
        watchlist_id: row.get("watchlist_id")?,
        name: row.get("name")?,
        category: row.get("category")?,
        level: row.get("level")?,
        organizer: row.get("organizer")?,
        notes: row.get("notes")?,
        priority: normalize_priority(&raw_priority).to_string(),
        recurring: row.get::<_, i64>("recurring").unwrap_or(1) != 0,
        triage_reason: row.get("triage_reason")?,
        state: row.get("state")?,
        estimated_window: row.get("estimated_window")?,
        estimated_month: row.get("estimated_month")?,
        exact_start_at: row.get("exact_start_at")?,
        exact_deadline: row.get("exact_deadline")?,
        verified_url: row.get("verified_url")?,
        latest_update: row.get("latest_update")?,
        last_checked_at: row.get("last_checked_at")?,
        next_check_at: row.get("next_check_at")?,
        reminded_stage: row.get::<_, i64>("reminded_stage")? as i32,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

const ITEM_COLUMNS: &str = "id, watchlist_id, name, category, level, organizer, notes, priority, recurring, triage_reason, state, estimated_window, estimated_month, exact_start_at, exact_deadline, verified_url, latest_update, last_checked_at, next_check_at, reminded_stage, created_at, updated_at";

/// 列出所有清单（含重点关注/总条数与绑定 RSS 源）
pub fn list_watchlists(conn: &Connection) -> rusqlite::Result<Vec<WatchlistRow>> {
    let mut stmt = conn.prepare(
        "SELECT w.id, w.name, w.source_file, w.description, w.status, w.rss_feed_ids, w.created_at,
                (SELECT COUNT(*) FROM watchlist_items i WHERE i.watchlist_id = w.id) AS item_count,
                (SELECT COUNT(*) FROM watchlist_items i WHERE i.watchlist_id = w.id AND i.priority IN ('focus', 'P0')) AS focus_count
         FROM watchlists w ORDER BY w.id DESC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(WatchlistRow {
            id: row.get("id")?,
            name: row.get("name")?,
            source_file: row.get("source_file")?,
            description: row.get("description")?,
            status: row.get("status")?,
            rss_feed_ids: parse_rss_ids(row.get::<_, Option<String>>("rss_feed_ids")?),
            created_at: row.get("created_at")?,
            focus_count: row.get("focus_count")?,
            item_count: row.get("item_count")?,
        })
    })?;
    rows.collect()
}

/// 读取某清单绑定的 RSS 源 ID 列表
pub fn get_rss_feed_ids(conn: &Connection, watchlist_id: i64) -> rusqlite::Result<Vec<i64>> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT rss_feed_ids FROM watchlists WHERE id = ?1",
            params![watchlist_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten();
    Ok(parse_rss_ids(raw))
}

/// 更新某清单绑定的 RSS 源 ID 列表（保序去重）
pub fn update_rss_feed_ids(
    conn: &Connection,
    watchlist_id: i64,
    feed_ids: &[i64],
) -> rusqlite::Result<Vec<i64>> {
    let mut deduped: Vec<i64> = Vec::new();
    for &id in feed_ids {
        if id > 0 && !deduped.contains(&id) {
            deduped.push(id);
        }
    }
    let json = serde_json::to_string(&deduped).unwrap_or_else(|_| "[]".to_string());
    conn.execute(
        "UPDATE watchlists SET rss_feed_ids = ?1 WHERE id = ?2",
        params![json, watchlist_id],
    )?;
    Ok(deduped)
}

/// 判断清单是否仍存在且处于 active 状态（供后台批处理每批开始前校验）
pub fn is_watchlist_active(conn: &Connection, watchlist_id: i64) -> rusqlite::Result<bool> {
    let status: Option<String> = conn
        .query_row(
            "SELECT status FROM watchlists WHERE id = ?1",
            params![watchlist_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(status.as_deref() == Some("active"))
}

/// 读取某清单的全部条目（重点关注优先，同关注度按创建顺序）
pub fn get_items(conn: &Connection, watchlist_id: i64) -> rusqlite::Result<Vec<WatchlistItemRow>> {
    let sql = format!(
        "SELECT {ITEM_COLUMNS} FROM watchlist_items
         WHERE watchlist_id = ?1
         ORDER BY CASE WHEN priority IN ('focus', 'P0') THEN 0 ELSE 1 END, id ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![watchlist_id], map_item)?;
    rows.collect()
}

/// 单事务创建清单与全部条目
pub fn create_with_items(
    conn: &mut Connection,
    name: &str,
    source_file: Option<&str>,
    description: Option<&str>,
    rss_feed_ids: &[i64],
    items: &[ItemDraft],
) -> rusqlite::Result<i64> {
    let mut deduped_rss: Vec<i64> = Vec::new();
    for &id in rss_feed_ids {
        if id > 0 && !deduped_rss.contains(&id) {
            deduped_rss.push(id);
        }
    }
    let rss_json = serde_json::to_string(&deduped_rss).unwrap_or_else(|_| "[]".to_string());
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO watchlists (name, source_file, description, status, rss_feed_ids) VALUES (?1, ?2, ?3, 'active', ?4)",
        params![name, source_file, description, rss_json],
    )?;
    let watchlist_id = tx.last_insert_rowid();
    for item in items {
        insert_item_in_tx(&tx, watchlist_id, item)?;
    }
    tx.commit()?;
    Ok(watchlist_id)
}

fn insert_item_in_tx(
    tx: &rusqlite::Transaction<'_>,
    watchlist_id: i64,
    item: &ItemDraft,
) -> rusqlite::Result<i64> {
    let priority = normalize_priority(item.priority.as_deref().unwrap_or("normal"));
    let recurring = if item.recurring.unwrap_or(true) { 1 } else { 0 };
    tx.execute(
        "INSERT INTO watchlist_items
         (watchlist_id, name, category, level, organizer, notes, priority, recurring, triage_reason,
          estimated_window, estimated_month, exact_start_at, exact_deadline, verified_url)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            watchlist_id,
            item.name,
            item.category,
            item.level,
            item.organizer,
            item.notes,
            priority,
            recurring,
            item.triage_reason,
            item.estimated_window,
            item.estimated_month,
            item.exact_start_at,
            item.exact_deadline,
            item.verified_url,
        ],
    )?;
    Ok(tx.last_insert_rowid())
}

pub fn add_item(conn: &Connection, watchlist_id: i64, item: &ItemDraft) -> rusqlite::Result<i64> {
    let tx = conn.unchecked_transaction()?;
    let id = insert_item_in_tx(&tx, watchlist_id, item)?;
    tx.commit()?;
    Ok(id)
}

/// 删除清单（条目通过外键级联删除）
pub fn delete_watchlist(conn: &Connection, watchlist_id: i64) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM watchlists WHERE id = ?1",
        params![watchlist_id],
    )?;
    Ok(())
}

pub fn toggle_status(conn: &Connection, watchlist_id: i64) -> rusqlite::Result<String> {
    let current: String = conn.query_row(
        "SELECT status FROM watchlists WHERE id = ?1",
        params![watchlist_id],
        |row| row.get(0),
    )?;
    let next = if current == "active" {
        "paused"
    } else {
        "active"
    };
    conn.execute(
        "UPDATE watchlists SET status = ?1 WHERE id = ?2",
        params![next, watchlist_id],
    )?;
    Ok(next.to_string())
}

/// 更新单条条目（仅更新传入的字段，None 表示不动）
#[allow(clippy::too_many_arguments)]
pub fn update_item(
    conn: &Connection,
    item_id: i64,
    name: Option<&str>,
    priority: Option<&str>,
    recurring: Option<bool>,
    notes: Option<&str>,
    estimated_window: Option<&str>,
    verified_url: Option<&str>,
    triage_reason: Option<&str>,
) -> rusqlite::Result<()> {
    let norm_priority = priority.map(normalize_priority);
    let recurring_int = recurring.map(|v| if v { 1i64 } else { 0i64 });
    conn.execute(
        "UPDATE watchlist_items SET
            name = COALESCE(?1, name),
            priority = COALESCE(?2, priority),
            recurring = COALESCE(?3, recurring),
            notes = COALESCE(?4, notes),
            estimated_window = COALESCE(?5, estimated_window),
            verified_url = COALESCE(?6, verified_url),
            triage_reason = COALESCE(?7, triage_reason),
            updated_at = datetime('now')
         WHERE id = ?8",
        params![
            name,
            norm_priority,
            recurring_int,
            notes,
            estimated_window,
            verified_url,
            triage_reason,
            item_id
        ],
    )?;
    Ok(())
}

pub fn batch_update_priority(
    conn: &Connection,
    item_ids: &[i64],
    priority: &str,
) -> rusqlite::Result<usize> {
    let norm = normalize_priority(priority);
    let tx = conn.unchecked_transaction()?;
    let mut count = 0;
    for id in item_ids {
        count += tx.execute(
            "UPDATE watchlist_items SET priority = ?1, updated_at = datetime('now') WHERE id = ?2",
            params![norm, id],
        )?;
    }
    tx.commit()?;
    Ok(count)
}

pub fn delete_item(conn: &Connection, item_id: i64) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM watchlist_items WHERE id = ?1",
        params![item_id],
    )?;
    Ok(())
}

/// 取单条（供测试与详情）
pub fn get_item(conn: &Connection, item_id: i64) -> rusqlite::Result<Option<WatchlistItemRow>> {
    let sql = format!("SELECT {ITEM_COLUMNS} FROM watchlist_items WHERE id = ?1");
    conn.query_row(&sql, params![item_id], map_item).optional()
}

// ---------- 1.3B 到期查询与核验写库 ----------

/// 到期批量核验的排序：URGENT > APPROACHING > 重点关注 UNLOCATED > 普通 UNLOCATED > CONFIRMED > DORMANT
const DUE_ORDER: &str = "CASE
        WHEN state = 'URGENT' THEN 0
        WHEN state = 'APPROACHING' THEN 1
        WHEN state = 'UNLOCATED' AND priority IN ('focus', 'P0') THEN 2
        WHEN state = 'UNLOCATED' THEN 3
        WHEN state = 'CONFIRMED' THEN 4
        WHEN state = 'DORMANT' THEN 5
        ELSE 6 END";

/// 取一批到期条目：所有条目都参与追踪（重点关注优先）、清单须 active、next_check_at 为空或已到期。
pub fn select_due_items(
    conn: &Connection,
    now: &str,
    limit: usize,
    watchlist_id: Option<i64>,
) -> rusqlite::Result<Vec<WatchlistItemRow>> {
    let sql = format!(
        "SELECT {ITEM_COLUMNS} FROM watchlist_items i
         WHERE EXISTS (SELECT 1 FROM watchlists w WHERE w.id = i.watchlist_id AND w.status = 'active')
           AND (i.next_check_at IS NULL OR i.next_check_at <= ?1)
           AND (?3 IS NULL OR i.watchlist_id = ?3)
         ORDER BY {DUE_ORDER},
                  CASE WHEN i.priority IN ('focus', 'P0') THEN 0 ELSE 1 END,
                  i.next_check_at IS NOT NULL,
                  i.next_check_at ASC,
                  i.id ASC
         LIMIT ?2"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![now, limit as i64, watchlist_id], map_item)?;
    rows.collect()
}

/// 统计当前到期/待摸底条目总数（用于告知前端还剩多少项可继续摸底）
pub fn count_due_items(
    conn: &Connection,
    now: &str,
    watchlist_id: Option<i64>,
) -> rusqlite::Result<usize> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM watchlist_items i
         WHERE EXISTS (SELECT 1 FROM watchlists w WHERE w.id = i.watchlist_id AND w.status = 'active')
           AND (i.next_check_at IS NULL OR i.next_check_at <= ?1)
           AND (?2 IS NULL OR i.watchlist_id = ?2)",
        params![now, watchlist_id],
        |row| row.get(0),
    )?;
    Ok(count.max(0) as usize)
}

/// 核验成功写库：非空覆盖、空值保留旧值。state / next_check_at / reminded_stage 由状态机给出。
/// clear_stale 为 true 时强制清空 exact_start_at / exact_deadline（清理往年脏日期）。
#[allow(clippy::too_many_arguments)]
pub fn apply_probe(
    conn: &Connection,
    item_id: i64,
    estimated_window: Option<&str>,
    estimated_month: Option<i32>,
    exact_start_at: Option<&str>,
    exact_deadline: Option<&str>,
    verified_url: Option<&str>,
    latest_update: Option<&str>,
    state: &str,
    next_check_at: Option<&str>,
    reminded_stage: i32,
    checked_at: &str,
    clear_stale: bool,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE watchlist_items SET
            estimated_window = COALESCE(?1, estimated_window),
            estimated_month  = COALESCE(?2, estimated_month),
            exact_start_at   = CASE WHEN ?12 = 1 THEN NULL ELSE COALESCE(?3, exact_start_at) END,
            exact_deadline   = CASE WHEN ?12 = 1 THEN NULL ELSE COALESCE(?4, exact_deadline) END,
            verified_url     = COALESCE(?5, verified_url),
            latest_update    = COALESCE(?6, latest_update),
            state            = ?7,
            next_check_at    = ?8,
            reminded_stage   = ?9,
            last_checked_at  = ?10,
            updated_at       = datetime('now')
         WHERE id = ?11",
        params![
            estimated_window,
            estimated_month,
            exact_start_at,
            exact_deadline,
            verified_url,
            latest_update,
            state,
            next_check_at,
            reminded_stage,
            checked_at,
            item_id,
            clear_stale as i32
        ],
    )?;
    Ok(())
}

/// 核验失败退避：仅推后下次核验时间，绝不改动已有字段
pub fn mark_check_failed(
    conn: &Connection,
    item_id: i64,
    retry_at: &str,
    checked_at: &str,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE watchlist_items SET
            next_check_at = ?1,
            last_checked_at = ?2,
            updated_at = datetime('now')
         WHERE id = ?3",
        params![retry_at, checked_at, item_id],
    )?;
    Ok(())
}

/// 仅更新排期与状态（用于纯日历刷新，不联网）
pub fn update_schedule(
    conn: &Connection,
    item_id: i64,
    state: &str,
    next_check_at: Option<&str>,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE watchlist_items SET state = ?1, next_check_at = ?2, updated_at = datetime('now')
         WHERE id = ?3",
        params![state, next_check_at, item_id],
    )?;
    Ok(())
}

/// 更新提醒阶梯
pub fn set_reminded_stage(conn: &Connection, item_id: i64, stage: i32) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE watchlist_items SET reminded_stage = ?1, updated_at = datetime('now') WHERE id = ?2",
        params![stage, item_id],
    )?;
    Ok(())
}

/// 滚动至下一周期：保留/补齐月份与官网链接，清空精确日期，重置提醒
pub fn rollover_item(
    conn: &Connection,
    item_id: i64,
    state: &str,
    next_check_at: Option<&str>,
    estimated_month: Option<i32>,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE watchlist_items SET
            estimated_month = COALESCE(?1, estimated_month),
            exact_start_at = NULL,
            exact_deadline = NULL,
            latest_update = '已滚动至下一周期，等待最新公告',
            state = ?2,
            next_check_at = ?3,
            reminded_stage = 0,
            updated_at = datetime('now')
         WHERE id = ?4",
        params![estimated_month, state, next_check_at, item_id],
    )?;
    Ok(())
}

/// 未来 N 天内即将截止的条目（供今日总览倒计时）
pub fn upcoming_deadlines(
    conn: &Connection,
    today: &str,
    end: &str,
) -> rusqlite::Result<Vec<WatchlistItemRow>> {
    let sql = format!(
        "SELECT {ITEM_COLUMNS} FROM watchlist_items i
         WHERE i.exact_deadline IS NOT NULL
           AND i.exact_deadline >= ?1 AND i.exact_deadline <= ?2
           AND EXISTS (SELECT 1 FROM watchlists w WHERE w.id = i.watchlist_id AND w.status = 'active')
         ORDER BY i.exact_deadline ASC, i.id ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![today, end], map_item)?;
    rows.collect()
}

/// 读取所有分级、清单 active 的条目，供调度器做纯本地日历刷新
pub fn list_active_items(conn: &Connection) -> rusqlite::Result<Vec<WatchlistItemRow>> {
    let sql = format!(
        "SELECT {ITEM_COLUMNS} FROM watchlist_items i
         WHERE EXISTS (SELECT 1 FROM watchlists w WHERE w.id = i.watchlist_id AND w.status = 'active')
         ORDER BY i.id ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], map_item)?;
    rows.collect()
}

/// 读取所有 active 清单下的全部条目（含 P2），供 Agent 只读查询使用
pub fn list_all_active_items(conn: &Connection) -> rusqlite::Result<Vec<WatchlistItemRow>> {
    let sql = format!(
        "SELECT {ITEM_COLUMNS} FROM watchlist_items i
         WHERE EXISTS (SELECT 1 FROM watchlists w WHERE w.id = i.watchlist_id AND w.status = 'active')
         ORDER BY i.id ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], map_item)?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../schema.sql")).unwrap();
        conn
    }

    fn draft(name: &str, priority: &str) -> ItemDraft {
        ItemDraft {
            name: name.to_string(),
            category: Some("学术会议".to_string()),
            level: Some("顶会".to_string()),
            organizer: None,
            notes: None,
            priority: Some(priority.to_string()),
            recurring: Some(true),
            triage_reason: Some("测试理由".to_string()),
            estimated_window: Some("每年3月".to_string()),
            estimated_month: Some(3),
            exact_start_at: None,
            exact_deadline: None,
            verified_url: None,
        }
    }

    #[test]
    fn create_and_list_watchlists_with_counts() {
        let mut conn = mem_db();
        let id = create_with_items(
            &mut conn,
            "年度重要节点",
            Some("名单.xlsx"),
            None,
            &[1, 3, 1],
            &[
                draft("NeurIPS", "focus"),
                draft("某行业峰会", "normal"),
                draft("某关键发布", "P0"),
            ],
        )
        .unwrap();
        let lists = list_watchlists(&conn).unwrap();
        assert_eq!(lists.len(), 1);
        assert_eq!(lists[0].id, id);
        assert_eq!(lists[0].item_count, 3);
        assert_eq!(lists[0].focus_count, 2);
        assert_eq!(lists[0].rss_feed_ids, vec![1, 3]);
        assert_eq!(lists[0].source_file.as_deref(), Some("名单.xlsx"));
    }

    #[test]
    fn items_crud_and_batch_priority() {
        let mut conn = mem_db();
        let id =
            create_with_items(&mut conn, "清单", None, None, &[], &[draft("A", "normal")]).unwrap();
        let items = get_items(&conn, id).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].state, "UNLOCATED");
        assert_eq!(items[0].priority, "normal");
        assert!(items[0].recurring);
        assert_eq!(items[0].reminded_stage, 0);

        let item_id = items[0].id;
        update_item(
            &conn,
            item_id,
            Some("A改名"),
            Some("focus"),
            Some(false),
            Some("备注"),
            Some("每年5月"),
            Some("https://example.com"),
            Some("新理由"),
        )
        .unwrap();
        let updated = get_item(&conn, item_id).unwrap().unwrap();
        assert_eq!(updated.name, "A改名");
        assert_eq!(updated.priority, "focus");
        assert!(!updated.recurring);
        assert_eq!(updated.verified_url.as_deref(), Some("https://example.com"));

        batch_update_priority(&conn, &[item_id], "normal").unwrap();
        assert_eq!(get_item(&conn, item_id).unwrap().unwrap().priority, "normal");

        // 手动新增单条
        add_item(&conn, id, &draft("B", "focus")).unwrap();
        assert_eq!(get_items(&conn, id).unwrap().len(), 2);

        delete_item(&conn, item_id).unwrap();
        assert_eq!(get_items(&conn, id).unwrap().len(), 1);
    }

    #[test]
    fn delete_watchlist_cascades_items() {
        let mut conn = mem_db();
        let id = create_with_items(
            &mut conn,
            "清单",
            None,
            None,
            &[],
            &[draft("A", "normal"), draft("B", "focus")],
        )
        .unwrap();
        delete_watchlist(&conn, id).unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM watchlist_items", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn toggle_status_switches() {
        let mut conn = mem_db();
        let id = create_with_items(&mut conn, "清单", None, None, &[], &[]).unwrap();
        assert_eq!(toggle_status(&conn, id).unwrap(), "paused");
        assert_eq!(toggle_status(&conn, id).unwrap(), "active");
    }

    #[test]
    fn select_due_items_respects_limit_filter_and_order() {
        let mut conn = mem_db();
        let list = create_with_items(
            &mut conn,
            "主清单",
            None,
            None,
            &[],
            &[
                draft("U", "normal"),  // URGENT
                draft("AP", "focus"),  // APPROACHING
                draft("U0", "focus"),  // 重点关注 UNLOCATED
                draft("U1", "normal"), // 普通 UNLOCATED
                draft("C", "focus"),   // CONFIRMED
                draft("D", "normal"),  // DORMANT
                draft("X", "normal"),  // 普通仍持续追踪
                draft("F", "focus"),   // 未到期
            ],
        )
        .unwrap();
        for (name, state) in [
            ("U", "URGENT"),
            ("AP", "APPROACHING"),
            ("C", "CONFIRMED"),
            ("D", "DORMANT"),
        ] {
            conn.execute(
                "UPDATE watchlist_items SET state = ?1 WHERE watchlist_id = ?2 AND name = ?3",
                params![state, list, name],
            )
            .unwrap();
        }
        conn.execute(
            "UPDATE watchlist_items SET next_check_at = '2026-12-01 00:00:00'
             WHERE watchlist_id = ?1 AND name = 'F'",
            params![list],
        )
        .unwrap();
        // 另一个暂停清单里的条目也必须被过滤
        let paused =
            create_with_items(&mut conn, "暂停清单", None, None, &[], &[draft("P", "focus")])
                .unwrap();
        conn.execute(
            "UPDATE watchlists SET status = 'paused' WHERE id = ?1",
            params![paused],
        )
        .unwrap();

        let now = "2026-11-24 10:00:00";
        let first = select_due_items(&conn, now, 5, None).unwrap();
        let names: Vec<&str> = first.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["U", "AP", "U0", "U1", "X"]);

        let all = select_due_items(&conn, now, 20, None).unwrap();
        let all_names: Vec<&str> = all.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(all_names, vec!["U", "AP", "U0", "U1", "X", "C", "D"]);
        assert!(all_names.contains(&"X"), "普通条目也必须参与排期");
        assert!(!all_names.contains(&"F"), "未到期条目不应排期");
        assert!(!all_names.contains(&"P"), "暂停清单条目不应排期");

        // 按清单过滤
        let scoped = select_due_items(&conn, now, 20, Some(paused)).unwrap();
        assert!(scoped.is_empty());
    }

    #[test]
    fn rollover_item_resets_cycle_fields() {
        let mut conn = mem_db();
        let list =
            create_with_items(&mut conn, "清单", None, None, &[], &[draft("A", "normal")]).unwrap();
        let id = get_items(&conn, list).unwrap()[0].id;
        conn.execute(
            "UPDATE watchlist_items SET
                exact_start_at = '2026-03-01', exact_deadline = '2026-03-15',
                reminded_stage = 7, latest_update = '2026 年已截止'
             WHERE id = ?1",
            params![id],
        )
        .unwrap();

        rollover_item(&conn, id, "DORMANT", Some("2027-02-01 00:00:00"), Some(3)).unwrap();
        let item = get_item(&conn, id).unwrap().unwrap();
        assert_eq!(item.state, "DORMANT");
        assert_eq!(item.exact_start_at, None);
        assert_eq!(item.exact_deadline, None);
        assert_eq!(item.reminded_stage, 0);
        assert_eq!(item.estimated_month, Some(3));
        assert_eq!(item.next_check_at.as_deref(), Some("2027-02-01 00:00:00"));
        assert_eq!(
            item.latest_update.as_deref(),
            Some("已滚动至下一周期，等待最新公告")
        );
    }

    #[test]
    fn rollover_item_fills_month_from_hint() {
        let mut conn = mem_db();
        let list =
            create_with_items(&mut conn, "清单", None, None, &[], &[draft("A", "normal")]).unwrap();
        let id = get_items(&conn, list).unwrap()[0].id;
        conn.execute(
            "UPDATE watchlist_items SET estimated_month = NULL WHERE id = ?1",
            params![id],
        )
        .unwrap();

        rollover_item(&conn, id, "DORMANT", None, Some(5)).unwrap();
        assert_eq!(
            get_item(&conn, id).unwrap().unwrap().estimated_month,
            Some(5)
        );
    }

    #[test]
    fn upcoming_deadlines_includes_both_focus_and_normal() {
        let mut conn = mem_db();
        let list = create_with_items(
            &mut conn,
            "清单",
            None,
            None,
            &[],
            &[
                draft("近", "focus"),
                draft("中", "focus"),
                draft("远", "focus"),
                draft("过", "focus"),
                draft("普通", "normal"),
            ],
        )
        .unwrap();
        for (name, deadline) in [
            ("近", "2026-11-26"),
            ("中", "2026-12-04"),
            ("远", "2026-12-20"),
            ("过", "2026-11-01"),
            ("普通", "2026-11-27"),
        ] {
            conn.execute(
                "UPDATE watchlist_items SET exact_deadline = ?1 WHERE watchlist_id = ?2 AND name = ?3",
                params![deadline, list, name],
            )
            .unwrap();
        }

        let rows = upcoming_deadlines(&conn, "2026-11-24", "2026-12-08").unwrap();
        let names: Vec<&str> = rows.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["近", "普通", "中"]);
    }
}
