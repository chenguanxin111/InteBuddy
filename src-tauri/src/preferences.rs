// 反馈与偏好：记录赞踩/短评，聚合同类反馈生成偏好提案，并按时间衰减生效

use rusqlite::{params, Connection};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreferenceRow {
    pub id: i64,
    pub kind: String,
    pub target: String,
    pub delta: f64,
    pub status: String,
    pub evidence_count: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackOutcome {
    pub proposal: Option<PreferenceRow>,
    pub message: String,
}

pub struct ActivePreference {
    pub kind: String,
    pub target: String,
    pub weight: f64,
}

pub fn list(conn: &Connection) -> rusqlite::Result<Vec<PreferenceRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, type, target, delta, status, evidence, created_at
           FROM preferences ORDER BY id DESC",
    )?;
    let rows = stmt.query_map([], |row| {
        let evidence: Option<String> = row.get(5)?;
        let evidence_count = evidence
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .and_then(|value| value.get("count").and_then(|c| c.as_i64()))
            .unwrap_or(1);
        Ok(PreferenceRow {
            id: row.get(0)?,
            kind: row.get(1)?,
            target: row.get(2)?,
            delta: row.get(3)?,
            status: row.get(4)?,
            evidence_count,
            created_at: row.get(6)?,
        })
    })?;
    rows.collect()
}

/// 记录一次反馈；同类同向累计 2 次时生成偏好提案。
pub fn submit(
    conn: &Connection,
    item_id: i64,
    brief_id: Option<i64>,
    kind: &str,
    comment: Option<&str>,
    target: &str,
    target_kind: &str,
) -> rusqlite::Result<FeedbackOutcome> {
    conn.execute(
        "INSERT INTO feedbacks (item_id, brief_id, kind, comment, target, aggregated)
         VALUES (?1, ?2, ?3, ?4, ?5, 0)",
        params![item_id, brief_id, kind, comment, target],
    )?;

    if kind != "up" && kind != "down" {
        return Ok(FeedbackOutcome {
            proposal: None,
            message: "短评已记录".to_string(),
        });
    }

    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM feedbacks
          WHERE target = ?1 AND kind = ?2 AND aggregated = 0",
        params![target, kind],
        |row| row.get(0),
    )?;

    if count < 2 {
        return Ok(FeedbackOutcome {
            proposal: None,
            message: format!(
                "已记录：{}「{target}」（同类 {count}/2）",
                if kind == "up" { "偏好" } else { "不偏好" }
            ),
        });
    }

    let delta = if kind == "up" { 0.2 } else { -0.2 };
    let evidence = serde_json::json!({ "count": count });
    conn.execute(
        "INSERT INTO preferences (type, target, delta, status, evidence)
         VALUES (?1, ?2, ?3, 'proposed', ?4)",
        params![target_kind, target, delta, evidence.to_string()],
    )?;
    let id = conn.last_insert_rowid();

    conn.execute(
        "UPDATE feedbacks SET aggregated = 1
          WHERE target = ?1 AND kind = ?2 AND aggregated = 0",
        params![target, kind],
    )?;

    let proposal = conn.query_row(
        "SELECT id, type, target, delta, status, created_at FROM preferences WHERE id = ?1",
        params![id],
        |row| {
            Ok(PreferenceRow {
                id: row.get(0)?,
                kind: row.get(1)?,
                target: row.get(2)?,
                delta: row.get(3)?,
                status: row.get(4)?,
                evidence_count: count,
                created_at: row.get(5)?,
            })
        },
    )?;

    Ok(FeedbackOutcome {
        proposal: Some(proposal),
        message: format!(
            "已累计 {count} 次同类反馈，建议{}「{target}」",
            if delta > 0.0 { "多推" } else { "少推" }
        ),
    })
}

pub fn confirm(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    let affected = conn.execute(
        "UPDATE preferences SET status = 'active' WHERE id = ?1 AND status = 'proposed'",
        params![id],
    )?;
    Ok(affected > 0)
}

pub fn revoke(conn: &Connection, id: i64) -> rusqlite::Result<bool> {
    let affected = conn.execute(
        "UPDATE preferences SET status = 'revoked' WHERE id = ?1",
        params![id],
    )?;
    Ok(affected > 0)
}

/// 生效中的偏好，权重按 30 天半衰期衰减
pub fn active_weighted(conn: &Connection) -> rusqlite::Result<Vec<ActivePreference>> {
    let mut stmt = conn.prepare(
        "SELECT type, target, delta, created_at FROM preferences WHERE status = 'active'",
    )?;
    let rows = stmt.query_map([], |row| {
        let kind: String = row.get(0)?;
        let target: String = row.get(1)?;
        let delta: f64 = row.get(2)?;
        let created_at: String = row.get(3)?;
        Ok((kind, target, delta, created_at))
    })?;

    let now = chrono::Local::now().naive_local();
    let mut out = Vec::new();
    for row in rows {
        let (kind, target, delta, created_at) = row?;
        let age_days = chrono::NaiveDateTime::parse_from_str(&created_at, "%Y-%m-%d %H:%M:%S")
            .map(|t| (now - t).num_days().max(0) as f64)
            .unwrap_or(0.0);
        let weight = delta * 0.5_f64.powf(age_days / 30.0);
        out.push(ActivePreference {
            kind,
            target,
            weight,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("schema.sql")).unwrap();
        conn.execute(
            "INSERT INTO items (id, source, title, url, url_norm) VALUES (1, 'arxiv', 't1', 'u1', 'u1')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO items (id, source, title, url, url_norm) VALUES (2, 'arxiv', 't2', 'u2', 'u2')",
            [],
        )
        .unwrap();
        conn
    }

    #[test]
    fn two_same_feedbacks_create_proposal_and_can_be_revoked() {
        let conn = memory_db();

        let first = submit(&conn, 1, None, "down", None, "课程广告", "keyword").unwrap();
        assert!(first.proposal.is_none(), "一次反馈不应生成偏好");

        let second = submit(&conn, 2, None, "down", None, "课程广告", "keyword").unwrap();
        let proposal = second.proposal.expect("两次同类反馈应生成提案");
        assert_eq!(proposal.target, "课程广告");
        assert!(proposal.delta < 0.0);
        assert_eq!(proposal.status, "proposed");

        assert!(confirm(&conn, proposal.id).unwrap());
        let active = active_weighted(&conn).unwrap();
        assert_eq!(active.len(), 1);
        assert!(active[0].weight < 0.0);

        assert!(revoke(&conn, proposal.id).unwrap());
        assert!(active_weighted(&conn).unwrap().is_empty());
    }
}
