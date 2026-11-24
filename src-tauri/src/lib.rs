// InteBuddy 应用入口：日志、数据库、托盘与命令注册

mod agent;
mod chat;
mod config;
mod db;
mod items;
mod llm;
mod logging;
mod preferences;
mod providers;
mod runner;
mod scheduler;
mod settings;
mod tasks;
mod tools;
mod tray;
mod watchlist;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use rusqlite::{params, Connection, OptionalExtension};
use tauri::{Emitter, Manager, State, WindowEvent};

pub struct AppState {
    pub db: Arc<Mutex<Connection>>,
    /// 追踪清单核验互斥：防止后台自动批处理与手动摸底并发重复消耗额度
    pub watchlist_lock: Arc<tokio::sync::Mutex<()>>,
    /// 流式对话的取消信号：requestId → oneshot Sender
    pub chat_stops: Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<()>>>>,
}

#[tauri::command]
fn app_info(app: tauri::AppHandle) -> Result<serde_json::Value, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| e.to_string())?
        .to_string_lossy()
        .to_string();

    Ok(serde_json::json!({
        "name": "InteBuddy",
        "version": app.package_info().version.to_string(),
        "dataDir": data_dir,
    }))
}

#[tauri::command]
async fn fetch_arxiv(
    state: State<'_, AppState>,
    query: String,
    limit: Option<u32>,
) -> Result<serde_json::Value, String> {
    let query = query.trim().to_string();
    if query.is_empty() {
        return Err("检索词不能为空".to_string());
    }

    let limit = limit.unwrap_or(20).clamp(1, 50);
    let found = providers::arxiv::search(&query, limit, None).await?;
    let fetched = found.len();

    // 锁只在入库期间持有，避免跨 await
    let inserted = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        items::insert_many(&conn, &found).map_err(|e| format!("入库失败: {e}"))?
    };

    logging::info(&format!("arXiv 检索「{query}」抓取 {fetched} 条，新增 {inserted} 条"));

    Ok(serde_json::json!({
        "fetched": fetched,
        "inserted": inserted,
        "skipped": fetched - inserted,
    }))
}

#[tauri::command]
fn list_items(state: State<'_, AppState>, limit: Option<u32>) -> Result<Vec<items::ItemRow>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    items::list(&conn, limit.unwrap_or(100)).map_err(|e| format!("读取条目失败: {e}"))
}

#[tauri::command]
fn count_items(state: State<'_, AppState>) -> Result<i64, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    items::count(&conn).map_err(|e| format!("统计条目失败: {e}"))
}

fn last4(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let start = chars.len().saturating_sub(4);
    chars[start..].iter().collect()
}

#[tauri::command]
fn get_llm_settings(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let cfg = settings::load_llm(&conn);
    let key_hint = if cfg.api_key.is_empty() {
        String::new()
    } else {
        format!("****{}", last4(&cfg.api_key))
    };

    Ok(serde_json::json!({
        "baseUrl": cfg.base_url,
        "model": cfg.model,
        "keyHint": key_hint,
        "supportsVision": settings::llm_supports_vision(&conn),
    }))
}

#[tauri::command]
fn save_llm_settings(
    state: State<'_, AppState>,
    base_url: String,
    model: String,
    api_key: Option<String>,
    supports_vision: bool,
) -> Result<(), String> {
    if base_url.trim().is_empty() {
        return Err("Base URL 不能为空".to_string());
    }
    if model.trim().is_empty() {
        return Err("模型名称不能为空".to_string());
    }

    let conn = state.db.lock().map_err(|e| e.to_string())?;
    settings::set(&conn, "llm.baseUrl", base_url.trim()).map_err(|e| e.to_string())?;
    settings::set(&conn, "llm.model", model.trim()).map_err(|e| e.to_string())?;
    settings::set(
        &conn,
        "llm.supportsVision",
        if supports_vision { "true" } else { "false" },
    )
    .map_err(|e| e.to_string())?;
    if let Some(key) = api_key {
        let key = key.trim();
        if !key.is_empty() {
            settings::set(&conn, "llm.apiKey", key).map_err(|e| e.to_string())?;
        }
    }

    logging::info(&format!(
        "LLM 配置已更新: {} / {}",
        model.trim(),
        base_url.trim()
    ));
    Ok(())
}

#[tauri::command]
async fn test_llm(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let cfg = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        settings::load_llm(&conn)
    };
    llm::ping(&cfg).await
}

#[tauri::command]
fn get_zhihu_settings(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let secret = settings::zhihu_secret(&conn).unwrap_or_default();
    let key_hint = if secret.is_empty() {
        String::new()
    } else {
        format!("****{}", last4(&secret))
    };
    Ok(serde_json::json!({
        "keyHint": key_hint,
        "dailyUsed": providers::zhihu_dive_used(&conn),
        "dailyLimit": providers::ZHIHU_DIVE_LIMIT,
    }))
}

#[tauri::command]
fn save_zhihu_secret(state: State<'_, AppState>, secret: String) -> Result<(), String> {
    let secret = secret.trim();
    if secret.is_empty() {
        return Err("知乎 Access Secret 不能为空".to_string());
    }
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    settings::set(&conn, "zhihu.accessSecret", secret).map_err(|e| e.to_string())?;
    logging::info("知乎 Access Secret 已更新");
    Ok(())
}

#[tauri::command]
async fn test_zhihu(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let secret = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        settings::zhihu_secret(&conn)
            .ok_or_else(|| "尚未配置知乎 Access Secret".to_string())?
    };

    let started = std::time::Instant::now();
    let count = providers::zhihu::ping(&secret).await?;
    Ok(serde_json::json!({
        "latencyMs": started.elapsed().as_millis() as u64,
        "sampleCount": count,
    }))
}

#[tauri::command]
fn get_scheduler_settings(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let cfg = settings::scheduler_settings(&conn);
    Ok(serde_json::json!({
        "quietEnabled": cfg.quiet_enabled,
        "quietStart": cfg.quiet_start,
        "quietEnd": cfg.quiet_end,
    }))
}

#[tauri::command]
fn save_scheduler_settings(
    state: State<'_, AppState>,
    quiet_enabled: bool,
    quiet_start: u32,
    quiet_end: u32,
) -> Result<(), String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    settings::save_scheduler_settings(&conn, quiet_enabled, quiet_start, quiet_end)
        .map_err(|e| format!("保存静默时段失败: {e}"))?;
    logging::info(&format!(
        "静默时段已更新: enabled={quiet_enabled} {quiet_start}:00-{quiet_end}:00"
    ));
    Ok(())
}

#[tauri::command]
fn get_brief_settings(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    Ok(serde_json::json!({
        "explorationEnabled": settings::brief_exploration_enabled(&conn),
    }))
}

#[tauri::command]
fn save_brief_settings(
    state: State<'_, AppState>,
    exploration_enabled: bool,
) -> Result<(), String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    settings::set(
        &conn,
        "brief.explorationEnabled",
        if exploration_enabled { "true" } else { "false" },
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

// ---------- 1.3 节点事件追踪：追踪清单 ----------

/// 解析清单输入：文件字节（base64 已由前端解码）或纯文本或图片 data URL。
/// 只返回预览，不写库；用户确认后再调用 create_watchlist_with_items。
#[tauri::command]
async fn parse_watchlist_input(
    state: State<'_, AppState>,
    file_name: Option<String>,
    text: Option<String>,
    file_base64: Option<String>,
    image_data_url: Option<String>,
    background: Option<String>,
) -> Result<watchlist::ParseResult, String> {
    let name = file_name.unwrap_or_else(|| "清单.txt".to_string());
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let is_image = matches!(ext.as_str(), "jpg" | "jpeg" | "png");

    // 收集配置（不在持锁状态下 await）
    let (cfg, vision_ok, stored_hint) = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        (settings::load_llm(&conn), settings::llm_supports_vision(&conn), settings::profile_hint(&conn))
    };
    if cfg.api_key.trim().is_empty() {
        return Err("未配置模型 API Key，请先在设置中填写".to_string());
    }

    // 用户背景：优先用本次输入，其次用已存 profile.hint
    let bg = background.unwrap_or_default().trim().to_string();
    let effective_bg = if bg.is_empty() { stored_hint.clone() } else { bg.clone() };
    if !bg.is_empty() {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        settings::set_profile_hint(&conn, &bg).map_err(|e| e.to_string())?;
    }

    // 图片：后端二次校验 vision 开关（与前端形成双保险）
    if is_image {
        if !vision_ok {
            return Err("当前配置的模型未开启视觉输入，暂不支持直接读取图片；请在设置中的模型服务里切换支持视觉的模型并勾选支持视觉输入，或改传 Excel、CSV、PDF、Word 或文本文件。".to_string());
        }
        let data_url = image_data_url
            .ok_or_else(|| "缺少图片数据".to_string())?;
        let system = EXTRACT_VISION_SYSTEM;
        let user_text = format!("用户背景：{}\n请从图片中提取赛事清单，严格按 JSON 返回。", effective_bg);
        let content = llm::vision_completion(&cfg, system, &user_text, &data_url).await?;
        let items = watchlist::extract::parse_extract_json(&content);
        if items.is_empty() {
            return Err("模型未能从图片中识别出有效赛事条目".to_string());
        }
        return Ok(watchlist::ParseResult {
            total_lines: items.len(),
            items,
            batches_ok: 1,
            batches_failed: 0,
            used_vision: true,
        });
    }

    // 文本/表格/文档：优先用后端 doc_reader 从 base64 字节解析（支持 GBK/xlsx/docx）；
    // 若为粘贴文本或 PDF 前端已提取的文本，则直接用 text。
    let lines: Vec<String> = if let Some(b64) = file_base64 {
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|e| format!("文件 base64 解码失败：{e}"))?;
        let doc = tools::doc_reader::parse_document(&name, &bytes)?;
        doc.lines
    } else {
        text.unwrap_or_default()
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect()
    };
    if lines.is_empty() {
        return Err("没有可解析的文本内容".to_string());
    }
    let total_lines = lines.len();
    let (items, batches_ok, batches_failed) =
        watchlist::extract::extract_async(&cfg, &lines, &effective_bg).await?;
    Ok(watchlist::ParseResult {
        items,
        batches_ok,
        batches_failed,
        used_vision: false,
        total_lines,
    })
}

