// AI 分块抽取、预分级与草稿微调（1.3）。所有对外纯函数均可单测。

use serde_json::Value;

use super::*;

/// 超过该行数才分块
pub const CHUNK_THRESHOLD: usize = 30;
/// 每批行数
pub const CHUNK_SIZE: usize = 25;

const EXTRACT_SYSTEM: &str = r#"你是通用时刻表与重要事件节点结构化助手。输入是一段事件/日程/节点名单文本（可能带表头，场景不限，如学术会议、产品发布、财报披露、行业大会、考试或竞赛报名、政策/项目申报、游戏影视发售、演出赛事等）与用户个人背景。
只输出 JSON：
{"items":[{"name":"事件名称","category":"事件类型","level":"级别或标签（可选）","organizer":"主办方或发布方","estimatedWindow":"每年3-4月或2026年Q3","estimatedMonth":3,"notes":"备注","priority":"focus","recurring":true,"triageReason":"一句中文关注理由"}]}

规则：
1. 每一行有效事件抽取一项，忽略空行与纯表头行；name 必填，其余可空字符串/null。
2. estimatedMonth 为 1-12 整数或 null；estimatedWindow 为大致时间窗文字或 null。
3. priority 采用二元关注模型（所有条目都会一视同仁持续追踪，仅巡检频次和排序不同）：
   - "focus"：与用户背景高度契合、或影响重大的「重点关注」事件（一般占 20%-40%，也可按用户明确要求标注）
   - "normal"：常规「普通追踪」事件
4. recurring 为布尔值：按年/定期循环举办的事件（如年度大会、年度财报季、年度考试/竞赛）为 true；单次事件（如某型号单次发布会、某款游戏发售、某次临时申报）为 false；无法判断时默认 true。
5. triageReason 用一句简短中文说明为何标为重点关注或普通追踪。
6. 严禁编造输入中不存在的事件；只输出 JSON，不要解释或代码块标记。"#;

const REFINE_SYSTEM: &str = r#"你在帮用户微调一份通用时刻表追踪清单草稿。输入包含：用户画像、上传文件时的背景说明、最近几轮对话历史、当前条目的精简信息（索引、名称、类型、级别、主办方、预计窗口、备注、当前关注度、理由）与用户最新一句话。
你要结合画像和历史准确理解指代（如"刚才提到的那两个"）与条件（如"国际顶会""上半年截止的"）。
只输出 JSON：
{"reply":"一句中文回复，自然说明改了什么","updates":[{"index":0,"priority":"focus","triageReason":"新理由","notes":"可选新备注","estimatedWindow":"可选新窗口"}],"removeIndices":[2]}

规则：
1. 若用户只是提问/探讨（如"为什么把这个标成重点关注"），reply 正常回答，updates 与 removeIndices 必须为空数组。
2. 若用户要求调整重点关注状态、备注、时间窗或删除条目，updates 只列需要改动的条目索引及要改的字段（不需要改的字段省略）；removeIndices 只列要删除的索引。绝对不要输出所有条目。
3. index 必须来自输入条目，禁止编造；priority 只能是 "focus"（重点关注）或 "normal"（普通追踪）；notes 与 estimatedWindow 可选。
4. reply 里用一句话说明本次改动（如"已将 3 项设为重点关注，移除 1 项"），纯探讨时正常作答即可。
5. 只输出 JSON，不要解释或代码块标记。"#;

const RSS_SELECT_SYSTEM: &str = r#"你是时刻表清单情报源规划助手。给定一份新建时刻表清单的名称、背景与样本事件列表，以及用户当前已启用的 RSS 订阅源目录（含 id、name、tags）。
请判断哪些 RSS 订阅源会发布该清单事件的最新公告、发售/发布消息或日程变动。
只输出 JSON：
{"feedIds":[1,5],"reason":"一句中文说明为何选这些源（或为何不选）"}

规则：
1. 只从输入提供的 availableFeeds 中挑选确实相关的 id，最多选 6 个；严禁编造不存在的 id。
2. 宁缺毋滥：若清单属于小众/高校/内部/定向申报类，现有 RSS 目录里没有匹配领域的源，必须返回 {"feedIds":[]}，不要强行凑无关分类（如把娱乐/体育源绑给学术/科技清单）。
3. 只输出 JSON，不要解释或代码块标记。"#;

