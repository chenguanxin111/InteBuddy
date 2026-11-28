// InteBuddy 应用入口：日志、数据库、托盘与命令注册

mod agent;
mod autostart;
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

use rusqlite::{Connection, OptionalExtension, params};
use tauri::{Emitter, Manager, State, WindowEvent};

pub struct AppState {
    pub db: Arc<Mutex<Connection>>,
    /// 追踪清单核验互斥：防止后台自动批处理与手动摸底并发重复消耗额度
    pub watchlist_lock: Arc<tokio::sync::Mutex<()>>,
    /// 追踪清单摸底中止标记：用户点「停止摸底」时置 true
    pub watchlist_cancel: Arc<std::sync::atomic::AtomicBool>,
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

    logging::info(&format!(
        "arXiv 检索「{query}」抓取 {fetched} 条，新增 {inserted} 条"
    ));

    Ok(serde_json::json!({
        "fetched": fetched,
        "inserted": inserted,
        "skipped": fetched - inserted,
    }))
}

#[tauri::command]
fn list_items(
    state: State<'_, AppState>,
    limit: Option<u32>,
) -> Result<Vec<items::ItemRow>, String> {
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

/// 列出全部模型服务供应商（按优先级排序，密钥只回传尾号提示）
#[tauri::command]
fn list_llm_providers(state: State<'_, AppState>) -> Result<Vec<serde_json::Value>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    Ok(settings::load_llm_providers(&conn)
        .into_iter()
        .map(|p| {
            let key_hint = if p.api_key.is_empty() {
                String::new()
            } else {
                format!("****{}", last4(&p.api_key))
            };
            serde_json::json!({
                "id": p.id,
                "name": p.name,
                "baseUrl": p.base_url,
                "model": p.model,
                "keyHint": key_hint,
                "supportsVision": p.supports_vision,
            })
        })
        .collect())
}

/// 保存全部供应商：提交顺序即优先级；apiKey 留空沿用同 id 的旧密钥
#[tauri::command]
fn save_llm_providers(
    state: State<'_, AppState>,
    providers: Vec<settings::LlmProviderInput>,
) -> Result<(), String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let existing = settings::load_llm_providers(&conn);
    let merged = settings::merge_provider_inputs(&existing, providers)?;
    settings::save_llm_providers(&conn, &merged).map_err(|e| e.to_string())?;
    logging::info(&format!("模型服务供应商已更新，共 {} 个", merged.len()));
    Ok(())
}

/// 测试单个供应商连通性（不触发 fallback，便于定位具体哪一条不可用）
#[tauri::command]
async fn test_llm_provider(
    state: State<'_, AppState>,
    provider_id: Option<String>,
    base_url: String,
    model: String,
    api_key: Option<String>,
) -> Result<serde_json::Value, String> {
    if base_url.trim().is_empty() {
        return Err("Base URL 不能为空".to_string());
    }
    if model.trim().is_empty() {
        return Err("模型名称不能为空".to_string());
    }
    let key = match api_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty())
    {
        Some(key) => key.to_string(),
        None => {
            let stored = {
                let conn = state.db.lock().map_err(|e| e.to_string())?;
                settings::load_llm_providers(&conn)
            };
            provider_id
                .as_deref()
                .and_then(|id| stored.iter().find(|p| p.id == id))
                .map(|p| p.api_key.clone())
                .unwrap_or_default()
        }
    };
    let cfg = settings::LlmConfig::single(base_url.trim(), model.trim(), key);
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
        settings::zhihu_secret(&conn).ok_or_else(|| "尚未配置知乎 Access Secret".to_string())?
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
fn get_autostart_settings(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    Ok(serde_json::json!({
        "enabled": settings::auto_start_enabled(&conn),
        "devMode": autostart::is_dev_mode(),
    }))
}