const EXTRACT_VISION_SYSTEM: &str = r#"你是赛事清单结构化助手。从图片中提取赛事表格或名单。
只输出 JSON：
{"items":[{"name":"竞赛名称","category":"类别","level":"级别","organizer":"主办方","estimatedWindow":"每年3-4月","estimatedMonth":3,"notes":"备注","priority":"P0","triageReason":"一句中文分级理由"}]}
priority 严格按用户背景判断：P0 高度匹配 / P1 一般相关 / P2 基本不匹配。只输出 JSON，不要解释。"#;

#[tauri::command]
fn list_watchlists(state: State<'_, AppState>) -> Result<Vec<watchlist::store::WatchlistRow>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    watchlist::store::list_watchlists(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
fn get_watchlist_items(
    state: State<'_, AppState>,
    watchlist_id: i64,
) -> Result<Vec<watchlist::store::WatchlistItemRow>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    watchlist::store::get_items(&conn, watchlist_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn create_watchlist_with_items(
    state: State<'_, AppState>,
    name: String,
    source_file: Option<String>,
    description: Option<String>,
    items: Vec<watchlist::ItemDraft>,
) -> Result<i64, String> {
    if name.trim().is_empty() {
        return Err("清单名称不能为空".to_string());
    }
    let mut conn = state.db.lock().map_err(|e| e.to_string())?;
    watchlist::store::create_with_items(
        &mut conn, name.trim(), source_file.as_deref(), description.as_deref(), &items,
    )
    .map_err(|e| e.to_string())
}

#[tauri::command]
fn delete_watchlist(state: State<'_, AppState>, watchlist_id: i64) -> Result<(), String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    watchlist::store::delete_watchlist(&conn, watchlist_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn toggle_watchlist_status(state: State<'_, AppState>, watchlist_id: i64) -> Result<String, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    watchlist::store::toggle_status(&conn, watchlist_id).map_err(|e| e.to_string())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
fn update_watchlist_item(
    state: State<'_, AppState>,
    item_id: i64,
    name: Option<String>,
    priority: Option<String>,
    notes: Option<String>,
    estimated_window: Option<String>,
    verified_url: Option<String>,
    triage_reason: Option<String>,
) -> Result<(), String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let before = watchlist::store::get_item(&conn, item_id).map_err(|e| e.to_string())?;
    watchlist::store::update_item(
        &conn, item_id, name.as_deref(), priority.as_deref(), notes.as_deref(),
        estimated_window.as_deref(), verified_url.as_deref(), triage_reason.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    // 分级变化时同步排期：P2 清空、P2→P0/P1 重算
    if let Some(p) = priority.as_deref() {
        if let Some(item) = before {
            watchlist::apply_priority_schedule(&conn, &item, p).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[tauri::command]
fn batch_update_priority(
    state: State<'_, AppState>,
    item_ids: Vec<i64>,
    priority: String,
) -> Result<usize, String> {
    if !matches!(priority.as_str(), "P0" | "P1" | "P2") {
        return Err("无效的分级".to_string());
    }
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let before: Vec<watchlist::store::WatchlistItemRow> = item_ids
        .iter()
        .filter_map(|id| watchlist::store::get_item(&conn, *id).ok().flatten())
        .collect();
    let count =
        watchlist::store::batch_update_priority(&conn, &item_ids, &priority).map_err(|e| e.to_string())?;
    for item in before {
        watchlist::apply_priority_schedule(&conn, &item, &priority).map_err(|e| e.to_string())?;
    }
    Ok(count)
}

#[tauri::command]
fn add_watchlist_item(
    state: State<'_, AppState>,
    watchlist_id: i64,
    item: watchlist::ItemDraft,
) -> Result<i64, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    watchlist::store::add_item(&conn, watchlist_id, &item).map_err(|e| e.to_string())
}

#[tauri::command]
fn delete_watchlist_item(state: State<'_, AppState>, item_id: i64) -> Result<(), String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    watchlist::store::delete_item(&conn, item_id).map_err(|e| e.to_string())
}

/// 草稿微调：带完整上下文（画像 + 上传背景 + 最近对话），只返回严格校验后的局部补丁
#[tauri::command]
async fn refine_watchlist_draft(
    state: State<'_, AppState>,
    draft: Vec<watchlist::PreviewItem>,
    user_message: String,
    history: Option<Vec<watchlist::ChatTurn>>,
    background: Option<String>,
) -> Result<watchlist::RefineResult, String> {
    let (cfg, profile_hint) = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        (settings::load_llm(&conn), settings::profile_hint(&conn))
    };
    if cfg.api_key.trim().is_empty() {
        return Err("未配置模型 API Key".to_string());
    }
    // 对话历史最多取最近 8 条，避免 token 膨胀
    let history = history.unwrap_or_default();
    let history = if history.len() > 8 {
        history[history.len() - 8..].to_vec()
    } else {
        history
    };
    let background = background.unwrap_or_default();
    watchlist::extract::refine_async(
        &cfg,
        &draft,
        &user_message,
        &history,
        &background,
        &profile_hint,
    )
    .await
}

// ---------- 1.3B 追踪清单：核验与排期 ----------

/// 手动核验单条
#[tauri::command]
async fn probe_watchlist_item(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    item_id: i64,
) -> Result<watchlist::ProbeOutcome, String> {
    let (cfg, configs, item) = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        let item = watchlist::store::get_item(&conn, item_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "条目不存在".to_string())?;
        (
            settings::load_llm(&conn),
            providers::load_configs(&conn),
            item,
        )
    };
    if cfg.api_key.trim().is_empty() {
        return Err("尚未配置大模型 API Key，请先到设置页完成配置".to_string());
    }
    let search_available = !watchlist::probe::available_search_sources(&configs).is_empty();
    let can_fetch_directly = item
        .verified_url
        .as_deref()
        .map(|url| url.starts_with("http"))
        .unwrap_or(false)
        && matches!(item.state.as_str(), "APPROACHING" | "CONFIRMED" | "URGENT");
    if !search_available && !can_fetch_directly {
        return Err(watchlist::probe::no_source_message());
    }
    let db = state.db.clone();
    let lock = state.watchlist_lock.clone();
    let _guard = lock
        .try_lock()
        .map_err(|_| "已有核验任务正在执行，请稍后再试".to_string())?;

    match watchlist::probe_and_persist(&db, &cfg, &configs, item.clone()).await {
        Ok(outcome) => {
            let payload = serde_json::json!({
                "watchlistId": item.watchlist_id,
                "itemId": item.id,
                "current": 1,
                "total": 1,
                "itemName": item.name,
                "detail": "核验完成",
                "done": true,
            });
            let _ = app.emit("watchlist://progress", payload);
            Ok(outcome)
        }
        Err(e) => {
            watchlist::backoff_failed(&db, item.id);
            Err(e)
        }
    }
}

/// 手动分批摸底（最多 5 条）
#[tauri::command]
async fn probe_watchlist_batch(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    watchlist_id: Option<i64>,
    max_items: Option<usize>,
) -> Result<watchlist::BatchOutcome, String> {
    // 先拿互斥锁再取到期快照，避免与后台批处理并发读到同一批条目
    let db = state.db.clone();
    let lock = state.watchlist_lock.clone();
    let _guard = lock
        .try_lock()
        .map_err(|_| "已有核验任务正在执行，请稍后再试".to_string())?;

    let (cfg, configs, items) = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        let cfg = settings::load_llm(&conn);
        let configs = providers::load_configs(&conn);
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let limit = max_items.unwrap_or(5).clamp(1, 5);
        let items = watchlist::store::select_due_items(&conn, &now, limit, watchlist_id)
            .map_err(|e| e.to_string())?;
        (cfg, configs, items)
    };

    if cfg.api_key.trim().is_empty() {
        return Err("尚未配置大模型 API Key，请先到设置页完成配置".to_string());
    }
    if watchlist::probe::available_search_sources(&configs).is_empty() {
        return Err(watchlist::probe::no_source_message());
    }
    if items.is_empty() {
        return Ok(watchlist::BatchOutcome {
            total: 0,
            succeeded: 0,
            failed: 0,
        });
    }

    let total = items.len();
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    for (index, item) in items.into_iter().enumerate() {
        emit_watchlist_progress(&app, &item, index, total, "正在核验", false);
        match watchlist::probe_and_persist(&db, &cfg, &configs, item.clone()).await {
            Ok(_) => {
                succeeded += 1;
                emit_watchlist_progress(&app, &item, index + 1, total, "核验完成", index + 1 == total);
            }
            Err(e) => {
                failed += 1;
                crate::logging::warn(&format!("手动核验 #{} 失败: {e}", item.id));
                watchlist::backoff_failed(&db, item.id);
                emit_watchlist_progress(
                    &app,
                    &item,
                    index + 1,
                    total,
                    "核验失败，6 小时后重试",
                    index + 1 == total,
                );
            }
        }
    }

    Ok(watchlist::BatchOutcome {
        total,
        succeeded,
        failed,
    })
}

/// 手动滚动至下一年
#[tauri::command]
fn rollover_watchlist_item(state: State<'_, AppState>, item_id: i64) -> Result<(), String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let item = watchlist::store::get_item(&conn, item_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "条目不存在".to_string())?;
    let today = chrono::Local::now().date_naive();
    let old_month = watchlist::state_machine::parse_date(item.exact_deadline.as_deref())
        .map(|d| chrono::Datelike::month(&d) as i32);
    let month_hint = item.estimated_month.or(old_month);
    let (new_state, next) = watchlist::state_machine::rollover_state(today, &item.priority, month_hint);
    watchlist::store::rollover_item(&conn, item_id, &new_state, next.as_deref(), month_hint)
        .map_err(|e| e.to_string())
}

/// 未来 N 天内即将截止的条目（今日总览倒计时）
#[tauri::command]
fn list_upcoming_deadlines(
    state: State<'_, AppState>,
    days: Option<i64>,
) -> Result<Vec<watchlist::store::WatchlistItemRow>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let today = chrono::Local::now().date_naive();
    let end = today + chrono::Duration::days(days.unwrap_or(14).clamp(1, 90));
    watchlist::store::upcoming_deadlines(
        &conn,
        &today.format("%Y-%m-%d").to_string(),
        &end.format("%Y-%m-%d").to_string(),
    )
    .map_err(|e| e.to_string())
}