/// 校验并解析优先级字符串：仅接受 focus/normal 及历史兼容的 P0/P1/P2/重点/普通，其余视为非法
fn parse_valid_priority(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("focus")
        || trimmed.eq_ignore_ascii_case("p0")
        || trimmed == "重点"
        || trimmed == "重点关注"
    {
        Some("focus".to_string())
    } else if trimmed.eq_ignore_ascii_case("normal")
        || trimmed.eq_ignore_ascii_case("p1")
        || trimmed.eq_ignore_ascii_case("p2")
        || trimmed == "普通"
        || trimmed == "普通追踪"
    {
        Some("normal".to_string())
    } else {
        None
    }
}

/// 严格校验模型返回的补丁：过滤越界 index、非法关注度（忽略整条），可选字段仅在合法时保留。
/// 供单测与 refine_watchlist_draft 调用，确保脏数据不污染前端状态。
pub fn validate_refine_result(raw: RefineResult, item_count: usize) -> RefineResult {
    let mut updates: Vec<DraftUpdate> = Vec::new();
    let mut used = std::collections::HashSet::new();
    for u in raw.updates {
        if u.index >= item_count {
            crate::logging::warn(&format!(
                "微调补丁 index {} 越界（共 {item_count} 项），已忽略",
                u.index
            ));
            continue;
        }
        // 关注度可选：填了就必须是合法值，非法则整条忽略；不填表示只改其它字段
        let priority = match u.priority {
            Some(p) => match parse_valid_priority(&p) {
                Some(norm) => Some(norm),
                None => {
                    crate::logging::warn(&format!(
                        "微调补丁 index {} 关注度非法「{p}」，已忽略该条",
                        u.index
                    ));
                    continue;
                }
            },
            None => None,
        };
        if !used.insert(u.index) {
            continue;
        }
        updates.push(DraftUpdate {
            index: u.index,
            priority,
            triage_reason: u
                .triage_reason
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            notes: u
                .notes
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            estimated_window: u
                .estimated_window
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
        });
    }
    let mut remove_indices: Vec<usize> = raw
        .remove_indices
        .into_iter()
        .filter(|i| *i < item_count)
        .collect();
    remove_indices.sort_unstable();
    remove_indices.dedup();
    RefineResult {
        reply: raw.reply,
        updates,
        remove_indices,
    }
}

// ---------- JSON 容错解析 ----------

fn strip_fences(text: &str) -> &str {
    let mut t = text.trim();
    if let Some(rest) = t.strip_prefix("```json") {
        t = rest.trim();
    } else if let Some(rest) = t.strip_prefix("```") {
        t = rest.trim();
    }
    if let Some(rest) = t.strip_suffix("```") {
        t = rest.trim();
    }
    t
}

/// 从模型输出容错解析抽取结果：围栏、前后叙述、字段缺失/类型异常均兜底
pub fn parse_extract_json(content: &str) -> Vec<PreviewItem> {
    let text = strip_fences(content);
    let value: Value = serde_json::from_str(text)
        .or_else(|_| {
            let start = text.find('{').ok_or_else(|| {
                serde_json::Error::io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "no json object",
                ))
            })?;
            let end = text.rfind('}').ok_or_else(|| {
                serde_json::Error::io(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "no json end",
                ))
            })?;
            serde_json::from_str(&text[start..=end])
        })
        .unwrap_or(Value::Null);

    let arr = value.get("items").and_then(|v| v.as_array());
    let arr = match arr {
        Some(a) => a,
        None => return Vec::new(),
    };
    arr.iter()
        .filter_map(|v| {
            let name = as_string(v.get("name")).trim().to_string();
            if name.is_empty() {
                return None;
            }
            let priority = super::state_machine::normalize_priority(&as_string(v.get("priority")))
                .to_string();
            let recurring = v
                .get("recurring")
                .and_then(|b| b.as_bool())
                .unwrap_or(true);
            let month = v
                .get("estimatedMonth")
                .and_then(|m| m.as_i64())
                .and_then(|m| {
                    if (1..=12).contains(&m) {
                        Some(m as i32)
                    } else {
                        None
                    }
                });
            Some(PreviewItem {
                name,
                category: optional_string(v.get("category")),
                level: optional_string(v.get("level")),
                organizer: optional_string(v.get("organizer")),
                notes: optional_string(v.get("notes")),
                estimated_window: optional_string(v.get("estimatedWindow")),
                estimated_month: month,
                priority,
                recurring,
                triage_reason: optional_string(v.get("triageReason")),
            })
        })
        .collect()
}

