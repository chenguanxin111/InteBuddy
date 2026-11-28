// 情报条目的入库与查询

use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde::Serialize;

/// 待入库的规范化条目
#[derive(Debug, Clone)]
pub struct NewItem {
    pub source: String,
    pub external_id: String,
    pub title: String,
    pub url: String,
    pub url_norm: String,
    pub title_fp: String,
    pub author: String,
    pub published_at: String,
    pub snippet: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemRow {
    pub id: i64,
    pub source: String,
    pub title: String,
    pub url: String,
    pub author: String,
    pub published_at: String,
    pub snippet: String,
}

/// 批量入库，返回新增条数。
/// 去重规则：链接规范化后相同，或标题指纹相同，视为已存在，直接跳过。
pub fn insert_many(conn: &Connection, items: &[NewItem]) -> rusqlite::Result<usize> {
    let mut inserted = 0;

    for item in items {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM items WHERE url_norm = ?1 OR title_fp = ?2)",
            params![item.url_norm, item.title_fp],
            |row| row.get(0),
        )?;

        if exists {
            continue;
        }

        conn.execute(
            "INSERT INTO items
               (source, external_id, title, url, url_norm, title_fp, author, published_at, snippet)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                item.source,
                item.external_id,
                item.title,
                item.url,
                item.url_norm,
                item.title_fp,
                item.author,
                item.published_at,
                item.snippet
            ],
        )?;
        inserted += 1;
    }

    Ok(inserted)
}

pub fn list(conn: &Connection, limit: u32) -> rusqlite::Result<Vec<ItemRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, source, title, url, author, published_at, snippet
           FROM items
          ORDER BY published_at DESC, id DESC
          LIMIT ?1",
    )?;

    let rows = stmt.query_map(params![limit.min(200)], |row| {
        Ok(ItemRow {
            id: row.get(0)?,
            source: row.get(1)?,
            title: row.get(2)?,
            url: row.get(3)?,
            author: row.get(4)?,
            published_at: row.get(5)?,
            snippet: row.get(6)?,
        })
    })?;

    rows.collect()
}

pub fn count(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("SELECT COUNT(*) FROM items", [], |row| row.get(0))
}

pub fn id_by_url_norm(conn: &Connection, url_norm: &str) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT id FROM items WHERE url_norm = ?1",
        params![url_norm],
        |row| row.get(0),
    )
    .optional()
}

pub fn get_by_ids(conn: &Connection, ids: &[i64]) -> rusqlite::Result<Vec<ItemRow>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT id, source, title, url, author, published_at, snippet
           FROM items WHERE id IN ({placeholders})"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(ids.iter()), |row| {
        Ok(ItemRow {
            id: row.get(0)?,
            source: row.get(1)?,
            title: row.get(2)?,
            url: row.get(3)?,
            author: row.get(4)?,
            published_at: row.get(5)?,
            snippet: row.get(6)?,
        })
    })?;
    rows.collect()
}

/// 该条目是否在最近 days 天内已经进入过任何一份简报。
/// 跨期去重用：同一任务连续执行时，不让旧内容重复推送。
pub fn pushed_within_days(
    conn: &Connection,
    url_norm: &str,
    title_fp: &str,
    days: i64,
) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(
            SELECT 1
              FROM brief_items bi
              JOIN items i ON i.id = bi.item_id
              JOIN briefs b ON b.id = bi.brief_id
             WHERE (i.url_norm = ?1 OR i.title_fp = ?2)
               AND b.created_at >= datetime('now', ?3)
        )",
        params![url_norm, title_fp, format!("-{} days", days.max(1))],
        |row| row.get(0),
    )
}