fn emit_watchlist_progress(
    app: &tauri::AppHandle,
    item: &watchlist::store::WatchlistItemRow,
    current: usize,
    total: usize,
    detail: &str,
    done: bool,
) {
    let payload = serde_json::json!({
        "watchlistId": item.watchlist_id,
        "itemId": item.id,
        "current": current,
        "total": total,
        "itemName": item.name,
        "detail": detail,
        "done": done,
    });
    let _ = app.emit("watchlist://progress", payload);
}

#[tauri::command]
async fn parse_task_intent(
    state: State<'_, AppState>,
    text: String,
) -> Result<llm::TaskDraft, String> {
    if text.trim().is_empty() {
        return Err("请先描述你关注的内容".to_string());
    }

    let (cfg, available) = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        (settings::load_llm(&conn), providers::available(&conn))
    };

    llm::parse_task(&cfg, text.trim(), &available).await
}

#[tauri::command]
async fn refine_draft(
    state: State<'_, AppState>,
    draft: llm::TaskDraft,
    instruction: String,
) -> Result<llm::TaskDraft, String> {
    if instruction.trim().is_empty() {
        return Err("请先说明要改什么".to_string());
    }

    let (cfg, available) = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        (settings::load_llm(&conn), providers::available(&conn))
    };

    llm::refine_task(&cfg, &draft, instruction.trim(), &available).await
}

#[tauri::command]
async fn chat_turn(
    state: State<'_, AppState>,
    text: String,
    context: Vec<llm::ChatContext>,
) -> Result<llm::ChatResult, String> {
    if text.trim().is_empty() {
        return Err("请先描述你的需求".to_string());
    }

    let (cfg, briefs, available) = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        let briefs = tasks::briefs(&conn).map_err(|e| format!("读取任务失败: {e}"))?;
        (
            settings::load_llm(&conn),
            briefs,
            providers::available(&conn),
        )
    };

    let mut result = llm::chat_turn(&cfg, text.trim(), &briefs, &context, &available, &[]).await?;

    // 校验 update 指向的任务确实存在，否则按新建处理
    if result.mode == "plan" {
        let Some(plan) = result.plan.as_mut() else {
            return Err("没有从这句话里提取到任务配置，请换个说法再试".to_string());
        };
        if plan.action == "update" {
            let valid = plan
                .task_id
                .map(|id| briefs.iter().any(|b| b.id == id))
                .unwrap_or(false);
            if !valid {
                plan.action = "create".to_string();
                plan.task_id = None;
                if plan.reply.is_empty() {
                    plan.reply = "没有找到要修改的任务，先按新任务处理。".to_string();
                }
            }
        }
    }

    Ok(result)
}

// ---------- 2.1A 伴随对话：会话管理 ----------

