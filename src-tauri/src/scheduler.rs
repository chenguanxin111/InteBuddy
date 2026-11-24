// 后台调度：每 30 秒检查到期任务，执行后重算下次时间并合并通知

use std::sync::Arc;
use std::time::Duration;

use rusqlite::{params, Connection};
use tauri::{AppHandle, Manager};

use crate::AppState;

pub fn spawn(app: AppHandle) {
    tauri::async_runtime::spawn(async move { run(app).await });
}

async fn run(app: AppHandle) {
    {
        let state = app.state::<AppState>();
        if let Ok(conn) = state.db.lock() {
            let _ = crate::tasks::ensure_schedules(&conn);
        }
    }

    let mut ticker = tokio::time::interval(Duration::from_secs(30));
    loop {
        ticker.tick().await;
        tick(&app).await;
    }
}

async fn tick(app: &AppHandle) {
    let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();

    let (ids, cfg, scheduler) = {
        let state = app.state::<AppState>();
        let Ok(conn) = state.db.lock() else {
            return;
        };
        let ids = crate::tasks::due_ids(&conn, &now).unwrap_or_default();
        let cfg = crate::settings::load_llm(&conn);
        let scheduler = crate::settings::scheduler_settings(&conn);
        (ids, cfg, scheduler)
    };

    if ids.is_empty() {
        return;
    }

    let db: Arc<std::sync::Mutex<Connection>> = app.state::<AppState>().db.clone();
    let mut ready = 0usize;
    let mut last_brief: Option<i64> = None;

    for id in ids {
        match crate::runner::run_task(&db, &cfg, id, Some(app), "scheduled").await {
            Ok(summary) => {
                ready += 1;
                last_brief = Some(summary.brief.id);
                crate::logging::info(&format!("定时任务 #{id} 执行完成"));
            }
            Err(e) => crate::logging::warn(&format!("定时任务 #{id} 执行失败: {e}")),
        }

        if let Ok(conn) = db.lock() {
            let next = conn
                .query_row(
                    "SELECT freq_type, freq_time, freq_days FROM tasks WHERE id = ?1",
                    params![id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, Option<String>>(2)?,
                        ))
                    },
                )
                .ok()
                .and_then(|(freq_type, freq_time, freq_days_text)| {
                    let days: Vec<i64> = freq_days_text
                        .and_then(|text| serde_json::from_str(&text).ok())
                        .unwrap_or_default();
                    crate::tasks::compute_next(&freq_type, &freq_time, &days)
                });

            let _ = conn.execute(
                "UPDATE tasks SET last_run_at = datetime('now'), next_run_at = ?2 WHERE id = ?1",
                params![id, next],
            );
        }
    }

    if ready > 0 {
        use chrono::Timelike;
        let hour = chrono::Local::now().hour();
        if crate::settings::is_quiet_hour(&scheduler, hour) {
            crate::logging::info(&format!("静默时段，跳过系统通知（{ready} 份新简报）"));
        } else {
            notify(app, ready, last_brief);
        }
    }
}

fn notify(app: &AppHandle, count: usize, brief_id: Option<i64>) {
    use tauri_plugin_notification::NotificationExt;

    let body = if count == 1 {
        "1 份新简报已生成，点击查看".to_string()
    } else {
        format!("{count} 份新简报已生成，点击查看最新一份")
    };

    let mut builder = app
        .notification()
        .builder()
        .title("InteBuddy")
        .body(body);

    // 把简报 ID 带进通知，点击时据此跳转到对应简报
    if let Some(id) = brief_id {
        builder = builder.extra("briefId", id);
    }

    if let Err(e) = builder.show() {
        crate::logging::warn(&format!("系统通知发送失败: {e}"));
    } else {
        crate::logging::info(&format!("已发送系统通知（{count} 份新简报）"));
    }
}
