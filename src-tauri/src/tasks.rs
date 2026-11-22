// 监控任务的入库与查询

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::llm::{DraftFrequency, TaskDraft};

/// 计算下一次执行时间；手动任务返回 None
pub fn compute_next(freq_type: &str, freq_time: &str) -> Option<String> {
    use chrono::{Datelike, Duration, Local, NaiveTime, Weekday};

    if freq_type == "manual" {
        return None;
    }

    let time = NaiveTime::parse_from_str(freq_time.trim(), "%H:%M")
        .unwrap_or_else(|_| NaiveTime::from_hms_opt(8, 30, 0).unwrap());
    let now = Local::now().naive_local();
    let mut date = now.date();

    if freq_type == "weekly" {
        while date.weekday() != Weekday::Mon {
            date = date.succ_opt()?;
        }
        if date.and_time(time) <= now {
            date += Duration::days(7);
        }
    } else if date.and_time(time) <= now {
        date = date.succ_opt()?;
    }

    Some(date.and_time(time).format("%Y-%m-%d %H:%M:%S").to_string())
}

/// 到期且需要执行的任务 id
pub fn due_ids(conn: &Connection, now: &str) -> rusqlite::Result<Vec<i64>> {    let mut stmt = conn.prepare(
        "SELECT id FROM tasks
          WHERE status = 'active'
            AND freq_type != 'manual'
            AND (next_run_at IS NULL OR next_run_at <= ?1)
          ORDER BY id",
    )?;
    let rows = stmt.query_map(params![now], |row| row.get(0))?;
    rows.collect()
}

/// 所有启用中的任务 id（托盘“立即执行全部”）
pub fn active_ids(conn: &Connection) -> rusqlite::Result<Vec<i64>> {
    let mut stmt = conn.prepare("SELECT id FROM tasks WHERE status = 'active' ORDER BY id")?;
    let rows = stmt.query_map([], |row| row.get(0))?;
    rows.collect()
}

/// 启动时补齐缺失的下次执行时间
pub fn ensure_schedules(conn: &Connection) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare(
        "SELECT id, freq_type, freq_time FROM tasks
          WHERE status = 'active' AND freq_type != 'manual' AND next_run_at IS NULL",
    )?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    for (id, freq_type, freq_time) in rows {
        if let Some(next) = compute_next(&freq_type, &freq_time) {
            conn.execute(
                "UPDATE tasks SET next_run_at = ?2 WHERE id = ?1",
                params![id, next],
            )?;
        }
    }
    Ok(())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRow {
    pub id: i64,
    pub name: String,
    pub status: String,
    pub freq_type: String,
    pub freq_time: String,
    pub sources: Vec<String>,
    pub next_run_at: Option<String>,
    pub created_at: String,
}

/// 确认后的任务写库，返回完整记录。
pub fn create(conn: &mut Connection, draft: &TaskDraft) -> rusqlite::Result<TaskRow> {
    let tx = conn.transaction()?;

    tx.execute(
        "INSERT INTO tasks (name, status, freq_type, freq_time, sources)
         VALUES (?1, 'active', ?2, ?3, ?4)",
        params![
            draft.name,
            draft.freq.freq_type,
            draft.freq.time,
            serde_json::to_string(&draft.sources).unwrap_or_else(|_| "[]".to_string())
        ],
    )?;
    let task_id = tx.last_insert_rowid();

    for keyword in &draft.keywords {
        tx.execute(
            "INSERT INTO task_terms (task_id, kind, value, origin) VALUES (?1, 'keyword', ?2, 'llm')",
            params![task_id, keyword],
        )?;
    }
    for block in &draft.blocks {
        tx.execute(
            "INSERT INTO task_terms (task_id, kind, value, origin) VALUES (?1, 'block', ?2, 'llm')",
            params![task_id, block],
        )?;
    }
    for (index, topic) in draft.topics.iter().enumerate() {
        tx.execute("INSERT OR IGNORE INTO topics (name) VALUES (?1)", params![topic])?;
        let topic_id: i64 = tx.query_row(
            "SELECT id FROM topics WHERE name = ?1",
            params![topic],
            |row| row.get(0),
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO task_topics (task_id, topic_id, is_primary) VALUES (?1, ?2, ?3)",
            params![task_id, topic_id, if index == 0 { 1 } else { 0 }],
        )?;
    }

    tx.commit()?;

    if let Some(next) = compute_next(&draft.freq.freq_type, &draft.freq.time) {
        conn.execute(
            "UPDATE tasks SET next_run_at = ?2 WHERE id = ?1",
            params![task_id, next],
        )?;
    }

    let row = conn.query_row(
        "SELECT id, name, status, freq_type, freq_time, sources, next_run_at, created_at
           FROM tasks WHERE id = ?1",
        params![task_id],
        map_row,
    )?;

    Ok(row)
}

pub fn list(conn: &Connection) -> rusqlite::Result<Vec<TaskRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, status, freq_type, freq_time, sources, next_run_at, created_at
           FROM tasks ORDER BY id DESC",
    )?;
    let rows = stmt.query_map([], map_row)?;
    rows.collect()
}

pub fn delete(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    let affected = conn.execute("DELETE FROM tasks WHERE id = ?1", params![id])?;
    Ok(affected > 0)
}