#[tauri::command]
fn list_chat_sessions(state: State<'_, AppState>) -> Result<Vec<chat::ChatSessionRow>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    chat::list_sessions(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
fn create_chat_session(state: State<'_, AppState>, title: Option<String>) -> Result<i64, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    chat::create_session(&conn, title.as_deref()).map_err(|e| e.to_string())
}

#[tauri::command]
fn get_chat_messages(
    state: State<'_, AppState>,
    session_id: i64,
) -> Result<Vec<chat::ChatMessageRow>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    chat::get_messages(&conn, session_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn delete_chat_session(state: State<'_, AppState>, session_id: i64) -> Result<bool, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    chat::delete_session(&conn, session_id).map_err(|e| e.to_string())
}

/// 重新生成前调用：删除该会话最后一条 assistant 及其之后的消息，避免旧回答残留在库中
#[tauri::command]
fn delete_trailing_assistant(state: State<'_, AppState>, session_id: i64) -> Result<usize, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    chat::delete_trailing_assistant(&conn, session_id).map_err(|e| e.to_string())
}

/// 任务草稿确认后清空持久化草稿，避免重开软件或切换会话后草稿卡复活
#[tauri::command]
fn clear_chat_message_draft(state: State<'_, AppState>, message_id: i64) -> Result<bool, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    chat::clear_message_draft(&conn, message_id).map_err(|e| e.to_string())
}

/// 任务草稿被放弃时同步删除该条消息
#[tauri::command]
fn delete_chat_message(state: State<'_, AppState>, message_id: i64) -> Result<bool, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    chat::delete_message(&conn, message_id).map_err(|e| e.to_string())
}

/// 触发停止生成：向对应 requestId 发送取消信号
#[tauri::command]
fn stop_chat_stream(state: State<'_, AppState>, request_id: String) -> Result<bool, String> {
    let mut stops = state.chat_stops.lock().map_err(|e| e.to_string())?;
    match stops.remove(&request_id) {
        Some(tx) => {
            let _ = tx.send(());
            Ok(true)
        }
        None => Ok(false),
    }
}

// ---------- 2.1A 伴随对话：流式编排 ----------

/// 划词所属条目的完整情报背景
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ChatParentItem {
    #[serde(default)]
    item_id: i64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    source: String,
    #[serde(default)]
    published_at: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    task_name: String,
}

/// 前端挂载的上下文（兼容任务 / 情报条目 / 原句，可携带完整元数据）
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct StreamContext {
    #[serde(default)]
    id: Option<i64>,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    meta: Option<serde_json::Value>,
    /// 划词所属条目的完整背景（向下兼容旧数据，可缺省）
    #[serde(default)]
    parent_item: Option<ChatParentItem>,
    /// 用户划选的原句（向下兼容旧数据，可缺省）
    #[serde(default)]
    selected_quote: Option<String>,
}

impl StreamContext {
    /// 折叠成给模型的纯文本上下文：划选原句与所属完整情报分层呈现，避免断章取义
    fn to_chat_context(&self) -> llm::ChatContext {
        let mut sections: Vec<String> = Vec::new();
        let quote = self
            .selected_quote
            .as_deref()
            .map(str::trim)
            .filter(|quote| !quote.is_empty());
        if let Some(quote) = quote {
            sections.push(format!("【用户划选原句】\n{quote}"));
        }
        if let Some(parent) = &self.parent_item {
            sections.push(format!(
                "【该句所属完整情报背景】\n标题：{}\n摘要：{}\n来源：{}\n发布时间：{}\n原文链接：{}\n所属任务：{}",
                parent.title,
                parent.summary,
                parent.source,
                parent.published_at,
                parent.url,
                parent.task_name
            ));
        }
        if !self.content.trim().is_empty()
            && quote.map(|quote| quote != self.content.trim()).unwrap_or(true)
        {
            sections.push(self.content.clone());
        }
        if let Some(meta) = &self.meta {
            sections.push(format!("元数据：{}", meta));
        }
        llm::ChatContext {
            kind: self.kind.clone(),
            title: self.title.clone(),
            content: sections.join("\n\n"),
        }
    }
}

/// 对话附件：图片走多模态 data URL，文档/表格提取纯文本后作为普通上下文。
/// base64 只在内存中使用，绝不写进数据库。
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatAttachment {
    #[serde(default)]
    file_name: String,
    #[serde(default)]
    ext: String,
    #[serde(default)]
    is_image: bool,
    #[serde(default)]
    image_data_url: Option<String>,
    #[serde(default)]
    file_base64: Option<String>,
    #[serde(default)]
    text: Option<String>,
}

/// 单个文档挂进对话的最大字符数
const MAX_ATTACHMENT_CHARS: usize = 6000;

fn truncate_chars(text: &str, max: usize) -> String {
    let total = text.chars().count();
    let mut out: String = text.chars().take(max).collect();
    if total > max {
        out.push_str("\n…（内容已截断）");
    }
    out
}

fn extract_attachment_text(file: &ChatAttachment) -> String {
    if let Some(text) = file.text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        return text.to_string();
    }
    let Some(b64) = file.file_base64.as_deref() else {
        return String::new();
    };
    use base64::Engine;
    let bytes = match base64::engine::general_purpose::STANDARD.decode(b64.trim()) {
        Ok(bytes) => bytes,
        Err(e) => return format!("（附件 base64 解码失败：{e}）"),
    };
    match tools::doc_reader::parse_document(&file.file_name, &bytes) {
        Ok(doc) => doc.text,
        Err(e) => format!("（附件解析失败：{e}）"),
    }
}

/// 把附件拆成「文件文本上下文」与「图片 data URL」两条通道
fn attachment_payloads(attachments: &[ChatAttachment]) -> (Vec<StreamContext>, Option<String>) {
    let mut contexts = Vec::new();
    let mut image_url = None;

    for file in attachments {
        let name = if file.file_name.trim().is_empty() {
            "附件"
        } else {
            file.file_name.trim()
        };
        let is_image = file.is_image
            || file.image_data_url.is_some()
            || matches!(
                file.ext.to_ascii_lowercase().as_str(),
                "jpg" | "jpeg" | "png"
            );

        if is_image {
            if image_url.is_none() {
                image_url = file.image_data_url.clone();
            }
            // 只记文件名，不存 base64
            contexts.push(StreamContext {
                id: None,
                kind: "file".to_string(),
                title: name.to_string(),
                content: "[图片附件] 用户随本条消息上传的图片，请结合图片内容回答。".to_string(),
                meta: None,
                parent_item: None,
                selected_quote: None,
            });
            continue;
        }

        let text = extract_attachment_text(file);
        if text.trim().is_empty() {
            continue;
        }
        contexts.push(StreamContext {
            id: None,
            kind: "file".to_string(),
            title: name.to_string(),
            content: truncate_chars(text.trim(), MAX_ATTACHMENT_CHARS),
            meta: None,
            parent_item: None,
            selected_quote: None,
        });
    }

    (contexts, image_url)
}

/// 一轮流式对话的回执：明确区分会话 id 与新消息 id，避免前端把 messageId 当 sessionId
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamTurnReceipt {
    pub session_id: i64,
    pub message_id: Option<i64>,
}

#[tauri::command]
async fn stream_chat_turn(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    session_id: Option<i64>,
    request_id: String,
    text: String,
    context: Vec<StreamContext>,
    active_view_context: Option<String>,
    skip_save_user: Option<bool>,
    attachments: Option<Vec<ChatAttachment>>,
) -> Result<StreamTurnReceipt, String> {
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("请先输入内容".to_string());
    }

    let db = state.db.clone();
    let stops = state.chat_stops.clone();
    let result = run_stream_turn(
        app,
        db,
        stops.clone(),
        session_id,
        request_id.clone(),
        text,
        context,
        active_view_context,
        skip_save_user.unwrap_or(false),
        attachments.unwrap_or_default(),
    )
    .await;

    // 无论成功失败都清理取消信号
    if let Ok(mut map) = stops.lock() {
        map.remove(&request_id);
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn run_stream_turn(
    app: tauri::AppHandle,
    db: Arc<Mutex<Connection>>,
    stops: Arc<Mutex<HashMap<String, tokio::sync::oneshot::Sender<()>>>>,
    session_id: Option<i64>,
    request_id: String,
    text: String,
    mut context: Vec<StreamContext>,
    active_view_context: Option<String>,
    skip_save_user: bool,
    attachments: Vec<ChatAttachment>,
) -> Result<StreamTurnReceipt, String> {
    // 附件：文档正文并入显式上下文，图片 data URL 单独走多模态通道
    let (mut file_contexts, image_data_url) = attachment_payloads(&attachments);
    if !file_contexts.is_empty() {
        context.append(&mut file_contexts);
    }
    if image_data_url.is_some() {
        let conn = db.lock().map_err(|e| e.to_string())?;
        if !settings::llm_supports_vision(&conn) {
            return Err(
                "当前模型未开启视觉识图，请到设置页开启视觉能力后再发图片提问".to_string()
            );
        }
    }

    // 1) 会话、历史与配置（历史要在写入本轮用户消息之前取）
    let (session_id, history, cfg, briefs, available) = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        let sid = match session_id {
            Some(id) if chat::get_session(&conn, id).map_err(|e| e.to_string())?.is_some() => id,
            _ => chat::create_session(&conn, None).map_err(|e| e.to_string())?,
        };
        let history = chat::recent_messages(&conn, sid, 12).map_err(|e| e.to_string())?;
        // 重新生成时用户消息已存在，跳过重复写库
        if !skip_save_user {
            let contexts_json = if context.is_empty() {
                None
            } else {
                Some(serde_json::to_string(&context).map_err(|e| e.to_string())?)
            };
            chat::append_message(
                &conn,
                sid,
                "user",
                &text,
                contexts_json.as_deref(),
                None,
                None,
            )
            .map_err(|e| e.to_string())?;
        }
        (
            sid,
            history,
            settings::load_llm(&conn),
            tasks::briefs(&conn).map_err(|e| e.to_string())?,
            providers::available(&conn),
        )
    };

    // 2) 注册取消信号
    let (tx, mut rx) = tokio::sync::oneshot::channel::<()>();
    {
        let mut map = stops.lock().map_err(|e| e.to_string())?;
        map.insert(request_id.clone(), tx);
    }

    let mut steps: Vec<serde_json::Value> = Vec::new();
    let context_desc = if context.is_empty() {
        "无".to_string()
    } else {
        context
            .iter()
            .map(|c| {
                format!(
                    "{}/{}/{}字",
                    c.kind,
                    preview(&c.title, 20),
                    c.content.chars().count()
                )
            })
            .collect::<Vec<_>>()
            .join(" | ")
    };
    logging::info(&format!(
        "chat 流式请求 request={request_id} session={session_id} 历史={}轮 本轮={}字 挂载上下文={}：{context_desc} 阅读视角={}",
        history.len(),
        text.chars().count(),
        context.len(),
        active_view_context.as_deref().unwrap_or("无"),
    ));
    emit_chat_step(
        &app,
        &request_id,
        session_id,
        &mut steps,
        "context",
        "正在整合会话与阅读视角上下文",
        "running",
    );

    // 3) 意图判断：只有“引用原句/单条情报”才强制普通问答；
    //    附件（截图、文档）不阻断任务修改，否则用户贴一张编辑页截图就没法让 Agent 改任务了
    let has_attached = context
        .iter()
        .any(|c| c.kind == "quote" || c.kind == "item");
    let wants_plan = !has_attached && looks_like_task_intent(&text);

    emit_chat_step(
        &app,
        &request_id,
        session_id,
        &mut steps,
        "context",
        "正在整合会话与阅读视角上下文",
        "done",
    );

    if wants_plan {
        logging::info(&format!(
            "chat 意图=任务草稿 request={request_id} 文本={}",
            preview(&text, 60)
        ));
        emit_chat_step(
            &app,
            &request_id,
            session_id,
            &mut steps,
            "plan",
            "正在解析监控任务草稿",
            "running",
        );
        let mut plan_context: Vec<llm::ChatContext> =
            context.iter().map(StreamContext::to_chat_context).collect();
        // 把当前阅读视角也带进规划：用户正开着某个任务简报说“改成 00:30”时可直接锁定 taskId
        if let Some(view) = active_view_context
            .as_deref()
            .map(str::trim)
            .filter(|view| !view.is_empty())
        {
            plan_context.push(llm::ChatContext {
                kind: "view".to_string(),
                title: "当前阅读视角".to_string(),
                content: view.to_string(),
            });
        }
        // 带上最近 6 轮历史：用户只说“把时间改成 0:15”时也能认出上一轮聊的是哪个任务
        let plan_history: Vec<(String, String)> = history
            .iter()
            .skip(history.len().saturating_sub(6))
            .map(|turn| (turn.role.clone(), turn.content.clone()))
            .collect();

        let plan_result = tokio::select! {
            _ = &mut rx => {
                // 解析草稿期间也能被立刻停止
                emit_chat_step(
                    &app,
                    &request_id,
                    session_id,
                    &mut steps,
                    "plan",
                    "已停止生成",
                    "warn",
                );
                let _ = app.emit(
                    "chat://done",
                    serde_json::json!({
                        "requestId": request_id,
                        "sessionId": session_id,
                        "messageId": serde_json::Value::Null,
                        "fullText": "",
                        "stopped": true,
                        "plan": serde_json::Value::Null,
                    }),
                );
                return Ok(StreamTurnReceipt {
                    session_id,
                    message_id: None,
                });
            }
            res = llm::chat_turn(&cfg, &text, &briefs, &plan_context, &available, &plan_history) => res,
        };

        match plan_result {
            Ok(result) if result.mode == "plan" => {
                let Some(mut plan) = result.plan else {
                    let msg = "没有从这句话里提取到任务配置，请换个说法再试".to_string();
                    logging::warn(&format!(
                        "chat 任务草稿为空 request={request_id} 文本={}",
                        preview(&text, 60)
                    ));
                    let _ = app.emit(
                        "chat://error",
                        serde_json::json!({
                            "requestId": request_id,
                            "sessionId": session_id,
                            "message": msg,
                        }),
                    );
                    return Err(msg);
                };
                if plan.action == "update" {
                    let valid = plan
                        .task_id
                        .map(|id| briefs.iter().any(|b| b.id == id))
                        .unwrap_or(false);
                    if !valid {
                        plan.action = "create".to_string();
                        plan.task_id = None;
                        if plan.reply.is_empty() {
                            plan.reply = "没有找到要修改的任务，先按新任务处理。".to_string();
                        }
                    }
                }

                emit_chat_step(
                    &app,
                    &request_id,
                    session_id,
                    &mut steps,
                    "plan",
                    "已生成监控任务草稿",
                    "done",
                );

                if plan.reply.trim().is_empty() {
                    plan.reply = "已生成新的任务草稿，确认后会生效。".to_string();
                }
                let reply = plan.reply.clone();
                let _ = app.emit(
                    "chat://delta",
                    serde_json::json!({
                        "requestId": request_id,
                        "sessionId": session_id,
                        "content": reply,
                    }),
                );

                let draft_json = serde_json::to_string(&plan).ok();
                let steps_json = serde_json::to_string(&steps).ok();
                let message_id = {
                    let conn = db.lock().map_err(|e| e.to_string())?;
                    chat::append_message(
                        &conn,
                        session_id,
                        "assistant",
                        &reply,
                        None,
                        steps_json.as_deref(),
                        draft_json.as_deref(),
                    )
                    .map_err(|e| e.to_string())?
                };

                let _ = app.emit(
                    "chat://done",
                    serde_json::json!({
                        "requestId": request_id,
                        "sessionId": session_id,
                        "messageId": message_id,
                        "fullText": reply,
                        "stopped": false,
                        "plan": plan,
                    }),
                );
                return Ok(StreamTurnReceipt {
                    session_id,
                    message_id: Some(message_id),
                });
            }
            Ok(_) => {
                // 模型判断并非建任务：退回普通回答，避免功能误判
                emit_chat_step(
                    &app,
                    &request_id,
                    session_id,
                    &mut steps,
                    "plan",
                    "未识别到明确的建任务意图，转为普通回答",
                    "warn",
                );
            }
            Err(e) => {
                logging::warn(&format!(
                    "chat 任务草稿解析失败 request={request_id}: {e}"
                ));
                let _ = app.emit(
                    "chat://error",
                    serde_json::json!({
                        "requestId": request_id,
                        "sessionId": session_id,
                        "message": e,
                    }),
                );
                return Err(e);
            }
        }
    }

    // 4) 普通问答：逐字流式输出 Markdown
    emit_chat_step(
        &app,
        &request_id,
        session_id,
        &mut steps,
        "answer",
        "正在思考并生成回答",
        "running",
    );

    let system = build_chat_system(&active_view_context, &context);
    logging::info(&format!(
        "chat 系统提示词 request={request_id} 长度={}字 上下文JSON={}",
        system.chars().count(),
        preview(
            &serde_json::to_string(&context).unwrap_or_else(|_| "序列化失败".to_string()),
            400
        )
    ));
    let history_pairs: Vec<(String, String)> = history
        .iter()
        .map(|turn| (turn.role.clone(), turn.content.clone()))
        .collect();

    let delta_app = app.clone();
    let delta_request = request_id.clone();
    let streamed = llm::stream_chat(
        &cfg,
        &system,
        &history_pairs,
        &text,
        image_data_url.as_deref(),
        move |delta| {
            let _ = delta_app.emit(
                "chat://delta",
                serde_json::json!({
                    "requestId": delta_request,
                    "sessionId": session_id,
                    "content": delta,
                }),
            );
        },
        rx,
    )
    .await;

    match streamed {
        Ok(outcome) => {
            logging::info(&format!(
                "chat 流式结束 request={request_id} 输出={}字 stopped={}",
                outcome.text.chars().count(),
                outcome.stopped
            ));
            emit_chat_step(
                &app,
                &request_id,
                session_id,
                &mut steps,
                "answer",
                if outcome.stopped {
                    "已停止生成，保留已输出内容"
                } else {
                    "回答生成完成"
                },
                if outcome.stopped { "warn" } else { "done" },
            );

            let message_id = if outcome.text.trim().is_empty() {
                None
            } else {
                let steps_json = serde_json::to_string(&steps).ok();
                let conn = db.lock().map_err(|e| e.to_string())?;
                Some(
                    chat::append_message(
                        &conn,
                        session_id,
                        "assistant",
                        &outcome.text,
                        None,
                        steps_json.as_deref(),
                        None,
                    )
                    .map_err(|e| e.to_string())?,
                )
            };

            let _ = app.emit(
                "chat://done",
                serde_json::json!({
                    "requestId": request_id,
                    "sessionId": session_id,
                    "messageId": message_id,
                    "fullText": outcome.text,
                    "stopped": outcome.stopped,
                    "plan": serde_json::Value::Null,
                }),
            );
            Ok(StreamTurnReceipt {
                session_id,
                message_id,
            })
        }
        Err(e) => {
            logging::warn(&format!("chat 流式失败 request={request_id}: {e}"));
            let _ = app.emit(
                "chat://error",
                serde_json::json!({
                    "requestId": request_id,
                    "sessionId": session_id,
                    "message": e,
                }),
            );
            Err(e)
        }
    }
}

fn emit_chat_step(
    app: &tauri::AppHandle,
    request_id: &str,
    session_id: i64,
    steps: &mut Vec<serde_json::Value>,
    step_id: &str,
    label: &str,
    status: &str,
) {
    if status != "running" {
        steps.push(serde_json::json!({
            "stepId": step_id,
            "label": label,
            "status": status,
        }));
    }
    let _ = app.emit(
        "chat://step",
        serde_json::json!({
            "requestId": request_id,
            "sessionId": session_id,
            "stepId": step_id,
            "label": label,
            "status": status,
        }),
    );
}

/// 普通问答的系统提示词：结合多轮历史、阅读视角与挂载上下文
fn build_chat_system(active_view_context: &Option<String>, context: &[StreamContext]) -> String {
    // 按类型分层渲染上下文：划选原句与所属完整情报背景清晰分开，避免模型断章取义
    let context_text = if context.is_empty() {
        String::new()
    } else {
        context
            .iter()
            .map(|item| {
                let kind_label = match item.kind.as_str() {
                    "task" => "任务",
                    "item" => "情报条目",
                    "quote" => "原句",
                    "file" => "附件",
                    "view" => "阅读视角",
                    other => other,
                };
                format!(
                    "### [{}] {}\n{}",
                    kind_label,
                    item.title,
                    item.to_chat_context().content
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n---\n\n")
    };
    let empty_hint = if context.is_empty() {
        "（本轮没有额外挂载条目上下文：请直接基于“当前阅读视角”和用户问题作答，\
         绝对不要回答“没有收到上下文/没有读取到挂载的上下文/上下文为空”，也不要要求用户重新提供材料；\
         确实缺少关键信息时，只追问真正必要的那一项。）"
    } else {
        "（以上为用户显式挂载的条目上下文，引用时请写明标题与来源。）"
    };
    format!(
        "你是 InteBuddy 的伴随对话助手。请结合多轮历史、用户当前阅读视角与附带的上下文作答。\n\
         要求：\n\
         1. 使用清晰的 Markdown 排版（小标题、要点列表、**加粗重点**）。\n\
         2. 严禁编造事实；上下文没有的信息要明确说明未提供。\n\
         3. 引用具体条目时写明来源标题。\n\
         4. 涉及横向对比、多条目的数据罗列时，使用标准 Markdown 表格（表头 + |---| 分隔行）。\n\
         5. “当前阅读视角”仅用于回答用户问及“当前/今天/第几条/这个清单”等指代问题；\
         如果用户提出的是一个全新话题或新要求，直接正常回答或引导，不要硬扯阅读视角，\
         也绝不要声称“没有读取到挂载的上下文”。\n\
         6. 当前处于纯文本对话模式，你没有直接修改数据库、修改任务时间/频率/配置或执行系统操作的权限。\
         绝对禁止编造并声称“已为你修改、已改为 XX、已保存、已暂停”等未实际发生的操作。\
         如果用户要求修改某个任务的时间、频率或配置，而本轮没有进入任务草稿卡片流程，\
         必须如实说明本次回答不会直接改动配置，并提醒用户：在左侧任务上点编辑，\
         或明确说出任务名称以生成修改草稿卡。\n\n\
         用户当前屏幕正在查看的内容（当前阅读视角，仅在用户问及“当前/今天/第几条/这个清单”等指代问题时参考）：{}\n\
         用户挂载上下文：\n{}\n{}",
        active_view_context.as_deref().unwrap_or("无"),
        context_text,
        empty_hint
    )
}

/// 日志用：截断长文本，避免日志被整段提示词撑爆
fn preview(text: &str, max: usize) -> String {
    let total = text.chars().count();
    let mut out: String = text.chars().take(max).collect();
    if total > max {
        out.push('…');
    }
    out
}

/// 是否明确表达建/改监控任务意图（仅在没有原句或单条情报上下文时才会被调用）
fn looks_like_task_intent(text: &str) -> bool {
    // 明确的任务动作词：命中即为任务意图
    const ACTIONS: [&str; 16] = [
        "新建任务",
        "创建任务",
        "修改任务",
        "更新任务",
        "监控任务",
        "屏蔽词",
        "定时提醒",
        "改频率",
        "帮我盯",
        "帮我监控",
        "帮我建",
        "帮我创建",
        "帮我追踪",
        "帮我关注",
        "建一个",
        "创建一个",
    ];
    // 修改动作 + 修改对象：用户要求改时间/频率/配置时也应进入草稿流程
    const EDIT_VERBS: [&str; 6] = ["改成", "改到", "改为", "调整为", "修改", "换到"];
    const EDIT_TARGETS: [&str; 10] = [
        "时间", "几点", "点钟", "分", "频率", "关键词", "屏蔽", "信源", "每天", "每周",
    ];
    // 宽泛词：必须与频率/规则词同时出现才算任务意图
    const BROAD: [&str; 8] = ["关注", "追踪", "提醒", "推送", "订阅", "日报", "周报", "监控"];
    const RULES: [&str; 13] = [
        "每天",
        "每周",
        "每日",
        "定时",
        "几点",
        "早上",
        "晚上",
        "频率",
        "别推",
        "不要推",
        "最新进展",
        "动态",
        "行业",
    ];

    let lower = text.to_lowercase();
    if ACTIONS.iter().any(|word| lower.contains(word)) {
        return true;
    }
    // 明显提问语气（如“还是9点啊，你刚才修改成功了吗”）不劫持为建任务
    if is_question_like(&lower) {
        return false;
    }
    let edit_verb = EDIT_VERBS.iter().any(|word| lower.contains(word));
    let edit_target = EDIT_TARGETS.iter().any(|word| lower.contains(word)) || has_clock_time(&lower);
    if edit_verb && edit_target {
        return true;
    }
    let broad = BROAD.iter().any(|word| lower.contains(word));
    let rule = RULES.iter().any(|word| lower.contains(word));
    broad && rule
}

/// 粗判提问语气：问号、疑问词或句末“吗”
fn is_question_like(lower: &str) -> bool {
    const MARKERS: [&str; 7] = ["?", "？", "什么", "怎么", "为什么", "哪", "吗"];
    MARKERS.iter().any(|marker| lower.contains(marker))
}

/// 检测 0:15 / 8:30 / 08:30 这类冒号时间格式，用于识别“把时间改成 0:15”
fn has_clock_time(lower: &str) -> bool {
    let chars: Vec<char> = lower.chars().collect();
    chars.windows(4).any(|window| {
        window[0].is_ascii_digit()
            && window[1] == ':'
            && window[2].is_ascii_digit()
            && window[3].is_ascii_digit()
    })
}

#[tauri::command]
async fn run_task_now(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    id: i64,
) -> Result<runner::RunSummary, String> {
    let cfg = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        settings::load_llm(&conn)
    };

    let summary = runner::run_task(&state.db, &cfg, id, Some(&app), "manual").await?;
    logging::info(&format!(
        "任务 #{} 执行完成：抓取 {}，入选 {}，过滤 {}",
        id, summary.fetched, summary.included, summary.filtered
    ));
    Ok(summary)
}

#[tauri::command]
fn get_latest_brief(state: State<'_, AppState>) -> Result<Option<runner::BriefView>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    runner::latest_brief(&conn)
}

#[tauri::command]
fn get_brief(state: State<'_, AppState>, id: i64) -> Result<Option<runner::BriefView>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    runner::get_brief(&conn, id)
}

#[tauri::command]
fn list_briefs(
    state: State<'_, AppState>,
    task_id: Option<i64>,
    limit: Option<u32>,
) -> Result<Vec<runner::BriefSummary>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    runner::list_briefs(&conn, task_id, limit.unwrap_or(30))
}

#[tauri::command]
fn get_today_merged_brief(
    state: State<'_, AppState>,
) -> Result<Option<runner::BriefView>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    runner::today_merged_brief(&conn)
}

#[tauri::command]
fn list_filtered_items(
    state: State<'_, AppState>,
    brief_id: i64,
) -> Result<Vec<runner::FilteredItemView>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    runner::list_filtered_items(&conn, brief_id)
}

