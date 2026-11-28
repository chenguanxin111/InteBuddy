// 2.1A 伴随对话：会话与消息的持久化读写。
// 只做数据访问，流式编排与事件推送在 lib.rs。

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

/// 会话列表行（带消息条数）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSessionRow {
    pub id: i64,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
    pub message_count: i64,
}

/// 单条持久化消息
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessageRow {
    pub id: i64,
    pub session_id: i64,
    pub role: String,
    pub content: String,
    pub contexts_json: Option<String>,
    pub steps_json: Option<String>,
    pub draft_json: Option<String>,
    pub proposals_json: Option<String>,
    pub created_at: String,
}

/// 多轮上下文（只含角色与内容）
#[derive(Debug, Clone)]
pub struct HistoryTurn {
    pub role: String,
    pub content: String,
}

const DEFAULT_TITLE: &str = "新对话";

/// 新建会话，返回会话 id
pub fn create_session(conn: &Connection, title: Option<&str>) -> rusqlite::Result<i64> {
    let title = title
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .unwrap_or(DEFAULT_TITLE);
    conn.execute(
        "INSERT INTO chat_sessions (title) VALUES (?1)",
        params![title],
    )?;
    Ok(conn.last_insert_rowid())
}

/// 读取单个会话
pub fn get_session(conn: &Connection, id: i64) -> rusqlite::Result<Option<ChatSessionRow>> {
    conn.query_row(
        "SELECT s.id, s.title, s.created_at, s.updated_at,
                (SELECT COUNT(*) FROM chat_messages m WHERE m.session_id = s.id)
         FROM chat_sessions s WHERE s.id = ?1",
        params![id],
        map_session,
    )
    .optional()
}

/// 历史会话列表：按 updated_at 倒序
pub fn list_sessions(conn: &Connection) -> rusqlite::Result<Vec<ChatSessionRow>> {
    let mut stmt = conn.prepare(
        "SELECT s.id, s.title, s.created_at, s.updated_at,
                (SELECT COUNT(*) FROM chat_messages m WHERE m.session_id = s.id)
         FROM chat_sessions s
         ORDER BY s.updated_at DESC, s.id DESC",
    )?;
    let rows = stmt.query_map([], map_session)?;
    rows.collect()
}

/// 读取某会话全部消息（按时间正序）
pub fn get_messages(conn: &Connection, session_id: i64) -> rusqlite::Result<Vec<ChatMessageRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, session_id, role, content, contexts_json, steps_json, draft_json, proposals_json, created_at
         FROM chat_messages WHERE session_id = ?1 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map(params![session_id], map_message)?;
    rows.collect()
}

/// 追加一条消息；首条用户消息会把默认标题替换为正文前 24 个字
pub fn append_message(
    conn: &Connection,
    session_id: i64,
    role: &str,
    content: &str,
    contexts_json: Option<&str>,
    steps_json: Option<&str>,
    draft_json: Option<&str>,
) -> rusqlite::Result<i64> {
    conn.execute(
        "INSERT INTO chat_messages (session_id, role, content, contexts_json, steps_json, draft_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![session_id, role, content, contexts_json, steps_json, draft_json],
    )?;
    let message_id = conn.last_insert_rowid();

    if role == "user" {
        let user_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM chat_messages WHERE session_id = ?1 AND role = 'user'",
            params![session_id],
            |row| row.get(0),
        )?;
        if user_count == 1 {
            let title = make_title(content);
            if !title.is_empty() {
                conn.execute(
                    "UPDATE chat_sessions SET title = ?1 WHERE id = ?2 AND title = ?3",
                    params![title, session_id, DEFAULT_TITLE],
                )?;
            }
        }
    }

    conn.execute(
        "UPDATE chat_sessions SET updated_at = datetime('now') WHERE id = ?1",
        params![session_id],
    )?;
    Ok(message_id)
}

/// 删除会话（消息随外键级联删除）
pub fn delete_session(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    let affected = conn.execute("DELETE FROM chat_sessions WHERE id = ?1", params![id])?;
    Ok(affected > 0)
}

/// 重新生成前清理：删除最后一条用户消息之后的 assistant 回复（失败或旧回答）。
/// 返回被删除的行数；当前轮没有落库回复时不动历史。
pub fn delete_trailing_assistant(conn: &Connection, session_id: i64) -> rusqlite::Result<usize> {
    conn.execute(
        "DELETE FROM chat_messages
         WHERE session_id = ?1
           AND role = 'assistant'
           AND id > COALESCE(
                (SELECT MAX(id) FROM chat_messages WHERE session_id = ?1 AND role = 'user'),
                0
           )",
        params![session_id],
    )
}

