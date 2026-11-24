// 节点事件追踪引擎（1.3）：追踪清单的 AI 抽取、预分级与增删改查。
// 拆分为 extract（抽取/分块/JSON 容错）与 store（数据库读写）。

pub mod extract;
pub mod store;

use serde::{Deserialize, Serialize};

/// 抽取预览条目（前端可编辑）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewItem {
    pub name: String,
    pub category: Option<String>,
    pub level: Option<String>,
    pub organizer: Option<String>,
    pub notes: Option<String>,
    pub estimated_window: Option<String>,
    pub estimated_month: Option<i32>,
    /// P0 / P1 / P2
    pub priority: String,
    pub triage_reason: Option<String>,
}

/// parse_watchlist_input 的返回结果
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParseResult {
    pub items: Vec<PreviewItem>,
    /// 成功抽取的批次数
    pub batches_ok: usize,
    /// 失败的批次数
    pub batches_failed: usize,
    /// 是否使用了视觉模型（图片输入）
    pub used_vision: bool,
    /// 解析出的有效行数
    pub total_lines: usize,
}

/// 创建清单时的条目载荷（前端确认导入后提交）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemDraft {
    pub name: String,
    pub category: Option<String>,
    pub level: Option<String>,
    pub organizer: Option<String>,
    pub notes: Option<String>,
    pub priority: Option<String>,
    pub triage_reason: Option<String>,
    pub estimated_window: Option<String>,
    pub estimated_month: Option<i32>,
    pub exact_start_at: Option<String>,
    pub exact_deadline: Option<String>,
    pub verified_url: Option<String>,
}

impl From<PreviewItem> for ItemDraft {
    fn from(p: PreviewItem) -> Self {
        Self {
            name: p.name,
            category: p.category,
            level: p.level,
            organizer: p.organizer,
            notes: p.notes,
            priority: Some(p.priority),
            triage_reason: p.triage_reason,
            estimated_window: p.estimated_window,
            estimated_month: p.estimated_month,
            exact_start_at: None,
            exact_deadline: None,
            verified_url: None,
        }
    }
}

/// 对话历史中的一轮纯文本消息（去掉草稿体，避免 token 爆炸）
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatTurn {
    pub role: String,
    pub text: String,
}

/// refine_watchlist_draft 的局部修改项
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftUpdate {
    pub index: usize,
    /// 可选：新分级；不填表示只改其它字段、保留原分级
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default)]
    pub triage_reason: Option<String>,
    /// 可选：修改备注
    #[serde(default)]
    pub notes: Option<String>,
    /// 可选：修改预计报名窗口
    #[serde(default)]
    pub estimated_window: Option<String>,
}

/// refine_watchlist_draft 返回：模型回复 + 局部补丁
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefineResult {
    pub reply: String,
    #[serde(default)]
    pub updates: Vec<DraftUpdate>,
    #[serde(default)]
    pub remove_indices: Vec<usize>,
}
