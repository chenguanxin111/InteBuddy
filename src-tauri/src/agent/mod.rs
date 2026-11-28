// Agent 编排层：查询策略规划、补抓筛选、实时执行轨迹与持久化汇总。
// runner.rs 只负责串联主流程，具体“怎么规划、怎么筛补抓、怎么记录轨迹”收敛在这里。

pub mod copilot;
pub mod planner;
pub mod rerank;

use std::collections::HashMap;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::items::NewItem;

/// 单条结构化轨迹明细（如一路子查询、某源抓回条数、某批审校进度、某篇精读状态）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RunTraceItem {
    /// 可选简短徽标（如信源 id `brightdata` / `tavily` / `批 1` / `配额`）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// 主文本（检索词、篇目标题、缺失维度名等）
    pub text: String,
    /// 可选次要说明（命中条数、耗时、维度、失败原因等）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub: Option<String>,
    /// 可选语气：ok / warn / muted
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<String>,
}

impl RunTraceItem {
    pub fn new(
        tag: Option<impl Into<String>>,
        text: impl Into<String>,
        sub: Option<impl Into<String>>,
        tone: Option<&str>,
    ) -> Self {
        Self {
            tag: tag.map(Into::into).filter(|s| !s.trim().is_empty()),
            text: text.into(),
            sub: sub.map(Into::into).filter(|s| !s.trim().is_empty()),
            tone: tone.map(str::to_string),
        }
    }
}

/// run://progress 事件载荷与持久化轨迹节点：任务执行过程中推送给前端并写入 runs.trace_json
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunProgress {
    pub task_id: i64,
    pub step: String,
    pub status: String,
    pub detail: String,
    /// 可选思考思路或决策依据（如 Planner rationale、反思触发原因）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// 本步耗时（毫秒），步骤进入 done/warn 时自动计算
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// 结构化子明细列表，前端支持展开查看
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<RunTraceItem>,
    /// 距离本轮开始的耗时秒数（保留 1 位小数）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_secs: Option<f64>,
}

/// 执行步骤名，前后端约定一致的取值
pub mod step {
    pub const QUOTA: &str = "quota";
    pub const PLAN: &str = "plan";
    pub const SEARCH: &str = "search";
    pub const DEDUPE: &str = "dedupe";
    pub const RERANK: &str = "rerank";
    pub const REFLECT: &str = "reflect";
    pub const RERANK_FINAL: &str = "rerank_final";
    pub const FETCH: &str = "fetch";
    pub const BRIEF: &str = "brief";
    pub const DONE: &str = "done";
}

/// 步骤状态
pub mod status {
    pub const RUNNING: &str = "running";
    pub const DONE: &str = "done";
    pub const WARN: &str = "warn";
}

/// 单次任务运行的实时轨迹收集器：负责自动计时、实时推送 run://progress 并产出持久化 trace_json
pub struct RunTracer<'a> {
    app: Option<&'a AppHandle>,
    task_id: i64,
    run_started: Instant,
    step_started: HashMap<String, Instant>,
    entries: Vec<RunProgress>,
}

impl<'a> RunTracer<'a> {
    pub fn new(app: Option<&'a AppHandle>, task_id: i64) -> Self {
        Self {
            app,
            task_id,
            run_started: Instant::now(),
            step_started: HashMap::new(),
            entries: Vec::new(),
        }
    }

    pub fn elapsed_secs(&self) -> f64 {
        (self.run_started.elapsed().as_secs_f64() * 10.0).round() / 10.0
    }

    /// 推送轻量纯文本步骤（兼容既有简单节点）
    pub fn emit(&mut self, step: &str, status: &str, detail: &str) {
        self.emit_rich(step, status, detail, None, Vec::new());
    }

    /// 推送带思考思路与结构化子明细的步骤，并同步更新内存轨迹快照
    pub fn emit_rich(
        &mut self,
        step: &str,
        status: &str,
        detail: &str,
        summary: Option<String>,
        items: Vec<RunTraceItem>,
    ) {
        let now = Instant::now();
        let duration_ms = if status == status::RUNNING {
            self.step_started.entry(step.to_string()).or_insert(now);
            None
        } else {
            self.step_started
                .remove(step)
                .map(|started| started.elapsed().as_millis() as u64)
        };

        let payload = RunProgress {
            task_id: self.task_id,
            step: step.to_string(),
            status: status.to_string(),
            detail: detail.to_string(),
            summary: summary.filter(|s| !s.trim().is_empty()),
            duration_ms,
            items,
            elapsed_secs: Some(self.elapsed_secs()),
        };

        if let Some(existing) = self.entries.iter_mut().find(|entry| entry.step == step) {
            *existing = payload.clone();
        } else {
            self.entries.push(payload.clone());
        }

        crate::runner::update_live_trace(self.task_id, &self.entries);

        if let Some(app) = self.app {
            if let Err(e) = app.emit("run://progress", payload) {
                crate::logging::warn(&format!("推送执行进度失败: {e}"));
            }
        }
    }

    pub fn has_done(&self) -> bool {
        self.entries.iter().any(|entry| entry.step == step::DONE)
    }

    /// 返回当前已记录的完整轨迹切片
    pub fn entries(&self) -> &[RunProgress] {
        &self.entries
    }

    /// 序列化为可落库 runs.trace_json 的紧凑 JSON
    pub fn to_json(&self) -> String {
        serde_json::to_string(&self.entries).unwrap_or_else(|_| "[]".to_string())
    }
}

/// 兼容旧调用的快捷发射函数
#[allow(dead_code)]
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
        summary: None,
        duration_ms: None,
        items: Vec::new(),
        elapsed_secs: None,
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

    #[test]
    fn run_tracer_records_and_updates_steps_with_structured_items() {
        let mut tracer = RunTracer::new(None, 7);
        tracer.emit(step::PLAN, status::RUNNING, "正在规划");
        tracer.emit_rich(
            step::PLAN,
            status::DONE,
            "规划 2 路检索",
            Some("聚焦行业首发与学术前沿".to_string()),
            vec![RunTraceItem::new(
                Some("brightdata"),
                "无人驾驶 Robotaxi 商业化",
                Some("商业化落地"),
                Some("ok"),
            )],
        );
        assert_eq!(tracer.entries().len(), 1);
        assert_eq!(tracer.entries()[0].status, status::DONE);
        assert!(tracer.entries()[0].duration_ms.is_some());
        assert_eq!(tracer.entries()[0].items.len(), 1);
        let parsed: Vec<RunProgress> = serde_json::from_str(&tracer.to_json()).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].items[0].tag.as_deref(), Some("brightdata"));
    }
}
