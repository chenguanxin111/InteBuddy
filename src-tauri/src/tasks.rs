// 监控任务的入库与查询

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::llm::{DraftFrequency, TaskDraft};

/// 计算下一次执行时间；手动任务返回 None。
/// weekly 时按 freqDays 选择星期（1=周一 … 7=周日），为空则视为周一。
pub fn compute_next(freq_type: &str, freq_time: &str, freq_days: &[i64]) -> Option<String> {
    use chrono::{Datelike, Local, NaiveTime};

    if freq_type == "manual" {
        return None;
    }

    let time = NaiveTime::parse_from_str(freq_time.trim(), "%H:%M")
        .unwrap_or_else(|_| NaiveTime::from_hms_opt(8, 30, 0).unwrap());
    let now = Local::now().naive_local();
    let mut date = now.date();

    if freq_type == "weekly" {
        let mut days: Vec<u32> = freq_days
            .iter()
            .filter(|day| **day >= 1 && **day <= 7)
            .map(|day| *day as u32)
            .collect();
        days.sort_unstable();
        days.dedup();
        if days.is_empty() {
            days.push(1);
        }

        for _ in 0..8 {
            if days.contains(&date.weekday().number_from_monday()) && date.and_time(time) > now {
                return Some(date.and_time(time).format("%Y-%m-%d %H:%M:%S").to_string());
            }
            date = date.succ_opt()?;
        }
        return None;
    }

    if date.and_time(time) <= now {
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
        "SELECT id, freq_type, freq_time, freq_days FROM tasks
          WHERE status = 'active' AND freq_type != 'manual' AND next_run_at IS NULL",
    )?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    for (id, freq_type, freq_time, freq_days_text) in rows {
        let freq_days = parse_days(&freq_days_text);
        if let Some(next) = compute_next(&freq_type, &freq_time, &freq_days) {
            conn.execute(
                "UPDATE tasks SET next_run_at = ?2 WHERE id = ?1",
                params![id, next],
            )?;
        }
    }
    Ok(())
}

fn parse_days(text: &Option<String>) -> Vec<i64> {
    text.as_ref()
        .and_then(|value| serde_json::from_str::<Vec<i64>>(value).ok())
        .unwrap_or_default()
}

fn days_json(days: &[i64]) -> String {
    serde_json::to_string(days).unwrap_or_else(|_| "[]".to_string())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRow {
    pub id: i64,
    pub name: String,
    pub status: String,
    pub freq_type: String,
    pub freq_time: String,
    pub freq_days: Vec<i64>,
    pub sources: Vec<String>,
    pub next_run_at: Option<String>,
    pub created_at: String,
    pub time_window_days: i64,
    pub max_per_source: i64,
}

/// 确认后的任务写库，返回完整记录。
pub fn create(conn: &mut Connection, draft: &TaskDraft) -> rusqlite::Result<TaskRow> {
    let tx = conn.transaction()?;

    tx.execute(
        "INSERT INTO tasks (name, status, freq_type, freq_time, freq_days, sources, time_window_days, max_per_source)
         VALUES (?1, 'active', ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            draft.name,
            draft.freq.freq_type,
            draft.freq.time,
            days_json(&draft.freq_days),
            serde_json::to_string(&draft.sources).unwrap_or_else(|_| "[]".to_string()),
            draft.time_window_days,
            draft.max_per_source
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

    if let Some(next) = compute_next(
        &draft.freq.freq_type,
        &draft.freq.time,
        &draft.freq_days,
    ) {
        conn.execute(
            "UPDATE tasks SET next_run_at = ?2 WHERE id = ?1",
            params![task_id, next],
        )?;
    }

    let row = conn.query_row(
        "SELECT id, name, status, freq_type, freq_time, freq_days, sources, next_run_at,
                created_at, time_window_days, max_per_source
           FROM tasks WHERE id = ?1",
        params![task_id],
        map_row,
    )?;

    Ok(row)
}

pub fn list(conn: &Connection) -> rusqlite::Result<Vec<TaskRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, status, freq_type, freq_time, freq_days, sources, next_run_at,
                created_at, time_window_days, max_per_source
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
            "SELECT name, freq_type, freq_time, freq_days, sources, time_window_days, max_per_source
               FROM tasks WHERE id = ?1",
            params![id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            },
        )
        .optional()?;

    let Some((name, freq_type, freq_time, freq_days_text, sources_text, window_days, max_per_source)) =
        base
    else {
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
        time_window_days: window_days,
        max_per_source,
        freq_days: parse_days(&freq_days_text),
        missing: Vec::new(),
        question: String::new(),
    }))
}

