// 反馈与偏好：记录赞踩/短评，聚合同类反馈生成偏好提案，并按时间衰减生效。
// 3.1A 起偏好支持任务级自然语言规则：task_id 隔离防串味、pinned 常驻、paused 临时暂停。

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::Value;

/// 偏好的证据条目（把 evidence JSON 解析成结构化数组）
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceItem {
    pub item_id: Option<i64>,
    pub title: String,
    pub action: String,
    pub comment: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreferenceRow {
    pub id: i64,
    pub kind: String,
    pub target: String,
    /// 人话自然语言规则；为空时已回退为 target
    pub rule_text: String,
    pub delta: f64,
    pub status: String,
    /// NULL 表示全局偏好；非空表示仅作用于指定任务
    pub task_id: Option<i64>,
    pub task_name: Option<String>,
    pub pinned: bool,
    pub paused: bool,
    pub evidence_count: i64,
    pub evidence_items: Vec<EvidenceItem>,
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

const SELECT_PREFIX: &str = "SELECT p.id, p.type, p.target, p.rule_text, p.delta, p.status, \
     p.task_id, t.name, p.pinned, p.paused, p.evidence, p.created_at \
     FROM preferences p LEFT JOIN tasks t ON t.id = p.task_id";

/// 解析 evidence JSON：兼容新格式 {"count":n,"items":[...]}、顶层数组与旧格式 {"count":2}。
fn parse_evidence(raw: Option<&str>) -> (i64, Vec<EvidenceItem>) {
    let Some(text) = raw.map(str::trim).filter(|text| !text.is_empty()) else {
        return (1, Vec::new());
    };
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return (1, Vec::new());
    };
    let items = value
        .get("items")
        .and_then(Value::as_array)
        .or_else(|| value.as_array())
        .map(|array| array.iter().filter_map(evidence_item).collect::<Vec<_>>())
        .unwrap_or_default();
    let count = value
        .get("count")
        .and_then(Value::as_i64)
        .unwrap_or(items.len() as i64);
    (count.max(1), items)
}

fn evidence_item(value: &Value) -> Option<EvidenceItem> {
    let obj = value.as_object()?;
    let text = |key: &str| {
        obj.get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    Some(EvidenceItem {
        item_id: obj.get("itemId").and_then(Value::as_i64),
        title: text("title"),
        action: text("action"),
        comment: text("comment"),
        created_at: text("createdAt"),
    })
}

fn row_to_pref(row: &rusqlite::Row<'_>) -> rusqlite::Result<PreferenceRow> {
    let target: String = row.get(2)?;
    let raw_rule: Option<String> = row.get(3)?;
    let rule_text = raw_rule
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| target.clone());
    let evidence: Option<String> = row.get(10)?;
    let (evidence_count, evidence_items) = parse_evidence(evidence.as_deref());
    Ok(PreferenceRow {
        id: row.get(0)?,
        kind: row.get(1)?,
        target,
        rule_text,
        delta: row.get(4)?,
        status: row.get(5)?,
        task_id: row.get(6)?,
        task_name: row.get(7)?,
        pinned: row.get::<_, i64>(8)? != 0,
        paused: row.get::<_, i64>(9)? != 0,
        evidence_count,
        evidence_items,
        created_at: row.get(11)?,
    })
}

fn by_id(conn: &Connection, id: i64) -> rusqlite::Result<Option<PreferenceRow>> {
    let sql = format!("{SELECT_PREFIX} WHERE p.id = ?1");
    conn.query_row(&sql, params![id], row_to_pref).optional()
}

pub fn list(conn: &Connection) -> rusqlite::Result<Vec<PreferenceRow>> {
    let sql = format!("{SELECT_PREFIX} ORDER BY p.id DESC");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], row_to_pref)?;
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

    // 把参与聚合的反馈明细写入 evidence.items，供记忆页展示证据条目
    let evidence_items: Vec<Value> = {
        let mut stmt = conn.prepare(
            "SELECT f.item_id, COALESCE(i.title, ''), f.kind, COALESCE(f.comment, ''), f.created_at
               FROM feedbacks f LEFT JOIN items i ON i.id = f.item_id
              WHERE f.target = ?1 AND f.kind = ?2 AND f.aggregated = 0
              ORDER BY f.id DESC",
        )?;
        let rows = stmt.query_map(params![target, kind], |row| {
            Ok(serde_json::json!({
                "itemId": row.get::<_, Option<i64>>(0)?,
                "title": row.get::<_, String>(1)?,
                "action": row.get::<_, String>(2)?,
                "comment": row.get::<_, String>(3)?,
                "createdAt": row.get::<_, String>(4)?,
            }))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    let delta = if kind == "up" { 0.2 } else { -0.2 };
    let evidence = serde_json::json!({ "count": count, "items": evidence_items });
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

    let proposal = by_id(conn, id)?;
    Ok(FeedbackOutcome {
        proposal,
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

/// 记忆页直接编辑：改规则文案时同步写 rule_text 与 target；置顶/暂停单独切换。
pub fn update(
    conn: &Connection,
    id: i64,
    rule_text: Option<&str>,
    pinned: Option<bool>,
    paused: Option<bool>,
) -> rusqlite::Result<bool> {
    let rule = rule_text.map(str::trim).filter(|text| !text.is_empty());
    let affected = conn.execute(
        "UPDATE preferences
            SET target = COALESCE(?2, target),
                rule_text = COALESCE(?2, rule_text),
                pinned = COALESCE(?3, pinned),
                paused = COALESCE(?4, paused)
          WHERE id = ?1",
        params![id, rule, pinned.map(|value| value as i64), paused.map(|value| value as i64)],
    )?;
    Ok(affected > 0)
}

/// 权重衰减：pinned=1 永不衰减；其余按 created_at 起 30 天半衰期。
/// SQLite 的 datetime('now') 存的是 UTC，这里必须用 UTC 当前时间计算 age_days，
/// 否则在东八区会产生 8 小时偏差、把衰减算错。
fn weighted_value(delta: f64, created_at: &str, pinned: bool) -> f64 {
    if pinned {
        return delta;
    }
    let now = chrono::Utc::now().naive_utc();
    let age_days = chrono::NaiveDateTime::parse_from_str(created_at, "%Y-%m-%d %H:%M:%S")
        .map(|time| (now - time).num_days().max(0) as f64)
        .unwrap_or(0.0);
    delta * 0.5_f64.powf(age_days / 30.0)
}

/// 生效中的偏好（全量），权重按 30 天半衰期衰减，pinned 不衰减。
pub fn active_weighted(conn: &Connection) -> rusqlite::Result<Vec<ActivePreference>> {
    let mut stmt = conn.prepare(
        "SELECT type, COALESCE(NULLIF(TRIM(rule_text), ''), target), delta, created_at, pinned
           FROM preferences WHERE status = 'active' AND paused = 0",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, f64>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, i64>(4)? != 0,
        ))
    })?;

    let mut out = Vec::new();
    for row in rows {
        let (kind, target, delta, created_at, pinned) = row?;
        out.push(ActivePreference {
            kind,
            target,
            weight: weighted_value(delta, &created_at, pinned),
        });
    }
    Ok(out)
}

/// 当前任务真正生效的偏好：status=active、未暂停，且为全局规则或本任务专属规则。
/// task_id 严格隔离，任务 A 的专属规则绝不会出现在任务 B 的结果里。
pub fn active_for_task(conn: &Connection, task_id: i64) -> rusqlite::Result<Vec<ActivePreference>> {
    let mut stmt = conn.prepare(
        "SELECT type, COALESCE(NULLIF(TRIM(rule_text), ''), target), delta, created_at, pinned
           FROM preferences
          WHERE status = 'active' AND paused = 0
            AND (task_id IS NULL OR task_id = ?1)",
    )?;
    let rows = stmt.query_map(params![task_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, f64>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, i64>(4)? != 0,
        ))
    })?;

    let mut out = Vec::new();
    for row in rows {
        let (kind, target, delta, created_at, pinned) = row?;
        out.push(ActivePreference {
            kind,
            target,
            weight: weighted_value(delta, &created_at, pinned),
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

    fn insert_pref(
        conn: &Connection,
        target: &str,
        delta: f64,
        task_id: Option<i64>,
        pinned: bool,
        paused: bool,
        created_expr: &str,
    ) -> i64 {
        let sql = format!(
            "INSERT INTO preferences (type, target, rule_text, delta, status, task_id, pinned, paused, created_at)
             VALUES ('rule', ?1, ?1, ?2, 'active', ?3, ?4, ?5, {created_expr})"
        );
        conn.execute(
            &sql,
            params![target, delta, task_id, pinned as i64, paused as i64],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn insert_task(conn: &Connection, name: &str) -> i64 {
        conn.execute("INSERT INTO tasks (name) VALUES (?1)", params![name])
            .unwrap();
        conn.last_insert_rowid()
    }

    #[test]
    fn two_same_feedbacks_create_proposal_and_can_be_revoked() {
        let conn = memory_db();

        let first = submit(&conn, 1, None, "down", None, "课程广告", "keyword").unwrap();
        assert!(first.proposal.is_none(), "一次反馈不应生成偏好");

        let second = submit(&conn, 2, None, "down", None, "课程广告", "keyword").unwrap();
        let proposal = second.proposal.expect("两次同类反馈应生成提案");
        assert_eq!(proposal.target, "课程广告");
        assert_eq!(proposal.rule_text, "课程广告", "rule_text 为空时应回退 target");
        assert!(proposal.delta < 0.0);
        assert_eq!(proposal.status, "proposed");
        assert_eq!(proposal.evidence_count, 2);
        assert_eq!(proposal.evidence_items.len(), 2, "应解析出两条证据明细");

        assert!(confirm(&conn, proposal.id).unwrap());
        let active = active_weighted(&conn).unwrap();
        assert_eq!(active.len(), 1);
        assert!(active[0].weight < 0.0);

        assert!(revoke(&conn, proposal.id).unwrap());
        assert!(active_weighted(&conn).unwrap().is_empty());
    }

    #[test]
    fn legacy_evidence_count_is_compatible() {
        let conn = memory_db();
        conn.execute(
            "INSERT INTO preferences (type, target, delta, status, evidence)
             VALUES ('keyword', '旧规则', -0.2, 'active', '{\"count\":2}')",
            [],
        )
        .unwrap();
        let rows = list(&conn).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].evidence_count, 2);
        assert!(rows[0].evidence_items.is_empty(), "旧格式应解析为空证据数组");
        assert_eq!(rows[0].rule_text, "旧规则");
    }

    #[test]
    fn task_scoped_preferences_do_not_leak_across_tasks() {
        let conn = memory_db();
        let task_a = insert_task(&conn, "任务A");
        let task_b = insert_task(&conn, "任务B");
        insert_pref(&conn, "任务A专属：只看国产芯片", 0.2, Some(task_a), true, false, "datetime('now')");
        insert_pref(&conn, "全局：少看政策通稿", -0.2, None, true, false, "datetime('now')");

        let a: Vec<String> = active_for_task(&conn, task_a)
            .unwrap()
            .into_iter()
            .map(|p| p.target)
            .collect();
        let b: Vec<String> = active_for_task(&conn, task_b)
            .unwrap()
            .into_iter()
            .map(|p| p.target)
            .collect();

        assert!(a.iter().any(|t| t.contains("任务A专属")), "任务A应看到自己的专属规则");
        assert!(!b.iter().any(|t| t.contains("任务A专属")), "任务B绝不能串到任务A的规则");
        assert!(a.iter().any(|t| t.contains("全局")), "全局规则应对所有任务生效");
        assert!(b.iter().any(|t| t.contains("全局")));
    }

    #[test]
    fn pinned_never_decays_but_unpinned_decays() {
        let conn = memory_db();
        insert_pref(&conn, "置顶规则", 0.2, None, true, false, "datetime('now','-40 days')");
        insert_pref(&conn, "普通规则", 0.2, None, false, false, "datetime('now','-40 days')");

        let active = active_weighted(&conn).unwrap();
        let pinned = active.iter().find(|p| p.target == "置顶规则").unwrap();
        let unpinned = active.iter().find(|p| p.target == "普通规则").unwrap();
        assert!((pinned.weight - 0.2).abs() < 1e-9, "pinned=1 永不衰减");
        assert!(unpinned.weight < 0.15, "pinned=0 应按 30 天半衰期衰减");
        assert!(unpinned.weight > 0.0);
    }

    #[test]
    fn paused_preference_is_inactive_until_resumed() {
        let conn = memory_db();
        let id = insert_pref(&conn, "临时暂停规则", 0.2, None, true, true, "datetime('now')");
        assert!(active_for_task(&conn, 1).unwrap().is_empty(), "暂停后不参与权重");

        assert!(update(&conn, id, None, None, Some(false)).unwrap());
        let active = active_for_task(&conn, 1).unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].target, "临时暂停规则");
    }

    #[test]
    fn update_preference_edits_rule_text_and_pins() {
        let conn = memory_db();
        let id = insert_pref(&conn, "旧文案", 0.2, None, false, false, "datetime('now')");

        assert!(update(&conn, id, Some("新文案：多看一手基准测试"), Some(true), None).unwrap());
        let row = &list(&conn).unwrap()[0];
        assert_eq!(row.rule_text, "新文案：多看一手基准测试");
        assert_eq!(row.target, "新文案：多看一手基准测试", "target 应同步更新");
        assert!(row.pinned);
        assert!(!row.paused);
    }
}