#[tauri::command]
fn save_autostart_settings(state: State<'_, AppState>, enabled: bool) -> Result<(), String> {
    {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        settings::save_auto_start_enabled(&conn, enabled)
            .map_err(|e| format!("保存开机自启动设置失败: {e}"))?;
    }
    autostart::sync_os_autostart(enabled)?;
    Ok(())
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

/// 清单解析背景只影响当次解析：有本次输入就用本次，否则回退已保存画像。
/// 绝不在解析时写回全局画像，避免把聊天句子污染进身份与专业背景。
fn resolve_watchlist_background(conn: &Connection, background: Option<String>) -> String {
    let bg = background.unwrap_or_default().trim().to_string();
    if bg.is_empty() {
        settings::get_user_profile(conn).full_text()
    } else {
        bg
    }
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ParsedAttachment {
    text: String,
    row_count: usize,
}

/// 附件解析：走 Tauri raw IPC，避免大文件 base64 进入 JSON 后卡住 WebView。
/// 前端用 Uint8Array 发送原始字节，文件后缀放在 x-file-ext 请求头。
#[tauri::command]
async fn parse_attachment(request: tauri::ipc::Request<'_>) -> Result<ParsedAttachment, String> {
    let ext = request
        .headers()
        .get("x-file-ext")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !matches!(ext.as_str(), "txt" | "md" | "csv" | "xlsx" | "xls" | "docx") {
        return Err(format!("暂不支持的文件格式：.{ext}"));
    }

    let bytes = match request.body() {
        tauri::ipc::InvokeBody::Raw(bytes) => bytes.clone(),
        _ => return Err("附件解析需要原始二进制数据".to_string()),
    };
    logging::info(&format!(
        "附件解析开始 ext={ext} bytes={}",
        bytes.len()
    ));
    let file_name = format!("attachment.{ext}");
    let doc = tokio::task::spawn_blocking(move || {
        tools::doc_reader::parse_document(&file_name, &bytes)
    })
    .await
    .map_err(|e| format!("附件解析线程失败：{e}"))??;
    logging::info(&format!(
        "附件解析完成 ext={ext} chars={} lines={}",
        doc.text.chars().count(),
        doc.lines.len()
    ));
    Ok(ParsedAttachment {
        text: doc.text,
        row_count: doc.row_count,
    })
}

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

    // 收集配置（不在持锁状态下 await）；background 仅作本次解析的临时上下文
    let (cfg, vision_ok, effective_bg, enabled_rss_feeds) = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        (
            settings::load_llm(&conn),
            settings::llm_supports_vision(&conn),
            resolve_watchlist_background(&conn, background),
            providers::rss::list_enabled(&conn).unwrap_or_default(),
        )
    };
    if cfg.api_key.trim().is_empty() {
        return Err("未配置模型 API Key，请先在设置中填写".to_string());
    }

    // 注意：绝不在解析时 save_profile_text，全局画像只能由记忆页主动保存或画像确认卡确认后写入

    // 图片：后端二次校验 vision 开关（与前端形成双保险）
    if is_image {
        if !vision_ok {
            return Err("当前配置的模型未开启视觉输入，暂不支持直接读取图片；请在设置中的模型服务里切换支持视觉的模型并勾选支持视觉输入，或改传 Excel、CSV、PDF、Word 或文本文件。".to_string());
        }
        let data_url = image_data_url.ok_or_else(|| "缺少图片数据".to_string())?;
        let system = EXTRACT_VISION_SYSTEM;
        let user_text = format!(
            "用户背景：{}\n请从图片中提取时刻表/事件追踪清单，严格按 JSON 返回。",
            effective_bg
        );
        let content = llm::vision_completion(&cfg, system, &user_text, &data_url).await?;
        let items = watchlist::extract::parse_extract_json(&content);
        if items.is_empty() {
            return Err("模型未能从图片中识别出有效事件条目".to_string());
        }
        let recommended_rss_ids = watchlist::extract::select_rss_feeds_for_watchlist(
            &cfg,
            &name,
            &effective_bg,
            &items,
            &enabled_rss_feeds,
        )
        .await;
        return Ok(watchlist::ParseResult {
            total_lines: items.len(),
            items,
            recommended_rss_ids,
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
    let recommended_rss_ids = watchlist::extract::select_rss_feeds_for_watchlist(
        &cfg,
        &name,
        &effective_bg,
        &items,
        &enabled_rss_feeds,
    )
    .await;
    Ok(watchlist::ParseResult {
        items,
        recommended_rss_ids,
        batches_ok,
        batches_failed,
        used_vision: false,
        total_lines,
    })
}

const EXTRACT_VISION_SYSTEM: &str = r#"你是通用时刻表与重要事件清单结构化助手。从图片中提取事件/日程/节点表格或名单（场景不限，如学术会议、产品发布、财报披露、行业大会、考试或竞赛报名、政策申报、影视游戏发售等）。
只输出 JSON：
{"items":[{"name":"事件名称","category":"事件类型","level":"级别或标签（可选）","organizer":"主办方或发布方","estimatedWindow":"每年3-4月或2026年Q3","estimatedMonth":3,"notes":"备注","priority":"focus","recurring":true,"triageReason":"一句中文关注理由"}]}
priority 采用二元模型："focus"=重点关注，"normal"=普通追踪（所有条目均会持续追踪）；recurring=true 表示按年循环，false 表示一次性节点。只输出 JSON，不要解释。"#;

#[tauri::command]
fn list_watchlists(
    state: State<'_, AppState>,
) -> Result<Vec<watchlist::store::WatchlistRow>, String> {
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
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    name: String,
    source_file: Option<String>,
    description: Option<String>,
    rss_feed_ids: Option<Vec<i64>>,
    items: Vec<watchlist::ItemDraft>,
    auto_probe: Option<bool>,
) -> Result<i64, String> {
    if name.trim().is_empty() {
        return Err("清单名称不能为空".to_string());
    }
    let rss_ids = rss_feed_ids.unwrap_or_default();
    let has_items = !items.is_empty();
    let watchlist_id = {
        let mut conn = state.db.lock().map_err(|e| e.to_string())?;
        watchlist::store::create_with_items(
            &mut conn,
            name.trim(),
            source_file.as_deref(),
            description.as_deref(),
            &rss_ids,
            &items,
        )
        .map_err(|e| e.to_string())?
    };

    // 创建后默认自动挂载后台执行首轮分批摸底：每批 5 条，最多先跑 2 批（10 条），剩余由用户决定是否继续
    if auto_probe.unwrap_or(true) && has_items {
        let db = state.db.clone();
        let lock = state.watchlist_lock.clone();
        let cancel = state.watchlist_cancel.clone();
        spawn_initial_watchlist_probe(app, db, lock, cancel, watchlist_id);
    }

    Ok(watchlist_id)
}

#[tauri::command]
fn update_watchlist_rss_feeds(
    state: State<'_, AppState>,
    watchlist_id: i64,
    rss_feed_ids: Vec<i64>,
) -> Result<Vec<i64>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    watchlist::store::update_rss_feed_ids(&conn, watchlist_id, &rss_feed_ids)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn stop_watchlist_probe(state: State<'_, AppState>) -> Result<bool, String> {
    state
        .watchlist_cancel
        .store(true, std::sync::atomic::Ordering::SeqCst);
    Ok(true)
}

#[tauri::command]
fn delete_watchlist(state: State<'_, AppState>, watchlist_id: i64) -> Result<(), String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    watchlist::store::delete_watchlist(&conn, watchlist_id).map_err(|e| e.to_string())
}

#[tauri::command]
fn toggle_watchlist_status(
    state: State<'_, AppState>,
    watchlist_id: i64,
) -> Result<String, String> {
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
    recurring: Option<bool>,
    notes: Option<String>,
    estimated_window: Option<String>,
    verified_url: Option<String>,
    triage_reason: Option<String>,
) -> Result<(), String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let before = watchlist::store::get_item(&conn, item_id).map_err(|e| e.to_string())?;
    watchlist::store::update_item(
        &conn,
        item_id,
        name.as_deref(),
        priority.as_deref(),
        recurring,
        notes.as_deref(),
        estimated_window.as_deref(),
        verified_url.as_deref(),
        triage_reason.as_deref(),
    )
    .map_err(|e| e.to_string())?;
    // 关注度变化时同步排期：所有条目都按新节拍重算
    if let Some(p) = priority.as_deref() {
        if let Some(item) = before {
            let norm = watchlist::state_machine::normalize_priority(p);
            watchlist::apply_priority_schedule(&conn, &item, norm).map_err(|e| e.to_string())?;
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
    let trimmed = priority.trim();
    if !matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "focus" | "normal" | "p0" | "p1" | "p2"
    ) {
        return Err("无效的关注度".to_string());
    }
    let norm = watchlist::state_machine::normalize_priority(trimmed);
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let before: Vec<watchlist::store::WatchlistItemRow> = item_ids
        .iter()
        .filter_map(|id| watchlist::store::get_item(&conn, *id).ok().flatten())
        .collect();
    let count = watchlist::store::batch_update_priority(&conn, &item_ids, norm)
        .map_err(|e| e.to_string())?;
    for item in before {
        watchlist::apply_priority_schedule(&conn, &item, norm).map_err(|e| e.to_string())?;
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
        let profile_text = settings::get_user_profile(&conn).full_text();
        (settings::load_llm(&conn), profile_text)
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
    let (cfg, configs, item, has_bound_rss) = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        let item = watchlist::store::get_item(&conn, item_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "条目不存在".to_string())?;
        let has_bound_rss =
            !watchlist::bound_rss_feeds_for_watchlist(&conn, item.watchlist_id).is_empty();
        (
            settings::load_llm(&conn),
            providers::load_configs(&conn),
            item,
            has_bound_rss,
        )
    };
    if cfg.api_key.trim().is_empty() {
        return Err("尚未配置大模型 API Key，请先到设置页完成配置".to_string());
    }
    let search_available =
        !watchlist::probe::available_search_sources(&configs, has_bound_rss).is_empty();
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
            emit_watchlist_progress(
                &app,
                item.watchlist_id,
                item.id,
                1,
                1,
                &item.name,
                "核验完成",
                true,
                None,
                None,
                None,
                false,
            );
            Ok(outcome)
        }
        Err(e) => {
            watchlist::backoff_failed(&db, item.id);
            Err(e)
        }
    }
}

/// 手动分批摸底（每批最多 5 条，批内共享绑定 RSS 源缓存，支持中途停止）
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
    let cancel = state.watchlist_cancel.clone();
    let _guard = lock
        .try_lock()
        .map_err(|_| "已有核验任务正在执行，请稍后再试".to_string())?;
    cancel.store(false, std::sync::atomic::Ordering::SeqCst);

    let (cfg, configs, items, bound_rss_map) = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        let cfg = settings::load_llm(&conn);
        let configs = providers::load_configs(&conn);
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let limit = max_items.unwrap_or(5).clamp(1, 5);
        let items = watchlist::store::select_due_items(&conn, &now, limit, watchlist_id)
            .map_err(|e| e.to_string())?;
        let mut bound_rss_map: HashMap<i64, Vec<providers::rss::RssFeed>> = HashMap::new();
        for item in &items {
            bound_rss_map
                .entry(item.watchlist_id)
                .or_insert_with(|| watchlist::bound_rss_feeds_for_watchlist(&conn, item.watchlist_id));
        }
        (cfg, configs, items, bound_rss_map)
    };

    if cfg.api_key.trim().is_empty() {
        return Err("尚未配置大模型 API Key，请先到设置页完成配置".to_string());
    }
    let has_any_bound_rss = bound_rss_map.values().any(|feeds| !feeds.is_empty());
    if watchlist::probe::available_search_sources(&configs, has_any_bound_rss).is_empty() {
        return Err(watchlist::probe::no_source_message());
    }
    if items.is_empty() {
        return Ok(watchlist::BatchOutcome {
            total: 0,
            succeeded: 0,
            failed: 0,
            remaining_due: 0,
        });
    }

    // 批内按清单一次性预拉绑定 RSS 源，5 条共享匹配
    let mut rss_pools: HashMap<i64, Vec<items::NewItem>> = HashMap::new();
    if configs.get("rss").map(|c| c.enabled).unwrap_or(false) {
        for (wl_id, feeds) in &bound_rss_map {
            if !feeds.is_empty() {
                rss_pools.insert(*wl_id, watchlist::prefetch_rss_pool(feeds).await);
            }
        }
    }

    let total = items.len();
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let mut stopped = false;
    let mut last_wl_id = items[0].watchlist_id;
    let mut last_item_id = items[0].id;
    let mut last_name = items[0].name.clone();

    for (index, item) in items.into_iter().enumerate() {
        if cancel.load(std::sync::atomic::Ordering::SeqCst) {
            stopped = true;
            break;
        }
        last_wl_id = item.watchlist_id;
        last_item_id = item.id;
        last_name = item.name.clone();
        let rss_pool = rss_pools.get(&item.watchlist_id).map(|v| v.as_slice());

        emit_watchlist_progress(
            &app,
            item.watchlist_id,
            item.id,
            index,
            total,
            &item.name,
            "正在核验",
            false,
            None,
            None,
            None,
            false,
        );
        match watchlist::probe_and_persist_with_rss_pool(
            &db,
            &cfg,
            &configs,
            item.clone(),
            rss_pool,
        )
        .await
        {
            Ok(_) => {
                succeeded += 1;
                emit_watchlist_progress(
                    &app,
                    item.watchlist_id,
                    item.id,
                    index + 1,
                    total,
                    &item.name,
                    "核验完成",
                    false,
                    None,
                    None,
                    None,
                    false,
                );
            }
            Err(e) => {
                failed += 1;
                crate::logging::warn(&format!("手动核验 #{} 失败: {e}", item.id));
                watchlist::backoff_failed(&db, item.id);
                emit_watchlist_progress(
                    &app,
                    item.watchlist_id,
                    item.id,
                    index + 1,
                    total,
                    &item.name,
                    "核验失败，6 小时后重试",
                    false,
                    None,
                    None,
                    None,
                    false,
                );
            }
        }
    }

    let remaining_due = {
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        db.lock()
            .ok()
            .and_then(|conn| watchlist::store::count_due_items(&conn, &now, watchlist_id).ok())
            .unwrap_or(0)
    };
    let final_detail = if stopped {
        format!("已停止摸底（已完成 {} 项，剩余 {} 项）", succeeded + failed, remaining_due)
    } else if remaining_due > 0 {
        format!("本批已完成（成功 {succeeded}，失败 {failed}），还有 {remaining_due} 项待摸底")
    } else {
        format!("摸底完成（成功 {succeeded}，失败 {failed}）")
    };
    emit_watchlist_progress(
        &app,
        last_wl_id,
        last_item_id,
        succeeded + failed,
        total,
        &last_name,
        &final_detail,
        true,
        None,
        None,
        Some(remaining_due),
        remaining_due > 0 && !stopped,
    );

    Ok(watchlist::BatchOutcome {
        total,
        succeeded,
        failed,
        remaining_due,
    })
}