/// 该条目在最近 days 天内是否已经进入过指定任务的简报。
/// 按任务隔离去重：A 任务推送过的内容不会误杀 B 任务同样高度相关的条目。
pub fn pushed_within_days_for_task(
    conn: &Connection,
    task_id: i64,
    url_norm: &str,
    title_fp: &str,
    days: i64,
) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(
            SELECT 1
              FROM brief_items bi
              JOIN items i ON i.id = bi.item_id
              JOIN briefs b ON b.id = bi.brief_id
             WHERE b.task_id = ?1
               AND (i.url_norm = ?2 OR i.title_fp = ?3)
               AND b.created_at >= datetime('now', ?4)
        )",
        params![
            task_id,
            url_norm,
            title_fp,
            format!("-{} days", days.max(1))
        ],
        |row| row.get(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("schema.sql")).unwrap();
        conn
    }

    fn sample(url: &str, title: &str) -> NewItem {
        NewItem {
            source: "arxiv".to_string(),
            external_id: "test".to_string(),
            title: title.to_string(),
            url: url.to_string(),
            url_norm: crate::providers::normalize_url(url),
            title_fp: crate::providers::fingerprint(title),
            author: "tester".to_string(),
            published_at: "2026-11-20T00:00:00Z".to_string(),
            snippet: String::new(),
        }
    }

    #[test]
    fn dedupes_by_normalized_url_and_title() {
        let conn = memory_db();

        assert_eq!(
            insert_many(&conn, &[sample("https://a.com/1", "Paper A")]).unwrap(),
            1
        );
        // 同一链接，仅多了跟踪参数
        assert_eq!(
            insert_many(&conn, &[sample("https://a.com/1?utm_source=x", "Paper A2")]).unwrap(),
            0
        );
        // 不同链接但标题相同
        assert_eq!(
            insert_many(&conn, &[sample("https://b.com/2", "Paper, A!")]).unwrap(),
            0
        );
        // 全新内容
        assert_eq!(
            insert_many(&conn, &[sample("https://c.com/3", "Paper B")]).unwrap(),
            1
        );
        assert_eq!(count(&conn).unwrap(), 2);
    }

    fn push_into_brief(conn: &Connection, item_id: i64, days_ago: i64) {
        conn.execute(
            "INSERT INTO briefs (trigger, status, created_at)
             VALUES ('manual', 'ready', datetime('now', ?1))",
            params![format!("-{days_ago} days")],
        )
        .unwrap();
        let brief_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO brief_items (brief_id, item_id) VALUES (?1, ?2)",
            params![brief_id, item_id],
        )
        .unwrap();
    }

    fn push_into_brief_for_task(conn: &Connection, task_id: i64, item_id: i64, days_ago: i64) {
        conn.execute(
            "INSERT INTO briefs (task_id, trigger, status, created_at)
             VALUES (?1, 'scheduled', 'ready', datetime('now', ?2))",
            params![task_id, format!("-{days_ago} days")],
        )
        .unwrap();
        let brief_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO brief_items (brief_id, item_id) VALUES (?1, ?2)",
            params![brief_id, item_id],
        )
        .unwrap();
    }

    #[test]
    fn detects_items_pushed_within_window() {
        let conn = memory_db();
        insert_many(&conn, &[sample("https://a.com/1", "Paper A")]).unwrap();
        let id = id_by_url_norm(&conn, "https://a.com/1").unwrap().unwrap();

        push_into_brief(&conn, id, 3);
        assert!(
            pushed_within_days(
                &conn,
                "https://a.com/1",
                &crate::providers::fingerprint("Paper A"),
                30
            )
            .unwrap(),
            "3 天前推送过，应判定为重复"
        );
        assert!(
            !pushed_within_days(
                &conn,
                "https://b.com/2",
                &crate::providers::fingerprint("Other"),
                30
            )
            .unwrap(),
            "未推送过的条目不应判定为重复"
        );

        let conn2 = memory_db();
        insert_many(&conn2, &[sample("https://a.com/1", "Paper A")]).unwrap();
        let id2 = id_by_url_norm(&conn2, "https://a.com/1").unwrap().unwrap();
        push_into_brief(&conn2, id2, 40);
        assert!(
            !pushed_within_days(
                &conn2,
                "https://a.com/1",
                &crate::providers::fingerprint("Paper A"),
                30
            )
            .unwrap(),
            "40 天前推送过，超出 30 天窗口，不应判定为重复"
        );
    }

    #[test]
    fn pushed_within_days_for_task_is_isolated_by_task_id() {
        let conn = memory_db();
        insert_many(&conn, &[sample("https://a.com/1", "Paper A")]).unwrap();
        let item_id = id_by_url_norm(&conn, "https://a.com/1").unwrap().unwrap();
        let title_fp = crate::providers::fingerprint("Paper A");

        conn.execute("INSERT INTO tasks (name) VALUES ('任务A')", [])
            .unwrap();
        let task_a = conn.last_insert_rowid();
        conn.execute("INSERT INTO tasks (name) VALUES ('任务B')", [])
            .unwrap();
        let task_b = conn.last_insert_rowid();

        push_into_brief_for_task(&conn, task_a, item_id, 3);
        assert!(
            pushed_within_days_for_task(&conn, task_a, "https://a.com/1", &title_fp, 30).unwrap(),
            "同一任务推送过，应判定为重复"
        );
        assert!(
            !pushed_within_days_for_task(&conn, task_b, "https://a.com/1", &title_fp, 30).unwrap(),
            "A 任务推送过不应导致 B 任务被判重复"
        );
    }
}
