// InteBuddy 应用入口：日志、数据库、托盘与命令注册

mod arxiv;
mod db;
mod items;
mod logging;
mod tray;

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
            count_items
        ])
        .run(tauri::generate_context!())
        .expect("InteBuddy 启动失败");
}