/// 新建清单后自动挂载后台摸底：每批 5 条，最多先自动跑 2 批（10 条），剩余由用户手动决定是否继续
fn spawn_initial_watchlist_probe(
    app: tauri::AppHandle,
    db: Arc<Mutex<Connection>>,
    lock: Arc<tokio::sync::Mutex<()>>,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    watchlist_id: i64,
) {
    tauri::async_runtime::spawn(async move {
        // 留出短暂缓冲，等待前端切换到新清单页面并挂载 watchlist://progress 监听
        tokio::time::sleep(std::time::Duration::from_millis(450)).await;

        let _guard = lock.lock().await;
        cancel.store(false, std::sync::atomic::Ordering::SeqCst);

        const BATCH_SIZE: usize = 5;
        const MAX_AUTO_BATCHES: usize = 2;

        let mut total_succeeded = 0usize;
        let mut total_failed = 0usize;
        let mut last_item_id = 0i64;
        let mut last_item_name = String::new();

        for batch in 1..=MAX_AUTO_BATCHES {
            if cancel.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            let snapshot = {
                let Ok(conn) = db.lock() else { break };
                if !watchlist::store::is_watchlist_active(&conn, watchlist_id).unwrap_or(false) {
                    break;
                }
                let cfg = settings::load_llm(&conn);
                let configs = providers::load_configs(&conn);
                let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
                let due_before =
                    watchlist::store::count_due_items(&conn, &now, Some(watchlist_id)).unwrap_or(0);
                let items = watchlist::store::select_due_items(
                    &conn,
                    &now,
                    BATCH_SIZE,
                    Some(watchlist_id),
                )
                .unwrap_or_default();
                let bound_feeds = watchlist::bound_rss_feeds_for_watchlist(&conn, watchlist_id);
                (cfg, configs, due_before, items, bound_feeds)
            };
            let (cfg, configs, due_before, items, bound_feeds) = snapshot;

            if items.is_empty() {
                break;
            }
            if cfg.api_key.trim().is_empty()
                || watchlist::probe::available_search_sources(&configs, !bound_feeds.is_empty())
                    .is_empty()
            {
                logging::info(&format!(
                    "清单 #{watchlist_id} 自动摸底跳过：尚未配置模型或可用搜索源"
                ));
                return;
            }

            let planned_batches = if batch == 1 && due_before > BATCH_SIZE {
                MAX_AUTO_BATCHES
            } else {
                batch
            };
            let batch_len = items.len();

            // 批内预拉一次该清单绑定的 RSS 源
            let rss_pool = if configs.get("rss").map(|c| c.enabled).unwrap_or(false)
                && !bound_feeds.is_empty()
            {
                Some(watchlist::prefetch_rss_pool(&bound_feeds).await)
            } else {
                None
            };

            let mut cancelled_mid_batch = false;
            for (index, item) in items.into_iter().enumerate() {
                if cancel.load(std::sync::atomic::Ordering::SeqCst) {
                    cancelled_mid_batch = true;
                    break;
                }
                last_item_id = item.id;
                last_item_name = item.name.clone();
                emit_watchlist_progress(
                    &app,
                    watchlist_id,
                    item.id,
                    index,
                    batch_len,
                    &item.name,
                    &format!("后台自动摸底 · 第 {batch}/{planned_batches} 批"),
                    false,
                    Some(batch),
                    Some(planned_batches),
                    None,
                    false,
                );
                match watchlist::probe_and_persist_with_rss_pool(
                    &db,
                    &cfg,
                    &configs,
                    item.clone(),
                    rss_pool.as_deref(),
                )
                .await
                {
                    Ok(_) => {
                        total_succeeded += 1;
                        emit_watchlist_progress(
                            &app,
                            watchlist_id,
                            item.id,
                            index + 1,
                            batch_len,
                            &item.name,
                            &format!("第 {batch}/{planned_batches} 批 · 核验完成"),
                            false,
                            Some(batch),
                            Some(planned_batches),
                            None,
                            false,
                        );
                    }
                    Err(e) => {
                        total_failed += 1;
                        logging::warn(&format!("自动摸底 #{} 失败: {e}", item.id));
                        watchlist::backoff_failed(&db, item.id);
                        emit_watchlist_progress(
                            &app,
                            watchlist_id,
                            item.id,
                            index + 1,
                            batch_len,
                            &item.name,
                            &format!("第 {batch}/{planned_batches} 批 · 未命中，稍后重试"),
                            false,
                            Some(batch),
                            Some(planned_batches),
                            None,
                            false,
                        );
                    }
                }
            }

            let remaining_due = {
                let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
                db.lock()
                    .ok()
                    .and_then(|conn| {
                        watchlist::store::count_due_items(&conn, &now, Some(watchlist_id)).ok()
                    })
                    .unwrap_or(0)
            };

            if cancelled_mid_batch || cancel.load(std::sync::atomic::Ordering::SeqCst) {
                emit_watchlist_progress(
                    &app,
                    watchlist_id,
                    last_item_id,
                    total_succeeded + total_failed,
                    total_succeeded + total_failed,
                    &last_item_name,
                    &format!(
                        "已停止自动摸底（已完成 {} 项，剩余 {} 项）",
                        total_succeeded + total_failed,
                        remaining_due
                    ),
                    true,
                    Some(batch),
                    Some(planned_batches),
                    Some(remaining_due),
                    remaining_due > 0,
                );
                return;
            }

            if remaining_due == 0 {
                emit_watchlist_progress(
                    &app,
                    watchlist_id,
                    last_item_id,
                    batch_len,
                    batch_len,
                    &last_item_name,
                    &format!(
                        "首批自动摸底完成（成功 {total_succeeded}，失败 {total_failed}）"
                    ),
                    true,
                    Some(batch),
                    Some(planned_batches),
                    Some(0),
                    false,
                );
                return;
            }

            if batch >= MAX_AUTO_BATCHES {
                emit_watchlist_progress(
                    &app,
                    watchlist_id,
                    last_item_id,
                    batch_len,
                    batch_len,
                    &last_item_name,
                    &format!(
                        "已完成前 {MAX_AUTO_BATCHES} 批自动摸底（共 {} 项），还有 {remaining_due} 项待摸底",
                        total_succeeded + total_failed
                    ),
                    true,
                    Some(batch),
                    Some(planned_batches),
                    Some(remaining_due),
                    true,
                );
                return;
            }

            // 第 1 批与第 2 批之间稍作缓冲，支持中途即时响应停止
            for _ in 0..8 {
                if cancel.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
        }
    });
}

/// 手动滚动至下一周期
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
    let (new_state, next) =
        watchlist::state_machine::rollover_state(today, &item.priority, month_hint);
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

#[allow(clippy::too_many_arguments)]
fn emit_watchlist_progress(
    app: &tauri::AppHandle,
    watchlist_id: i64,
    item_id: i64,
    current: usize,
    total: usize,
    item_name: &str,
    detail: &str,
    done: bool,
    batch: Option<usize>,
    batch_total: Option<usize>,
    remaining_due: Option<usize>,
    auto_paused: bool,
) {
    let payload = serde_json::json!({
        "watchlistId": watchlist_id,
        "itemId": item_id,
        "current": current,
        "total": total,
        "itemName": item_name,
        "detail": detail,
        "done": done,
        "batch": batch,
        "batchTotal": batch_total,
        "remainingDue": remaining_due,
        "autoPaused": auto_paused,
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
            // 只有存在划选原句时，背景才是“该句所属”；否则就是整条情报的背景
            let heading = if quote.is_some() {
                "该句所属完整情报背景"
            } else {
                "完整情报背景"
            };
            sections.push(format!(
                "【{heading}】\n标题：{}\n摘要：{}\n来源：{}\n发布时间：{}\n原文链接：{}\n所属任务：{}",
                parent.title,
                parent.summary,
                parent.source,
                parent.published_at,
                parent.url,
                parent.task_name
            ));
        }
        // 摘要与原文链接已经在背景里时不再重复；只有额外的提问指令才追加
        let content = self.content.trim();
        let is_repeated_quote = quote.map(|quote| quote == content).unwrap_or(false);
        let extra = if content.is_empty() || is_repeated_quote {
            None
        } else if let Some(parent) = &self.parent_item {
            extra_content(content, parent)
        } else {
            Some(content.to_string())
        };
        if let Some(extra) = extra {
            sections.push(extra);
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

/// 判断 content 是否只是摘要/链接的重复；是则返回 None，含额外指令才保留
fn extra_content(content: &str, parent: &ChatParentItem) -> Option<String> {
    let mut rest = content.to_string();
    for needle in [
        parent.summary.trim(),
        parent.url.trim(),
        parent.title.trim(),
        parent.task_name.trim(),
    ]
    .iter()
    .filter(|needle| !needle.is_empty())
    {
        rest = rest.replace(needle, " ");
    }
    for label in [
        "原文：",
        "原文:",
        "摘要：",
        "摘要:",
        "来源：",
        "来源:",
        "链接：",
        "链接:",
        "标题：",
        "标题:",
        "所属任务：",
        "所属任务:",
    ] {
        rest = rest.replace(label, " ");
    }
    let leftover: String = rest.chars().filter(|ch| ch.is_alphanumeric()).collect();
    if leftover.chars().count() < 4 {
        None
    } else {
        Some(content.to_string())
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
    if let Some(text) = file
        .text
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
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
    // 清单工具需要完整附件文本；对话上下文仍按 MAX_ATTACHMENT_CHARS 截断，避免撑爆提示词
    let watchlist_source = attachments.iter().find_map(|file| {
        let text = extract_attachment_text(file);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some((file.file_name.clone(), trimmed.to_string()))
        }
    });
    if !file_contexts.is_empty() {
        context.append(&mut file_contexts);
    }
    if image_data_url.is_some() {
        let conn = db.lock().map_err(|e| e.to_string())?;
        if !settings::llm_supports_vision(&conn) {
            return Err("当前模型未开启视觉识图，请到设置页开启视觉能力后再发图片提问".to_string());
        }
    }

    // 1) 会话、历史与配置（历史要在写入本轮用户消息之前取）
    let (session_id, history, cfg) = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        let sid = match session_id {
            Some(id)
                if chat::get_session(&conn, id)
                    .map_err(|e| e.to_string())?
                    .is_some() =>
            {
                id
            }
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
        (sid, history, settings::load_llm(&conn))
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

    // 3) 2.2B：不再用关键词硬猜任务意图，所有对话统一交给 Copilot，
    //    由模型决定是只读查询、生成确认卡还是控制任务。

    emit_chat_step(
        &app,
        &request_id,
        session_id,
        &mut steps,
        "context",
        "正在整合会话与阅读视角上下文",
        "done",
    );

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

    // 4) 普通问答 / 深挖：交给 Copilot 自主调用只读工具，逐字流式输出 Markdown
    let rendered_context: Vec<llm::ChatContext> =
        context.iter().map(StreamContext::to_chat_context).collect();
    let history_pairs: Vec<(String, String)> = history
        .iter()
        .map(|turn| (turn.role.clone(), turn.content.clone()))
        .collect();
    logging::info(&format!(
        "chat 系统提示词 request={request_id} 上下文条数={} 阅读视角={}",
        rendered_context.len(),
        active_view_context.as_deref().unwrap_or("无"),
    ));

    let outcome = match agent::copilot::run(
        &app,
        db.clone(),
        &cfg,
        session_id,
        &request_id,
        &history_pairs,
        &text,
        watchlist_source.as_ref().map(|(_, text)| text.as_str()),
        watchlist_source.as_ref().map(|(name, _)| name.as_str()),
        &rendered_context,
        active_view_context.as_deref(),
        image_data_url.as_deref(),
        &mut rx,
    )
    .await
    {
        Ok(outcome) => outcome,
        Err(e) => {
            logging::warn(&format!("chat copilot 失败 request={request_id}: {e}"));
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
    };

    steps.extend(outcome.steps);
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

    let proposals_json = if outcome.proposals.is_empty() {
        None
    } else {
        serde_json::to_string(&outcome.proposals).ok()
    };
    let message_id = if outcome.text.trim().is_empty() && proposals_json.is_none() {
        None
    } else {
        let steps_json = serde_json::to_string(&steps).ok();
        let conn = db.lock().map_err(|e| e.to_string())?;
        let message_id = chat::append_message(
            &conn,
            session_id,
            "assistant",
            &outcome.text,
            None,
            steps_json.as_deref(),
            None,
        )
        .map_err(|e| e.to_string())?;
        if let Some(json) = proposals_json.as_deref() {
            chat::update_message_proposals(&conn, message_id, Some(json))
                .map_err(|e| e.to_string())?;
        }
        Some(message_id)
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
            "proposals": outcome.proposals,
        }),
    );
    Ok(StreamTurnReceipt {
        session_id,
        message_id,
    })
}

pub(crate) fn emit_chat_step(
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

/// 日志用：截断长文本，避免日志被整段提示词撑爆
fn preview(text: &str, max: usize) -> String {
    let total = text.chars().count();
    let mut out: String = text.chars().take(max).collect();
    if total > max {
        out.push('…');
    }
    out
}

/// 确认卡片落库的输入项
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct TriageApplyInput {
    item_id: i64,
    priority: String,
    reason: Option<String>,
}

/// RSS 订阅确认卡落库的单条输入
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct RssFeedApplyInput {
    name: String,
    url: String,
    #[serde(default)]
    tags: Vec<String>,
}

/// RSS 订阅确认卡落库结果
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ApplyRssProposalResult {
    added: usize,
    skipped: usize,
    attached_task_name: Option<String>,
}

/// 写入一条对话产生的偏好规则（可直接单测的核心实现）
fn apply_preference_row(
    conn: &Connection,
    rule_text: &str,
    direction: &str,
    scope: &str,
    task_id: Option<i64>,
    reason: Option<&str>,
) -> Result<i64, String> {
    let rule_text = rule_text.trim();
    if rule_text.is_empty() {
        return Err("偏好规则不能为空".to_string());
    }
    if !matches!(direction, "prefer" | "avoid") {
        return Err("direction 只能是 prefer 或 avoid".to_string());
    }
    if !matches!(scope, "global" | "task") {
        return Err("scope 只能是 global 或 task".to_string());
    }
    if scope == "task" {
        let Some(id) = task_id else {
            return Err("scope=task 时必须提供 taskId".to_string());
        };
        let exists = conn
            .query_row("SELECT id FROM tasks WHERE id = ?1", params![id], |row| {
                row.get::<_, i64>(0)
            })
            .optional()
            .map_err(|e| e.to_string())?;
        if exists.is_none() {
            return Err(format!("任务 #{id} 不存在，偏好规则未落库"));
        }
    }
    let delta = if direction == "prefer" { 0.2 } else { -0.2 };
    // 全局规则写 NULL，任务专属规则写真实 task_id，杜绝跨任务串味
    let scoped_task_id = if scope == "task" { task_id } else { None };
    let evidence = serde_json::json!({
        "source": "chat",
        "scope": scope,
        "taskId": scoped_task_id,
        "reason": reason.unwrap_or_default(),
        "count": 1,
    });
    // 对话中显式确认的规则默认 pinned=1（常驻不衰减），并同时写入 rule_text 与 target
    conn.execute(
        "INSERT INTO preferences (type, target, rule_text, delta, status, pinned, paused, task_id, evidence)
         VALUES ('rule', ?1, ?1, ?2, 'active', 1, 0, ?3, ?4)",
        params![rule_text, delta, scoped_task_id, evidence.to_string()],
    )
    .map_err(|e| e.to_string())?;
    Ok(conn.last_insert_rowid())
}

/// 逐条应用清单关注度，并同步重算排期（所有条目都持续追踪）
fn apply_watchlist_triage_rows(
    conn: &Connection,
    updates: &[TriageApplyInput],
) -> Result<usize, String> {
    let mut applied = 0usize;
    for update in updates {
        let trimmed = update.priority.trim();
        if !matches!(
            trimmed.to_ascii_lowercase().as_str(),
            "focus" | "normal" | "p0" | "p1" | "p2"
        ) {
            continue;
        }
        let priority = watchlist::state_machine::normalize_priority(trimmed);
        let Some(item) =
            watchlist::store::get_item(conn, update.item_id).map_err(|e| e.to_string())?
        else {
            continue;
        };
        // 空字符串绝不能写进 triage_reason，否则 COALESCE('', 原值) 会把原理由抹掉
        let reason = update
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|reason| !reason.is_empty());
        conn.execute(
            "UPDATE watchlist_items
                SET priority = ?2,
                    triage_reason = COALESCE(?3, triage_reason),
                    updated_at = datetime('now')
              WHERE id = ?1",
            params![update.item_id, priority, reason],
        )
        .map_err(|e| e.to_string())?;
        // 用更新前的旧关注度判断是否需要重新排期
        watchlist::apply_priority_schedule(conn, &item, priority).map_err(|e| e.to_string())?;
        applied += 1;
    }
    Ok(applied)
}

/// 批量写入确认后的 RSS 订阅源，并在指定任务未启用 rss 时自动追加（纯 DB 函数，便于单测）
fn apply_rss_feeds_rows(
    conn: &Connection,
    feeds: &[RssFeedApplyInput],
    task_id: Option<i64>,
) -> Result<ApplyRssProposalResult, String> {
    let existing = providers::rss::list(conn).map_err(|e| format!("读取现有订阅源失败: {e}"))?;
    let mut seen: std::collections::HashSet<String> = existing
        .iter()
        .map(|feed| tools::rss_discover::normalize_feed_url(&feed.url))
        .collect();

    let mut added = 0usize;
    let mut skipped = 0usize;

    for feed in feeds {
        let url = feed.url.trim();
        if url.is_empty() {
            skipped += 1;
            continue;
        }
        let norm = tools::rss_discover::normalize_feed_url(url);
        if !seen.insert(norm) {
            skipped += 1;
            continue;
        }
        let fallback_name = reqwest::Url::parse(url)
            .ok()
            .and_then(|parsed| parsed.host_str().map(str::to_string))
            .unwrap_or_else(|| url.to_string());
        let name = if feed.name.trim().is_empty() {
            fallback_name.as_str()
        } else {
            feed.name.trim()
        };

        match providers::rss::save(conn, None, name, url, &feed.tags, true) {
            Ok(_) => added += 1,
            Err(err) if err.contains("已经存在") => skipped += 1,
            Err(err) => return Err(err),
        }
    }

    let mut attached_task_name = None;
    if let Some(tid) = task_id {
        let found: Option<(String, String)> = conn
            .query_row(
                "SELECT name, sources FROM tasks WHERE id = ?1",
                params![tid],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;

        if let Some((task_name, sources_json)) = found {
            let mut sources: Vec<String> = serde_json::from_str(&sources_json).unwrap_or_default();
            if !sources.iter().any(|item| item == "rss") {
                sources.push("rss".to_string());
                let updated_json =
                    serde_json::to_string(&sources).unwrap_or_else(|_| "[\"rss\"]".to_string());
                conn.execute(
                    "UPDATE tasks SET sources = ?2, updated_at = datetime('now') WHERE id = ?1",
                    params![tid, updated_json],
                )
                .map_err(|e| format!("关联任务 RSS 信源失败: {e}"))?;
                attached_task_name = Some(task_name);
            }
        }
    }

    Ok(ApplyRssProposalResult {
        added,
        skipped,
        attached_task_name,
    })
}

#[tauri::command]
fn apply_preference_proposal(
    state: State<'_, AppState>,
    rule_text: String,
    direction: String,
    scope: String,
    task_id: Option<i64>,
    reason: Option<String>,
) -> Result<i64, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    apply_preference_row(
        &conn,
        &rule_text,
        &direction,
        &scope,
        task_id,
        reason.as_deref(),
    )
}

#[tauri::command]
fn apply_profile_proposal(
    state: State<'_, AppState>,
    updated_profile: String,
) -> Result<(), String> {
    if updated_profile.trim().is_empty() {
        return Err("画像内容不能为空".to_string());
    }
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    // 同步更新 profile.structured 与 profile.hint，保持全系统只有一份画像真相
    settings::save_profile_text(&conn, &updated_profile).map_err(|e| e.to_string())
}

#[tauri::command]
fn get_user_profile(state: State<'_, AppState>) -> Result<settings::UserProfile, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    Ok(settings::get_user_profile(&conn))
}

#[tauri::command]
fn save_user_profile(
    state: State<'_, AppState>,
    profile: settings::UserProfile,
) -> Result<(), String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    settings::save_user_profile(&conn, &profile).map_err(|e| e.to_string())
}

#[tauri::command]
fn update_preference(
    state: State<'_, AppState>,
    id: i64,
    rule_text: Option<String>,
    pinned: Option<bool>,
    paused: Option<bool>,
) -> Result<bool, String> {
    if let Some(text) = rule_text.as_deref() {
        if text.trim().is_empty() {
            return Err("规则文案不能为空".to_string());
        }
    }
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    preferences::update(&conn, id, rule_text.as_deref(), pinned, paused)
        .map_err(|e| format!("更新偏好失败: {e}"))
}

#[tauri::command]
fn apply_watchlist_triage_proposal(
    state: State<'_, AppState>,
    updates: Vec<TriageApplyInput>,
) -> Result<usize, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    apply_watchlist_triage_rows(&conn, &updates)
}

#[tauri::command]
fn apply_rss_feeds_proposal(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    feeds: Vec<RssFeedApplyInput>,
    task_id: Option<i64>,
) -> Result<ApplyRssProposalResult, String> {
    let result = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        apply_rss_feeds_rows(&conn, &feeds, task_id)?
    };
    if result.added > 0 || result.attached_task_name.is_some() {
        let _ = app.emit("tasks://changed", ());
    }
    Ok(result)
}

/// 卡片确认或放弃后写回最新状态，防止切换会话/重启后复活
#[tauri::command]
fn update_chat_message_proposals(
    state: State<'_, AppState>,
    message_id: i64,
    proposals_json: String,
) -> Result<bool, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    chat::update_message_proposals(&conn, message_id, Some(&proposals_json))
        .map_err(|e| e.to_string())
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
    scheduler::notify_single(
        &app,
        &summary.brief.task_name,
        summary.included,
        summary.brief.id,
    );
    Ok(summary)
}

