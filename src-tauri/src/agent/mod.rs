// Agent 编排层：查询策略规划、补抓筛选与执行进度推送。
// runner.rs 只负责串联主流程，具体“怎么规划、怎么筛补抓”收敛在这里。

pub mod copilot;
pub mod planner;
pub mod rerank;

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::items::NewItem;

/// run://progress 事件载荷：任务执行过程中推送给前端的实时步骤
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunProgress {
    pub task_id: i64,
    pub step: String,
    pub status: String,
    pub detail: String,
}

/// 执行步骤名，前后端约定一致的取值
pub mod step {
    pub const PLAN: &str = "plan";
    pub const SEARCH: &str = "search";
    pub const DEDUPE: &str = "dedupe";
    pub const FETCH: &str = "fetch";
    pub const RERANK: &str = "rerank";
    pub const REFLECT: &str = "reflect";
    pub const BRIEF: &str = "brief";
    pub const DONE: &str = "done";
}

/// 步骤状态
pub mod status {
    pub const RUNNING: &str = "running";
    pub const DONE: &str = "done";
    pub const WARN: &str = "warn";
}

/// 统一发射进度事件。app 为 None（如单元测试）时只做空操作，不阻塞流程。
pub fn emit_progress(
    app: Option<&AppHandle>,
    task_id: i64,
    step: &str,
    status: &str,
    detail: &str,
) {
    let Some(app) = app else { return };
    let payload = RunProgress {
        task_id,
        step: step.to_string(),
        status: status.to_string(),
        detail: detail.to_string(),
    };
    if let Err(e) = app.emit("run://progress", payload) {
        crate::logging::warn(&format!("推送执行进度失败: {e}"));
    }
}

/// 打分后的候选条目：在原有条目/评分/评分明细上，额外挂载自主补抓的正文片段。
#[derive(Debug, Clone)]
pub struct Candidate {
    pub item: NewItem,
    pub id: i64,
    pub score: f64,
    pub detail: serde_json::Value,
    pub enriched_text: Option<String>,
}

impl Candidate {
    /// 传给简报生成接口的摘要：原文摘要 + 补抓正文片段（最多 1200 字）
    pub fn brief_snippet(&self) -> String {
        match &self.enriched_text {
            Some(text) if !text.trim().is_empty() => {
                let chars: Vec<char> = text.chars().collect();
                let fragment: String = if chars.len() > 1200 {
                    chars[..1200].iter().collect()
                } else {
                    text.clone()
                };
                format!("{}\n补抓正文：{}", self.item.snippet, fragment)
            }
            _ => self.item.snippet.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate_with_enriched(text: String) -> Candidate {
        Candidate {
            item: NewItem {
                source: "tavily".to_string(),
                external_id: String::new(),
                title: "标题".to_string(),
                url: "https://example.com/1".to_string(),
                url_norm: "https://example.com/1".to_string(),
                title_fp: "fp".to_string(),
                author: String::new(),
                published_at: "2026-11-22T08:00:00Z".to_string(),
                snippet: "摘要".to_string(),
            },
            id: 1,
            score: 0.5,
            detail: serde_json::json!({}),
            enriched_text: Some(text),
        }
    }

    #[test]
    fn brief_snippet_keeps_up_to_1200_chars_of_enriched_text() {
        let body = "关键数据与结论。".repeat(300);
        let candidate = candidate_with_enriched(body);
        let snippet = candidate.brief_snippet();
        let enriched = snippet.split("补抓正文：").nth(1).unwrap_or("");
        assert_eq!(enriched.chars().count(), 1200, "补抓正文最多保留 1200 字");
    }
}