/// 草稿确认后清空 draft_json，避免重载或切换会话后草稿卡复活成待确认
pub fn clear_message_draft(conn: &Connection, message_id: i64) -> rusqlite::Result<bool> {
    let affected = conn.execute(
        "UPDATE chat_messages SET draft_json = NULL WHERE id = ?1",
        params![message_id],
    )?;
    Ok(affected > 0)
}

/// 保存或清空某条消息上的确认提案，避免切换会话/重启后卡片复活
pub fn update_message_proposals(
    conn: &Connection,
    message_id: i64,
    proposals_json: Option<&str>,
) -> rusqlite::Result<bool> {
    let affected = conn.execute(
        "UPDATE chat_messages SET proposals_json = ?2 WHERE id = ?1",
        params![message_id, proposals_json],
    )?;
    Ok(affected > 0)
}

/// 删除单条消息（放弃草稿时同步清理）
pub fn delete_message(conn: &Connection, message_id: i64) -> rusqlite::Result<bool> {
    let affected = conn.execute(
        "DELETE FROM chat_messages WHERE id = ?1",
        params![message_id],
    )?;
    Ok(affected > 0)
}

/// 最近 N 条有效消息，供大模型作为多轮上下文（时间正序）
pub fn recent_messages(
    conn: &Connection,
    session_id: i64,
    limit: usize,
) -> rusqlite::Result<Vec<HistoryTurn>> {
    let mut stmt = conn.prepare(
        "SELECT role, content FROM (
            SELECT id, role, content FROM chat_messages
            WHERE session_id = ?1 AND TRIM(content) != ''
            ORDER BY id DESC LIMIT ?2
         ) ORDER BY id ASC",
    )?;
    let rows = stmt.query_map(params![session_id, limit as i64], |row| {
        Ok(HistoryTurn {
            role: row.get(0)?,
            content: row.get(1)?,
        })
    })?;
    rows.collect()
}

/// 标题截取：前 24 个字，换行压成空格
fn make_title(content: &str) -> String {
    let flat: String = content
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    flat.trim().chars().take(24).collect::<String>()
}