#[tauri::command]
fn stop_task_run(id: i64) -> bool {
    let hit = runner::cancel_task(id);
    if hit {
        logging::info(&format!("已向运行中的任务 #{id} 发送中止信号"));
    }
    hit
}

#[tauri::command]
fn get_active_run_traces() -> HashMap<i64, Vec<agent::RunProgress>> {
    runner::active_run_traces()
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
fn get_today_merged_brief(state: State<'_, AppState>) -> Result<Option<runner::BriefView>, String> {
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

/// 同一任务的后台品味提炼互斥标记，防止连点触发并发提炼
static DISTILLING_TASKS: Mutex<Vec<i64>> = Mutex::new(Vec::new());

/// 提交反馈：同步阶段只做毫秒级写库，绝不阻塞在 LLM 调用上。
/// 真正的品味提炼交给后台异步任务，完成后通过事件推送提案。
#[tauri::command]
async fn submit_feedback(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    item_id: i64,
    brief_id: Option<i64>,
    kind: String,
    comment: Option<String>,
) -> Result<String, String> {
    if !matches!(kind.as_str(), "up" | "down" | "comment" | "cancel") {
        return Err("未知的反馈类型".to_string());
    }
    let comment_text = comment.unwrap_or_default().trim().to_string();
    if kind == "comment" && comment_text.is_empty() {
        return Err("短评内容不能为空".to_string());
    }

    let (task_id, task_name, cfg, should_distill) = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;

        // brief_id 为 0/空（今日总览虚拟简报）时回溯真实 brief 与 task，绝不把 0 写进外键列
        let (real_brief_id, task_id) = resolve_feedback_target(&conn, item_id, brief_id)?;

        if kind == "cancel" {
            // 删除该条目在该简报下所有 up/down 残留，旧库重复行也不会复活
            preferences::cancel_votes(&conn, item_id, real_brief_id)
                .map_err(|e| format!("取消反馈失败: {e}"))?;
        } else if kind == "up" || kind == "down" {
            // 同条目同简报同向去重；反向则原地更新状态，避免重复累计
            let existing: Option<(i64, String)> = conn
                .query_row(
                    "SELECT id, kind FROM feedbacks
                      WHERE item_id = ?1 AND brief_id IS ?2 AND kind IN ('up','down')
                      ORDER BY id DESC LIMIT 1",
                    params![item_id, real_brief_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(|e| e.to_string())?;
            match existing {
                Some((_id, old)) if old == kind => {}
                Some((id, _)) => {
                    conn.execute(
                        "UPDATE feedbacks SET kind = ?2, task_id = ?3, aggregated = 0 WHERE id = ?1",
                        params![id, kind, task_id],
                    )
                    .map_err(|e| format!("更新反馈失败: {e}"))?;
                }
                None => {
                    conn.execute(
                        "INSERT INTO feedbacks (item_id, brief_id, task_id, kind, comment, aggregated)
                         VALUES (?1, ?2, ?3, ?4, NULL, 0)",
                        params![item_id, real_brief_id, task_id, kind],
                    )
                    .map_err(|e| format!("记录反馈失败: {e}"))?;
                }
            }
        } else {
            conn.execute(
                "INSERT INTO feedbacks (item_id, brief_id, task_id, kind, comment, aggregated)
                 VALUES (?1, ?2, ?3, 'comment', ?4, 0)",
                params![item_id, real_brief_id, task_id, comment_text],
            )
            .map_err(|e| format!("保存短评失败: {e}"))?;
        }

        let cfg = settings::load_llm(&conn);
        let task_name = task_id
            .and_then(|id| {
                conn.query_row("SELECT name FROM tasks WHERE id = ?1", params![id], |row| {
                    row.get::<_, String>(0)
                })
                .optional()
                .ok()
                .flatten()
            })
            .unwrap_or_default();

        // 取消反馈绝不触发后台提炼
        let should_distill = if kind == "cancel" {
            false
        } else {
            match task_id {
                Some(id) if !cfg.api_key.trim().is_empty() => {
                    let pending =
                        preferences::unaggregated_for_task(&conn, id).map_err(|e| e.to_string())?;
                    let has_vote = pending
                        .iter()
                        .any(|entry| entry.action == "up" || entry.action == "down");
                    let strong_comment = kind == "comment" && comment_text.chars().count() > 4;
                    (pending.len() >= 2 && has_vote) || strong_comment
                }
                _ => false,
            }
        };

        (task_id, task_name, cfg, should_distill)
    };

    if should_distill {
        if let Some(task_id) = task_id {
            spawn_task_distill(app, state.db.clone(), cfg, task_id, task_name);
        }
    }

    Ok(match kind.as_str() {
        "up" => "已记录有用".to_string(),
        "down" => "已记录不感兴趣".to_string(),
        "cancel" => "已取消反馈".to_string(),
        _ => "短评已保存".to_string(),
    })
}

/// 解析反馈真正归属的简报与任务。
/// brief_id 为空或 <= 0（今日总览虚拟简报）时，回溯该情报所属的最新真实简报，绝不让 0 进入外键列。
fn resolve_feedback_target(
    conn: &Connection,
    item_id: i64,
    brief_id: Option<i64>,
) -> Result<(Option<i64>, Option<i64>), String> {
    let latest = |conn: &Connection| -> Result<Option<(i64, Option<i64>)>, String> {
        conn.query_row(
            "SELECT b.id, b.task_id FROM brief_items bi
               JOIN briefs b ON b.id = bi.brief_id
              WHERE bi.item_id = ?1
              ORDER BY b.id DESC LIMIT 1",
            params![item_id],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?)),
        )
        .optional()
        .map_err(|e| e.to_string())
    };

    if let Some(id) = brief_id.filter(|id| *id > 0) {
        let task: Option<Option<i64>> = conn
            .query_row(
                "SELECT task_id FROM briefs WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        match task {
            Some(Some(task_id)) => return Ok((Some(id), Some(task_id))),
            Some(None) => return Ok((Some(id), latest(conn)?.and_then(|(_, task)| task))),
            None => {}
        }
    }

    Ok(match latest(conn)? {
        Some((id, task_id)) => (Some(id), task_id),
        None => (None, None),
    })
}

/// 简报里每个条目的当前反馈状态，供前端加载/切换简报时恢复高亮
#[tauri::command]
fn list_brief_feedbacks(
    state: State<'_, AppState>,
    brief_id: i64,
) -> Result<Vec<preferences::BriefFeedbackState>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    preferences::list_brief_feedbacks(&conn, brief_id).map_err(|e| format!("读取反馈状态失败: {e}"))
}

