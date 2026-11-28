// 反馈与偏好：记录赞踩/短评，聚合同类反馈生成偏好提案，并按时间衰减生效。
// 3.1A 起偏好支持任务级自然语言规则：task_id 隔离防串味、pinned 常驻、paused 临时暂停。

use rusqlite::{Connection, OptionalExtension, params};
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

/// 简报里每个条目的当前反馈状态（用于前端恢复按钮高亮）
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BriefFeedbackState {
    pub item_id: i64,
    pub kind: String,
}

/// 待提炼的未聚合反馈明细（含条目标题与摘要，供模型判断规律）
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskFeedbackEvidence {
    pub id: i64,
    pub item_id: Option<i64>,
    pub title: String,
    pub snippet: String,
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
    /// 偏好提炼 / 对话确认时给出的理由
    pub evidence_reason: String,
    /// 证据来源：feedback（赞踩与短评）或 chat（对话确认）
    pub evidence_source: String,
    pub created_at: String,
}

pub struct ActivePreference {
    pub kind: String,
    pub target: String,
    pub weight: f64,
}

const SELECT_PREFIX: &str = "SELECT p.id, p.type, p.target, p.rule_text, p.delta, p.status, \
     p.task_id, t.name, p.pinned, p.paused, p.evidence, p.created_at \
     FROM preferences p LEFT JOIN tasks t ON t.id = p.task_id";