#[tauri::command]
fn restore_filtered_item(
    state: State<'_, AppState>,
    brief_id: i64,
    item_id: i64,
) -> Result<Option<runner::BriefView>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    runner::restore_filtered_item(&conn, brief_id, item_id)
}

#[tauri::command]
fn toggle_task_status(
    state: State<'_, AppState>,
    id: i64,
) -> Result<Option<tasks::TaskRow>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    tasks::toggle_status(&conn, id).map_err(|e| format!("切换任务状态失败: {e}"))
}

#[tauri::command]
async fn submit_feedback(
    state: State<'_, AppState>,
    item_id: i64,
    brief_id: Option<i64>,
    kind: String,
    comment: Option<String>,
) -> Result<preferences::FeedbackOutcome, String> {
    if !matches!(kind.as_str(), "up" | "down" | "comment") {
        return Err("未知的反馈类型".to_string());
    }

    let (title, snippet, source, task_name, cfg) = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;

        let (title, snippet, source): (String, Option<String>, String) = conn
            .query_row(
                "SELECT title, snippet, source FROM items WHERE id = ?1",
                params![item_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .map_err(|e| format!("条目不存在: {e}"))?;

        let task_config = brief_id
            .and_then(|brief| {
                conn.query_row(
                    "SELECT task_id FROM briefs WHERE id = ?1",
                    params![brief],
                    |row| row.get::<_, Option<i64>>(0),
                )
                .ok()
                .flatten()
            })
            .and_then(|task_id| tasks::load_config(&conn, task_id).ok().flatten());

        let task_name = match task_config {
            Some(config) => config.name,
            None => String::new(),
        };

        (
            title,
            snippet.unwrap_or_default(),
            source,
            task_name,
            settings::load_llm(&conn),
        )
    };

    // 赞踩与短评都交给模型判断：具体内容类型 + 倾向
    let mut note = String::new();
    let mut stored_kind = kind.clone();
    let mut target = String::new();
    let target_kind = "keyword";
    let text = format!("{title} {snippet}").to_lowercase();

    if kind == "comment" {
        let comment_text = comment.as_deref().unwrap_or("").trim().to_string();
        if comment_text.is_empty() {
            return Err("短评内容不能为空".to_string());
        }

        let mut decided: Option<(String, String)> = None;
        for attempt in 0..2 {
            let extra = if attempt == 0 {
                None
            } else {
                Some("请重新判断：给出明确倾向，并选一个确实出现在原文中的具体内容形态词。")
            };

            if let Ok(result) =
                llm::interpret_comment(&cfg, &comment_text, &title, &snippet, extra).await
            {
                let sentiment = result.sentiment.trim().to_lowercase();
                let category = result.category.trim().to_lowercase();
                let known = matches!(
                    category.as_str(),
                    "policy"
                        | "filing"
                        | "funding"
                        | "course"
                        | "product"
                        | "research"
                        | "competition"
                        | "advertisement"
                );
                let candidate = llm::canonical_target(&category, &result.target);
                let usable = if known {
                    !candidate.is_empty()
                } else {
                    !candidate.is_empty()
                        && text.contains(&candidate.to_lowercase())
                        && !llm::is_broad_target(&candidate)
                };

                if (sentiment == "like" || sentiment == "dislike") && usable {
                    if !result.reason.trim().is_empty() {
                        note = format!("（{}）", result.reason.trim());
                    }
                    decided = Some((candidate, sentiment));
                    break;
                }
            }
        }

        match decided {
            Some((value, sentiment)) => {
                stored_kind = if sentiment == "like" {
                    "up".to_string()
                } else {
                    "down".to_string()
                };
                target = value;
            }
            None => {
                note = "（未识别出明确偏好，已存档）".to_string();
            }
        }
    } else {
        let mut picked: Option<String> = None;
        for attempt in 0..2 {
            let extra = if attempt == 0 {
                None
            } else {
                Some("上一次结果太宽泛或不在原文中，请换成更具体、且确实出现在标题或摘要里的内容形态词。")
            };

            if let Ok(result) =
                llm::feedback_target(&cfg, &title, &snippet, &task_name, extra).await
            {
                let category = result.category.trim().to_lowercase();
                let known = matches!(
                    category.as_str(),
                    "policy"
                        | "filing"
                        | "funding"
                        | "course"
                        | "product"
                        | "research"
                        | "competition"
                        | "advertisement"
                );
                let candidate = llm::canonical_target(&category, &result.target);
                let usable = if known {
                    !candidate.is_empty()
                } else {
                    !candidate.is_empty()
                        && text.contains(&candidate.to_lowercase())
                        && !llm::is_broad_target(&candidate)
                };

                if usable {
                    picked = Some(candidate);
                    break;
                }
            }
        }

        match picked {
            Some(value) => target = value,
            None => {
                note = "（未能判断内容类别，暂按来源处理）".to_string();
                target = source;
            }
        }
    }

    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let mut outcome = preferences::submit(
        &conn,
        item_id,
        brief_id,
        &stored_kind,
        comment.as_deref(),
        &target,
        target_kind,
    )
    .map_err(|e| format!("记录反馈失败: {e}"))?;

    logging::info(&format!(
        "反馈已记录: item={item_id} kind={kind} target={target}"
    ));

    if !note.is_empty() {
        outcome.message = format!("{}{}", outcome.message, note);
    }
    Ok(outcome)
}

#[tauri::command]
fn list_preferences(state: State<'_, AppState>) -> Result<Vec<preferences::PreferenceRow>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    preferences::list(&conn).map_err(|e| format!("读取偏好失败: {e}"))
}

#[tauri::command]
fn confirm_preference(state: State<'_, AppState>, id: i64) -> Result<bool, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    preferences::confirm(&conn, id).map_err(|e| format!("确认偏好失败: {e}"))
}

#[tauri::command]
fn revoke_preference(state: State<'_, AppState>, id: i64) -> Result<bool, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    preferences::revoke(&conn, id).map_err(|e| format!("撤销偏好失败: {e}"))
}

#[tauri::command]
fn create_task(
    state: State<'_, AppState>,
    draft: llm::TaskDraft,
) -> Result<tasks::TaskRow, String> {
    let mut conn = state.db.lock().map_err(|e| e.to_string())?;
    let row = tasks::create(&mut *conn, &draft).map_err(|e| format!("保存任务失败: {e}"))?;
    logging::info(&format!("任务已创建: #{} {}", row.id, row.name));
    Ok(row)
}

#[tauri::command]
fn list_tasks(state: State<'_, AppState>) -> Result<Vec<tasks::TaskRow>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    tasks::list(&conn).map_err(|e| format!("读取任务失败: {e}"))
}

#[tauri::command]
fn delete_task(state: State<'_, AppState>, id: i64) -> Result<bool, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    tasks::delete(&conn, id).map_err(|e| format!("删除任务失败: {e}"))
}

#[tauri::command]
fn get_task_draft(state: State<'_, AppState>, id: i64) -> Result<llm::TaskDraft, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    tasks::load_draft(&conn, id)
        .map_err(|e| format!("读取任务失败: {e}"))?
        .ok_or_else(|| format!("任务 #{id} 不存在"))
}

#[tauri::command]
async fn refine_task_intent(
    state: State<'_, AppState>,
    id: i64,
    instruction: String,
) -> Result<llm::TaskDraft, String> {
    if instruction.trim().is_empty() {
        return Err("请先说明要改什么".to_string());
    }

    let (cfg, current, available) = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        let current = tasks::load_draft(&conn, id)
            .map_err(|e| format!("读取任务失败: {e}"))?
            .ok_or_else(|| format!("任务 #{id} 不存在"))?;
        (
            settings::load_llm(&conn),
            current,
            providers::available(&conn),
        )
    };

    llm::refine_task(&cfg, &current, instruction.trim(), &available).await
}