/// 后台提炼的互斥守卫：无论正常结束、提前返回还是 panic，Drop 都会释放任务锁
struct DistillGuard {
    task_id: i64,
}

impl Drop for DistillGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = DISTILLING_TASKS.lock() {
            guard.retain(|id| *id != self.task_id);
        }
    }
}

fn try_acquire_distill(task_id: i64) -> Option<DistillGuard> {
    let mut guard = DISTILLING_TASKS.lock().ok()?;
    if guard.contains(&task_id) {
        return None;
    }
    guard.push(task_id);
    Some(DistillGuard { task_id })
}

/// 启动后台提炼：按 task_id 互斥，连点只跑一次；任何失败都只记日志不影响主流程
fn spawn_task_distill(
    app: tauri::AppHandle,
    db: Arc<Mutex<Connection>>,
    cfg: settings::LlmConfig,
    task_id: i64,
    task_name: String,
) {
    let Some(guard) = try_acquire_distill(task_id) else {
        return;
    };

    tauri::async_runtime::spawn(async move {
        // 守卫随闭包作用域存活，任务结束自动释放互斥标记
        let _guard = guard;
        if let Err(e) = distill_task(&app, db, &cfg, task_id, &task_name).await {
            logging::warn(&format!("任务级品味提炼失败 task={task_id}: {e}"));
        }
    });
}