/// 读取任务当前配置，供“用一句话修改”时作为上下文。
pub fn load_draft(conn: &Connection, id: i64) -> rusqlite::Result<Option<TaskDraft>> {
    let base = conn
        .query_row(
            "SELECT name, freq_type, freq_time, sources FROM tasks WHERE id = ?1",
            params![id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            },
        )
        .optional()?;

    let Some((name, freq_type, freq_time, sources_text)) = base else {
        return Ok(None);
    };

    let mut stmt = conn.prepare("SELECT name FROM topics t JOIN task_topics tt ON tt.topic_id = t.id WHERE tt.task_id = ?1 ORDER BY tt.is_primary DESC, t.id")?;
    let topics: Vec<String> = stmt
        .query_map(params![id], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;

    let mut stmt = conn.prepare("SELECT kind, value FROM task_terms WHERE task_id = ?1 ORDER BY id")?;
    let mut keywords = Vec::new();
    let mut blocks = Vec::new();
    let rows = stmt.query_map(params![id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (kind, value) = row?;
        if kind == "keyword" {
            keywords.push(value);
        } else if kind == "block" {
            blocks.push(value);
        }
    }

    let sources: Vec<String> = sources_text
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();

    Ok(Some(TaskDraft {
        name,
        topics,
        keywords,
        blocks,
        sources,
        freq: DraftFrequency { freq_type, time: freq_time },
        missing: Vec::new(),
        question: String::new(),
    }))
}

/// 在原任务上更新配置，任务 id 保持不变。
pub fn update(conn: &mut Connection, id: i64, draft: &TaskDraft) -> rusqlite::Result<TaskRow> {
    let tx = conn.transaction()?;

    let affected = tx.execute(
        "UPDATE tasks
            SET name = ?2, freq_type = ?3, freq_time = ?4, sources = ?5,
                updated_at = datetime('now')
          WHERE id = ?1",
        params![
            id,
            draft.name,
            draft.freq.freq_type,
            draft.freq.time,
            serde_json::to_string(&draft.sources).unwrap_or_else(|_| "[]".to_string())
        ],
    )?;

    if affected == 0 {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }

    tx.execute("DELETE FROM task_terms WHERE task_id = ?1", params![id])?;
    tx.execute("DELETE FROM task_topics WHERE task_id = ?1", params![id])?;
    insert_children(&tx, id, draft)?;

    tx.commit()?;

    if let Some(next) = compute_next(&draft.freq.freq_type, &draft.freq.time) {
        conn.execute(
            "UPDATE tasks SET next_run_at = ?2 WHERE id = ?1",
            params![id, next],
        )?;
    }

    conn.query_row(
        "SELECT id, name, status, freq_type, freq_time, sources, next_run_at, created_at
           FROM tasks WHERE id = ?1",
        params![id],
        map_row,
    )
}

#[derive(Debug, Clone)]
pub struct TaskConfig {
    pub name: String,
    pub keywords: Vec<String>,
    pub blocks: Vec<String>,
    pub sources: Vec<String>,
    pub window_days: i64,
    pub max_per_source: u32,
}

/// 执行任务所需的完整配置
pub fn load_config(conn: &Connection, id: i64) -> rusqlite::Result<Option<TaskConfig>> {
    let base = conn
        .query_row(
            "SELECT name, time_window_days, max_per_source FROM tasks WHERE id = ?1",
            params![id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )
        .optional()?;

    let Some((name, window_days, max_per_source)) = base else {
        return Ok(None);
    };
    let Some(draft) = load_draft(conn, id)? else {
        return Ok(None);
    };

    Ok(Some(TaskConfig {
        name,
        keywords: draft.keywords,
        blocks: draft.blocks,
        sources: draft.sources,
        window_days,
        max_per_source: max_per_source.max(1) as u32,
    }))
}

pub fn briefs(conn: &Connection) -> rusqlite::Result<Vec<crate::llm::TaskBrief>> {
    let mut stmt = conn.prepare("SELECT id FROM tasks ORDER BY id")?;
    let ids: Vec<i64> = stmt
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;

    let mut out = Vec::new();
    for id in ids {
        if let Some(draft) = load_draft(conn, id)? {
            out.push(crate::llm::TaskBrief {
                id,
                name: draft.name.clone(),
                freq: format!("{} {}", draft.freq.freq_type, draft.freq.time),
                keywords: draft.keywords,
                sources: draft.sources,
            });
        }
    }
    Ok(out)
}

fn insert_children(tx: &rusqlite::Transaction<'_>, task_id: i64, draft: &TaskDraft) -> rusqlite::Result<()> {
    for keyword in &draft.keywords {
        tx.execute(
            "INSERT INTO task_terms (task_id, kind, value, origin) VALUES (?1, 'keyword', ?2, 'llm')",
            params![task_id, keyword],
        )?;
    }
    for block in &draft.blocks {
        tx.execute(
            "INSERT INTO task_terms (task_id, kind, value, origin) VALUES (?1, 'block', ?2, 'llm')",
            params![task_id, block],
        )?;
    }
    for (index, topic) in draft.topics.iter().enumerate() {
        tx.execute("INSERT OR IGNORE INTO topics (name) VALUES (?1)", params![topic])?;
        let topic_id: i64 = tx.query_row(
            "SELECT id FROM topics WHERE name = ?1",
            params![topic],
            |row| row.get(0),
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO task_topics (task_id, topic_id, is_primary) VALUES (?1, ?2, ?3)",
            params![task_id, topic_id, if index == 0 { 1 } else { 0 }],
        )?;
    }
    Ok(())
}

fn map_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TaskRow> {
    let sources_text: Option<String> = row.get(5)?;
    let sources: Vec<String> = sources_text
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();

    Ok(TaskRow {
        id: row.get(0)?,
        name: row.get(1)?,
        status: row.get(2)?,
        freq_type: row.get(3)?,
        freq_time: row.get(4)?,
        sources,
        next_run_at: row.get(6)?,
        created_at: row.get(7)?,
    })
}
