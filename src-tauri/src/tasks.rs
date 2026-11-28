// 监控任务的入库与查询

use rusqlite::{Connection, OptionalExtension, params};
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
pub fn due_ids(conn: &Connection, now: &str) -> rusqlite::Result<Vec<i64>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM tasks
          WHERE status = 'active'
            AND (
              (freq_type != 'manual' AND (next_run_at IS NULL OR next_run_at <= ?1))
              OR (freq_type = 'manual' AND next_run_at IS NOT NULL AND next_run_at <= ?1)
            )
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

/// 验收用：把任务恢复启用并把下次执行时间推到 delay 秒后。
/// 只改 status / next_run_at，保留原 freq_type 与 freq_time，执行后由 scheduler 按原周期重算。
pub fn schedule_test_run(
    conn: &Connection,
    id: i64,
    delay_seconds: i64,
) -> rusqlite::Result<String> {
    let delay = delay_seconds.clamp(30, 600);
    let next = (chrono::Local::now() + chrono::Duration::seconds(delay))
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let affected = conn.execute(
        "UPDATE tasks SET status = 'active', next_run_at = ?2, updated_at = datetime('now','localtime')
          WHERE id = ?1",
        params![id, next],
    )?;
    if affected == 0 {
        return Err(rusqlite::Error::QueryReturnedNoRows);
    }
    Ok(next)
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

/// 解析字符串 JSON 数组：列为 NULL 或历史脏数据时安全回退为空数组
fn parse_string_list(text: &Option<String>) -> Vec<String> {
    text.as_ref()
        .and_then(|value| serde_json::from_str::<Vec<String>>(value).ok())
        .unwrap_or_default()
}

/// 落库前统一清洗监控规格：goal 去首尾空白并最多保留 300 字，
/// angles 逐项去空白、保序去重并最多保留 5 项，确保前端编辑与大模型路径规范一致。
fn clean_goal_angles(draft: &TaskDraft) -> (String, Vec<String>) {
    let goal: String = draft.goal.trim().chars().take(300).collect();
    let mut angles: Vec<String> = Vec::new();
    for angle in &draft.angles {
        let angle = angle.trim();
        if angle.is_empty() || angles.iter().any(|existing| existing == angle) {
            continue;
        }
        angles.push(angle.to_string());
        if angles.len() >= 5 {
            break;
        }
    }
    (goal, angles)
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
    pub goal: String,
    pub angles: Vec<String>,
    pub next_run_at: Option<String>,
    pub created_at: String,
    pub time_window_days: i64,
    pub max_per_source: i64,
}

/// 确认后的任务写库，返回完整记录。
pub fn create(conn: &mut Connection, draft: &TaskDraft) -> rusqlite::Result<TaskRow> {
    let tx = conn.transaction()?;
    let (goal, angles) = clean_goal_angles(draft);

    tx.execute(
        "INSERT INTO tasks (name, status, freq_type, freq_time, freq_days, sources, goal, angles, time_window_days, max_per_source)
         VALUES (?1, 'active', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            draft.name,
            draft.freq.freq_type,
            draft.freq.time,
            days_json(&draft.freq_days),
            serde_json::to_string(&draft.sources).unwrap_or_else(|_| "[]".to_string()),
            goal,
            serde_json::to_string(&angles).unwrap_or_else(|_| "[]".to_string()),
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
        tx.execute(
            "INSERT OR IGNORE INTO topics (name) VALUES (?1)",
            params![topic],
        )?;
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

    if let Some(next) = compute_next(&draft.freq.freq_type, &draft.freq.time, &draft.freq_days) {
        conn.execute(
            "UPDATE tasks SET next_run_at = ?2 WHERE id = ?1",
            params![task_id, next],
        )?;
    }

    let row = conn.query_row(
        "SELECT id, name, status, freq_type, freq_time, freq_days, sources, goal, angles, next_run_at,
                created_at, time_window_days, max_per_source
           FROM tasks WHERE id = ?1",
        params![task_id],
        map_row,
    )?;

    Ok(row)
}

pub fn list(conn: &Connection) -> rusqlite::Result<Vec<TaskRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, status, freq_type, freq_time, freq_days, sources, goal, angles, next_run_at,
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
            "SELECT name, freq_type, freq_time, freq_days, sources, goal, angles, time_window_days, max_per_source
               FROM tasks WHERE id = ?1",
            params![id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8)?,
                ))
            },
        )
        .optional()?;

    let Some((
        name,
        freq_type,
        freq_time,
        freq_days_text,
        sources_text,
        goal,
        angles_text,
        window_days,
        max_per_source,
    )) = base
    else {
        return Ok(None);
    };

    let mut stmt = conn.prepare("SELECT name FROM topics t JOIN task_topics tt ON tt.topic_id = t.id WHERE tt.task_id = ?1 ORDER BY tt.is_primary DESC, t.id")?;
    let topics: Vec<String> = stmt
        .query_map(params![id], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;

    let mut stmt =
        conn.prepare("SELECT kind, value FROM task_terms WHERE task_id = ?1 ORDER BY id")?;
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
        goal,
        angles: parse_string_list(&angles_text),
        sources,
        freq: DraftFrequency {
            freq_type,
            time: freq_time,
        },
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
    let (goal, angles) = clean_goal_angles(draft);

    let affected = tx.execute(
        "UPDATE tasks
            SET name = ?2, freq_type = ?3, freq_time = ?4, freq_days = ?5, sources = ?6,
                goal = ?7, angles = ?8, time_window_days = ?9, max_per_source = ?10,
                updated_at = datetime('now')
          WHERE id = ?1",
        params![
            id,
            draft.name,
            draft.freq.freq_type,
            draft.freq.time,
            days_json(&draft.freq_days),
            serde_json::to_string(&draft.sources).unwrap_or_else(|_| "[]".to_string()),
            goal,
            serde_json::to_string(&angles).unwrap_or_else(|_| "[]".to_string()),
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
        compute_next(&draft.freq.freq_type, &draft.freq.time, &draft.freq_days)
    } else {
        None
    };
    conn.execute(
        "UPDATE tasks SET next_run_at = ?2 WHERE id = ?1",
        params![id, next],
    )?;

    conn.query_row(
        "SELECT id, name, status, freq_type, freq_time, freq_days, sources, goal, angles, next_run_at,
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

    let next_status = if status == "active" {
        "paused"
    } else {
        "active"
    };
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
        "SELECT id, name, status, freq_type, freq_time, freq_days, sources, goal, angles, next_run_at,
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
    pub goal: String,
    pub angles: Vec<String>,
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
        goal: draft.goal,
        angles: draft.angles,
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

fn insert_children(
    tx: &rusqlite::Transaction<'_>,
    task_id: i64,
    draft: &TaskDraft,
) -> rusqlite::Result<()> {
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
        tx.execute(
            "INSERT OR IGNORE INTO topics (name) VALUES (?1)",
            params![topic],
        )?;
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
    let goal: String = row.get(7)?;
    let angles_text: Option<String> = row.get(8)?;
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
        goal,
        angles: parse_string_list(&angles_text),
        next_run_at: row.get(9)?,
        created_at: row.get(10)?,
        time_window_days: row.get(11)?,
        max_per_source: row.get(12)?,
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

    #[test]
    fn schedule_test_run_reactivates_and_keeps_frequency() {
        use chrono::NaiveDateTime;

        let conn = memory_db();
        conn.execute(
            "INSERT INTO tasks (name, status, freq_type, freq_time) VALUES ('日报A', 'paused', 'weekly', '09:15')",
            [],
        )
        .unwrap();
        let id = conn.last_insert_rowid();

        let next = schedule_test_run(&conn, id, 120).unwrap();
        let (status, freq_type, freq_time, next_run): (String, String, String, Option<String>) =
            conn.query_row(
                "SELECT status, freq_type, freq_time, next_run_at FROM tasks WHERE id = ?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(status, "active", "测试触发应把 paused 任务恢复为 active");
        assert_eq!(freq_type, "weekly", "不得破坏原 freq_type");
        assert_eq!(freq_time, "09:15", "不得破坏原 freq_time");
        assert_eq!(next_run.as_deref(), Some(next.as_str()));

        let parsed = NaiveDateTime::parse_from_str(&next, "%Y-%m-%d %H:%M:%S").unwrap();
        let diff = (parsed - chrono::Local::now().naive_local()).num_seconds();
        assert!(
            (110..=130).contains(&diff),
            "下次执行应约在 2 分钟后，实际 {diff}s"
        );
    }

    #[test]
    fn schedule_test_run_clamps_delay_to_range() {
        let conn = memory_db();
        conn.execute("INSERT INTO tasks (name) VALUES ('日报B')", [])
            .unwrap();
        let id = conn.last_insert_rowid();
        let next = schedule_test_run(&conn, id, 5).unwrap();
        let parsed = chrono::NaiveDateTime::parse_from_str(&next, "%Y-%m-%d %H:%M:%S").unwrap();
        let diff = (parsed - chrono::Local::now().naive_local()).num_seconds();
        assert!(
            (25..=40).contains(&diff),
            "小于 30 秒应被夹到 30 秒，实际 {diff}s"
        );
    }

    #[test]
    fn manual_task_scheduled_for_test_run_is_picked_up_by_due_ids() {
        let conn = memory_db();
        conn.execute(
            "INSERT INTO tasks (name, status, freq_type, freq_time, next_run_at)
             VALUES ('手动日报', 'active', 'manual', '09:00', NULL)",
            [],
        )
        .unwrap();
        let id = conn.last_insert_rowid();

        assert!(
            due_ids(&conn, "2099-01-01 00:00:00").unwrap().is_empty(),
            "未安排测试触发的手动任务不应到期"
        );

        let next = schedule_test_run(&conn, id, 120).unwrap();
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        assert!(
            due_ids(&conn, &now).unwrap().is_empty(),
            "未到测试触发时间前不应提前捞起"
        );
        assert_eq!(
            due_ids(&conn, &next).unwrap(),
            vec![id],
            "手动任务调用 schedule_test_run 到点后必须能被 due_ids 查出"
        );

        // 模拟 scheduler 执行完毕后用 compute_next("manual", ..) -> None 清空 next_run_at
        let after_run = compute_next("manual", "09:00", &[]);
        assert!(after_run.is_none());
        conn.execute(
            "UPDATE tasks SET next_run_at = ?2 WHERE id = ?1",
            params![id, after_run],
        )
        .unwrap();
        assert!(
            due_ids(&conn, "2099-01-01 00:00:00").unwrap().is_empty(),
            "清空 next_run_at 后应恢复纯手动，不再被捞起"
        );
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
            goal: String::new(),
            angles: Vec::new(),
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
        assert!(
            manual.next_run_at.is_none(),
            "改为手动后必须清空旧的下次执行时间"
        );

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
        assert!(
            resumed.next_run_at.is_some(),
            "恢复后应重新计算下次执行时间"
        );
    }

    #[test]
    fn goal_and_angles_survive_create_load_update() {
        let mut conn = memory_db();
        let mut source = draft("daily", "09:00");
        source.goal = "  盯住 HBM 与 DDR5 的价格和扩产信号，排除纯营销通稿  ".to_string();
        source.angles = vec![
            "产能与扩产".to_string(),
            "价格趋势".to_string(),
            "技术路线".to_string(),
        ];

        let created = create(&mut conn, &source).unwrap();
        assert_eq!(
            created.goal,
            "盯住 HBM 与 DDR5 的价格和扩产信号，排除纯营销通稿"
        );
        assert_eq!(created.angles, vec!["产能与扩产", "价格趋势", "技术路线"]);

        let loaded = load_draft(&conn, created.id).unwrap().unwrap();
        assert_eq!(loaded.goal, created.goal);
        assert_eq!(loaded.angles, created.angles);

        let config = load_config(&conn, created.id).unwrap().unwrap();
        assert_eq!(config.goal, created.goal);
        assert_eq!(config.angles, created.angles);

        let mut changed = loaded;
        changed.goal = "转向关注先进封装与 CoWoS 供应链".to_string();
        changed.angles = vec!["先进封装".to_string(), "供应链".to_string()];
        let updated = update(&mut conn, created.id, &changed).unwrap();
        assert_eq!(updated.goal, "转向关注先进封装与 CoWoS 供应链");
        assert_eq!(updated.angles, vec!["先进封装", "供应链"]);

        let reloaded = load_draft(&conn, created.id).unwrap().unwrap();
        assert_eq!(reloaded.goal, updated.goal);
        assert_eq!(reloaded.angles, updated.angles);
    }

    #[test]
    fn legacy_null_angles_reads_as_empty() {
        let conn = memory_db();
        conn.execute(
            "INSERT INTO tasks (name, freq_type, freq_time, angles) VALUES ('老任务', 'daily', '09:00', NULL)",
            [],
        )
        .unwrap();
        let id = conn.last_insert_rowid();

        let loaded = load_draft(&conn, id).unwrap().unwrap();
        assert_eq!(loaded.goal, "", "老任务 goal 应兼容为空字符串");
        assert!(
            loaded.angles.is_empty(),
            "angles 为 NULL 时应安全回退为空数组"
        );

        let config = load_config(&conn, id).unwrap().unwrap();
        assert!(config.angles.is_empty());

        let rows = list(&conn).unwrap();
        assert!(rows[0].angles.is_empty());
    }
}