async fn distill_task(
    app: &tauri::AppHandle,
    db: Arc<Mutex<Connection>>,
    cfg: &settings::LlmConfig,
    task_id: i64,
    task_name: &str,
) -> Result<(), String> {
    // 锁内只做快速读写，绝不跨 await 持有连接锁
    let (evidence, existing_rules) = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        let evidence =
            preferences::unaggregated_for_task(&conn, task_id).map_err(|e| e.to_string())?;
        if evidence.is_empty() {
            return Ok(());
        }
        // 传给模型的已有规则必须覆盖 active 与 proposed（含全局），避免重复提炼已待确认的同类建议
        let rules = preferences::rules_for_task(&conn, task_id).map_err(|e| e.to_string())?;
        (evidence, rules)
    };

    let feedbacks_payload: Vec<serde_json::Value> = evidence
        .iter()
        .map(|entry| {
            serde_json::json!({
                "title": entry.title,
                "snippet": entry.snippet.chars().take(150).collect::<String>(),
                "action": entry.action,
                "comment": entry.comment,
            })
        })
        .collect();
    let feedbacks_json =
        serde_json::to_string(&feedbacks_payload).unwrap_or_else(|_| "[]".to_string());
    let rules_json = serde_json::to_string(&existing_rules).unwrap_or_else(|_| "[]".to_string());

    let result = llm::distill_task_preference(cfg, task_name, &feedbacks_json, &rules_json).await?;

    if !result.should_propose || result.rule_text.trim().is_empty() {
        // 攒够 3 条仍无规律才标记已处理，避免每点一次都反复重算同一批无关记录
        if evidence.len() >= 3 {
            let conn = db.lock().map_err(|e| e.to_string())?;
            let ids: Vec<i64> = evidence.iter().map(|entry| entry.id).collect();
            preferences::mark_aggregated(&conn, &ids).map_err(|e| e.to_string())?;
        }
        return Ok(());
    }

    let proposal = {
        let conn = db.lock().map_err(|e| e.to_string())?;
        let ids: Vec<i64> = evidence.iter().map(|entry| entry.id).collect();

        // 竞态防护：模型返回期间用户可能已取消并删除这批反馈，全部仍存在才允许落库
        let still_exist =
            preferences::existing_feedback_ids(&conn, &ids).map_err(|e| e.to_string())?;
        if still_exist.len() != ids.len() {
            logging::info(&format!(
                "品味提炼放弃：反馈已被取消 task={task_id} {} / {}",
                still_exist.len(),
                ids.len()
            ));
            return Ok(());
        }

        // 精确去重：已存在同文案的 active/proposed 规则时不再重复写入
        if preferences::exists_similar_rule(&conn, task_id, result.rule_text.trim())
            .map_err(|e| e.to_string())?
        {
            preferences::mark_aggregated(&conn, &ids).map_err(|e| e.to_string())?;
            logging::info(&format!(
                "品味提炼去重：规则已存在，跳过 task={task_id} rule={}",
                result.rule_text.trim()
            ));
            return Ok(());
        }

        let proposal = preferences::insert_proposed(
            &conn,
            Some(task_id),
            result.rule_text.trim(),
            &result.direction,
            result.reason.trim(),
            &evidence,
        )
        .map_err(|e| e.to_string())?;
        preferences::mark_aggregated(&conn, &ids).map_err(|e| e.to_string())?;
        proposal
    };

    let _ = app.emit("preference://proposed", &proposal);
    logging::info(&format!(
        "已生成任务级品味建议 task={task_id} rule={}",
        proposal.rule_text
    ));
    Ok(())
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

/// 最近执行记录（默认 30 条，最多 50 条）
#[tauri::command]
fn list_recent_runs(
    state: State<'_, AppState>,
    limit: Option<i64>,
) -> Result<Vec<runner::RunLogRow>, String> {
    let limit = limit.unwrap_or(30).clamp(1, 50);
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    runner::list_recent_runs(&conn, limit).map_err(|e| format!("读取执行日志失败: {e}"))
}

