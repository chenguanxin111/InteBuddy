// AI 分块抽取、预分级与草稿微调（1.3）。所有对外纯函数均可单测。

use serde_json::Value;

use super::*;

/// 超过该行数才分块
pub const CHUNK_THRESHOLD: usize = 30;
/// 每批行数
pub const CHUNK_SIZE: usize = 25;

const EXTRACT_SYSTEM: &str = r#"你是赛事清单结构化助手。输入是一段赛事名单文本（可能带表头）与用户个人背景。
只输出 JSON：
{"items":[{"name":"竞赛名称","category":"类别","level":"级别","organizer":"主办方","estimatedWindow":"每年3-4月","estimatedMonth":3,"notes":"备注","priority":"P0","triageReason":"一句中文分级理由"}]}

规则：
1. 每一行有效赛事抽取一项，忽略空行与纯表头行；name 必填，其余可空字符串/null。
2. estimatedMonth 为 1-12 整数或 null；estimatedWindow 为往年大致时间窗文字或 null。
3. priority 严格按个人背景判断：P0=高度匹配（重点盯防）、P1=一般相关、P2=基本不匹配（暂不关注）。
4. triageReason 用一句简短中文说明为何给这个分级，须结合个人背景。
5. 严禁编造输入中不存在的赛事；只输出 JSON，不要解释或代码块标记。"#;

const REFINE_SYSTEM: &str = r#"你在帮用户微调一份赛事追踪清单草稿。输入包含当前精简条目列表（索引、名称、类别、当前分级、理由）与用户最新一句话。
只输出 JSON：
{"reply":"一句中文回复","updates":[{"index":0,"priority":"P0","triageReason":"新理由"}],"removeIndices":[2]}

规则：
1. 若用户只是提问/探讨（如"为什么把蓝桥杯标成P1"），reply 正常回答，updates 与 removeIndices 必须为空数组。
2. 若用户要求调整分级或删除条目，updates 只列需要改动的条目索引与新分级；removeIndices 只列要删除的索引。绝对不要输出所有条目。
3. index 必须来自输入条目，禁止编造；priority 只能是 P0/P1/P2。
4. 只输出 JSON，不要解释或代码块标记。"#;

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
            let start = text.find('{').ok_or_else(|| serde_json::Error::io(std::io::Error::new(
                std::io::ErrorKind::InvalidData, "no json object")))?;
            let end = text.rfind('}').ok_or_else(|| serde_json::Error::io(std::io::Error::new(
                std::io::ErrorKind::InvalidData, "no json end")))?;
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
            let priority = normalize_priority(&as_string(v.get("priority")));
            let month = v.get("estimatedMonth").and_then(|m| m.as_i64()).and_then(|m| {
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
                    let priority = normalize_priority(&as_string(u.get("priority")));
                    Some(DraftUpdate {
                        index,
                        priority,
                        triage_reason: optional_string(u.get("triageReason")),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let remove_indices: Vec<usize> = value
        .get("removeIndices")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|x| x.as_u64().map(|n| n as usize)).collect())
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

fn normalize_priority(s: &str) -> String {
    match s.trim().to_uppercase().as_str() {
        "P0" => "P0".to_string(),
        "P2" => "P2".to_string(),
        _ => "P1".to_string(),
    }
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

/// 异步分块抽取：小并发（2）调用 DeepSeek，顺序汇总保证稳定顺序
pub async fn extract_async(
    cfg: &crate::settings::LlmConfig,
    lines: &[String],
    background: &str,
) -> (Vec<PreviewItem>, usize, usize) {
    let chunks = chunk_lines(lines);
    let mut results: Vec<Option<String>> = Vec::with_capacity(chunks.len());
    // 简单两路并发：用 JoinSet 保序收集
    let mut set = tokio::task::JoinSet::new();
    for (idx, chunk) in chunks.iter().enumerate() {
        let cfg = cfg.clone();
        let bg = background.to_string();
        let content = chunk.clone();
        set.spawn(async move {
            let user = serde_json::json!({ "background": bg, "content": content }).to_string();
            let out = crate::llm::json_completion(&cfg, EXTRACT_SYSTEM, &user).await;
            (idx, out)
        });
    }
    let mut buffer: Vec<(usize, Option<String>)> = Vec::new();
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok((idx, Ok(content))) => buffer.push((idx, Some(content))),
            Ok((idx, Err(e))) => {
                crate::logging::warn(&format!("抽取批次 {idx} 调用失败：{e}"));
                buffer.push((idx, None));
            }
            Err(e) => crate::logging::warn(&format!("抽取任务异常：{e}")),
        }
    }
    buffer.sort_by_key(|(idx, _)| *idx);
    results.extend(buffer.into_iter().map(|(_, content)| content));

    let mut all = Vec::new();
    let mut ok = 0;
    let mut failed = 0;
    for content in results {
        match content {
            Some(text) => {
                let items = parse_extract_json(&text);
                if items.is_empty() {
                    failed += 1;
                } else {
                    ok += 1;
                    all.extend(items);
                }
            }
            None => failed += 1,
        }
    }
    (all, ok, failed)
}

/// 异步草稿微调
pub async fn refine_async(
    cfg: &crate::settings::LlmConfig,
    draft: &[super::PreviewItem],
    user_text: &str,
) -> Result<RefineResult, String> {
    let brief: Vec<Value> = draft
        .iter()
        .enumerate()
        .map(|(i, item)| {
            serde_json::json!({
                "index": i,
                "name": item.name,
                "category": item.category,
                "priority": item.priority,
                "triageReason": item.triage_reason,
            })
        })
        .collect();
    let user = serde_json::json!({
        "items": brief,
        "userMessage": user_text,
    })
    .to_string();
    let content = crate::llm::json_completion(cfg, REFINE_SYSTEM, &user).await?;
    Ok(parse_refine_json(&content))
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
        assert_eq!(items[0].priority, "P0");
        assert_eq!(items[0].estimated_month, Some(3));
        assert_eq!(items[1].name, "挑战杯");
        assert_eq!(items[1].estimated_month, None);
        assert_eq!(items[1].priority, "P1");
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
        assert_eq!(r.updates[0].priority, "P0");
        assert_eq!(r.remove_indices, vec![3]);

        let question = r#"{"reply":"因为与你背景匹配度一般","updates":[],"removeIndices":[]}"#;
        let r2 = parse_refine_json(question);
        assert!(r2.updates.is_empty());
        assert!(r2.remove_indices.is_empty());
    }
}