/// 在原任务上更新配置，任务 id 保持不变。
pub fn update(conn: &mut Connection, id: i64, draft: &TaskDraft) -> rusqlite::Result<TaskRow> {
    let tx = conn.transaction()?;

    let affected = tx.execute(
        "UPDATE tasks
            SET name = ?2, freq_type = ?3, freq_time = ?4, freq_days = ?5, sources = ?6,
                time_window_days = ?7, max_per_source = ?8, updated_at = datetime('now')
          WHERE id = ?1",
        params![
            id,
            draft.name,
            draft.freq.freq_type,
            draft.freq.time,
            days_json(&draft.freq_days),
            serde_json::to_string(&draft.sources).unwrap_or_else(|_| "[]".to_string()),
            draft.time_window_days,
            draft.max_per_source
        ],
    )?;

    if affected == 0 {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }

    tx.execute("DELETE FROM task_terms WHERE task_id = ?1", params![id])?;
    tx.execute("DELETE FROM task_topics WHERE task_id = ?1", params![id])?;
    insert_children(&tx, id, draft)?;

    tx.commit()?;

    // 只有启用中的非手动任务才保留下次执行时间；否则显式清空，避免旧时间残留
    let status: String = conn.query_row(
        "SELECT status FROM tasks WHERE id = ?1",
        params![id],
        |row| row.get(0),
    )?;
    let next = if status == "active" && draft.freq.freq_type != "manual" {
        compute_next(
            &draft.freq.freq_type,
            &draft.freq.time,
            &draft.freq_days,
        )
    } else {
        None
    };
    conn.execute(
        "UPDATE tasks SET next_run_at = ?2 WHERE id = ?1",
        params![id, next],
    )?;

    conn.query_row(
        "SELECT id, name, status, freq_type, freq_time, freq_days, sources, next_run_at,
                created_at, time_window_days, max_per_source
           FROM tasks WHERE id = ?1",
        params![id],
        map_row,
    )
}