/// 验收用：把任务下次执行时间推到 delay 秒后（默认 120，夹在 30~600），保留原周期设置
#[tauri::command]
fn schedule_task_test_run(
    state: State<'_, AppState>,
    task_id: i64,
    delay_seconds: Option<i64>,
) -> Result<String, String> {
    let delay = delay_seconds.unwrap_or(120);
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    let next = tasks::schedule_test_run(&conn, task_id, delay)
        .map_err(|e| format!("设置测试触发时间失败: {e}"))?;
    logging::info(&format!(
        "任务 #{task_id} 已安排测试触发：{next}（约 {} 秒后）",
        delay.clamp(30, 600)
    ));
    Ok(next)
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

/// 知乎直答深挖的可复用核心结果（命令与 Copilot 工具共用）
pub(crate) struct DeepDiveCore {
    pub content: String,
    pub model: String,
    pub cached: bool,
    pub created_at: String,
}

/// 知乎直答按需深挖的核心逻辑：同一条目同一问题先读缓存，避免消耗每天 100 次的额度。
pub(crate) async fn deep_dive_core(
    db: &Arc<Mutex<Connection>>,
    item_id: i64,
    question: &str,
) -> Result<DeepDiveCore, String> {
    let question = question.trim();
    let question = if question.is_empty() {
        DEFAULT_DIVE_QUESTION
    } else {
        question
    };

    let (title, snippet, url, cached, secret, used) = {
        let conn = db.lock().map_err(|e| e.to_string())?;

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
        let used = providers::zhihu_dive_used(&conn);

        (
            title,
            snippet.unwrap_or_default(),
            url,
            cached,
            secret,
            used,
        )
    };

    if let Some((content, model, created_at)) = cached {
        return Ok(DeepDiveCore {
            content,
            model,
            cached: true,
            created_at,
        });
    }

    if secret.trim().is_empty() {
        return Err(
            "未配置知乎 Access Secret，无法调用知乎直答；请改用 search_intel 或 fetch_webpage 获取信息"
                .to_string(),
        );
    }
    if used >= providers::ZHIHU_DIVE_LIMIT {
        return Err(format!(
            "今日知乎直答额度已用完（{used}/{}），请改用 search_intel 或 fetch_webpage 获取信息",
            providers::ZHIHU_DIVE_LIMIT
        ));
    }

    logging::info(&format!("调用知乎直答深挖 item={item_id}"));
    let (content, model) =
        providers::zhihu::deep_dive(&title, &snippet, &url, question, &secret).await?;

    let created_at = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
    {
        let conn = db.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT OR REPLACE INTO deep_dives (item_id, question, content, model, created_at)
             VALUES (?1, ?2, ?3, ?4, datetime('now', 'localtime'))",
            params![item_id, question, content, model],
        )
        .map_err(|e| format!("保存深挖结果失败: {e}"))?;
        // 只有真正调用直答才计数，命中缓存不消耗额度
        let _ = providers::record_zhihu_dive(&conn);
    }

    Ok(DeepDiveCore {
        content,
        model,
        cached: false,
        created_at,
    })
}

/// 知乎直答按需深挖命令（2.2B 起也会注册为 AI 工具）
#[tauri::command]
async fn deep_dive_item(
    state: State<'_, AppState>,
    item_id: i64,
    question: Option<String>,
) -> Result<DeepDiveResult, String> {
    let core = deep_dive_core(&state.db, item_id, question.as_deref().unwrap_or("")).await?;
    Ok(DeepDiveResult {
        content: core.content,
        model: core.model,
        cached: core.cached,
        created_at: core.created_at,
    })
}