fn map_session(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChatSessionRow> {
    Ok(ChatSessionRow {
        id: row.get(0)?,
        title: row.get(1)?,
        created_at: row.get(2)?,
        updated_at: row.get(3)?,
        message_count: row.get(4)?,
    })
}

fn map_message(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChatMessageRow> {
    Ok(ChatMessageRow {
        id: row.get(0)?,
        session_id: row.get(1)?,
        role: row.get(2)?,
        content: row.get(3)?,
        contexts_json: row.get(4)?,
        steps_json: row.get(5)?,
        draft_json: row.get(6)?,
        proposals_json: row.get(7)?,
        created_at: row.get(8)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        conn.execute_batch(include_str!("schema.sql")).unwrap();
        conn
    }

    #[test]
    fn create_and_list_sessions() {
        let conn = mem_db();
        let first = create_session(&conn, None).unwrap();
        let second = create_session(&conn, Some("深度研究")).unwrap();
        append_message(&conn, second, "user", "你好", None, None, None).unwrap();

        let rows = list_sessions(&conn).unwrap();
        assert_eq!(rows.len(), 2);
        // 有消息的会话 updated_at 更新，排在最前
        assert_eq!(rows[0].id, second);
        assert_eq!(rows[0].title, "深度研究");
        assert_eq!(rows[0].message_count, 1);
        assert!(rows.iter().any(|r| r.id == first && r.title == "新对话"));
    }

    #[test]
    fn first_user_message_renames_session() {
        let conn = mem_db();
        let id = create_session(&conn, None).unwrap();
        let text = "请帮我重点关注人工智能领域的顶级会议并且每周汇总一次最新动态和截止时间";
        append_message(&conn, id, "user", text, None, None, None).unwrap();

        let title = get_session(&conn, id).unwrap().unwrap().title;
        assert_eq!(title.chars().count(), 24);
        assert!(text.starts_with(&title));

        // 第二条用户消息不再改标题
        append_message(&conn, id, "user", "再补充一点", None, None, None).unwrap();
        assert_eq!(get_session(&conn, id).unwrap().unwrap().title, title);
    }

    #[test]
    fn append_and_read_messages() {
        let conn = mem_db();
        let id = create_session(&conn, None).unwrap();
        append_message(&conn, id, "user", "问题", Some("[\"上下文\"]"), None, None).unwrap();
        let mid =
            append_message(&conn, id, "assistant", "回答", None, Some("[]"), Some("{}")).unwrap();

        let rows = get_messages(&conn, id).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].id, mid);
        assert_eq!(rows[1].role, "assistant");
        assert_eq!(rows[1].draft_json.as_deref(), Some("{}"));
    }

    #[test]
    fn recent_messages_keeps_last_twelve() {
        let conn = mem_db();
        let id = create_session(&conn, None).unwrap();
        for i in 0..15 {
            append_message(&conn, id, "user", &format!("消息{i}"), None, None, None).unwrap();
        }
        let recent = recent_messages(&conn, id, 12).unwrap();
        assert_eq!(recent.len(), 12);
        assert_eq!(recent.first().unwrap().content, "消息3");
        assert_eq!(recent.last().unwrap().content, "消息14");
    }

    #[test]
    fn delete_trailing_assistant_removes_last_reply_only() {
        let conn = mem_db();
        let id = create_session(&conn, None).unwrap();
        append_message(&conn, id, "user", "第一问", None, None, None).unwrap();
        let first_reply =
            append_message(&conn, id, "assistant", "第一答", None, None, None).unwrap();
        append_message(&conn, id, "user", "第二问", None, None, None).unwrap();
        let last_reply =
            append_message(&conn, id, "assistant", "第二答", None, None, None).unwrap();

        let removed = delete_trailing_assistant(&conn, id).unwrap();
        assert_eq!(removed, 1);
        let rows = get_messages(&conn, id).unwrap();
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().any(|row| row.id == first_reply));
        assert!(!rows.iter().any(|row| row.id == last_reply));
        assert_eq!(rows.last().unwrap().content, "第二问");

        // 当前轮失败、没有落库回复时，不能误删上一轮的正常回答
        assert_eq!(delete_trailing_assistant(&conn, id).unwrap(), 0);
        let rows = get_messages(&conn, id).unwrap();
        assert_eq!(rows.len(), 3);
    }

    #[test]
    fn clear_and_delete_message_draft() {
        let conn = mem_db();
        let id = create_session(&conn, None).unwrap();
        let message_id = append_message(
            &conn,
            id,
            "assistant",
            "草稿已生成",
            None,
            None,
            Some("{\"action\":\"create\"}"),
        )
        .unwrap();

        assert!(clear_message_draft(&conn, message_id).unwrap());
        let rows = get_messages(&conn, id).unwrap();
        assert!(rows[0].draft_json.is_none());

        assert!(delete_message(&conn, message_id).unwrap());
        assert!(get_messages(&conn, id).unwrap().is_empty());
        assert!(!delete_message(&conn, message_id).unwrap());
    }

    #[test]
    fn update_message_proposals_round_trips_and_clears() {
        let conn = mem_db();
        let id = create_session(&conn, None).unwrap();
        let message_id =
            append_message(&conn, id, "assistant", "已生成确认卡", None, None, None).unwrap();
        assert!(get_messages(&conn, id).unwrap()[0].proposals_json.is_none());

        let json = r#"[{"id":"prop-1","kind":"profile_update","status":"pending","payload":{}}]"#;
        assert!(update_message_proposals(&conn, message_id, Some(json)).unwrap());
        let rows = get_messages(&conn, id).unwrap();
        assert_eq!(rows[0].proposals_json.as_deref(), Some(json));

        // 确认或放弃后写回新状态，切换会话/重启不会复活旧卡片
        let confirmed =
            r#"[{"id":"prop-1","kind":"profile_update","status":"confirmed","payload":{}}]"#;
        assert!(update_message_proposals(&conn, message_id, Some(confirmed)).unwrap());
        assert_eq!(
            get_messages(&conn, id).unwrap()[0]
                .proposals_json
                .as_deref(),
            Some(confirmed)
        );

        assert!(update_message_proposals(&conn, message_id, None).unwrap());
        assert!(get_messages(&conn, id).unwrap()[0].proposals_json.is_none());
        assert!(!update_message_proposals(&conn, 999_999, Some(json)).unwrap());
    }

    #[test]
    fn delete_session_cascades_messages() {
        let conn = mem_db();
        let id = create_session(&conn, None).unwrap();
        append_message(&conn, id, "user", "会被级联删除", None, None, None).unwrap();

        assert!(delete_session(&conn, id).unwrap());
        assert!(get_session(&conn, id).unwrap().is_none());
        assert!(get_messages(&conn, id).unwrap().is_empty());
        assert!(!delete_session(&conn, id).unwrap());
    }
}