#[tauri::command]
fn update_task(
    state: State<'_, AppState>,
    id: i64,
    draft: llm::TaskDraft,
) -> Result<tasks::TaskRow, String> {
    let mut conn = state.db.lock().map_err(|e| e.to_string())?;
    let row = tasks::update(&mut *conn, id, &draft).map_err(|e| format!("更新任务失败: {e}"))?;
    logging::info(&format!("任务已更新: #{} {}", row.id, row.name));
    Ok(row)
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct DeepDiveResult {
    content: String,
    model: String,
    cached: bool,
    created_at: String,
}

const DEFAULT_DIVE_QUESTION: &str =
    "这条内容讲了什么？关键结论、影响与值得继续追踪的线索分别是什么？";

/// 知乎直答按需深挖。同一条目同一问题直接读缓存，避免消耗每天 100 次的额度。
#[tauri::command]
async fn deep_dive_item(
    state: State<'_, AppState>,
    item_id: i64,
    question: Option<String>,
) -> Result<DeepDiveResult, String> {
    let question = question
        .map(|q| q.trim().to_string())
        .filter(|q| !q.is_empty())
        .unwrap_or_else(|| DEFAULT_DIVE_QUESTION.to_string());

    let (title, snippet, url, cached, secret) = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;

        let (title, snippet, url): (String, Option<String>, String) = conn
            .query_row(
                "SELECT title, snippet, url FROM items WHERE id = ?1",
                params![item_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .map_err(|e| format!("条目不存在: {e}"))?;

        let cached: Option<(String, String, String)> = conn
            .query_row(
                "SELECT content, model, created_at FROM deep_dives
                  WHERE item_id = ?1 AND question = ?2",
                params![item_id, question],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;

        let secret = settings::zhihu_secret(&conn).unwrap_or_default();

        (title, snippet.unwrap_or_default(), url, cached, secret)
    };

    if let Some((content, model, created_at)) = cached {
        return Ok(DeepDiveResult {
            content,
            model,
            cached: true,
            created_at,
        });
    }

    logging::info(&format!("调用知乎直答深挖 item={item_id}"));
    let (content, model) =
        providers::zhihu::deep_dive(&title, &snippet, &url, &question, &secret).await?;

    let created_at = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
    {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT OR REPLACE INTO deep_dives (item_id, question, content, model, created_at)
             VALUES (?1, ?2, ?3, ?4, datetime('now', 'localtime'))",
            params![item_id, question, content, model],
        )
        .map_err(|e| format!("保存深挖结果失败: {e}"))?;
        // 只有真正调用直答才计数，命中缓存不消耗额度
        let _ = providers::record_zhihu_dive(&conn);
    }

    Ok(DeepDiveResult {
        content,
        model,
        cached: false,
        created_at,
    })
}

fn sanitize_file_stem(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim();
    if cleaned.is_empty() {
        "intebuddy".to_string()
    } else {
        cleaned.chars().take(80).collect()
    }
}

/// 解码标准 base64（导出 PNG 用，避免为一行解包引入额外依赖）
fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits = 0u32;

    for byte in input.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return Err("导出数据不是合法的 PNG 编码".to_string()),
        };
        buf = (buf << 6) | value as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }

    Ok(out)
}