fn sanitize_file_stem(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
        })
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
        let payload = data.strip_prefix("data:image/png;base64,").unwrap_or(&data);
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
            let parsed =
                anchor.and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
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

    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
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
#[allow(clippy::too_many_arguments)]
fn save_provider_config(
    state: State<'_, AppState>,
    id: String,
    enabled: bool,
    api_key: Option<String>,
    domains: Option<String>,
    search_db: Option<String>,
    search_depth: Option<String>,
    zone: Option<String>,
    search_mode: Option<String>,
    monthly_quota: Option<u32>,
    daily_quota_limit: Option<u32>,
    per_task_limit: Option<u32>,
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
        zone.as_deref(),
        search_mode.as_deref(),
        monthly_quota,
        daily_quota_limit,
        per_task_limit,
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
        exclude_domains: Vec::new(),
        search_db: if cfg.search_db.is_empty() {
            None
        } else {
            Some(cfg.search_db.clone())
        },
        search_mode: None,
    };

    let started = std::time::Instant::now();
    let items = providers::search(&id, &req, &cfg, &feeds).await?;

    if providers::quota::is_metered(&id) {
        if let Ok(conn) = state.db.lock() {
            let today = providers::quota::local_today();
            let _ = providers::quota::record_usage(&conn, &id, &today, 1);
        }
    }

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
async fn discover_rss_from_url(
    state: State<'_, AppState>,
    url: String,
) -> Result<Vec<tools::rss_discover::DiscoveredFeed>, String> {
    let existing_urls = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        providers::rss::list(&conn)
            .map_err(|e| format!("读取现有订阅源失败: {e}"))?
            .into_iter()
            .map(|feed| feed.url)
            .collect::<Vec<_>>()
    };

    let feeds = tools::rss_discover::discover_from_url(&url, &existing_urls).await?;
    if feeds.is_empty() {
        return Err("未在该网页检测到可用的RSS或Atom订阅地址".to_string());
    }
    Ok(feeds)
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
    let launched_via_autostart = autostart::is_launched_via_autostart();
    let window_state_plugin = if launched_via_autostart {
        // 开机自启动时忽略上次窗口可见状态，避免窗口弹出打扰，保持静默驻留托盘
        tauri_plugin_window_state::Builder::default()
            .with_state_flags(
                tauri_plugin_window_state::StateFlags::all()
                    - tauri_plugin_window_state::StateFlags::VISIBLE,
            )
            .build()
    } else {
        tauri_plugin_window_state::Builder::default().build()
    };

    tauri::Builder::default()
        .plugin(window_state_plugin)
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .setup(move |app| {
            logging::init(app.handle())?;
            logging::info(if launched_via_autostart {
                "应用由开机自启动静默拉起"
            } else {
                "应用启动"
            });
            let conn = db::init(app.handle())?;
            let auto_start = settings::auto_start_enabled(&conn);
            if let Err(e) = autostart::sync_os_autostart(auto_start) {
                logging::warn(&format!("启动时同步开机自启动状态失败: {e}"));
            }
            app.manage(AppState {
                db: Arc::new(Mutex::new(conn)),
                watchlist_lock: Arc::new(tokio::sync::Mutex::new(())),
                watchlist_cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                chat_stops: Arc::new(Mutex::new(HashMap::new())),
            });
            tray::create(app.handle())?;
            if launched_via_autostart {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.hide();
                }
            }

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
            list_llm_providers,
            save_llm_providers,
            test_llm_provider,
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
            stop_task_run,
            get_active_run_traces,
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
            discover_rss_from_url,
            fetch_webpage,
            get_scheduler_settings,
            save_scheduler_settings,
            get_brief_settings,
            save_brief_settings,
            get_autostart_settings,
            save_autostart_settings,
            parse_attachment,
            parse_watchlist_input,
            list_watchlists,
            get_watchlist_items,
            create_watchlist_with_items,
            update_watchlist_rss_feeds,
            stop_watchlist_probe,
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
            list_brief_feedbacks,
            list_preferences,
            confirm_preference,
            revoke_preference,
            update_preference,
            get_user_profile,
            save_user_profile,
            apply_preference_proposal,
            apply_profile_proposal,
            apply_watchlist_triage_proposal,
            apply_rss_feeds_proposal,
            update_chat_message_proposals,
            create_task,
            list_tasks,
            list_recent_runs,
            schedule_task_test_run,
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

    fn memory_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("schema.sql")).unwrap();
        conn
    }

    #[test]
    fn watchlist_background_never_overwrites_saved_profile() {
        let conn = memory_db();
        settings::save_profile_text(&conn, "大三计算机专业学生，主攻系统安全").unwrap();

        // 传入聊天里的 background 时，仅作为本次解析上下文，绝不写回画像
        let bg = resolve_watchlist_background(&conn, Some("帮我整理这份竞赛清单".to_string()));
        assert_eq!(bg, "帮我整理这份竞赛清单");
        assert_eq!(
            settings::get_user_profile(&conn).identity,
            "大三计算机专业学生，主攻系统安全",
            "解析清单不得篡改已保存的个人画像"
        );

        // 未传 background 时回退已保存画像，同样不改写
        let fallback = resolve_watchlist_background(&conn, None);
        assert!(fallback.contains("大三计算机专业学生"));
        assert_eq!(
            settings::get_user_profile(&conn).identity,
            "大三计算机专业学生，主攻系统安全"
        );
    }

    #[test]
    fn resolve_feedback_target_never_writes_zero_foreign_key() {
        let conn = memory_db();
        conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
        conn.execute("INSERT INTO tasks (name) VALUES ('AI 大模型动向')", [])
            .unwrap();
        let task_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO items (id, source, title, url, url_norm) VALUES (1, 'arxiv', 't1', 'u1', 'u1')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO briefs (trigger, task_id, status, digest) VALUES ('manual', ?1, 'ready', '{}')",
            params![task_id],
        )
        .unwrap();
        let brief_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO brief_items (brief_id, item_id, section, rank) VALUES (?1, 1, 'main', 0)",
            params![brief_id],
        )
        .unwrap();

        // 虚拟今日总览的 0 号 brief 直接写库会触发外键错误，这正是要修复的问题
        assert!(
            conn.execute(
                "INSERT INTO feedbacks (item_id, brief_id, kind, aggregated) VALUES (1, 0, 'up', 0)",
                [],
            )
            .is_err(),
            "brief_id=0 应触发外键错误"
        );

        // 传入 0 / 空 / 真实 id 都应解析到真实 brief 与 task，写入不再报外键错
        for requested in [Some(0_i64), None, Some(brief_id)] {
            let (resolved_brief, resolved_task) =
                resolve_feedback_target(&conn, 1, requested).unwrap();
            assert_eq!(resolved_brief, Some(brief_id));
            assert_eq!(resolved_task, Some(task_id));
            conn.execute(
                "INSERT INTO feedbacks (item_id, brief_id, task_id, kind, aggregated)
                 VALUES (1, ?1, ?2, 'up', 0)",
                params![resolved_brief, resolved_task],
            )
            .unwrap();
            conn.execute("DELETE FROM feedbacks WHERE item_id = 1", [])
                .unwrap();
        }
    }

    #[test]
    fn resolve_feedback_target_returns_none_when_item_has_no_brief() {
        let conn = memory_db();
        conn.execute(
            "INSERT INTO items (id, source, title, url, url_norm) VALUES (2, 'arxiv', 't2', 'u2', 'u2')",
            [],
        )
        .unwrap();
        let (brief, task) = resolve_feedback_target(&conn, 2, Some(0)).unwrap();
        assert_eq!(brief, None);
        assert_eq!(task, None);
    }

    #[test]
    fn apply_preference_proposal_writes_active_rule() {
        let conn = memory_db();
        let id = apply_preference_row(
            &conn,
            "少推政府通稿",
            "avoid",
            "global",
            None,
            Some("用户明确要求"),
        )
        .unwrap();
        let (kind, target, rule_text, delta, status, pinned, task_id, evidence): (
            String,
            String,
            Option<String>,
            f64,
            String,
            i64,
            Option<i64>,
            String,
        ) = conn
            .query_row(
                "SELECT type, target, rule_text, delta, status, pinned, task_id, evidence
                   FROM preferences WHERE id = ?1",
                params![id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(kind, "rule");
        assert_eq!(target, "少推政府通稿");
        assert_eq!(
            rule_text.as_deref(),
            Some("少推政府通稿"),
            "rule_text 与 target 同步写入"
        );
        assert!(delta < 0.0);
        assert_eq!(status, "active");
        assert_eq!(pinned, 1, "对话确认的规则默认置顶不衰减");
        assert!(task_id.is_none(), "全局规则 task_id 必须为 NULL");
        let evidence: serde_json::Value = serde_json::from_str(&evidence).unwrap();
        assert_eq!(evidence["source"], "chat");
        assert_eq!(evidence["scope"], "global");
        assert_eq!(evidence["count"], 1);
        assert_eq!(evidence["reason"], "用户明确要求");

        // 任务级规则必须真实写入 task_id，保证任务隔离
        conn.execute("INSERT INTO tasks (name) VALUES ('任务A')", [])
            .unwrap();
        let task_id = conn.last_insert_rowid();
        let task_pref = apply_preference_row(
            &conn,
            "任务A专属：只看国产芯片进展",
            "prefer",
            "task",
            Some(task_id),
            None,
        )
        .unwrap();
        let stored_task: Option<i64> = conn
            .query_row(
                "SELECT task_id FROM preferences WHERE id = ?1",
                params![task_pref],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored_task, Some(task_id));

        // 非法输入必须拒绝
        assert!(apply_preference_row(&conn, " ", "prefer", "global", None, None).is_err());
        assert!(apply_preference_row(&conn, "x", "neutral", "global", None, None).is_err());
        assert!(apply_preference_row(&conn, "x", "prefer", "task", None, None).is_err());
        assert!(
            apply_preference_row(&conn, "x", "prefer", "task", Some(999_999), None).is_err(),
            "不存在的 taskId 必须拒绝落库"
        );
    }

    #[test]
    fn apply_watchlist_triage_updates_priority_and_schedule() {
        let conn = memory_db();
        conn.execute(
            "INSERT INTO watchlists (name, status) VALUES ('重要节点清单', 'active')",
            [],
        )
        .unwrap();
        let watchlist_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO watchlist_items
                (watchlist_id, name, priority, state, exact_deadline, next_check_at)
             VALUES (?1, 'NeurIPS 截稿', 'normal', 'CONFIRMED', '2027-06-01', '2099-01-01 00:00:00')",
            params![watchlist_id],
        )
        .unwrap();
        let item_id = conn.last_insert_rowid();

        let applied = apply_watchlist_triage_rows(
            &conn,
            &[TriageApplyInput {
                item_id,
                priority: "focus".to_string(),
                reason: Some("核心顶会，设为重点关注".to_string()),
            }],
        )
        .unwrap();
        assert_eq!(applied, 1);
        let (priority, next_check, reason): (String, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT priority, next_check_at, triage_reason FROM watchlist_items WHERE id = ?1",
                params![item_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(priority, "focus");
        assert!(next_check.is_some(), "重点关注必须保留排期");
        assert_eq!(reason.as_deref(), Some("核心顶会，设为重点关注"));

        // 切回普通追踪：保留排期与原理由
        let applied = apply_watchlist_triage_rows(
            &conn,
            &[TriageApplyInput {
                item_id,
                priority: "normal".to_string(),
                reason: Some("   ".to_string()),
            }],
        )
        .unwrap();
        assert_eq!(applied, 1);
        let (priority, next_check, reason): (String, Option<String>, Option<String>) = conn
            .query_row(
                "SELECT priority, next_check_at, triage_reason FROM watchlist_items WHERE id = ?1",
                params![item_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(priority, "normal");
        assert!(next_check.is_some(), "普通追踪也必须保留排期");
        assert_eq!(
            reason.as_deref(),
            Some("核心顶会，设为重点关注"),
            "空白 reason 必须保留原值"
        );

        // 非法关注度与不存在的 id 直接跳过
        let applied = apply_watchlist_triage_rows(
            &conn,
            &[
                TriageApplyInput {
                    item_id,
                    priority: "高".to_string(),
                    reason: None,
                },
                TriageApplyInput {
                    item_id: 999_999,
                    priority: "focus".to_string(),
                    reason: None,
                },
            ],
        )
        .unwrap();
        assert_eq!(applied, 0);
    }

    #[test]
    fn apply_rss_feeds_rows_inserts_dedups_and_attaches_rss_to_task() {
        let conn = memory_db();
        providers::rss::save(
            &conn,
            None,
            "36氪",
            "https://36kr.com/feed/",
            &["科技".to_string()],
            true,
        )
        .unwrap();

        conn.execute(
            "INSERT INTO tasks (name, sources) VALUES ('AI 大模型动向', '[\"zhihu_global\"]')",
            [],
        )
        .unwrap();
        let task_id = conn.last_insert_rowid();

        let result = apply_rss_feeds_rows(
            &conn,
            &[
                RssFeedApplyInput {
                    name: "36氪重复".to_string(),
                    url: "https://36kr.com/feed".to_string(),
                    tags: vec!["科技".to_string()],
                },
                RssFeedApplyInput {
                    name: "Hugging Face Blog".to_string(),
                    url: "https://huggingface.co/blog/feed.xml".to_string(),
                    tags: vec!["AI".to_string(), "开源".to_string()],
                },
                RssFeedApplyInput {
                    name: "HF 重复".to_string(),
                    url: "https://huggingface.co/blog/feed.xml/".to_string(),
                    tags: vec![],
                },
            ],
            Some(task_id),
        )
        .unwrap();

        assert_eq!(result.added, 1);
        assert_eq!(result.skipped, 2);
        assert_eq!(result.attached_task_name.as_deref(), Some("AI 大模型动向"));

        let feeds = providers::rss::list(&conn).unwrap();
        assert_eq!(feeds.len(), 2);

        let sources_json: String = conn
            .query_row(
                "SELECT sources FROM tasks WHERE id = ?1",
                params![task_id],
                |row| row.get(0),
            )
            .unwrap();
        let sources: Vec<String> = serde_json::from_str(&sources_json).unwrap();
        assert_eq!(sources, vec!["zhihu_global".to_string(), "rss".to_string()]);

        // 再次关联同一任务时不应重复追加 rss
        let second = apply_rss_feeds_rows(
            &conn,
            &[RssFeedApplyInput {
                name: "阮一峰的网络日志".to_string(),
                url: "https://www.ruanyifeng.com/blog/atom.xml".to_string(),
                tags: vec!["工程".to_string()],
            }],
            Some(task_id),
        )
        .unwrap();
        assert_eq!(second.added, 1);
        assert_eq!(second.skipped, 0);
        assert!(second.attached_task_name.is_none());

        let sources_json: String = conn
            .query_row(
                "SELECT sources FROM tasks WHERE id = ?1",
                params![task_id],
                |row| row.get(0),
            )
            .unwrap();
        let sources: Vec<String> = serde_json::from_str(&sources_json).unwrap();
        assert_eq!(sources, vec!["zhihu_global".to_string(), "rss".to_string()]);
    }
}