/// 解析 evidence JSON：兼容新格式 {"count":n,"reason":..,"source":..,"items":[...]}、
/// 顶层数组与旧格式 {"count":2}。
fn parse_evidence(raw: Option<&str>) -> (i64, Vec<EvidenceItem>, String, String) {
    let Some(text) = raw.map(str::trim).filter(|text| !text.is_empty()) else {
        return (1, Vec::new(), String::new(), String::new());
    };
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return (1, Vec::new(), String::new(), String::new());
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
    let reason = value
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let source = value
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    // 旧数据没有 source：有反馈明细即视为 feedback，否则留空
    let source = if !source.is_empty() {
        source
    } else if !items.is_empty() {
        "feedback".to_string()
    } else {
        String::new()
    };
    (count.max(1), items, reason, source)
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
    let (evidence_count, evidence_items, evidence_reason, evidence_source) =
        parse_evidence(evidence.as_deref());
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
        evidence_reason,
        evidence_source,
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

/// 简报里每个条目当前已选的反馈（up/down），用于前端恢复按钮高亮。
/// brief_id <= 0 视为「今日总览」虚拟简报：汇总今天所有真实简报里各条目的最新状态。
pub fn list_brief_feedbacks(
    conn: &Connection,
    brief_id: i64,
) -> rusqlite::Result<Vec<BriefFeedbackState>> {
    let pairs: Vec<(Option<i64>, String)> = if brief_id <= 0 {
        let mut stmt = conn.prepare(
            "SELECT f.item_id, f.kind
               FROM feedbacks f JOIN briefs b ON b.id = f.brief_id
              WHERE f.kind IN ('up','down') AND f.brief_id IS NOT NULL
                AND date(b.created_at, 'localtime') = date('now', 'localtime')
              ORDER BY f.id ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    } else {
        let mut stmt = conn.prepare(
            "SELECT item_id, kind FROM feedbacks
              WHERE brief_id = ?1 AND kind IN ('up','down')
              ORDER BY id ASC",
        )?;
        let rows = stmt.query_map(params![brief_id], |row| {
            Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };

    let mut latest: std::collections::BTreeMap<i64, String> = std::collections::BTreeMap::new();
    for (item_id, kind) in pairs {
        if let Some(item_id) = item_id {
            latest.insert(item_id, kind);
        }
    }
    Ok(latest
        .into_iter()
        .map(|(item_id, kind)| BriefFeedbackState { item_id, kind })
        .collect())
}

/// 取消某条目在某期简报下的赞/踩：删除该条目全部 up/down 残留行，避免旧库重复行复活
pub fn cancel_votes(
    conn: &Connection,
    item_id: i64,
    brief_id: Option<i64>,
) -> rusqlite::Result<usize> {
    conn.execute(
        "DELETE FROM feedbacks
          WHERE item_id = ?1 AND brief_id IS ?2 AND kind IN ('up','down')",
        params![item_id, brief_id],
    )
}

/// 该任务及全局下所有未撤销的规则（active / proposed），供提炼时避免重复建议
pub fn rules_for_task(conn: &Connection, task_id: i64) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT COALESCE(NULLIF(TRIM(rule_text), ''), target)
           FROM preferences
          WHERE status IN ('active','proposed')
            AND (task_id IS NULL OR task_id = ?1)
          ORDER BY id DESC",
    )?;
    let rows = stmt.query_map(params![task_id], |row| row.get::<_, String>(0))?;
    rows.collect()
}

/// 落库前的精确去重：同任务或全局下已存在同文案的 active/proposed 规则
pub fn exists_similar_rule(
    conn: &Connection,
    task_id: i64,
    rule_text: &str,
) -> rusqlite::Result<bool> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM preferences
          WHERE status IN ('active','proposed')
            AND (task_id IS NULL OR task_id = ?1)
            AND TRIM(COALESCE(NULLIF(TRIM(rule_text), ''), target)) = TRIM(?2)",
        params![task_id, rule_text],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

/// 核对这批反馈 id 是否仍然存在（用户可能已取消删除），返回仍存在的 id
pub fn existing_feedback_ids(conn: &Connection, ids: &[i64]) -> rusqlite::Result<Vec<i64>> {
    let mut stmt = conn.prepare("SELECT 1 FROM feedbacks WHERE id = ?1")?;
    let mut existing = Vec::new();
    for id in ids {
        if stmt
            .query_row(params![id], |_| Ok(()))
            .optional()?
            .is_some()
        {
            existing.push(*id);
        }
    }
    Ok(existing)
}

/// 某任务下尚未聚合的反馈明细（含条目标题与摘要，供模型判断共同规律）
pub fn unaggregated_for_task(
    conn: &Connection,
    task_id: i64,
) -> rusqlite::Result<Vec<TaskFeedbackEvidence>> {
    let mut stmt = conn.prepare(
        "SELECT f.id, f.item_id, COALESCE(i.title, ''), COALESCE(i.snippet, ''),
                f.kind, COALESCE(f.comment, ''), f.created_at
           FROM feedbacks f LEFT JOIN items i ON i.id = f.item_id
          WHERE f.aggregated = 0 AND f.task_id = ?1
          ORDER BY f.id ASC",
    )?;
    let rows = stmt.query_map(params![task_id], |row| {
        Ok(TaskFeedbackEvidence {
            id: row.get(0)?,
            item_id: row.get(1)?,
            title: row.get(2)?,
            snippet: row.get(3)?,
            action: row.get(4)?,
            comment: row.get(5)?,
            created_at: row.get(6)?,
        })
    })?;
    rows.collect()
}

/// 写入一条任务级 proposed 提案，evidence 为完整结构化反馈数组
pub fn insert_proposed(
    conn: &Connection,
    task_id: Option<i64>,
    rule_text: &str,
    direction: &str,
    reason: &str,
    evidence: &[TaskFeedbackEvidence],
) -> rusqlite::Result<PreferenceRow> {
    let delta = if direction == "avoid" { -0.2 } else { 0.2 };
    let items: Vec<Value> = evidence
        .iter()
        .map(|entry| {
            serde_json::json!({
                "itemId": entry.item_id,
                "title": entry.title,
                "action": entry.action,
                "comment": entry.comment,
                "createdAt": entry.created_at,
            })
        })
        .collect();
    let evidence_json = serde_json::json!({
        "count": items.len(),
        "reason": reason,
        "items": items,
    });
    conn.execute(
        "INSERT INTO preferences (type, target, rule_text, delta, status, task_id, pinned, paused, evidence)
         VALUES ('rule', ?1, ?1, ?2, 'proposed', ?3, 0, 0, ?4)",
        params![rule_text, delta, task_id, evidence_json.to_string()],
    )?;
    let id = conn.last_insert_rowid();
    by_id(conn, id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)
}

/// 把一批反馈标记为已聚合，避免重复提炼同一批记录
pub fn mark_aggregated(conn: &Connection, ids: &[i64]) -> rusqlite::Result<()> {
    for id in ids {
        conn.execute(
            "UPDATE feedbacks SET aggregated = 1 WHERE id = ?1",
            params![id],
        )?;
    }
    Ok(())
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
        params![
            id,
            rule,
            pinned.map(|value| value as i64),
            paused.map(|value| value as i64)
        ],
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

    fn insert_feedback(
        conn: &Connection,
        item_id: i64,
        brief_id: Option<i64>,
        task_id: Option<i64>,
        kind: &str,
        comment: Option<&str>,
    ) -> i64 {
        conn.execute(
            "INSERT INTO feedbacks (item_id, brief_id, task_id, kind, comment, aggregated)
             VALUES (?1, ?2, ?3, ?4, ?5, 0)",
            params![item_id, brief_id, task_id, kind, comment],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn insert_brief(conn: &Connection, task_id: Option<i64>) -> i64 {
        conn.execute(
            "INSERT INTO briefs (trigger, task_id, status, digest) VALUES ('manual', ?1, 'ready', '{}')",
            params![task_id],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    #[test]
    fn insert_proposed_persists_full_evidence_and_task_scope() {
        let conn = memory_db();
        let task_id = insert_task(&conn, "AI 大模型动向");
        let brief_id = insert_brief(&conn, Some(task_id));
        insert_feedback(&conn, 1, Some(brief_id), Some(task_id), "down", None);
        insert_feedback(
            &conn,
            2,
            Some(brief_id),
            Some(task_id),
            "comment",
            Some("这种空泛融资通稿没信息量"),
        );

        let evidence = unaggregated_for_task(&conn, task_id).unwrap();
        assert_eq!(evidence.len(), 2, "应读出该任务下未聚合反馈");
        let proposal = insert_proposed(
            &conn,
            Some(task_id),
            "减少无实质进展的泛泛融资通稿",
            "avoid",
            "多条反馈都对空泛融资消息点了不感兴趣",
            &evidence,
        )
        .unwrap();

        assert_eq!(proposal.status, "proposed");
        assert_eq!(proposal.task_id, Some(task_id));
        assert_eq!(proposal.task_name.as_deref(), Some("AI 大模型动向"));
        assert_eq!(proposal.rule_text, "减少无实质进展的泛泛融资通稿");
        assert_eq!(proposal.target, proposal.rule_text);
        assert!(proposal.delta < 0.0);
        assert!(!proposal.pinned);
        assert_eq!(proposal.evidence_count, 2);
        assert_eq!(proposal.evidence_items.len(), 2, "应写入完整 evidence 数组");
        assert_eq!(proposal.evidence_items[0].title, "t1");
        assert!(
            proposal
                .evidence_items
                .iter()
                .any(|entry| entry.action == "comment" && entry.comment.contains("融资"))
        );

        // 提炼返回的 reason 必须写进 evidence JSON，供记忆页展示
        let evidence_raw: String = conn
            .query_row(
                "SELECT evidence FROM preferences WHERE id = ?1",
                params![proposal.id],
                |row| row.get(0),
            )
            .unwrap();
        let evidence_json: serde_json::Value = serde_json::from_str(&evidence_raw).unwrap();
        assert_eq!(
            evidence_json["reason"],
            "多条反馈都对空泛融资消息点了不感兴趣"
        );

        // 聚合后这批反馈不再出现在待提炼集合，避免每点一次都重算同一批
        let ids: Vec<i64> = evidence.iter().map(|entry| entry.id).collect();
        mark_aggregated(&conn, &ids).unwrap();
        assert!(unaggregated_for_task(&conn, task_id).unwrap().is_empty());
    }

    #[test]
    fn list_brief_feedbacks_returns_latest_state_per_item() {
        let conn = memory_db();
        let brief_id = insert_brief(&conn, None);
        insert_feedback(&conn, 1, Some(brief_id), None, "up", None);
        insert_feedback(&conn, 1, Some(brief_id), None, "down", None);
        insert_feedback(&conn, 2, Some(brief_id), None, "down", None);

        let states = list_brief_feedbacks(&conn, brief_id).unwrap();
        assert_eq!(states.len(), 2, "每个条目只保留最新一条反馈");
        let item1 = states.iter().find(|state| state.item_id == 1).unwrap();
        assert_eq!(item1.kind, "down", "改点后应恢复为最新状态");
        let item2 = states.iter().find(|state| state.item_id == 2).unwrap();
        assert_eq!(item2.kind, "down");
    }

    #[test]
    fn cancel_votes_removes_highlight_and_clears_unaggregated() {
        let conn = memory_db();
        let task_id = insert_task(&conn, "任务A");
        let brief_id = insert_brief(&conn, Some(task_id));
        // 模拟旧库残留：同条目同简报存在重复 up 行
        insert_feedback(&conn, 1, Some(brief_id), Some(task_id), "up", None);
        insert_feedback(&conn, 1, Some(brief_id), Some(task_id), "up", None);
        assert_eq!(list_brief_feedbacks(&conn, brief_id).unwrap().len(), 1);
        assert_eq!(unaggregated_for_task(&conn, task_id).unwrap().len(), 2);

        let removed = cancel_votes(&conn, 1, Some(brief_id)).unwrap();
        assert_eq!(removed, 2, "取消应删除该条目全部 up/down 残留行");
        assert!(list_brief_feedbacks(&conn, brief_id).unwrap().is_empty());
        assert!(
            unaggregated_for_task(&conn, task_id).unwrap().is_empty(),
            "取消后未聚合集合应清空"
        );
    }

    #[test]
    fn list_brief_feedbacks_zero_returns_today_across_briefs() {
        let conn = memory_db();
        let brief_a = insert_brief(&conn, None);
        let brief_b = insert_brief(&conn, None);
        insert_feedback(&conn, 1, Some(brief_a), None, "up", None);
        insert_feedback(&conn, 2, Some(brief_b), None, "down", None);
        // 昨天的简报不应计入今日总览
        conn.execute(
            "INSERT INTO briefs (trigger, status, digest, created_at)
             VALUES ('manual', 'ready', '{}', datetime('now','localtime','-2 days'))",
            [],
        )
        .unwrap();
        let old_brief = conn.last_insert_rowid();
        insert_feedback(&conn, 1, Some(old_brief), None, "down", None);

        let states = list_brief_feedbacks(&conn, 0).unwrap();
        assert_eq!(states.len(), 2, "只汇总今天所有简报里的条目状态");
        assert_eq!(
            states.iter().find(|s| s.item_id == 1).unwrap().kind,
            "up",
            "不应被昨天的 down 覆盖"
        );
        assert_eq!(states.iter().find(|s| s.item_id == 2).unwrap().kind, "down");
    }

    #[test]
    fn exists_similar_rule_detects_proposed_and_paused_rules() {
        let conn = memory_db();
        let task_id = insert_task(&conn, "任务A");
        let brief_id = insert_brief(&conn, Some(task_id));
        insert_feedback(&conn, 1, Some(brief_id), Some(task_id), "down", None);
        let evidence = unaggregated_for_task(&conn, task_id).unwrap();
        assert!(!exists_similar_rule(&conn, task_id, "减少泛泛融资通稿").unwrap());

        insert_proposed(
            &conn,
            Some(task_id),
            "减少泛泛融资通稿",
            "avoid",
            "反馈一致",
            &evidence,
        )
        .unwrap();
        assert!(
            exists_similar_rule(&conn, task_id, "减少泛泛融资通稿").unwrap(),
            "已存在的 proposed 规则必须被识别，避免重复提炼"
        );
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
        assert!(
            rows[0].evidence_items.is_empty(),
            "旧格式应解析为空证据数组"
        );
        assert_eq!(rows[0].rule_text, "旧规则");
    }

    #[test]
    fn task_scoped_preferences_do_not_leak_across_tasks() {
        let conn = memory_db();
        let task_a = insert_task(&conn, "任务A");
        let task_b = insert_task(&conn, "任务B");
        insert_pref(
            &conn,
            "任务A专属：只看国产芯片",
            0.2,
            Some(task_a),
            true,
            false,
            "datetime('now')",
        );
        insert_pref(
            &conn,
            "全局：少看政策通稿",
            -0.2,
            None,
            true,
            false,
            "datetime('now')",
        );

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

        assert!(
            a.iter().any(|t| t.contains("任务A专属")),
            "任务A应看到自己的专属规则"
        );
        assert!(
            !b.iter().any(|t| t.contains("任务A专属")),
            "任务B绝不能串到任务A的规则"
        );
        assert!(
            a.iter().any(|t| t.contains("全局")),
            "全局规则应对所有任务生效"
        );
        assert!(b.iter().any(|t| t.contains("全局")));
    }

    #[test]
    fn pinned_never_decays_but_unpinned_decays() {
        let conn = memory_db();
        insert_pref(
            &conn,
            "置顶规则",
            0.2,
            None,
            true,
            false,
            "datetime('now','-40 days')",
        );
        insert_pref(
            &conn,
            "普通规则",
            0.2,
            None,
            false,
            false,
            "datetime('now','-40 days')",
        );

        let active = active_for_task(&conn, 0).unwrap();
        let pinned = active.iter().find(|p| p.target == "置顶规则").unwrap();
        let unpinned = active.iter().find(|p| p.target == "普通规则").unwrap();
        assert!((pinned.weight - 0.2).abs() < 1e-9, "pinned=1 永不衰减");
        assert!(unpinned.weight < 0.15, "pinned=0 应按 30 天半衰期衰减");
        assert!(unpinned.weight > 0.0);
    }

    #[test]
    fn paused_preference_is_inactive_until_resumed() {
        let conn = memory_db();
        let id = insert_pref(
            &conn,
            "临时暂停规则",
            0.2,
            None,
            true,
            true,
            "datetime('now')",
        );
        assert!(
            active_for_task(&conn, 1).unwrap().is_empty(),
            "暂停后不参与权重"
        );

        assert!(update(&conn, id, None, None, Some(false)).unwrap());
        let active = active_for_task(&conn, 1).unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].target, "临时暂停规则");
    }

    #[test]
    fn update_preference_edits_rule_text_and_pins() {
        let conn = memory_db();
        let id = insert_pref(&conn, "旧文案", 0.2, None, false, false, "datetime('now')");

        assert!(
            update(
                &conn,
                id,
                Some("新文案：多看一手基准测试"),
                Some(true),
                None
            )
            .unwrap()
        );
        let row = &list(&conn).unwrap()[0];
        assert_eq!(row.rule_text, "新文案：多看一手基准测试");
        assert_eq!(row.target, "新文案：多看一手基准测试", "target 应同步更新");
        assert!(row.pinned);
        assert!(!row.paused);
    }
}