/// 解析草稿微调结果
pub fn parse_refine_json(content: &str) -> RefineResult {
    let text = strip_fences(content);
    let value: Value = match serde_json::from_str::<Value>(text) {
        Ok(v) => v,
        Err(_) => {
            let start = text.find('{');
            let end = text.rfind('}');
            match (start, end) {
                (Some(s), Some(e)) if e > s => {
                    serde_json::from_str::<Value>(&text[s..=e]).unwrap_or(Value::Null)
                }
                _ => Value::Null,
            }
        }
    };

    let reply = as_string(value.get("reply"));
    let updates: Vec<DraftUpdate> = value
        .get("updates")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|u| {
                    let index = u.get("index").and_then(|x| x.as_u64())? as usize;
                    // 保留原始值交 validate_refine_result 严格校验；缺失为 None（只改其它字段）
                    let priority = optional_string(u.get("priority")).map(|s| s.to_uppercase());
                    Some(DraftUpdate {
                        index,
                        priority,
                        triage_reason: optional_string(u.get("triageReason")),
                        notes: optional_string(u.get("notes")),
                        estimated_window: optional_string(u.get("estimatedWindow")),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let remove_indices: Vec<usize> = value
        .get("removeIndices")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_u64().map(|n| n as usize))
                .collect()
        })
        .unwrap_or_default();
    RefineResult {
        reply,
        updates,
        remove_indices,
    }
}