/// 把导出内容写进下载目录（不可用时退回到应用数据目录下的 exports）
#[tauri::command]
fn save_export(
    app: tauri::AppHandle,
    file_stem: String,
    kind: String,
    data: String,
) -> Result<String, String> {
    let ext = match kind.as_str() {
        "md" => "md",
        "png" => "png",
        _ => return Err("不支持的导出格式".to_string()),
    };

    let dir = match app.path().download_dir() {
        Ok(dir) if dir.is_dir() => dir,
        _ => {
            let dir = app
                .path()
                .app_data_dir()
                .map_err(|e| e.to_string())?
                .join("exports");
            std::fs::create_dir_all(&dir).map_err(|e| format!("创建导出目录失败: {e}"))?;
            dir
        }
    };

    let stem = sanitize_file_stem(&file_stem);
    let mut path = dir.join(format!("{stem}.{ext}"));
    let mut index = 2;
    while path.exists() {
        path = dir.join(format!("{stem}-{index}.{ext}"));
        index += 1;
    }

    if kind == "md" {
        std::fs::write(&path, data.as_bytes()).map_err(|e| format!("写入导出文件失败: {e}"))?;
    } else {
        let payload = data
            .strip_prefix("data:image/png;base64,")
            .unwrap_or(&data);
        let bytes = decode_base64(payload)?;
        if bytes.is_empty() {
            return Err("导出图片为空".to_string());
        }
        std::fs::write(&path, bytes).map_err(|e| format!("写入导出文件失败: {e}"))?;
    }

    logging::info(&format!("导出已保存: {}", path.display()));
    Ok(path.to_string_lossy().to_string())
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AnnotationRow {
    id: i64,
    item_id: i64,
    action: String,
    note: String,
    quote: String,
    snippet: String,
    created_at: String,
}

fn clip_text(value: &str, max: usize) -> String {
    let chars: Vec<char> = value.trim().chars().collect();
    if chars.len() <= max {
        chars.iter().collect()
    } else {
        chars[..max].iter().collect()
    }
}

/// 保存批注：记录条目 ID 与用户选中的原句，不存像素坐标
#[tauri::command]
fn save_annotation(
    state: State<'_, AppState>,
    item_id: i64,
    action: String,
    note: Option<String>,
    quote: Option<String>,
) -> Result<AnnotationRow, String> {
    if !matches!(action.as_str(), "up" | "down" | "comment" | "to_chat") {
        return Err("未知的批注动作".to_string());
    }

    let conn = state.db.lock().map_err(|e| e.to_string())?;

    let (title, snippet): (String, Option<String>) = conn
        .query_row(
            "SELECT title, snippet FROM items WHERE id = ?1",
            params![item_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|e| format!("条目不存在: {e}"))?;

    let snippet = snippet.unwrap_or_default();
    let quote = quote.unwrap_or_default().trim().to_string();
    let anchor = serde_json::json!({
        "itemId": item_id,
        "titleSnippet": clip_text(&title, 40),
        "snippet": clip_text(&snippet, 120),
        "quote": clip_text(&quote, 300),
    })
    .to_string();
    let note = note.unwrap_or_default().trim().to_string();

    conn.execute(
        "INSERT INTO annotations (item_id, anchor, stroke, note, action)
         VALUES (?1, ?2, NULL, ?3, ?4)",
        params![item_id, anchor, note, action],
    )
    .map_err(|e| format!("保存批注失败: {e}"))?;

    let id = conn.last_insert_rowid();
    let created_at = conn
        .query_row(
            "SELECT created_at FROM annotations WHERE id = ?1",
            params![id],
            |row| row.get::<_, String>(0),
        )
        .unwrap_or_default();

    logging::info(&format!(
        "批注已保存: item={item_id} action={action} quote_len={}",
        quote.chars().count()
    ));

    Ok(AnnotationRow {
        id,
        item_id,
        action,
        note,
        quote,
        snippet: clip_text(&snippet, 120),
        created_at,
    })
}

#[tauri::command]
fn list_annotations(state: State<'_, AppState>) -> Result<Vec<AnnotationRow>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let mut stmt = conn
        .prepare(
            "SELECT id, item_id, action, note, anchor, created_at
               FROM annotations ORDER BY id DESC LIMIT 200",
        )
        .map_err(|e| e.to_string())?;

    let rows = stmt
        .query_map([], |row| {
            let action: Option<String> = row.get(2)?;
            let note: Option<String> = row.get(3)?;
            let anchor: Option<String> = row.get(4)?;
            let parsed = anchor
                .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
            let read_anchor = |key: &str| {
                parsed
                    .as_ref()
                    .and_then(|value| value.get(key))
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string()
            };
            let snippet = read_anchor("snippet");
            let quote = read_anchor("quote");

            Ok(AnnotationRow {
                id: row.get(0)?,
                item_id: row.get(1)?,
                action: action.unwrap_or_default(),
                note: note.unwrap_or_default(),
                quote,
                snippet,
                created_at: row.get(5)?,
            })
        })
        .map_err(|e| e.to_string())?;

    rows.collect::<Result<Vec<_>, _>>().map_err(|e| e.to_string())
}

#[tauri::command]
fn delete_annotation(state: State<'_, AppState>, id: i64) -> Result<bool, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let removed = conn
        .execute("DELETE FROM annotations WHERE id = ?1", params![id])
        .map_err(|e| format!("删除批注失败: {e}"))?;
    Ok(removed > 0)
}

#[tauri::command]
fn list_providers(state: State<'_, AppState>) -> Result<Vec<providers::ProviderMeta>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    Ok(providers::metas(&conn))
}

#[tauri::command]
fn save_provider_config(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
    api_key: Option<String>,
    domains: Option<String>,
    search_db: Option<String>,
    search_depth: Option<String>,
) -> Result<providers::ProviderMeta, String> {
    if !providers::exists(&id) {
        return Err(format!("未知情报源 {id}"));
    }

    let conn = state.db.lock().map_err(|e| e.to_string())?;
    providers::save_config(
        &conn,
        &id,
        enabled,
        api_key.as_deref(),
        domains.as_deref(),
        search_db.as_deref(),
        search_depth.as_deref(),
    )
    .map_err(|e| format!("保存情报源配置失败: {e}"))?;

    providers::meta(&conn, &id).ok_or_else(|| format!("未知情报源 {id}"))
}

#[tauri::command]
async fn test_provider(
    state: State<'_, AppState>,
    id: String,
) -> Result<serde_json::Value, String> {
    let (cfg, feeds) = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        let cfg = providers::load_config(&conn, &id)?;
        let feeds = if id == "rss" {
            providers::rss::list_enabled(&conn)
                .map_err(|e| e.to_string())?
                .into_iter()
                .take(1)
                .collect()
        } else {
            Vec::new()
        };
        (cfg, feeds)
    };

    let req = providers::SearchRequest {
        query: providers::test_query(&id).to_string(),
        limit: 3,
        since_secs: None,
        domains: cfg.domains.clone(),
        search_db: if cfg.search_db.is_empty() {
            None
        } else {
            Some(cfg.search_db.clone())
        },
    };

    let started = std::time::Instant::now();
    let items = providers::search(&id, &req, &cfg, &feeds).await?;

    Ok(serde_json::json!({
        "latencyMs": started.elapsed().as_millis() as u64,
        "sampleCount": items.len(),
        "firstTitle": items.first().map(|item| item.title.clone()).unwrap_or_default(),
    }))
}

#[tauri::command]
fn list_rss_feeds(state: State<'_, AppState>) -> Result<Vec<providers::rss::RssFeed>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    providers::rss::list(&conn).map_err(|e| format!("读取订阅源失败: {e}"))
}

#[tauri::command]
fn save_rss_feed(
    state: State<'_, AppState>,
    id: Option<i64>,
    name: String,
    url: String,
    tags: Vec<String>,
    enabled: bool,
) -> Result<providers::rss::RssFeed, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    providers::rss::save(&conn, id, &name, &url, &tags, enabled)
}

