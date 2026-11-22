// InteBuddy 应用入口：日志、数据库、托盘与命令注册

mod arxiv;
mod config;
mod db;
mod items;
mod llm;
mod logging;
mod runner;
mod settings;
mod tasks;
mod tray;
mod zhihu;

use std::sync::Mutex;

use rusqlite::Connection;
use tauri::{Manager, State, WindowEvent};

pub struct AppState {
    pub db: Mutex<Connection>,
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
    let found = arxiv::search(&query, limit).await?;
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
    }))
}

#[tauri::command]
fn save_llm_settings(
    state: State<'_, AppState>,
    base_url: String,
    model: String,
    api_key: Option<String>,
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
async fn parse_task_intent(
    state: State<'_, AppState>,
    text: String,
) -> Result<llm::TaskDraft, String> {
    if text.trim().is_empty() {
        return Err("请先描述你关注的内容".to_string());
    }

    let cfg = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        settings::load_llm(&conn)
    };

    llm::parse_task(&cfg, text.trim()).await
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

    let cfg = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        settings::load_llm(&conn)
    };

    llm::refine_task(&cfg, &draft, instruction.trim()).await
}

#[tauri::command]
async fn plan_message(
    state: State<'_, AppState>,
    text: String,
) -> Result<llm::PlanResult, String> {
    if text.trim().is_empty() {
        return Err("请先描述你的需求".to_string());
    }

    let (cfg, briefs) = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        let briefs = tasks::briefs(&conn).map_err(|e| format!("读取任务失败: {e}"))?;
        (settings::load_llm(&conn), briefs)
    };

    let mut plan = llm::plan_message(&cfg, text.trim(), &briefs).await?;

    // 校验 update 指向的任务确实存在，否则按新建处理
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

    Ok(plan)
}

#[tauri::command]
async fn run_task_now(
    state: State<'_, AppState>,
    id: i64,
) -> Result<runner::RunSummary, String> {
    let cfg = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        settings::load_llm(&conn)
    };

    let summary = runner::run_task(&state.db, &cfg, id).await?;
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

    let (cfg, current) = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        let current = tasks::load_draft(&conn, id)
            .map_err(|e| format!("读取任务失败: {e}"))?
            .ok_or_else(|| format!("任务 #{id} 不存在"))?;
        (settings::load_llm(&conn), current)
    };

    llm::refine_task(&cfg, &current, instruction.trim()).await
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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            logging::init(app.handle())?;
            logging::info("应用启动");
            let conn = db::init(app.handle())?;
            app.manage(AppState {
                db: Mutex::new(conn),
            });
            tray::create(app.handle())?;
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
            plan_message,
            run_task_now,
            get_latest_brief,
            create_task,
            list_tasks,
            delete_task,
            get_task_draft,
            refine_task_intent,
            update_task
        ])
        .run(tauri::generate_context!())
        .expect("InteBuddy 启动失败");
}