fn as_string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn optional_string(v: Option<&Value>) -> Option<String> {
    match v {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

/// 创建时刻表清单时，由 Agent 根据清单名称、样本条目与用户已启用的 RSS 目录，自动挑选最相关的 RSS 源 ID。
/// 任何异常或无匹配源时安全回退空列表，绝不阻塞清单创建。
pub async fn select_rss_feeds_for_watchlist(
    cfg: &crate::settings::LlmConfig,
    watchlist_name: &str,
    background: &str,
    items: &[PreviewItem],
    available_feeds: &[crate::providers::rss::RssFeed],
) -> Vec<i64> {
    if available_feeds.is_empty() || items.is_empty() || cfg.api_key.trim().is_empty() {
        return Vec::new();
    }
    let valid_ids: std::collections::HashSet<i64> = available_feeds.iter().map(|f| f.id).collect();
    let sample_items: Vec<Value> = items
        .iter()
        .take(15)
        .map(|it| {
            serde_json::json!({
                "name": it.name,
                "category": it.category,
                "organizer": it.organizer,
            })
        })
        .collect();
    let feed_catalog: Vec<Value> = available_feeds
        .iter()
        .map(|f| {
            serde_json::json!({
                "id": f.id,
                "name": f.name,
                "tags": f.tags,
            })
        })
        .collect();
    let user = serde_json::json!({
        "watchlistName": watchlist_name,
        "background": background,
        "sampleItems": sample_items,
        "availableFeeds": feed_catalog,
    })
    .to_string();

    let Ok(content) = crate::llm::json_completion(cfg, RSS_SELECT_SYSTEM, &user).await else {
        return Vec::new();
    };
    let text = strip_fences(&content);
    let value: Value = serde_json::from_str(text)
        .or_else(|_| match (text.find('{'), text.rfind('}')) {
            (Some(s), Some(e)) if e > s => serde_json::from_str(&text[s..=e]),
            _ => Ok(Value::Null),
        })
        .unwrap_or(Value::Null);

    let mut picked: Vec<i64> = Vec::new();
    if let Some(arr) = value.get("feedIds").and_then(|v| v.as_array()) {
        for raw in arr {
            if let Some(id) = raw.as_i64() {
                if valid_ids.contains(&id) && !picked.contains(&id) {
                    picked.push(id);
                    if picked.len() >= 6 {
                        break;
                    }
                }
            }
        }
    }
    picked
}

// ---------- 分块 ----------

/// 按行数把清单分成若干批；超过阈值才分块，每批带表头（第一行）。
/// 返回每批的文本（已含表头）。
pub fn chunk_lines(lines: &[String]) -> Vec<String> {
    if lines.is_empty() {
        return Vec::new();
    }
    if lines.len() <= CHUNK_THRESHOLD {
        return vec![lines.join("\n")];
    }
    let header = &lines[0];
    let body = &lines[1..];
    let mut chunks: Vec<String> = Vec::new();
    for part in body.chunks(CHUNK_SIZE) {
        let mut batch = Vec::with_capacity(part.len() + 1);
        batch.push(header.clone());
        batch.extend_from_slice(part);
        chunks.push(batch.join("\n"));
    }
    chunks
}

/// 从模型输出抽取并做分块调用（纯逻辑版，供测试与调用方复用）。
/// caller 接收每个批次的文本并返回该批原始模型输出。
pub fn extract_with_chunks<F>(
    lines: &[String],
    background: &str,
    mut caller: F,
) -> (Vec<PreviewItem>, usize, usize)
where
    F: FnMut(&str, &str) -> Result<String, String>,
{
    let chunks = chunk_lines(lines);
    let mut all = Vec::new();
    let mut ok = 0;
    let mut failed = 0;
    for chunk in &chunks {
        let user = serde_json::json!({
            "background": background,
            "content": chunk,
        })
        .to_string();
        match caller(EXTRACT_SYSTEM, &user) {
            Ok(content) => {
                let items = parse_extract_json(&content);
                if items.is_empty() {
                    failed += 1;
                    crate::logging::warn("抽取批次返回空条目，视为失败批次");
                } else {
                    ok += 1;
                    all.extend(items);
                }
            }
            Err(e) => {
                failed += 1;
                crate::logging::warn(&format!("抽取批次调用失败：{e}"));
            }
        }
    }
    (all, ok, failed)
}

/// 抽取并发上限：避免大表格一次性把所有分片打进接口触发限流
pub const EXTRACT_CONCURRENCY: usize = 2;

/// 异步分块抽取：真正限制并发数为 2（Semaphore 控制），顺序汇总保证稳定顺序。
/// 所有批次都失败时返回明确错误，避免静默产出 0 项空草稿卡。
pub async fn extract_async(
    cfg: &crate::settings::LlmConfig,
    lines: &[String],
    background: &str,
) -> Result<(Vec<PreviewItem>, usize, usize), String> {
    let chunks = chunk_lines(lines);
    if chunks.is_empty() {
        return Err("没有可解析的文本内容".to_string());
    }
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(EXTRACT_CONCURRENCY));
    let mut set = tokio::task::JoinSet::new();
    for (idx, chunk) in chunks.iter().enumerate() {
        let cfg = cfg.clone();
        let bg = background.to_string();
        let content = chunk.clone();
        let permit = semaphore.clone();
        set.spawn(async move {
            // 获取信号量许可后才发起请求，同时最多 EXTRACT_CONCURRENCY 个在飞
            let _guard = permit.acquire_owned().await.map_err(|e| e.to_string())?;
            let user = serde_json::json!({ "background": bg, "content": content }).to_string();
            let out = crate::llm::json_completion(&cfg, EXTRACT_SYSTEM, &user).await;
            Ok::<_, String>((idx, out))
        });
    }
    let mut buffer: Vec<(usize, Option<String>)> = Vec::new();
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok(Ok((idx, Ok(content)))) => buffer.push((idx, Some(content))),
            Ok(Ok((idx, Err(e)))) => {
                crate::logging::warn(&format!("抽取批次 {idx} 调用失败：{e}"));
                buffer.push((idx, None));
            }
            Ok(Err(e)) => crate::logging::warn(&format!("抽取任务许可获取失败：{e}")),
            Err(e) => crate::logging::warn(&format!("抽取任务异常：{e}")),
        }
    }
    buffer.sort_by_key(|(idx, _)| *idx);

    let mut all = Vec::new();
    let mut ok = 0;
    let mut failed = 0;
    for (idx, content) in buffer {
        match content {
            Some(text) => {
                let items = parse_extract_json(&text);
                if items.is_empty() {
                    failed += 1;
                    crate::logging::warn(&format!("抽取批次 {idx} 解析出 0 项，视为失败"));
                } else {
                    ok += 1;
                    all.extend(items);
                }
            }
            None => failed += 1,
        }
    }
    if ok == 0 {
        return Err(format!(
            "全部 {failed} 个批次均抽取失败，未得到任何事件条目；请检查模型配置或换一份清单再试"
        ));
    }
    Ok((all, ok, failed))
}