#[tauri::command]
fn delete_rss_feed(state: State<'_, AppState>, id: i64) -> Result<bool, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    providers::rss::delete(&conn, id)
}

#[tauri::command]
async fn test_rss_feed(url: String) -> Result<serde_json::Value, String> {
    let feed = providers::rss::RssFeed {
        id: 0,
        name: "测试源".to_string(),
        url: url.trim().to_string(),
        tags: Vec::new(),
        enabled: true,
        created_at: String::new(),
    };

    let started = std::time::Instant::now();
    let items = providers::rss::fetch_feed(&feed, &[], 3, None).await?;

    Ok(serde_json::json!({
        "latencyMs": started.elapsed().as_millis() as u64,
        "sampleCount": items.len(),
        "firstTitle": items.first().map(|item| item.title.clone()).unwrap_or_default(),
    }))
}

#[tauri::command]
async fn fetch_webpage(
    url: String,
    max_chars: Option<usize>,
) -> Result<tools::web_fetch::FetchedPage, String> {
    tools::web_fetch::fetch_webpage(&url, max_chars.unwrap_or(4000)).await
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            logging::init(app.handle())?;
            logging::info("应用启动");
            let conn = db::init(app.handle())?;
            app.manage(AppState {
                db: Arc::new(Mutex::new(conn)),
                watchlist_lock: Arc::new(tokio::sync::Mutex::new(())),
                chat_stops: Arc::new(Mutex::new(HashMap::new())),
            });
            tray::create(app.handle())?;

            // 通知点击：先看赛事追踪，再看简报，避免互相误触发
            {
                use tauri_plugin_notification::NotificationExt;
                let handle = app.handle().clone();
                if let Err(e) = app.notification().on_action(move |action| {
                    if action.action_id() != "tap" {
                        return;
                    }
                    let notification = action.notification();
                    let watchlist_id = notification
                        .and_then(|n| n.extra().get("watchlistId"))
                        .and_then(|value| value.as_i64());
                    let brief_id = notification
                        .and_then(|n| n.extra().get("briefId"))
                        .and_then(|value| value.as_i64());

                    if let Some(window) = handle.get_webview_window("main") {
                        let _ = window.show();
                        let _ = window.unminimize();
                        let _ = window.set_focus();
                    }

                    // 赛事提醒优先：只发 watchlist://open 并直接返回
                    if let Some(id) = watchlist_id {
                        logging::info(&format!("通知被点击，跳转追踪清单 {id}"));
                        let _ = handle.emit("watchlist://open", id);
                        return;
                    }

                    logging::info(&format!("通知被点击，跳转简报 {brief_id:?}"));
                    let _ = handle.emit("brief://open", brief_id);
                }) {
                    logging::warn(&format!("注册通知点击回调失败: {e}"));
                }
            }

            scheduler::spawn(app.handle().clone());
            scheduler::spawn_watchlist(app.handle().clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
                logging::info("主窗口已隐藏到托盘，进程继续运行");
            }
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            fetch_arxiv,
            list_items,
            count_items,
            get_llm_settings,
            save_llm_settings,
            test_llm,
            parse_task_intent,
            refine_draft,
            chat_turn,
            list_chat_sessions,
            create_chat_session,
            get_chat_messages,
            delete_chat_session,
            delete_trailing_assistant,
            clear_chat_message_draft,
            delete_chat_message,
            stop_chat_stream,
            stream_chat_turn,
            run_task_now,
            get_latest_brief,
            get_brief,
            list_briefs,
            get_today_merged_brief,
            list_filtered_items,
            restore_filtered_item,
            toggle_task_status,
            get_zhihu_settings,
            save_zhihu_secret,
            test_zhihu,
            list_providers,
            save_provider_config,
            test_provider,
            list_rss_feeds,
            save_rss_feed,
            delete_rss_feed,
            test_rss_feed,
            fetch_webpage,
            get_scheduler_settings,
            save_scheduler_settings,
            get_brief_settings,
            save_brief_settings,
            parse_watchlist_input,
            list_watchlists,
            get_watchlist_items,
            create_watchlist_with_items,
            delete_watchlist,
            toggle_watchlist_status,
            update_watchlist_item,
            batch_update_priority,
            add_watchlist_item,
            delete_watchlist_item,
            refine_watchlist_draft,
            probe_watchlist_item,
            probe_watchlist_batch,
            rollover_watchlist_item,
            list_upcoming_deadlines,
            submit_feedback,
            list_preferences,
            confirm_preference,
            revoke_preference,
            create_task,
            list_tasks,
            delete_task,
            get_task_draft,
            refine_task_intent,
            update_task,
            deep_dive_item,
            save_export,
            save_annotation,
            list_annotations,
            delete_annotation
        ])
        .run(tauri::generate_context!())
        .expect("InteBuddy 启动失败");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_png_base64_payload() {
        assert_eq!(decode_base64("UE5H").unwrap(), b"PNG".to_vec());
        assert_eq!(decode_base64("UE5H\n").unwrap(), b"PNG".to_vec());
        assert!(decode_base64("!!!!").is_err());
    }

    #[test]
    fn sanitizes_export_file_names() {
        assert_eq!(sanitize_file_stem("简报:2026/11/22"), "简报20261122");
        assert_eq!(sanitize_file_stem("  ..  "), "intebuddy");
    }

    #[test]
    fn task_intent_needs_action_or_frequency_rule() {
        // 明确动作词直接命中
        assert!(looks_like_task_intent("帮我新建任务跟踪大模型备案"));
        assert!(looks_like_task_intent("帮我盯一下这个比赛"));
        assert!(looks_like_task_intent("把屏蔽词改成抽签"));
        // 宽泛词 + 频率/规则词才算
        assert!(looks_like_task_intent("关注这个赛事，每天推送给我"));
        assert!(looks_like_task_intent("每周提醒我一次政策更新"));
        // 宽泛词单独出现不触发
        assert!(!looks_like_task_intent("关注一下这条新闻"));
        assert!(!looks_like_task_intent("这条推送给谁"));
        // 明显提问语气不触发
        assert!(!looks_like_task_intent("今天第 2 条有什么值得关注的"));
        assert!(!looks_like_task_intent("这个赛道每周都有新论文吗"));
        assert!(!looks_like_task_intent("为什么每天都有这么多推送？"));
        // 纯频率词没有任务动作也不触发
        assert!(!looks_like_task_intent("我每天早上八点起床"));
    }

    #[test]
    fn natural_task_requests_are_detected() {
        // 自然语言的新任务要求：应进入任务草稿规划
        assert!(looks_like_task_intent("我想关注固态电池最新进展"));
        assert!(looks_like_task_intent("帮我建一个看游戏行业动态的日报"));
        assert!(looks_like_task_intent("帮我追踪一下 AI 芯片动态"));
        assert!(looks_like_task_intent("创建一个每周推送的行业周报"));
        // 疑问句仍然不被劫持
        assert!(!looks_like_task_intent("今天第 2 条有什么值得关注的"));
        assert!(!looks_like_task_intent("这个清单里有哪些 P0？"));
        assert!(!looks_like_task_intent("你的日报是怎么生成的？"));
    }

    #[test]
    fn task_edit_requests_are_detected() {
        // 修改时间/频率/配置 → 应进入任务草稿卡
        assert!(looks_like_task_intent("你把时间改成0:15分，我测试一下"));
        assert!(looks_like_task_intent("把存储芯片动向的推送时间改为 00:15"));
        assert!(looks_like_task_intent("频率调整为每周"));
        assert!(looks_like_task_intent("把关键词换到固态电池"));
        // 纯疑问句不劫持
        assert!(!looks_like_task_intent("还是9点啊，你刚才修改成功了吗"));
        assert!(!looks_like_task_intent("还是9点啊，你刚才修改成功了吗？"));
        assert!(!looks_like_task_intent("为什么时间还是 9 点？"));
    }
}
