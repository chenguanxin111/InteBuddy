// 追踪清单数据库读写（1.3）。所有函数接收 &Connection，便于事务与单元测试。

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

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
    /// 该清单的 P0 条目数
    pub p0_count: i64,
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

fn map_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<WatchlistItemRow> {
    Ok(WatchlistItemRow {
        id: row.get("id")?,
        watchlist_id: row.get("watchlist_id")?,
        name: row.get("name")?,
        category: row.get("category")?,
        level: row.get("level")?,
        organizer: row.get("organizer")?,
        notes: row.get("notes")?,
        priority: row.get("priority")?,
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

const ITEM_COLUMNS: &str = "id, watchlist_id, name, category, level, organizer, notes, priority, triage_reason, state, estimated_window, estimated_month, exact_start_at, exact_deadline, verified_url, latest_update, last_checked_at, next_check_at, reminded_stage, created_at, updated_at";

/// 列出所有清单（含 P0/总条数统计）
pub fn list_watchlists(conn: &Connection) -> rusqlite::Result<Vec<WatchlistRow>> {
    let mut stmt = conn.prepare(
        "SELECT w.id, w.name, w.source_file, w.description, w.status, w.created_at,
                (SELECT COUNT(*) FROM watchlist_items i WHERE i.watchlist_id = w.id) AS item_count,
                (SELECT COUNT(*) FROM watchlist_items i WHERE i.watchlist_id = w.id AND i.priority = 'P0') AS p0_count
         FROM watchlists w ORDER BY w.id DESC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(WatchlistRow {
            id: row.get("id")?,
            name: row.get("name")?,
            source_file: row.get("source_file")?,
            description: row.get("description")?,
            status: row.get("status")?,
            created_at: row.get("created_at")?,
            p0_count: row.get("p0_count")?,
            item_count: row.get("item_count")?,
        })
    })?;
    rows.collect()
}

/// 读取某清单的全部条目
pub fn get_items(conn: &Connection, watchlist_id: i64) -> rusqlite::Result<Vec<WatchlistItemRow>> {
    let sql = format!(
        "SELECT {ITEM_COLUMNS} FROM watchlist_items WHERE watchlist_id = ?1 ORDER BY id ASC"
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
    items: &[ItemDraft],
) -> rusqlite::Result<i64> {
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO watchlists (name, source_file, description, status) VALUES (?1, ?2, ?3, 'active')",
        params![name, source_file, description],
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
    tx.execute(
        "INSERT INTO watchlist_items
         (watchlist_id, name, category, level, organizer, notes, priority, triage_reason,
          estimated_window, estimated_month, exact_start_at, exact_deadline, verified_url)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            watchlist_id,
            item.name,
            item.category,
            item.level,
            item.organizer,
            item.notes,
            item.priority.as_deref().unwrap_or("P1"),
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
    notes: Option<&str>,
    estimated_window: Option<&str>,
    verified_url: Option<&str>,
    triage_reason: Option<&str>,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE watchlist_items SET
            name = COALESCE(?1, name),
            priority = COALESCE(?2, priority),
            notes = COALESCE(?3, notes),
            estimated_window = COALESCE(?4, estimated_window),
            verified_url = COALESCE(?5, verified_url),
            triage_reason = COALESCE(?6, triage_reason),
            updated_at = datetime('now')
         WHERE id = ?7",
        params![
            name,
            priority,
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
    let tx = conn.unchecked_transaction()?;
    let mut count = 0;
    for id in item_ids {
        count += tx.execute(
            "UPDATE watchlist_items SET priority = ?1, updated_at = datetime('now') WHERE id = ?2",
            params![priority, id],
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

/// 到期批量核验的排序：URGENT > APPROACHING > P0 UNLOCATED > P1 UNLOCATED > CONFIRMED > DORMANT
const DUE_ORDER: &str = "CASE
        WHEN state = 'URGENT' THEN 0
        WHEN state = 'APPROACHING' THEN 1
        WHEN state = 'UNLOCATED' AND priority = 'P0' THEN 2
        WHEN state = 'UNLOCATED' THEN 3
        WHEN state = 'CONFIRMED' THEN 4
        WHEN state = 'DORMANT' THEN 5
        ELSE 6 END";

/// 取一批到期条目：P2 不排期、清单须 active、next_check_at 为空或已到期。
pub fn select_due_items(
    conn: &Connection,
    now: &str,
    limit: usize,
    watchlist_id: Option<i64>,
) -> rusqlite::Result<Vec<WatchlistItemRow>> {
    let sql = format!(
        "SELECT {ITEM_COLUMNS} FROM watchlist_items i
         WHERE i.priority != 'P2'
           AND EXISTS (SELECT 1 FROM watchlists w WHERE w.id = i.watchlist_id AND w.status = 'active')
           AND (i.next_check_at IS NULL OR i.next_check_at <= ?1)
           AND (?3 IS NULL OR i.watchlist_id = ?3)
         ORDER BY {DUE_ORDER}, i.next_check_at IS NOT NULL, i.next_check_at ASC, i.id ASC
         LIMIT ?2"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![now, limit as i64, watchlist_id], map_item)?;
    rows.collect()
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
            latest_update = '已滚动至下一年度周期，等待新公告',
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
         WHERE i.priority != 'P2'
           AND i.exact_deadline IS NOT NULL
           AND i.exact_deadline >= ?1 AND i.exact_deadline <= ?2
           AND EXISTS (SELECT 1 FROM watchlists w WHERE w.id = i.watchlist_id AND w.status = 'active')
         ORDER BY i.exact_deadline ASC, i.id ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![today, end], map_item)?;
    rows.collect()
}

/// 读取所有非 P2、清单 active 的条目，供调度器做纯本地日历刷新
pub fn list_active_items(conn: &Connection) -> rusqlite::Result<Vec<WatchlistItemRow>> {
    let sql = format!(
        "SELECT {ITEM_COLUMNS} FROM watchlist_items i
         WHERE i.priority != 'P2'
           AND EXISTS (SELECT 1 FROM watchlists w WHERE w.id = i.watchlist_id AND w.status = 'active')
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
            category: Some("学科竞赛".to_string()),
            level: Some("国家级".to_string()),
            organizer: None,
            notes: None,
            priority: Some(priority.to_string()),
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
            "校级认定竞赛",
            Some("名单.xlsx"),
            None,
            &[
                draft("蓝桥杯", "P0"),
                draft("挑战杯", "P1"),
                draft("某竞赛", "P0"),
            ],
        )
        .unwrap();
        let lists = list_watchlists(&conn).unwrap();
        assert_eq!(lists.len(), 1);
        assert_eq!(lists[0].id, id);
        assert_eq!(lists[0].item_count, 3);
        assert_eq!(lists[0].p0_count, 2);
        assert_eq!(lists[0].source_file.as_deref(), Some("名单.xlsx"));
    }

    #[test]
    fn items_crud_and_batch_priority() {
        let mut conn = mem_db();
        let id = create_with_items(&mut conn, "清单", None, None, &[draft("A", "P1")]).unwrap();
        let items = get_items(&conn, id).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].state, "UNLOCATED");
        assert_eq!(items[0].priority, "P1");
        assert_eq!(items[0].reminded_stage, 0);

        let item_id = items[0].id;
        update_item(
            &conn,
            item_id,
            Some("A改名"),
            Some("P2"),
            Some("备注"),
            Some("每年5月"),
            Some("https://example.com"),
            Some("新理由"),
        )
        .unwrap();
        let updated = get_item(&conn, item_id).unwrap().unwrap();
        assert_eq!(updated.name, "A改名");
        assert_eq!(updated.priority, "P2");
        assert_eq!(updated.verified_url.as_deref(), Some("https://example.com"));

        batch_update_priority(&conn, &[item_id], "P0").unwrap();
        assert_eq!(get_item(&conn, item_id).unwrap().unwrap().priority, "P0");

        // 手动新增单条
        add_item(&conn, id, &draft("B", "P2")).unwrap();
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
            &[draft("A", "P1"), draft("B", "P2")],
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
        let id = create_with_items(&mut conn, "清单", None, None, &[]).unwrap();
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
            &[
                draft("U", "P1"),  // URGENT
                draft("AP", "P0"), // APPROACHING
                draft("U0", "P0"), // P0 UNLOCATED
                draft("U1", "P1"), // P1 UNLOCATED
                draft("C", "P0"),  // CONFIRMED
                draft("D", "P1"),  // DORMANT
                draft("X", "P2"),  // P2 永不排期
                draft("F", "P0"),  // 未到期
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
        // 另一个暂停清单里的 P0 也必须被过滤
        let paused =
            create_with_items(&mut conn, "暂停清单", None, None, &[draft("P", "P0")]).unwrap();
        conn.execute(
            "UPDATE watchlists SET status = 'paused' WHERE id = ?1",
            params![paused],
        )
        .unwrap();

        let now = "2026-11-24 10:00:00";
        let first = select_due_items(&conn, now, 5, None).unwrap();
        let names: Vec<&str> = first.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["U", "AP", "U0", "U1", "C"]);

        let all = select_due_items(&conn, now, 20, None).unwrap();
        let all_names: Vec<&str> = all.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(all_names, vec!["U", "AP", "U0", "U1", "C", "D"]);
        assert!(!all_names.contains(&"X"), "P2 不应排期");
        assert!(!all_names.contains(&"F"), "未到期条目不应排期");
        assert!(!all_names.contains(&"P"), "暂停清单条目不应排期");

        // 按清单过滤
        let scoped = select_due_items(&conn, now, 20, Some(paused)).unwrap();
        assert!(scoped.is_empty());
    }

    #[test]
    fn rollover_item_resets_cycle_fields() {
        let mut conn = mem_db();
        let list = create_with_items(&mut conn, "清单", None, None, &[draft("A", "P1")]).unwrap();
        let id = get_items(&conn, list).unwrap()[0].id;
        conn.execute(
            "UPDATE watchlist_items SET
                exact_start_at = '2026-03-01', exact_deadline = '2026-03-15',
                reminded_stage = 7, latest_update = '2026 年报名已截止'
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
            Some("已滚动至下一年度周期，等待新公告")
        );
    }

    #[test]
    fn rollover_item_fills_month_from_hint() {
        let mut conn = mem_db();
        let list = create_with_items(&mut conn, "清单", None, None, &[draft("A", "P1")]).unwrap();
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
    fn upcoming_deadlines_filters_window_and_p2() {
        let mut conn = mem_db();
        let list = create_with_items(
            &mut conn,
            "清单",
            None,
            None,
            &[
                draft("近", "P0"),
                draft("中", "P0"),
                draft("远", "P0"),
                draft("过", "P0"),
                draft("P2", "P2"),
            ],
        )
        .unwrap();
        for (name, deadline) in [
            ("近", "2026-11-26"),
            ("中", "2026-12-04"),
            ("远", "2026-12-20"),
            ("过", "2026-11-01"),
            ("P2", "2026-11-27"),
        ] {
            conn.execute(
                "UPDATE watchlist_items SET exact_deadline = ?1 WHERE watchlist_id = ?2 AND name = ?3",
                params![deadline, list, name],
            )
            .unwrap();
        }

        let rows = upcoming_deadlines(&conn, "2026-11-24", "2026-12-08").unwrap();
        let names: Vec<&str> = rows.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["近", "中"]);
    }
}