/// 异步草稿微调：带上用户画像、背景说明、最近对话历史与条目完整字段。
/// 返回经过严格校验的局部补丁（越界/非法分级已过滤）。
pub async fn refine_async(
    cfg: &crate::settings::LlmConfig,
    draft: &[super::PreviewItem],
    user_text: &str,
    history: &[super::ChatTurn],
    background: &str,
    profile_hint: &str,
) -> Result<RefineResult, String> {
    // 条目精简但保留全部关键字段；为空的省略以省 token
    let items: Vec<Value> = draft
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let mut obj = serde_json::json!({
                "index": i,
                "name": item.name,
                "priority": item.priority,
            });
            // 只放非空的补充字段
            macro_rules! put_if {
                ($key:expr, $val:expr) => {
                    if let Some(v) = $val {
                        if !v.trim().is_empty() {
                            obj[$key] = Value::String(v.trim().to_string());
                        }
                    }
                };
            }
            put_if!("category", item.category.as_ref());
            put_if!("level", item.level.as_ref());
            put_if!("organizer", item.organizer.as_ref());
            put_if!("estimatedWindow", item.estimated_window.as_ref());
            put_if!("notes", item.notes.as_ref());
            put_if!("triageReason", item.triage_reason.as_ref());
            obj
        })
        .collect();
    let history_value: Vec<Value> = history
        .iter()
        .map(|turn| serde_json::json!({ "role": turn.role, "text": turn.text }))
        .collect();
    let user = serde_json::json!({
        "profile": profile_hint,
        "background": background,
        "history": history_value,
        "items": items,
        "userMessage": user_text,
    })
    .to_string();
    let content = crate::llm::json_completion(cfg, REFINE_SYSTEM, &user).await?;
    let parsed = parse_refine_json(&content);
    Ok(validate_refine_result(parsed, draft.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_below_threshold_is_single() {
        let lines: Vec<String> = (1..=10).map(|i| format!("赛事{i}")).collect();
        let chunks = chunk_lines(&lines);
        assert_eq!(chunks.len(), 1);
        assert!(chunks[0].contains("赛事10"));
    }

    #[test]
    fn chunk_above_threshold_keeps_header() {
        let mut lines = vec!["名称,级别".to_string()];
        for i in 1..=60 {
            lines.push(format!("赛事{i},国家级"));
        }
        let chunks = chunk_lines(&lines);
        assert_eq!(chunks.len(), 3); // 60 行按 25 分批 = 3 批
        for chunk in &chunks {
            assert!(chunk.starts_with("名称,级别"), "每批必须带表头");
        }
    }

    #[test]
    fn parse_extract_tolerates_fences_and_bad_fields() {
        let raw = r#"说明：
```json
{"items":[
 {"name":"蓝桥杯","level":"国家级","estimatedMonth":3,"priority":"p0","triageReason":"匹配"},
 {"name":"","priority":"P1"},
 {"name":"挑战杯","estimatedMonth":99,"priority":"X"}
]}
```"#;
        let items = parse_extract_json(raw);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].priority, "focus");
        assert_eq!(items[0].estimated_month, Some(3));
        assert_eq!(items[1].name, "挑战杯");
        assert_eq!(items[1].estimated_month, None);
        assert_eq!(items[1].priority, "normal");
    }

    #[test]
    fn parse_extract_handles_empty_object() {
        assert!(parse_extract_json("{}").is_empty());
        assert!(parse_extract_json("不是 JSON").is_empty());
    }

    #[test]
    fn extract_with_chunks_reports_failures_without_dropping_others() {
        let mut lines = vec!["表头".to_string()];
        for i in 1..=60 {
            lines.push(format!("赛事{i}"));
        }
        let (items, ok, failed) = extract_with_chunks(&lines, "背景", |_sys, user| {
            if user.contains("赛事30") {
                Err("模拟失败".to_string())
            } else {
                Ok(r#"{"items":[{"name":"抽取项","priority":"P1"}]}"#.to_string())
            }
        });
        assert_eq!(ok, 2);
        assert_eq!(failed, 1);
        assert_eq!(items.len(), 2);
    }

    #[test]
    fn parse_refine_patch_and_question() {
        let patch = r#"{"reply":"已调整","updates":[{"index":1,"priority":"P0","triageReason":"提级"}],"removeIndices":[3]}"#;
        let r = parse_refine_json(patch);
        assert_eq!(r.reply, "已调整");
        assert_eq!(r.updates.len(), 1);
        assert_eq!(r.updates[0].index, 1);
        assert_eq!(r.updates[0].priority.as_deref(), Some("P0"));
        assert_eq!(r.remove_indices, vec![3]);

        let question = r#"{"reply":"因为与你背景匹配度一般","updates":[],"removeIndices":[]}"#;
        let r2 = parse_refine_json(question);
        assert!(r2.updates.is_empty());
        assert!(r2.remove_indices.is_empty());
    }

    #[test]
    fn parse_refine_reads_optional_fields() {
        let raw = r#"{"reply":"改好了","updates":[{"index":0,"priority":"P2","notes":"改成区级","estimatedWindow":"每年9月"}]}"#;
        let r = parse_refine_json(raw);
        assert_eq!(r.updates[0].notes.as_deref(), Some("改成区级"));
        assert_eq!(r.updates[0].estimated_window.as_deref(), Some("每年9月"));
    }

    #[test]
    fn validate_refine_filters_bad_index_priority_and_optional_fields() {
        let raw = RefineResult {
            reply: "done".to_string(),
            updates: vec![
                DraftUpdate {
                    index: 0,
                    priority: Some("p0".to_string()),
                    triage_reason: None,
                    notes: None,
                    estimated_window: None,
                },
                DraftUpdate {
                    index: 9,
                    priority: Some("P0".to_string()),
                    triage_reason: None,
                    notes: None,
                    estimated_window: None,
                }, // 越界
                DraftUpdate {
                    index: 1,
                    priority: Some("P9".to_string()),
                    triage_reason: None,
                    notes: None,
                    estimated_window: None,
                }, // 非法
                DraftUpdate {
                    index: 2,
                    priority: Some(" P1 ".to_string()),
                    triage_reason: Some("  ".to_string()),
                    notes: Some("备注".to_string()),
                    estimated_window: None,
                },
                DraftUpdate {
                    index: 2,
                    priority: Some("P2".to_string()),
                    triage_reason: None,
                    notes: None,
                    estimated_window: None,
                }, // 重复 index
            ],
            remove_indices: vec![1, 9, 1], // 9 越界，1 重复
        };
        let v = validate_refine_result(raw, 3);
        assert_eq!(v.updates.len(), 2);
        assert_eq!(v.updates[0].index, 0);
        assert_eq!(v.updates[0].priority.as_deref(), Some("focus"));
        assert_eq!(v.updates[1].index, 2);
        assert_eq!(v.updates[1].priority.as_deref(), Some("normal"));
        assert_eq!(v.updates[1].notes.as_deref(), Some("备注"));
        assert!(v.updates[1].triage_reason.is_none());
        assert_eq!(v.remove_indices, vec![1]);
    }
}