/// 暂停 / 恢复单个任务，返回更新后的记录
pub fn toggle_status(conn: &Connection, id: i64) -> rusqlite::Result<Option<TaskRow>> {
    let current = conn
        .query_row(
            "SELECT status, freq_type, freq_time, freq_days FROM tasks WHERE id = ?1",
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

    let Some((status, freq_type, freq_time, freq_days_text)) = current else {
        return Ok(None);
    };

    let next_status = if status == "active" { "paused" } else { "active" };
    let next_run = if next_status == "active" && freq_type != "manual" {
        compute_next(&freq_type, &freq_time, &parse_days(&freq_days_text))
    } else {
        None
    };

    conn.execute(
        "UPDATE tasks SET status = ?2, next_run_at = ?3, updated_at = datetime('now')
          WHERE id = ?1",
        params![id, next_status, next_run],
    )?;

    conn.query_row(
        "SELECT id, name, status, freq_type, freq_time, freq_days, sources, next_run_at,
                created_at, time_window_days, max_per_source
           FROM tasks WHERE id = ?1",
        params![id],
        map_row,
    )
    .optional()
}

/// 托盘：暂停 / 恢复全部任务
pub fn set_all_status(conn: &Connection, status: &str) -> rusqlite::Result<usize> {
    let affected = conn.execute(
        "UPDATE tasks SET status = ?1, updated_at = datetime('now')",
        params![status],
    )?;

    if status == "active" {
        let mut stmt = conn.prepare(
            "SELECT id, freq_type, freq_time, freq_days FROM tasks WHERE freq_type != 'manual'",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, freq_type, freq_time, freq_days_text) in rows {
            let next = compute_next(&freq_type, &freq_time, &parse_days(&freq_days_text));
            conn.execute(
                "UPDATE tasks SET next_run_at = ?2 WHERE id = ?1",
                params![id, next],
            )?;
        }
    } else {
        conn.execute("UPDATE tasks SET next_run_at = NULL", [])?;
    }

    Ok(affected)
}

#[derive(Debug, Clone)]
pub struct TaskConfig {
    pub name: String,
    pub topics: Vec<String>,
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
        topics: draft.topics,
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
    let freq_days_text: Option<String> = row.get(5)?;
    let sources_text: Option<String> = row.get(6)?;
    let sources: Vec<String> = sources_text
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();

    Ok(TaskRow {
        id: row.get(0)?,
        name: row.get(1)?,
        status: row.get(2)?,
        freq_type: row.get(3)?,
        freq_time: row.get(4)?,
        freq_days: parse_days(&freq_days_text),
        sources,
        next_run_at: row.get(7)?,
        created_at: row.get(8)?,
        time_window_days: row.get(9)?,
        max_per_source: row.get(10)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn weekday_of(next: &str) -> u32 {
        use chrono::{Datelike, NaiveDateTime};
        NaiveDateTime::parse_from_str(next, "%Y-%m-%d %H:%M:%S")
            .unwrap()
            .date()
            .weekday()
            .number_from_monday()
    }

    #[test]
    fn weekly_next_stays_on_selected_days() {
        let next = compute_next("weekly", "09:00", &[3, 5]).expect("应算出下次时间");
        let day = weekday_of(&next);
        assert!(day == 3 || day == 5, "下次应落在周三或周五，实际 {day}");
    }

    #[test]
    fn weekly_without_days_defaults_to_monday() {
        let next = compute_next("weekly", "09:00", &[]).expect("应算出下次时间");
        assert_eq!(weekday_of(&next), 1);
    }

    #[test]
    fn manual_task_has_no_next_run() {
        assert!(compute_next("manual", "09:00", &[1]).is_none());
    }

    fn memory_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("schema.sql")).unwrap();
        conn
    }

    fn draft(freq_type: &str, time: &str) -> TaskDraft {
        TaskDraft {
            name: "测试任务".to_string(),
            topics: vec!["测试".to_string()],
            keywords: vec!["AI".to_string()],
            blocks: Vec::new(),
            sources: vec!["zhihu_global".to_string()],
            freq: DraftFrequency {
                freq_type: freq_type.to_string(),
                time: time.to_string(),
            },
            time_window_days: 7,
            max_per_source: 20,
            freq_days: Vec::new(),
            missing: Vec::new(),
            question: String::new(),
        }
    }

    #[test]
    fn update_clears_next_run_for_manual_or_paused() {
        let mut conn = memory_db();
        let created = create(&mut conn, &draft("daily", "09:00")).unwrap();
        assert!(created.next_run_at.is_some());

        let manual = update(&mut conn, created.id, &draft("manual", "09:00")).unwrap();
        assert!(manual.next_run_at.is_none(), "改为手动后必须清空旧的下次执行时间");

        conn.execute(
            "UPDATE tasks SET status = 'paused' WHERE id = ?1",
            params![created.id],
        )
        .unwrap();
        let paused = update(&mut conn, created.id, &draft("daily", "09:00")).unwrap();
        assert!(paused.next_run_at.is_none(), "暂停中的任务不应保留执行时间");

        conn.execute(
            "UPDATE tasks SET status = 'active' WHERE id = ?1",
            params![created.id],
        )
        .unwrap();
        let resumed = update(&mut conn, created.id, &draft("daily", "09:00")).unwrap();
        assert!(resumed.next_run_at.is_some(), "恢复后应重新计算下次执行时间");
    }
}
